//! The release channel is fixed when packaging. Runtime requests can choose
//! an installed product or camera model, never a verification key or URL.
mod reuse;
mod watch;
#[cfg(windows)]
mod windows;
use crate::{client, endpoint, engine::guard_link, now, read_limited, Error, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::signature::{self, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
};
const MAX: u64 = 2 << 30;
const BLOCK: u64 = 4 << 20;
const DOMAIN: &[u8] = b"Z-nsh release catalog v1\n";
type View = Arc<Mutex<Value>>;
pub type Installer = fn(&Path, &str, u64) -> Result<String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    manifest: String,
    signature: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema: u32,
    expires: u64,
    entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    features: Option<watch::Features>,
}
#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
struct Entry {
    platform: String,
    product: String,
    version: String,
    build: u64,
    url: String,
    size: u64,
    sha256: String,
    notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rollout: Option<Rollout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reuse: Option<reuse::Reuse>,
}
#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
struct Rollout {
    channel: String,
    regions: Vec<String>,
    percent: u8,
    minimum_build: u64,
}
impl Rollout {
    fn valid(&self, entry: &Entry) -> bool {
        entry.platform != "firmware"
            && !self.channel.is_empty()
            && self.channel.len() <= 40
            && self
                .channel
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            && self.regions.len() <= 256
            && self
                .regions
                .iter()
                .all(|v| v.len() == 2 && v.bytes().all(|c| c.is_ascii_uppercase()))
            && self.percent <= 100
            && self.minimum_build <= entry.build
    }
    fn includes(&self, channel: &str, region: &str, bucket: u8) -> bool {
        self.channel == channel
            && bucket < self.percent
            && (self.regions.is_empty() || self.regions.iter().any(|r| r == region))
    }
}
fn bucket(dir: &Path) -> Result<u8> {
    let path = dir.join("rollout-v1");
    guard_link(&path)?;
    if !path.try_exists()? {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        let random = uuid::Uuid::new_v4().as_u128() % 100;
        tmp.write_all(&[random as u8])?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&path).map_err(|_| Error::LocalIo)?;
    }
    let data = read_limited(File::open(path)?, 1)?;
    data.first()
        .copied()
        .filter(|v| *v < 100)
        .ok_or(Error::InvalidDocument)
}
fn policy(dir: &Path, key: &str, feed: &str, startup: bool) -> Result<Catalog> {
    let uri = endpoint(feed)?;
    let path = dir.join(format!(
        "catalog-{:x}",
        Sha256::digest(format!("{feed} {key}"))
    ));
    guard_link(&path)?;
    let fetch = (|| -> Result<Vec<u8>> {
        let client = if startup {
            crate::client_builder()
                .timeout(std::time::Duration::from_millis(1800))
                .build()
        } else {
            client()
        };
        let response = client.get(uri.as_str()).call()?;
        if response.status() != 200 {
            return Err(Error::Network);
        }
        read_limited(response.into_reader(), 1 << 20)
    })();
    match fetch.and_then(|bytes| verify(&bytes, key).map(|catalog| (bytes, catalog))) {
        Ok((bytes, catalog)) => {
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            tmp.write_all(&bytes)?;
            tmp.as_file().sync_all()?;
            tmp.persist(&path).map_err(|_| Error::LocalIo)?;
            Ok(catalog)
        }
        Err(_) if startup && path.is_file() => {
            verify(&read_limited(File::open(path)?, 1 << 20)?, key)
        }
        Err(e) => Err(e),
    }
}
#[derive(Clone, Deserialize)]
struct Installed {
    id: String,
    build: u64,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Request {
    action: String,
    root: PathBuf,
    model: String,
    firmware: String,
    #[serde(skip)]
    bucket: u8,
}
fn verify(envelope: &[u8], key: &str) -> Result<Catalog> {
    let decode = |s: &str| STANDARD.decode(s).map_err(|_| Error::Integrity);
    let env: Envelope = serde_json::from_slice(envelope)?;
    let signed = decode(&env.manifest)?;
    let public_key = decode(key)?;
    if public_key.len() != 32 {
        return Err(Error::InvalidConfig);
    }
    UnparsedPublicKey::new(&signature::ED25519, public_key)
        .verify(
            &[DOMAIN, signed.as_slice()].concat(),
            &decode(&env.signature)?,
        )
        .map_err(|_| Error::Integrity)?;
    let manifest: Catalog = serde_json::from_slice(&signed)?;
    if manifest.schema != 1
        || now() >= manifest.expires
        || manifest.entries.len() > 512
        || manifest.features.as_ref().is_some_and(|f| !f.valid())
    {
        return Err(Error::InvalidDocument);
    }
    for e in &manifest.entries {
        endpoint(&e.url)?;
        if e.reuse.as_ref().is_some_and(|r| !r.valid(e))
            || e.rollout.as_ref().is_some_and(|r| !r.valid(e))
            || e.size == 0
            || e.size > MAX
            || e.build == 0
            || e.build > i64::MAX as u64
            || e.sha256.len() != 64
            || !e
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || e.notes.len() > 8192
            || e.version.is_empty()
            || e.version.len() > 100
            || e.product.is_empty()
            || e.product.len() > 200
        {
            return Err(Error::InvalidDocument);
        }
    }
    Ok(manifest)
}
fn version(s: &str) -> Result<[u32; 4]> {
    let mut parts = [0; 4];
    let raw = s.trim().trim_start_matches(['v', 'V', 'C', ':', ' ']);
    for (index, part) in raw.split('.').enumerate() {
        if index > 3 || part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Unsupported);
        }
        parts[index] = part.parse().map_err(|_| Error::Unsupported)?;
    }
    Ok(parts)
}
fn select(
    c: &Catalog,
    platform: &str,
    installed: &Installed,
    request: &Request,
) -> Result<Option<Entry>> {
    let mut chosen: Option<Entry> = None;
    let camera = !request.model.is_empty();
    let mut floor = 0;
    let channel = option_env!("ZNSH_UPDATE_CHANNEL").unwrap_or("stable");
    let region = option_env!("ZNSH_UPDATE_REGION").unwrap_or("");
    for e in &c.entries {
        if camera {
            if e.platform != "firmware"
                || e.product != request.model
                || version(&e.version)? <= version(&request.firmware)?
            {
                continue;
            }
        } else if e.platform != platform || e.product != installed.id || e.build <= installed.build
        {
            continue;
        }
        if let Some(rule) = &e.rollout {
            if !rule.includes(channel, region, request.bucket) {
                continue;
            }
            floor = floor.max(rule.minimum_build);
        }
        let newer = match &chosen {
            None => true,
            Some(last) if camera => version(&e.version)? > version(&last.version)?,
            Some(last) => e.build > last.build,
        };
        if newer {
            chosen = Some(e.clone())
        }
    }
    if let Some(e) = chosen.as_mut().filter(|_| floor > 0) {
        e.rollout
            .get_or_insert_with(|| Rollout {
                channel: channel.to_string(),
                regions: vec![],
                percent: 100,
                minimum_build: 0,
            })
            .minimum_build = floor;
    }
    Ok(chosen)
}

fn check_file(path: &Path, e: &Entry) -> Result<()> {
    guard_link(path)?;
    let mut file = File::open(path)?;
    if file.metadata()?.len() != e.size {
        return Err(Error::Integrity);
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    if format!("{:x}", hash.finalize()) != e.sha256 {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn stage(
    dir: &Path,
    e: &Entry,
    stop: &AtomicBool,
    status: &View,
    installed: Option<&Path>,
) -> Result<(PathBuf, u64)> {
    let ext = match e.platform.as_str() {
        "android" => "apk",
        "windows" => "exe",
        "linux" => "tar.gz",
        "macos" => "zip",
        "firmware" => "bin",
        _ => return Err(Error::Unsupported),
    };
    let path = dir.join(format!("{}.{}", e.sha256, ext));
    let tmp = path.with_extension("part");
    guard_link(dir)?;
    guard_link(&tmp)?;
    guard_link(&path)?;
    if path.try_exists()? {
        check_file(&path, e)?;
        return Ok((path, 0));
    }
    let agent = client();
    let mut out = OpenOptions::new().create(true).append(true).open(&tmp)?;
    let mut offset = out.metadata()?.len();
    if offset > e.size {
        out.set_len(0)?;
        offset = 0;
    }
    if fs2::available_space(dir)? < e.size - offset + (64 << 20) {
        return Err(Error::Quota);
    }
    let mut local = reuse::Source::find(e, dir, ext, installed);
    let mut reused = 0;
    while offset < e.size {
        if stop.load(Ordering::Acquire) {
            return Err(Error::Paused);
        }
        let mut limit = (offset + BLOCK).min(e.size);
        if let Some(source) = &mut local {
            let (next, count) = source.next(offset, limit, &mut out)?;
            if count > 0 {
                offset += count;
                reused += count;
                *status.lock().unwrap() =
                    json!({"state":"Downloading","received":offset,"size":e.size,"reused":reused});
                continue;
            }
            limit = next;
        }
        let end = limit - 1;
        let response = agent
            .get(&e.url)
            .set("Accept-Encoding", "identity")
            .set("Range", &format!("bytes={offset}-{end}"))
            .call()?;
        let length = match response.status() {
            206 if response.header("Content-Range")
                == Some(format!("bytes {offset}-{end}/{}", e.size).as_str()) =>
            {
                end + 1 - offset
            }
            200 => {
                reused = 0;
                if offset > 0 {
                    out.set_len(0)?;
                    offset = 0
                }
                e.size
            }
            _ => return Err(Error::Integrity),
        };
        let mut reader = response.into_reader();
        let mut remaining = length;
        let mut buffer = [0u8; 65536];
        while remaining > 0 {
            if stop.load(Ordering::Acquire) {
                return Err(Error::Paused);
            }
            let limit = remaining.min(buffer.len() as u64) as usize;
            let n = reader
                .read(&mut buffer[..limit])
                .map_err(|_| Error::Network)?;
            if n == 0 {
                return Err(Error::Network);
            }
            out.write_all(&buffer[..n])?;
            remaining -= n as u64;
            offset += n as u64;
            *status.lock().unwrap() =
                json!({"state":"Downloading","received":offset,"size":e.size});
        }
        if reader.read(&mut buffer[..1]).map_err(|_| Error::Network)? != 0 {
            return Err(Error::Integrity);
        }
        out.sync_all()?;
    }
    out.sync_all()?;
    drop(out);
    if let Err(err) = check_file(&tmp, e) {
        fs::remove_file(&tmp)?;
        return Err(err);
    }
    fs::rename(&tmp, &path)?;
    Ok((path, reused))
}

fn rollback(catalog: &Catalog, installed: &Installed, entry: &Entry) -> Option<Entry> {
    if entry.platform != "windows"
        || entry.product != installed.id
        || entry.build <= installed.build
    {
        return None;
    }
    let mut choices = catalog.entries.iter().filter(|e| {
        e.platform == "windows"
            && e.product == installed.id
            && e.build == installed.build
            && e.sha256 != entry.sha256
            && e.rollout
                .as_ref()
                .is_none_or(|p| p.channel == option_env!("ZNSH_UPDATE_CHANNEL").unwrap_or("stable"))
    });
    let candidate = choices.next()?;
    choices.next().is_none().then(|| candidate.clone())
}
struct Offer {
    rollback: Option<Entry>,
    prepared: bool,
    reused: u64,
    required: bool,
    entry: Entry,
    expires: u64,
    dir: PathBuf,
    verified: Option<PathBuf>,
}
impl Offer {
    fn status(&self, install: bool) -> Value {
        let e = &self.entry;
        #[cfg(windows)]
        let desktop = windows::enabled();
        #[cfg(not(windows))]
        let desktop = false;
        json!({"state":if self.verified.is_some(){"Verified"}else{"Available"},
            "required":self.required,"expires":self.expires,"model":if e.platform=="firmware"{e.product.as_str()}else{""},
            "product":e.product,"version":e.version,"size":e.size,"notes":e.notes,
            "previous":if desktop {self.rollback.as_ref().map(|r|r.size)}else{None},
            "prepared":self.prepared,
            "path":self.verified,"reused":self.reused,"install":install&&self.verified.is_some()&&e.platform=="android"})
    }
}
pub struct Releases {
    notices: watch::State,
    tx: mpsc::SyncSender<Request>,
    stop: Arc<AtomicBool>,
    status: View,
    busy: Arc<AtomicBool>,
}
impl Releases {
    pub fn new(meta: &str, installer: Option<Installer>, installed_file: Option<PathBuf>) -> Self {
        let product = serde_json::from_str::<Installed>(meta).ok();
        let key = option_env!("ZNSH_UPDATE_PUBLIC_KEY").unwrap_or("");
        let feed = option_env!("ZNSH_UPDATE_FEED").unwrap_or("");
        let configured = !key.is_empty() && !feed.is_empty();
        let (tx, rx) = mpsc::sync_channel::<Request>(1);
        let stop = Arc::new(AtomicBool::new(false));
        let busy = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(
            json!({"state":if configured{"Ready"}else{"Unconfigured"}}),
        ));
        let notices = watch::State::default();
        let news = notices.clone();
        let (shared, stopping, working) = (status.clone(), stop.clone(), busy.clone());
        std::thread::spawn(move || {
            let mut offer: Option<Offer> = None;
            let mut watching = false;
            #[cfg(windows)]
            let mut scheduled: Option<Value> = None;
            while let Ok(mut r) = rx.recv() {
                use nx_core::diagnostics::{Area, Operation};
                let op = Operation::start(Area::Update, &r.action);
                let result = (|| {
                    #[cfg(windows)]
                    if let Some(status) = &scheduled {
                        return Ok(status.clone());
                    }
                    if !configured {
                        return Ok(json!({"state":"Unconfigured"}));
                    }
                    if matches!(r.action.as_str(), "release.check" | "release.start") {
                        let installed = product.as_ref().ok_or(Error::InvalidConfig)?;
                        if !r.root.is_absolute() {
                            return Err(Error::InvalidPath);
                        }
                        let dir = r.root.canonicalize()?.join("signed-updates");
                        guard_link(&dir)?;
                        fs::create_dir_all(&dir)?;
                        r.bucket = bucket(&dir)?;
                        if cfg!(target_os = "android") && !watching && r.action == "release.start" {
                            watch::start(&news, dir.clone(), installed.clone(), key, feed);
                            watching = true;
                        }
                        let catalog = policy(&dir, key, feed, r.action == "release.start")?;
                        if cfg!(target_os = "android") {
                            news.lock().unwrap().accept(&catalog, installed, r.bucket)?;
                        }
                        let Some(entry) = select(&catalog, std::env::consts::OS, installed, &r)?
                        else {
                            offer = None;
                            return Ok(json!({"state":"Current"}));
                        };
                        offer = Some(Offer {
                            rollback: rollback(&catalog, installed, &entry),
                            prepared: false,
                            reused: 0,
                            required: entry
                                .rollout
                                .as_ref()
                                .is_some_and(|p| installed.build < p.minimum_build),
                            entry,
                            expires: catalog.expires,
                            dir,
                            verified: None,
                        });
                    }
                    let selected = offer.as_mut().ok_or(Error::InvalidConfig)?;
                    if now() >= selected.expires {
                        return Err(Error::InvalidDocument);
                    }
                    match r.action.as_str() {
                        "release.check" | "release.start" => (),
                        "release.download" => {
                            let (path, reused) = stage(
                                &selected.dir,
                                &selected.entry,
                                &stopping,
                                &shared,
                                installed_file.as_deref(),
                            )?;
                            selected.reused = reused;
                            selected.verified = Some(path);
                        }
                        #[cfg(windows)]
                        "release.prepare" if windows::enabled() && selected.verified.is_some() => {
                            let previous =
                                selected.rollback.as_ref().ok_or(Error::InvalidConfig)?;
                            stage(&selected.dir, previous, &stopping, &shared, None)?;
                            selected.prepared = true;
                        }
                        #[cfg(windows)]
                        "release.install"
                            if selected.entry.platform == "windows" && selected.prepared =>
                        {
                            let message = windows::schedule(selected)?;
                            let mut view = selected.status(false);
                            view["message"] = json!(message);
                            view["scheduled"] = json!(true);
                            scheduled = Some(view.clone());
                            return Ok(view);
                        }
                        "release.install" if selected.entry.platform == "android" => {
                            let path = selected.verified.as_ref().ok_or(Error::Integrity)?;
                            check_file(path, &selected.entry)?;
                            let result = installer.ok_or(Error::Unsupported)?(
                                path,
                                &selected.entry.sha256,
                                selected.entry.build,
                            )?;
                            let mut v = selected.status(true);
                            v["message"] = json!(result);
                            return Ok(v);
                        }
                        _ => return Err(Error::InvalidConfig),
                    }
                    Ok(selected.status(installer.is_some()))
                })();
                op.finish(result.is_ok());
                *shared.lock().unwrap() = result.unwrap_or_else(|e| {
                    let mut view = offer
                        .as_ref()
                        .map(|o| o.status(installer.is_some()))
                        .unwrap_or(json!({"state":"Ready"}));
                    view["error"] = json!(e.to_string());
                    view
                });
                working.store(false, Ordering::Release);
            }
        });
        Self {
            notices,
            tx,
            stop,
            status,
            busy,
        }
    }
    pub fn call(&self, input: &str) -> Result<Value> {
        let req: Request = serde_json::from_str(input)?;
        if req.action == "release.features" {
            return Ok(self.notices.lock().unwrap().status());
        }
        if req.action == "release.pause" {
            self.stop.store(true, Ordering::Release)
        } else if req.action != "release.status" {
            if self.busy.swap(true, Ordering::AcqRel) {
                return Err(Error::Locked);
            }
            self.stop.store(false, Ordering::Release);
            *self.status.lock().unwrap() = json!({"state":"Checking"});
            if self.tx.try_send(req).is_err() {
                self.busy.store(false, Ordering::Release);
                return Err(Error::Locked);
            }
        }
        Ok(self.status.lock().unwrap().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        thread,
    };
    fn release() -> Entry {
        Entry {
            platform: "android".into(),
            product: "org.example.camera".into(),
            build: 9,
            version: "1.2".into(),
            notes: "Stable".into(),
            rollout: None,
            reuse: None,
            size: 6,
            sha256: format!("{:x}", Sha256::digest(b"abcdef")),
            url: "https://updates.example.org/pkg".into(),
        }
    }
    fn envelope(pair: &Ed25519KeyPair, catalog: &Catalog) -> Vec<u8> {
        let data = serde_json::to_vec(catalog).unwrap();
        let signature = pair.sign(&[DOMAIN, data.as_slice()].concat());
        serde_json::to_vec(&json!({"manifest":STANDARD.encode(data),"signature":STANDARD.encode(signature.as_ref())})).unwrap()
    }
    #[test]
    fn signed_rollouts_respect_region_channel_and_minimum_without_resampling() -> Result<()> {
        let root = tempfile::tempdir()?;
        let first = bucket(root.path())?;
        assert!(first < 100);
        assert_eq!(first, bucket(root.path())?);
        let mut rule = Rollout {
            channel: "stable".into(),
            regions: vec!["JP".into()],
            percent: 25,
            minimum_build: 9,
        };
        for (channel, region, group, eligible) in [
            ("stable", "JP", 24, true),
            ("stable", "US", 24, false),
            ("preview", "JP", 24, false),
            ("stable", "JP", 25, false),
        ] {
            assert_eq!(rule.includes(channel, region, group), eligible);
        }
        let installed = Installed {
            id: "org.example.camera".into(),
            build: 8,
        };
        let mut e = release();
        rule.regions.clear();
        e.rollout = Some(rule);
        let mut catalog = Catalog {
            schema: 1,
            features: None,
            expires: now() + 3600,
            entries: vec![e],
        };
        let mut req = Request {
            bucket: 24,
            ..Default::default()
        };
        let pair = Ed25519KeyPair::from_pkcs8(
            Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        let key = STANDARD.encode(pair.public_key().as_ref());
        let checked = verify(&envelope(&pair, &catalog), &key)?;
        let selected = select(&checked, "android", &installed, &req)?.unwrap();
        assert!(selected.rollout.unwrap().minimum_build > installed.build);
        req.bucket = 25;
        assert!(select(&checked, "android", &installed, &req)?.is_none());
        catalog.entries[0].rollout.as_mut().unwrap().minimum_build = 10;
        assert!(verify(&envelope(&pair, &catalog), &key).is_err());
        Ok(())
    }

    #[test]
    fn startup_rechecks_the_signed_cache_and_manual_checks_require_a_response() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pair = Ed25519KeyPair::from_pkcs8(
            Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        let key = STANDARD.encode(pair.public_key().as_ref());
        let catalog = Catalog {
            schema: 1,
            features: None,
            expires: now() + 60,
            entries: vec![release()],
        };
        let bytes = envelope(&pair, &catalog);
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/feed", listener.local_addr()?);
        let service = thread::spawn(move || {
            use std::io::Write;
            let (mut stream, _) = listener.accept().unwrap();
            for line in BufReader::new(&stream).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            stream.write_all(&bytes).unwrap();
        });
        assert_eq!(policy(root.path(), &key, &url, true)?.entries[0].build, 9);
        service.join().unwrap();
        assert_eq!(policy(root.path(), &key, &url, true)?.entries[0].build, 9);
        assert!(policy(root.path(), &key, &url, false).is_err());
        let file = fs::read_dir(root.path())?.next().unwrap()?.path();
        fs::write(file, b"untrusted cache")?;
        assert!(policy(root.path(), &key, &url, true).is_err());
        Ok(())
    }

    #[test]
    fn reject_tampering_expired_offers_and_downgrades() -> Result<()> {
        let pair = Ed25519KeyPair::from_pkcs8(
            Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        let key = STANDARD.encode(pair.public_key().as_ref());
        let mut catalog = Catalog {
            schema: 1,
            features: None,
            expires: now() + 3600,
            entries: vec![release()],
        };
        let signed = envelope(&pair, &catalog);
        let installed = Installed {
            id: "org.example.camera".into(),
            build: 8,
        };
        let c = verify(&signed, &key)?;
        assert_eq!(
            select(&c, "android", &installed, &Request::default())?
                .unwrap()
                .build,
            9
        );
        assert!(select(&c, "windows", &installed, &Request::default())?.is_none());
        assert!(select(
            &c,
            "android",
            &Installed {
                build: 9,
                id: installed.id.clone()
            },
            &Request::default()
        )?
        .is_none());
        assert!(verify(&signed, &STANDARD.encode([0u8; 32])).is_err());
        let mut altered: Value = serde_json::from_slice(&signed)?;
        catalog.entries[0].build = 10;
        altered["manifest"] = json!(STANDARD.encode(serde_json::to_vec(&catalog)?));
        assert!(matches!(
            verify(&serde_json::to_vec(&altered)?, &key),
            Err(Error::Integrity)
        ));
        catalog.expires = now();
        assert!(verify(&envelope(&pair, &catalog), &key).is_err());
        catalog.expires = now() + 3600;
        let e = &mut catalog.entries[0];
        e.platform = "firmware".into();
        e.product = "Test body".into();
        e.version = "1.10".into();
        let mut r = Request {
            model: "Test body".into(),
            firmware: "C: 1.9".into(),
            ..Default::default()
        };
        assert!(select(&catalog, "android", &installed, &r)?.is_some());
        r.firmware = "1.11".into();
        assert!(select(&catalog, "android", &installed, &r)?.is_none());
        r.firmware = "1.0".into();
        r.model = "Other".into();
        assert!(select(&catalog, "android", &installed, &r)?.is_none());
        catalog.entries[0].url = "http://example.org/upgrade".into();
        assert!(verify(&envelope(&pair, &catalog), &key).is_err());
        Ok(())
    }
    #[test]
    fn rollback_offer_requires_the_same_product_and_the_exact_installed_build() {
        let installed = Installed {
            id: "org.example.camera".into(),
            build: 8,
        };
        let mut next = release();
        next.platform = "windows".into();
        let mut previous = next.clone();
        previous.build = 8;
        previous.sha256 = "e".repeat(64);
        let mut c = Catalog {
            schema: 1,
            expires: now() + 60,
            features: None,
            entries: vec![next.clone(), previous.clone()],
        };
        assert_eq!(rollback(&c, &installed, &next).unwrap().build, 8);
        c.entries.push(previous);
        assert!(rollback(&c, &installed, &next).is_none());
        c.entries[1].build = 7;
        c.entries[2].platform = "android".into();
        assert!(rollback(&c, &installed, &next).is_none());
        c.entries[2].platform = "windows".into();
        c.entries[2].product = "other".into();
        assert!(rollback(&c, &installed, &next).is_none());
    }

    #[test]
    fn resume_at_verified_range_and_refuse_corrupt_payloads() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let mut e = release();
        e.url = format!("http://{}/file", listener.local_addr()?);
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut headers = String::new();
            let mut input = BufReader::new(&s);
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(input.read_line(&mut headers).unwrap(), 0)
            }
            assert!(headers.to_lowercase().contains("range: bytes=3-5"));
            s.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nConnection: close\r\n\r\ndef").unwrap();
        });
        fs::write(dir.path().join(format!("{}.part", e.sha256)), b"abc")?;
        let stop = AtomicBool::new(true);
        let view = Arc::new(Mutex::new(json!({})));
        assert_eq!(
            stage(dir.path(), &e, &stop, &view, None),
            Err(Error::Paused)
        );
        stop.store(false, Ordering::Release);
        let (path, _) = stage(dir.path(), &e, &stop, &view, None)?;
        server.join().unwrap();
        assert_eq!(fs::read(&path)?, b"abcdef");
        fs::write(&path, b"abcdex")?;
        assert_eq!(check_file(&path, &e), Err(Error::Integrity));
        fs::write(&path, b"abc")?;
        assert_eq!(check_file(&path, &e), Err(Error::Integrity));
        Ok(())
    }
    // Serve only the gaps in the signed map. Reject a full download, extra
    // requests or a range that reads bytes already in the previous package.
    fn stage_delta(entry: &Entry, dir: &Path, old: &Path, new: &Path) -> Result<(PathBuf, u64)> {
        let map = entry.reuse.as_ref().unwrap();
        let mut gaps = Vec::new();
        let mut cursor = 0;
        for &[target, _, count] in &map.spans {
            if cursor < target {
                gaps.push(cursor..target);
            }
            cursor = target + count;
        }
        if cursor < entry.size {
            gaps.push(cursor..entry.size);
        }
        let mut e = entry.clone();
        let listener = TcpListener::bind("127.0.0.1:0")?;
        e.url = format!("http://{}/file", listener.local_addr()?);
        let payload = fs::read(new)?;
        let peer = thread::spawn(move || {
            let mut sent = 0;
            for gap in gaps {
                for start in gap.clone().step_by(BLOCK as usize) {
                    let end = (start + BLOCK).min(gap.end) - 1;
                    let (mut s, _) = listener.accept().unwrap();
                    let mut headers = String::new();
                    let mut input = BufReader::new(&s);
                    while !headers.ends_with("\r\n\r\n") {
                        assert_ne!(input.read_line(&mut headers).unwrap(), 0);
                    }
                    assert!(headers
                        .to_lowercase()
                        .contains(&format!("range: bytes={start}-{end}\r\n")));
                    let bytes = &payload[start as usize..=end as usize];
                    write!(s,"HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nConnection: close\r\n\r\n",bytes.len(), payload.len()).unwrap();
                    s.write_all(bytes).unwrap();
                    sent += bytes.len() as u64;
                }
            }
            sent
        });
        let stop = AtomicBool::new(false);
        let view = Arc::new(Mutex::new(Value::Null));
        let (path, reused) = stage(dir, &e, &stop, &view, Some(old))?;
        assert_eq!(peer.join().unwrap() + reused, e.size);
        assert!(
            fs::read(&path)? == fs::read(new)?,
            "Rebuilt package differs"
        );
        Ok((path, reused))
    }

    #[test]
    #[ignore = "requires two Android packages on the PR runner"]
    fn stage_signed_companion_upgrade() -> Result<()> {
        let key = std::env::var("NX_RELEASE_KEY").unwrap();
        let manifest = PathBuf::from(std::env::var_os("NX_RELEASE_MANIFEST").unwrap());
        let catalog = verify(&fs::read(&manifest)?, &key)?;
        let [entry] = catalog.entries.as_slice() else {
            panic!("Expected one APK")
        };
        assert_eq!(entry.platform, "android");
        let root = manifest.parent().unwrap();
        let temp = tempfile::tempdir_in(root)?;
        let (path, reused) = stage_delta(
            entry,
            temp.path(),
            &root.join("companion.apk"),
            &root.join("next.apk"),
        )?;
        let report = json!({
            "build":entry.build, "apkBytes":entry.size, "transferredBytes":entry.size-reused,
            "reusedBytes":reused, "reusedPercent":100.0 * reused as f64 / entry.size as f64,
            "ranges":entry.reuse.as_ref().unwrap().spans.len()
        });
        println!("{report}");
        fs::write(root.join("android-upgrade.json"), report.to_string())?;
        assert!(
            reused * 100 >= entry.size * 60,
            "Expected at least 60% reuse for a build-number change"
        );
        fs::rename(path, root.join("rebuilt.apk"))?;
        Ok(())
    }

    #[test]
    #[ignore = "temporary keys from the PR signing workflow"]
    fn check_release_tool_output() -> Result<()> {
        let key = std::env::var("NX_RELEASE_KEY").unwrap();
        let envelope = fs::read(std::env::var_os("NX_RELEASE_MANIFEST").unwrap())?;
        let c = verify(&envelope, &key)?;
        assert_eq!(c.entries.len(), 2);
        let e = c.entries[1].clone();
        let map = e.reuse.as_ref().unwrap();
        assert_eq!(map.spans, vec![[0, 196608, 131072], [196608, 0, 131072]]);
        let fixture = PathBuf::from(std::env::var_os("NX_RELEASE_PAYLOAD").unwrap());
        let old = fixture.with_file_name("base.apk");
        let new = fixture.with_file_name("target.apk");
        let dir = tempfile::tempdir()?;
        let (_, reused) = stage_delta(&e, dir.path(), &old, &new)?;
        assert_eq!(reused * 100 / e.size, 80);
        assert!(reuse::Source::find(&e, dir.path(), "apk", Some(&new)).is_none());
        let mut broken = e.clone();
        broken.reuse.as_mut().unwrap().spans[1][0] = 1;
        assert!(!broken.reuse.as_ref().unwrap().valid(&broken));
        broken.reuse.as_mut().unwrap().spans[0][1] = u64::MAX;
        assert!(!broken.reuse.as_ref().unwrap().valid(&broken));
        let mut notices = watch::Notices::default();
        let mut installed = Installed {
            id: "org.example.camera".into(),
            build: 1,
        };
        notices.accept(&c, &installed, 39)?;
        assert_eq!(notices.status()["parallel"], true);
        assert_eq!(notices.status()["bracket"], false);
        notices.accept(&c, &installed, 40)?;
        assert_eq!(notices.status()["parallel"], false);
        installed.id = "unrelated".into();
        notices.accept(&c, &installed, 40)?;
        assert_eq!(notices.status()["parallel"], true);
        assert_eq!(notices.status()["bracket"], true);
        assert_eq!(c.entries[1].rollout.as_ref().unwrap().minimum_build, 5);
        check_file(
            Path::new(&std::env::var_os("NX_RELEASE_PAYLOAD").unwrap()),
            &c.entries[0],
        )
    }
}

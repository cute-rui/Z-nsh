//! The release channel is fixed when packaging. Runtime requests can choose
//! an installed product or camera model, never a verification key or URL.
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
}
#[derive(Deserialize)]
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
    if manifest.schema != 1 || now() >= manifest.expires || manifest.entries.len() > 512 {
        return Err(Error::InvalidDocument);
    }
    for e in &manifest.entries {
        endpoint(&e.url)?;
        if e.size == 0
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
        let newer = match &chosen {
            None => true,
            Some(last) if camera => version(&e.version)? > version(&last.version)?,
            Some(last) => e.build > last.build,
        };
        if newer {
            chosen = Some(e.clone())
        }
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
fn stage(dir: &Path, e: &Entry, stop: &AtomicBool, status: &View) -> Result<PathBuf> {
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
        return Ok(path);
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
    while offset < e.size {
        if stop.load(Ordering::Acquire) {
            return Err(Error::Paused);
        }
        let end = (offset + BLOCK).min(e.size) - 1;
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
    drop(out);
    if let Err(err) = check_file(&tmp, e) {
        fs::remove_file(&tmp)?;
        return Err(err);
    }
    fs::rename(&tmp, &path)?;
    Ok(path)
}

struct Offer {
    entry: Entry,
    expires: u64,
    dir: PathBuf,
    verified: Option<PathBuf>,
}
impl Offer {
    fn status(&self, install: bool) -> Value {
        let e = &self.entry;
        json!({"state":if self.verified.is_some(){"Verified"}else{"Available"},
            "model":if e.platform=="firmware"{e.product.as_str()}else{""},
            "product":e.product,"version":e.version,"size":e.size,"notes":e.notes,
            "path":self.verified,"install":install&&self.verified.is_some()&&e.platform=="android"})
    }
}
pub struct Releases {
    tx: mpsc::SyncSender<Request>,
    stop: Arc<AtomicBool>,
    status: View,
    busy: Arc<AtomicBool>,
}
impl Releases {
    pub fn new(meta: &'static str, installer: Option<Installer>) -> Self {
        let key = option_env!("ZNSH_UPDATE_PUBLIC_KEY").unwrap_or("");
        let feed = option_env!("ZNSH_UPDATE_FEED").unwrap_or("");
        let configured = !key.is_empty() && !feed.is_empty();
        let (tx, rx) = mpsc::sync_channel::<Request>(1);
        let stop = Arc::new(AtomicBool::new(false));
        let busy = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(
            json!({"state":if configured{"Ready"}else{"Unconfigured"}}),
        ));
        let (shared, stopping, working) = (status.clone(), stop.clone(), busy.clone());
        std::thread::spawn(move || {
            let mut offer: Option<Offer> = None;
            while let Ok(r) = rx.recv() {
                use nx_core::diagnostics::{Area, Operation};
                let op = Operation::start(Area::Update, &r.action);
                let result = (|| {
                    if !configured {
                        return Ok(json!({"state":"Unconfigured"}));
                    }
                    if r.action == "release.check" {
                        offer = None;
                        let installed: Installed = serde_json::from_str(meta)?;
                        let uri = endpoint(feed)?;
                        let res = client().get(uri.as_str()).call()?;
                        if res.status() != 200 {
                            return Err(Error::Network);
                        }
                        let catalog = verify(&read_limited(res.into_reader(), 1 << 20)?, key)?;
                        let Some(entry) = select(&catalog, std::env::consts::OS, &installed, &r)?
                        else {
                            return Ok(json!({"state":"Current"}));
                        };
                        if !r.root.is_absolute() {
                            return Err(Error::InvalidPath);
                        }
                        let dir = r.root.canonicalize()?.join("signed-updates");
                        guard_link(&dir)?;
                        fs::create_dir_all(&dir)?;
                        offer = Some(Offer {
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
                        "release.check" => (),
                        "release.download" => {
                            let path = stage(&selected.dir, &selected.entry, &stopping, &shared)?;
                            selected.verified = Some(path);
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
            tx,
            stop,
            status,
            busy,
        }
    }
    pub fn call(&self, input: &str) -> Result<Value> {
        let req: Request = serde_json::from_str(input)?;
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
        assert_eq!(stage(dir.path(), &e, &stop, &view), Err(Error::Paused));
        stop.store(false, Ordering::Release);
        let path = stage(dir.path(), &e, &stop, &view)?;
        server.join().unwrap();
        assert_eq!(fs::read(&path)?, b"abcdef");
        fs::write(&path, b"abcdex")?;
        assert_eq!(check_file(&path, &e), Err(Error::Integrity));
        fs::write(&path, b"abc")?;
        assert_eq!(check_file(&path, &e), Err(Error::Integrity));
        Ok(())
    }
    #[test]
    #[ignore = "temporary keys from the PR signing workflow"]
    fn check_release_tool_output() -> Result<()> {
        let key = std::env::var("NX_RELEASE_KEY").unwrap();
        let envelope = fs::read(std::env::var_os("NX_RELEASE_MANIFEST").unwrap())?;
        let c = verify(&envelope, &key)?;
        assert_eq!(c.entries.len(), 1);
        check_file(
            Path::new(&std::env::var_os("NX_RELEASE_PAYLOAD").unwrap()),
            &c.entries[0],
        )
    }
}

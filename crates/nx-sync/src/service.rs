//! The two shells share the same serialized worker and keyring policy.
use crate::{
    ConfigStore, Credentials, Error, GitStore, LibrarySync, MediaStore, Policy, Recovery,
    RemoteMedia, Result,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use nx_core::diagnostics::{Area, Operation};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[cfg(not(target_os = "android"))]
use keyring::{Entry, Error as KeyError};
#[cfg(target_os = "android")]
use keyring_core::{Entry, Error as KeyError};

fn credential(service: &str, app: &str) -> Result<Entry> {
    #[cfg(target_os = "android")]
    keyring_core::set_default_store(
        android_native_keyring_store::Store::new().map_err(|_| Error::Keyring)?,
    );
    Entry::new(service, app).map_err(|_| Error::Keyring)
}

pub(crate) fn keyring(app: &str) -> Result<Entry> {
    credential("org.z-nsh.sync", app)
}

/// Verify fresh handles can read and remove a disposable value. Never
/// load or overwrite a sync, OAuth or delivery profile during the check.
fn probe_keyring() -> Result<()> {
    let account = crate::id();
    let open = || credential("org.z-nsh.storage-check", &account);
    let entry = open()?;
    let value = Zeroizing::new(crate::id());
    entry.set_password(&value).map_err(|_| Error::Keyring)?;
    let read = open().and_then(|fresh| {
        fresh
            .get_password()
            .map(Zeroizing::new)
            .map_err(|_| Error::Keyring)
    });
    entry.delete_credential().map_err(|_| Error::Keyring)?;
    if read?.as_str() != value.as_str() || !matches!(open()?.get_password(), Err(KeyError::NoEntry))
    {
        return Err(Error::Keyring);
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Profile {
    root: PathBuf,
    git: String,
    branch: String,
    user: String,
    credentials: Credentials,
    #[serde(default)]
    media: String,
    #[serde(default)]
    endpoint: String,
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    account: String,
    #[serde(default)]
    bucket: String,
    #[serde(default)]
    region: String,
    #[serde(default)]
    virtual_host: bool,
    #[serde(default)]
    paused: bool,
}

impl Profile {
    fn load(app: &str) -> Result<Option<Self>> {
        match keyring(app)?.get_password() {
            Ok(stored) => Ok(Some(serde_json::from_str(&Zeroizing::new(stored))?)),
            Err(KeyError::NoEntry) => Ok(None),
            Err(_) => Err(Error::Keyring),
        }
    }
    fn store(&self, app: &str) -> Result<()> {
        let data = Zeroizing::new(serde_json::to_string(self)?);
        keyring(app)?
            .set_password(&data)
            .map_err(|_| Error::Keyring)
    }
    fn backend(&self) -> Result<Option<RemoteMedia>> {
        let secret = &self.credentials.media_secret;
        match self.media.as_str() {
            "" | "Git" => Ok(None),
            "WebDAV" => Ok(Some(RemoteMedia::webdav(
                &self.endpoint,
                &self.prefix,
                &self.account,
                secret,
            )?)),
            "S3" => Ok(Some(RemoteMedia::s3(
                &self.endpoint,
                &self.bucket,
                &self.region,
                !self.virtual_host,
                &self.prefix,
                &self.account,
                secret,
            )?)),
            _ => Err(Error::InvalidConfig),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Request {
    #[serde(skip)]
    control: crate::media::TransferControl,
    action: String,
    known: String,
    profile: Option<Profile>,
    path: String,
    policy: Policy,
    wifi: bool,
    session_stats: bool,
    report_region: String,
    value: i64,
    text: String,
}
impl Request {
    fn pending_status(&self) -> Value {
        if matches!(
            self.action.as_str(),
            "sync" | "pause" | "resume" | "disconnect"
        ) {
            json!({"state":"CheckingStorage"})
        } else {
            json!({"state":"Connecting"})
        }
    }
}
type Status = Arc<Mutex<Value>>;
type Link = Arc<Mutex<Option<(String, Instant, Zeroizing<String>)>>>;

/// Never put a recovery secret in the shared worker status or a log.
fn generate(recovery: Recovery) -> Result<Value> {
    let key = recovery.expose();
    let png = Zeroizing::new(qr_png(&key)?);
    Ok(json!({"key":key.as_str(),"qr":format!("data:image/png;base64,{}",png.as_str())}))
}
fn qr_png(key: &str) -> Result<String> {
    // A raster image is accepted by the same importer on every platform.
    let code = qrcode::QrCode::new(key.as_bytes()).map_err(|_| Error::InvalidConfig)?;
    let side = code.width() as u32;
    let pixels = image::GrayImage::from_fn((side + 8) * 8, (side + 8) * 8, |x, y| {
        let col = x / 8;
        let row = y / 8;
        let inside = (4..side + 4).contains(&col) && (4..side + 4).contains(&row);
        let black = inside && code[((col - 4) as usize, (row - 4) as usize)] == qrcode::Color::Dark;
        image::Luma([if black { 0 } else { 255 }])
    });
    let mut data = std::io::Cursor::new(Vec::new());
    pixels
        .write_to(&mut data, image::ImageFormat::Png)
        .map_err(|_| Error::InvalidDocument)?;
    Ok(STANDARD.encode(data.get_ref()))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CameraCode {
    znsh_camera: u8,
    address: std::net::SocketAddrV4,
    name: String,
}
impl CameraCode {
    fn validate(&self) -> Result<()> {
        let ip = self.address.ip();
        if self.znsh_camera != 1
            || self.address.port() == 0
            || !(ip.is_private() || ip.is_link_local())
            || matches!(ip.octets()[3], 0 | 255)
            || self.name.len() > 128
            || self.name.trim().is_empty()
            || self.name.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
        {
            return Err(Error::InvalidDocument);
        }
        Ok(())
    }
}
fn camera_code(address: &str, name: &str) -> Result<Value> {
    let code = CameraCode {
        znsh_camera: 1,
        address: address.parse().map_err(|_| Error::InvalidConfig)?,
        name: name.to_string(),
    };
    code.validate()?;
    let png = qr_png(&serde_json::to_string(&code)?)?;
    Ok(json!({"qr":format!("data:image/png;base64,{png}")}))
}

/// The result is a suggestion for the connection form. No network action is performed.
pub fn camera_tag(bytes: &[u8]) -> Result<Value> {
    if bytes.len() > 512 {
        return Err(Error::TooLarge);
    }
    let code: CameraCode = serde_json::from_slice(bytes)?;
    code.validate()?;
    Ok(json!({"host":code.address.ip(),"port":code.address.port(),"name":code.name}))
}
pub fn scan_luma(width: u32, height: u32, pixels: Vec<u8>, recovery: bool) -> Result<Value> {
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) != pixels.len() as u64
        || pixels.len() > 2_000_000
    {
        return Err(Error::InvalidDocument);
    }
    read_symbol(
        image::GrayImage::from_raw(width, height, pixels).ok_or(Error::InvalidDocument)?,
        recovery,
    )
}
fn read_symbol(image: image::GrayImage, recovery: bool) -> Result<Value> {
    let mut result = None;
    for grid in rqrr::PreparedImage::prepare(image).detect_grids() {
        if let Ok((_, text)) = grid.decode() {
            let text = Zeroizing::new(text);
            if result.is_some() {
                return Err(Error::InvalidDocument);
            }
            result = Some(if recovery {
                let key = Recovery::import(&text)?;
                json!({"key":key.expose().as_str()})
            } else {
                camera_tag(text.as_bytes())?
            });
        }
    }
    result.ok_or(if recovery {
        Error::WrongKey
    } else {
        Error::InvalidDocument
    })
}
fn decode_image(data: &str) -> Result<Value> {
    if data.len() > 12 << 20 {
        return Err(Error::TooLarge);
    }
    let bytes = STANDARD.decode(data).map_err(|_| Error::InvalidDocument)?;
    let reader = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format()?;
    let (w, h) = reader
        .into_dimensions()
        .map_err(|_| Error::InvalidDocument)?;
    if u64::from(w) * u64::from(h) > 12_000_000 {
        return Err(Error::TooLarge);
    }
    let image = image::load_from_memory(&bytes)
        .map_err(|_| Error::InvalidDocument)?
        .into_luma8();
    read_symbol(image, true)
}
fn run(
    app: &str,
    request: Request,
    status: &Status,
    link: &Link,
    cache: &mut Option<GitStore>,
) -> Result<Value> {
    if request.action == "disconnect" {
        *cache = None;
        match keyring(app)?.delete_credential() {
            Ok(()) | Err(KeyError::NoEntry) => (),
            Err(_) => return Err(Error::Keyring),
        }
        return Ok(json!({"state":"Disconnected"}));
    }
    if request.action != "pause" {
        request.control.running()?;
    }
    let setup = matches!(request.action.as_str(), "create" | "connect");
    let mut profile = if setup {
        request.profile.ok_or(Error::InvalidConfig)?
    } else {
        let Some(saved) = Profile::load(app).inspect_err(|_| *cache = None)? else {
            *cache = None;
            return Ok(json!({"state":"NoProfile"}));
        };
        saved
    };
    if request.action == "pause" || request.action == "resume" {
        profile.paused = request.action == "pause";
        profile.store(app)?;
    }
    if profile.paused {
        *cache = None;
        return Err(Error::Paused);
    }
    if !profile.root.is_absolute() {
        return Err(Error::InvalidPath);
    }
    let key = Recovery::import(&profile.credentials.recovery)?;
    let connection = GitStore::new(
        &profile.git,
        &profile.branch,
        &profile.user,
        &profile.credentials.git_token,
    )?;
    if cache.as_ref().is_none_or(|git| !git.matches(&connection)) {
        *cache = Some(connection)
    }
    let git = cache.as_mut().ok_or(Error::InvalidConfig)?;
    let mut backend = profile.backend()?;
    if let Some(store) = &mut backend {
        store.control = request.control.clone();
    }
    let wifi_wait = request.control.no_wifi() && backend.is_some();
    let media = backend
        .as_ref()
        .filter(|_| !wifi_wait)
        .map(|b| b as &dyn MediaStore);
    let create = request.action == "create";
    let candidate = if setup {
        let checkout = git.pull()?;
        match &checkout {
            None if create => (),
            Some(files) if !create => {
                key.open(files.get("vault.age").ok_or(Error::VaultMismatch)?)?;
            }
            _ => return Err(Error::VaultMismatch),
        }
        if !profile.root.exists() {
            std::fs::create_dir_all(&profile.root)?;
        }
        checkout
    } else {
        None
    };
    let mut library = LibrarySync::open(&profile.root, key)?;
    library.control = request.control.clone();
    request.control.running()?;
    if setup {
        library.check_setup(candidate.as_ref(), create)?;
        profile.store(app)?;
    }
    drop(candidate);
    let path = &request.path;
    if matches!(
        request.action.as_str(),
        "share" | "revealShare" | "revokeShare"
    ) {
        if request.text.is_empty()
            || profile.root != PathBuf::from(&request.text)
            || profile.media != "S3"
        {
            return Err(Error::InvalidConfig);
        }
        if wifi_wait {
            return Err(Error::NeedsMedia);
        }
        let backend = backend.as_ref().ok_or(Error::NeedsMedia)?;
        let mut ready = None;
        if request.action == "revokeShare" {
            library.revoke_share(backend, path)?;
        } else {
            let object = if request.action == "share" {
                library.create_share(
                    backend,
                    path,
                    request.value.try_into().map_err(|_| Error::InvalidConfig)?,
                )?
            } else {
                path.clone()
            };
            let url = library.share_url(backend, &object)?;
            ready = Some(object.clone());
            *link.lock().unwrap() = Some((object, Instant::now(), url));
        }
        return Ok(
            json!({"state":"LinksUpdated","root":profile.root,"shares":library.shares(backend,false)?,"ready":ready,"revision":crate::id()}),
        );
    }
    match request.action.as_str() {
        "create" | "connect" | "sync" | "resume" => (),
        "policy" => {
            if request.policy != Policy::Off && backend.is_none() {
                return Err(Error::NeedsMedia);
            }
            library.policy(path, request.policy)?;
        }
        "download" => {
            if backend.is_none() {
                return Err(Error::NeedsMedia);
            }
            library.request_download(path)?;
        }
        "evict" => library.evict(path, media.ok_or(Error::NeedsMedia)?)?,
        "trash" => library.trash(path)?,
        "restore" => library.restore(path)?,
        "purge" => library.purge(path)?,
        "save" => library.save_document(path, &request.text)?,
        "keep" => library.keep_conflict(path)?,
        "rating" | "label" | "adjust" => {
            let file = library.edit_target(path)?;
            match request.action.as_str() {
                "rating" => nx_library::Library::set_rating(&file, request.value),
                "label" => nx_library::Library::set_label(&file, request.value),
                _ => nx_library::Library::set_adjust(&file, &request.text),
            }
            .map_err(|_| Error::InvalidDocument)?;
        }
        _ => return Err(Error::InvalidConfig),
    }
    *status.lock().unwrap() = json!({"state":"Syncing","root":profile.root});
    let mut report = library.sync(git, media, create)?;
    let wifi_wait = wifi_wait || (backend.is_some() && request.control.no_wifi());
    let shares = if profile.media == "S3" {
        library.shares(backend.as_ref().ok_or(Error::NeedsMedia)?, !wifi_wait)?
    } else {
        vec![]
    };
    if matches!(
        request.action.as_str(),
        "save" | "label" | "rating" | "adjust" | "evict"
    ) {
        report.applied += 1;
    }
    Ok(
        json!({"state":if wifi_wait{"WaitingForWifi"}else if !report.deferred.is_empty(){"Deferred"}else{"Synced"},"root":profile.root,"media":profile.media,
        "git":profile.git,"shares":shares,"report":report,"revision":crate::id(),"folders":library.policies(),"time":crate::now()}),
    )
}

/// The native adapter provides aggregate counts only. No traces or identifiers.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionCounts {
    known: u32,
    crashes: u32,
    anrs: u32,
    missing: u32,
}
impl SessionCounts {
    fn valid(&self) -> bool {
        self.crashes.saturating_add(self.anrs) <= self.known && self.known < i32::MAX as u32
    }
}

/// A single background worker serializes all mutations. Requests made during a
/// transfer are queued. A large file never blocks a UI callback.
pub struct SyncService {
    control: crate::media::TransferControl,
    pub(super) wifi_only: bool,
    delivery: crate::delivery::Delivery,
    releases: crate::releases::Releases,
    tx: mpsc::SyncSender<Request>,
    keyring_check: Status,
    status: Status,
    link: Link,
    next: Instant,
    local_check: Instant,
    reviewed: Option<Value>,
    reporter: crate::reports::Reporter,
    session_counts: Option<fn(bool, bool) -> Option<SessionCounts>>,
}
impl SyncService {
    pub fn new(app: &'static str) -> Self {
        Self::with_releases(app, "{}", None)
    }
    pub fn with_releases(
        app: &'static str,
        meta: &'static str,
        installer: Option<crate::Installer>,
    ) -> Self {
        Self::with_installed_package(app, meta, installer, None)
    }
    pub fn with_installed_package(
        app: &'static str,
        meta: &str,
        installer: Option<crate::Installer>,
        installed: Option<PathBuf>,
    ) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Request>(8);
        let status = Arc::new(Mutex::new(json!({"state":"Idle"})));
        let shared = status.clone();
        let keyring_check = Arc::new(Mutex::new(json!({"state":"Idle"})));
        let checked = keyring_check.clone();
        let link: Link = Arc::new(Mutex::new(None));
        let ready = link.clone();
        std::thread::spawn(move || {
            let mut cache = None;
            let mut revision = None;
            let mut pending = None;
            while let Ok(mut request) = rx.recv() {
                if request.action == "checkKeyring" {
                    let ok = probe_keyring().is_ok();
                    *checked.lock().unwrap() = json!({"state":if ok {"Verified"} else {"Keyring"}});
                    continue;
                }
                if request.action == "watch" {
                    let root = shared.lock().unwrap()["root"].as_str().map(PathBuf::from);
                    let Some(root) = root else { continue };
                    let Ok(version) = crate::engine::local_revision(&root) else {
                        continue;
                    };
                    if revision == Some(version) {
                        pending = None;
                        continue;
                    }
                    // A second identical reading avoids uploading a file still being written.
                    if pending != Some(version) {
                        pending = Some(version);
                        continue;
                    }
                    request.action = "sync".into();
                }
                *shared.lock().unwrap() = request.pending_status();
                let op = Operation::start(Area::Sync, &request.action);
                ready.lock().unwrap().take();
                let response = run(app, request, &shared, &ready, &mut cache);
                op.finish(response.is_ok() || matches!(&response, Err(Error::Paused)));
                let result = response.unwrap_or_else(|e| json!({"state":e.to_string()}));
                revision = result["root"]
                    .as_str()
                    .and_then(|r| crate::engine::local_revision(std::path::Path::new(r)).ok());
                pending = None;
                *shared.lock().unwrap() = result;
            }
        });
        Self {
            control: Default::default(),
            wifi_only: app == "companion",
            delivery: crate::delivery::Delivery::new(app),
            releases: crate::releases::Releases::new(meta, installer, installed),
            tx,
            keyring_check,
            status,
            link,
            next: Instant::now(),
            local_check: Instant::now(),
            reviewed: None,
            reporter: Default::default(),
            session_counts: None,
        }
    }
    pub fn with_session_counts(mut self, adapter: fn(bool, bool) -> Option<SessionCounts>) -> Self {
        self.session_counts = Some(adapter);
        self
    }
    pub fn command(&mut self, input: String) -> String {
        let input = Zeroizing::new(input);
        self.call(&input)
            .unwrap_or_else(|e| json!({"state":e.to_string()}))
            .to_string()
    }
    fn call(&mut self, input: &str) -> Result<Value> {
        let mut request: Request = serde_json::from_str(input)?;
        if request.action.starts_with("release.") {
            return self.releases.call(input);
        }
        if request.action.starts_with("delivery.") || request.action.starts_with("account.") {
            return self.delivery.call(input);
        }
        if matches!(request.action.as_str(), "checkKeyring" | "keyringStatus") {
            let mut check = self.keyring_check.lock().unwrap();
            if request.action == "checkKeyring" && check["state"] != "Checking" {
                self.tx.try_send(request).map_err(|_| Error::Locked)?;
                *check = json!({"state":"Checking"});
            }
            return Ok(check.clone());
        }
        request.control = self.control.clone();
        if self.wifi_only
            && !matches!(
                request.action.as_str(),
                "status" | "takeShare" | "reviewReport" | "diagnosticLevel" | "clearReport"
            )
        {
            self.control.set_wifi(request.wifi);
        }
        match request.action.as_str() {
            "diagnosticLevel" | "clearReport" | "reviewReport" => {
                use nx_core::diagnostics::{self, Level};
                if request.action == "clearReport" {
                    diagnostics::clear()?;
                }
                if request.action == "diagnosticLevel" {
                    let level = match request.text.as_str() {
                        "Activity" => Level::Activity,
                        "Errors" => Level::Errors,
                        "Off" => Level::Off,
                        _ => return Err(Error::InvalidConfig),
                    };
                    diagnostics::configure(level, std::path::Path::new(&request.path))?;
                }
                let mut snapshot = diagnostics::report();
                if let Some(counts) = self.session_counts {
                    let enabled = request.session_stats && snapshot["level"] != "Off";
                    if let Some(sample) = counts(enabled, request.action == "clearReport") {
                        if enabled && sample.valid() {
                            snapshot["sessions"] = json!(sample);
                        }
                    }
                }
                self.reviewed = Some(snapshot);
                return Ok(json!({"diagnostics":self.reviewed}));
            }
            "reportDestination" => return Ok(self.reporter.view(&request.report_region)),
            "sendReport" | "sendInterruption" => {
                return self.reporter.send(
                    self.reviewed.as_ref().ok_or(Error::InvalidDocument)?,
                    request.action == "sendInterruption",
                    &request.text,
                    &request.report_region,
                )
            }
            "exportReport" => {
                nx_core::diagnostics::export(
                    std::path::Path::new(&request.path),
                    self.reviewed.as_ref().ok_or(Error::InvalidDocument)?,
                )?;
                return Ok(json!({"saved":true}));
            }
            "generate" => return generate(Recovery::generate()),
            "cameraCode" => return camera_code(&request.path, &request.text),
            "readQR" => return decode_image(&request.text),
            "takeShare" => {
                let (id, created, url) = self.link.lock().unwrap().take().ok_or(Error::NotFound)?;
                if request.path != id || created.elapsed() > Duration::from_secs(60) {
                    return Err(Error::NotFound);
                }
                return Ok(json!({"link":url.as_str()}));
            }
            "status" => return Ok(self.status.lock().unwrap().clone()),
            "poll" => {
                let current = {
                    let status = self.status.lock().unwrap();
                    if !request.known.is_empty() && status["revision"] == request.known {
                        json!({"state":status["state"],"root":status["root"],"revision":status["revision"]})
                    } else {
                        status.clone()
                    }
                };
                if matches!(
                    current["state"].as_str(),
                    Some(
                        "CheckingStorage"
                            | "Connecting"
                            | "Syncing"
                            | "Paused"
                            | "Keyring"
                            | "Disconnected"
                            | "NoProfile"
                    )
                ) {
                    return Ok(current);
                }
                let wifi_resumed = request.wifi && current["state"] == "WaitingForWifi";
                if !wifi_resumed && Instant::now() < self.next {
                    if Instant::now() >= self.local_check && current.get("root").is_some() {
                        self.local_check = Instant::now() + Duration::from_secs(10);
                        request.action = "watch".into();
                        let _ = self.tx.try_send(request);
                    }
                    return Ok(current);
                }
                request.action = "sync".into();
            }
            _ => (),
        }
        self.next = Instant::now() + Duration::from_secs(300);
        let stop = matches!(request.action.as_str(), "pause" | "disconnect");
        let pending = request.pending_status();
        self.tx.try_send(request).map_err(|_| Error::Locked)?;
        if stop {
            self.control.pause();
            self.control = Default::default();
        }
        Ok(pending)
    }
}

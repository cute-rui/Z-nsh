//! A device-local delivery queue, independent of private library sync. The
//! worker owns persistence. Transfer threads never hold the UI status lock.
mod account;
mod files;
mod http;
mod parts;
mod route;
mod tunnel;
use crate::{
    atomic,
    engine::{guard_link, is_media, opaque, relative},
    id, now, read_limited, Error, Result,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Seek},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Default, Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
enum Mode {
    #[default]
    Put,
    Form,
    Tus,
    Cloud,
    Sftp,
    Ftps,
}
#[derive(Default, Serialize, Deserialize, Zeroize)]
#[zeroize(drop)]
#[serde(deny_unknown_fields)]
struct Target {
    #[zeroize(skip)]
    mode: Mode,
    url: String,
    #[serde(default)]
    proxy: String,
    #[serde(default)]
    certificates: String,
    #[serde(default)]
    auth: String,
    #[serde(default)]
    account: String,
    #[serde(skip)]
    bearer: String,
    #[serde(default)]
    committed: u64,
    #[serde(default)]
    storage: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    visibility: String,
    #[serde(default)]
    header: String,
    #[serde(default)]
    value: String,
    #[serde(default)]
    mime: String,
    #[serde(default)]
    resource: String,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    pin: String,
    #[serde(default)]
    user: String,
    #[serde(default)]
    camera: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    folder: String,
    #[serde(default)]
    replace: bool,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
enum State {
    Queued,
    Running,
    Waiting,
    Paused,
    Failed,
    Done,
    Cancelled,
}
#[derive(Clone, Serialize, Deserialize)]
struct Job {
    id: String,
    path: String,
    host: String,
    mode: Mode,
    bytes: u64,
    sent: u64,
    state: State,
    retries: u8,
    next: u64,
    error: String,
    completed: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    uploaded_sha256: String,
    #[serde(default)]
    page: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Command {
    action: String,
    endpoint: String,
    proxy: String,
    root: PathBuf,
    paths: Vec<String>,
    id: String,
    target: Option<Target>,
    limit: u32,
    workers: u8,
}

fn validate(target: &Target) -> Result<String> {
    match target.mode {
        Mode::Sftp | Mode::Ftps => files::validate(target),
        _ => http::validate(target),
    }
}
// Pins outlive queued files. A changed key never overwrites the trusted one.
fn pin(app: &str, host: &str, actual: &str, confirm: bool) -> Result<bool> {
    #[cfg(not(target_os = "android"))]
    use keyring::Error as KeyError;
    #[cfg(target_os = "android")]
    use keyring_core::Error as KeyError;
    let key = crate::service::keyring(&format!(
        "{}-sftp-{:x}",
        app,
        Sha256::digest(host.as_bytes())
    ))?;
    match key.get_password() {
        Ok(saved) if saved == actual => Ok(true),
        Ok(_) => Err(Error::HostKey),
        Err(KeyError::NoEntry) if confirm => {
            key.set_password(actual).map_err(|_| Error::Keyring)?;
            Ok(true)
        }
        Err(KeyError::NoEntry) => Ok(false),
        Err(_) => Err(Error::Keyring),
    }
}
fn source(root: &Path, path: &str) -> Result<File> {
    relative(path)?;
    if !is_media(path) || path.len() > 2048 {
        return Err(Error::InvalidPath);
    }
    let mut p = root.to_owned();
    for part in path.split('/') {
        p.push(part);
        guard_link(&p)?
    }
    if !p.is_file() || !p.canonicalize()?.starts_with(root) {
        return Err(Error::InvalidPath);
    }
    let file = File::open(p)?;
    if !file.metadata()?.is_file() {
        return Err(Error::InvalidPath);
    }
    Ok(file)
}
// Bind vault references to the selection and destination so copying or
// rewriting the queue cannot repurpose a stored credential for another file.
fn reference(root: &Path, job: &Job) -> Result<String> {
    let data = serde_json::to_vec(&(root, &job.id, &job.path, &job.host, job.mode, job.bytes))?;
    Ok(format!("upload-{:x}", Sha256::digest(data)))
}
trait Vault: Send + Sync {
    fn store(&self, key: &str, target: &Target) -> Result<()>;
    fn load(&self, key: &str) -> Result<Target>;
    fn erase(&self, key: &str) -> Result<()>;
    fn bearer(&self, _id: &str, _origin: &str) -> Result<String> {
        Err(Error::Auth)
    }
}
struct System(&'static str);
impl Vault for System {
    fn bearer(&self, id: &str, origin: &str) -> Result<String> {
        account::bearer(self.0, id, origin)
    }
    fn store(&self, key: &str, target: &Target) -> Result<()> {
        let json = Zeroizing::new(serde_json::to_string(target)?);
        crate::service::keyring(&format!("{}-{key}", self.0))?
            .set_password(&json)
            .map_err(|_| Error::Keyring)
    }
    fn load(&self, key: &str) -> Result<Target> {
        let value = Zeroizing::new(
            crate::service::keyring(&format!("{}-{key}", self.0))?
                .get_password()
                .map_err(|_| Error::Keyring)?,
        );
        Ok(serde_json::from_str(&value)?)
    }
    fn erase(&self, key: &str) -> Result<()> {
        crate::service::keyring(&format!("{}-{key}", self.0))?
            .delete_credential()
            .map_err(|_| Error::Keyring)
    }
}

struct Control {
    stop: AtomicBool,
    sent: AtomicU64,
    page: Mutex<Option<String>>,
    uploaded_sha256: Mutex<String>,
}
struct Progress {
    ctrl: Arc<Control>,
    vault: Arc<dyn Vault>,
    key: String,
    job: Job,
    root: PathBuf,
    rate: u64,
}
impl Progress {
    fn check(&self) -> Result<()> {
        if self.ctrl.stop.load(Relaxed) {
            return Err(Error::Paused);
        }
        Ok(())
    }
    fn save(&self, target: &Target) -> Result<()> {
        self.vault.store(&self.key, target)
    }
    fn meter<R: Read>(&self, inner: R, offset: u64) -> Meter<'_, R> {
        self.ctrl.sent.store(offset, Relaxed);
        Meter {
            inner,
            offset,
            count: 0,
            progress: self,
            started: Instant::now(),
        }
    }
    fn run(&self) -> Result<()> {
        self.check()?;
        let mut target = self.vault.load(&self.key)?;
        if target.mode != self.job.mode || validate(&target)? != self.job.host {
            return Err(Error::InvalidConfig);
        }
        let mut data = source(&self.root, &self.job.path)?;
        if data.metadata()?.len() != self.job.bytes {
            return Err(Error::Integrity);
        }
        let mut sha = Sha256::new();
        let mut buf = vec![0; 128 * 1024];
        loop {
            self.check()?;
            let n = data.read(&mut buf)?;
            if n == 0 {
                break;
            }
            sha.update(&buf[..n]);
        }
        let digest = format!("{:x}", sha.finalize());
        if target.sha256.is_empty() {
            target.sha256 = digest;
            self.save(&target)?;
        } else if target.sha256 != digest {
            return Err(Error::Integrity);
        }
        data.rewind()?;
        self.check()?;
        if !target.account.is_empty() {
            target.bearer = self.vault.bearer(&target.account, &self.job.host)?;
        }
        let plugin: &dyn UploadTarget = match target.mode {
            Mode::Put | Mode::Form | Mode::Tus | Mode::Cloud => &http::Http,
            Mode::Sftp | Mode::Ftps => &files::Files,
        };
        plugin.put(&mut target, &mut data, self)?;
        *self.ctrl.uploaded_sha256.lock().unwrap() = target.sha256.clone();
        Ok(())
    }
}
trait UploadTarget {
    fn put(&self, target: &mut Target, data: &mut File, progress: &Progress) -> Result<()>;
}
struct Meter<'a, R> {
    inner: R,
    offset: u64,
    count: u64,
    progress: &'a Progress,
    started: Instant,
}
impl<R: Read> Read for Meter<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let ctrl = &self.progress.ctrl;
        let rate = self.progress.rate;
        if ctrl.stop.load(Relaxed) {
            return Err(std::io::ErrorKind::ConnectionAborted.into());
        }
        let len = bytes.len().min(if rate == 0 {
            65536
        } else {
            (rate / 10).clamp(1, 65536) as usize
        });
        let n = self.inner.read(&mut bytes[..len])?;
        self.count += n as u64;
        if rate > 0 {
            let expected = Duration::from_secs_f64(self.count as f64 / rate as f64);
            while let Some(pause) = expected.checked_sub(self.started.elapsed()) {
                if ctrl.stop.load(Relaxed) {
                    return Err(std::io::ErrorKind::ConnectionAborted.into());
                }
                std::thread::sleep(pause.min(Duration::from_millis(40)));
            }
        }
        ctrl.sent.store(self.offset + self.count, Relaxed);
        Ok(n)
    }
}

const MAX_JOBS: usize = 256;

/// Retain exclusivity until the last transfer has stopped. Explicit unlock
/// also releases a lock while a concurrently spawned child closes inherited
/// file descriptors on exec.
struct UploadLease(File);
impl Drop for UploadLease {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}
struct Queue {
    root: PathBuf,
    lease: Arc<UploadLease>,
    file: PathBuf,
    jobs: Vec<Job>,
    workers: u8,
    limit: u32,
    vault: Arc<dyn Vault>,
    active: HashMap<String, Arc<Control>>,
    tx: mpsc::Sender<(String, Result<()>)>,
    rx: mpsc::Receiver<(String, Result<()>)>,
}
impl Drop for Queue {
    fn drop(&mut self) {
        for ctrl in self.active.values() {
            ctrl.stop.store(true, Relaxed)
        }
    }
}
impl Queue {
    fn open(root: &Path, vault: Arc<dyn Vault>) -> Result<Self> {
        if !root.is_absolute() || !root.is_dir() {
            return Err(Error::InvalidPath);
        }
        let root = root.canonicalize()?;
        let dir = root.join(".znsh");
        guard_link(&dir)?;
        fs::create_dir_all(&dir)?;
        let file = dir.join("uploads-v1.json");
        let path = dir.join("uploads.lock");
        guard_link(&path)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        lock.try_lock_exclusive().map_err(|_| Error::Locked)?;
        guard_link(&file)?;
        let mut jobs: Vec<Job> = if file.try_exists()? {
            serde_json::from_slice(&read_limited(File::open(&file)?, 2 << 20)?)?
        } else {
            Vec::new()
        };
        let mut ids = HashSet::new();
        if jobs.len() > MAX_JOBS {
            return Err(Error::TooLarge);
        }
        for job in &mut jobs {
            relative(&job.path)?;
            if !opaque(&job.id)
                || !ids.insert(job.id.clone())
                || !is_media(&job.path)
                || job.retries > 4
                || job.completed > 253_402_300_799
                || (!job.uploaded_sha256.is_empty()
                    && (job.state != State::Done
                        || job.uploaded_sha256.len() != 64
                        || !job.uploaded_sha256.bytes().all(|c| c.is_ascii_hexdigit())))
                || job.bytes == 0
                || job.path.len() > 2048
                || job.host.len() > 512
            {
                return Err(Error::InvalidDocument);
            }
            if matches!(job.state, State::Queued | State::Running | State::Waiting) {
                job.state = State::Paused
            }
        }
        let (tx, rx) = mpsc::channel();
        Ok(Self {
            root,
            lease: Arc::new(UploadLease(lock)),
            file,
            jobs,
            workers: 1,
            limit: 0,
            vault,
            active: HashMap::new(),
            tx,
            rx,
        })
    }
    fn save(&self) -> Result<()> {
        guard_link(self.file.parent().ok_or(Error::InvalidPath)?)?;
        guard_link(&self.file)?;
        let bytes = serde_json::to_vec(&self.jobs)?;
        if bytes.len() > 2 << 20 {
            return Err(Error::TooLarge);
        }
        atomic(&self.file, &bytes)
    }
    fn enqueue(&mut self, paths: &[String], target: Target) -> Result<()> {
        let host = validate(&target)?;
        if target.committed != 0
            || !target.resource.is_empty()
            || !target.sha256.is_empty()
            || paths.is_empty()
            || paths.len() > 32
            || self.jobs.len() + paths.len() > MAX_JOBS
            || host.len() > 512
            || (target.mode == Mode::Put && paths.len() != 1)
        {
            return Err(Error::InvalidConfig);
        }
        let mut batch = Vec::new();
        let mut seen = HashSet::new();
        let mut destinations = HashSet::new();
        for path in paths {
            let bytes = source(&self.root, path)?.metadata()?.len();
            if bytes == 0
                || !seen.insert(path)
                || self.jobs.iter().any(|j| {
                    j.path == *path
                        && j.host == host
                        && j.mode == target.mode
                        && !matches!(j.state, State::Done | State::Cancelled)
                })
            {
                return Err(Error::Conflict);
            }
            let id = id();
            if matches!(target.mode, Mode::Sftp | Mode::Ftps)
                && !destinations.insert(files::remote(&target, path, &id)?)
            {
                return Err(Error::Conflict);
            }
            batch.push(Job {
                id,
                path: path.clone(),
                host: host.clone(),
                mode: target.mode,
                bytes,
                sent: 0,
                state: State::Queued,
                retries: 0,
                next: 0,
                error: String::new(),
                completed: 0,
                uploaded_sha256: String::new(),
                page: None,
            });
        }
        let old = self.jobs.len();
        let mut keys = Vec::new();
        let result = (|| {
            for job in batch {
                let key = reference(&self.root, &job)?;
                self.vault.store(&key, &target)?;
                keys.push(key);
                self.jobs.push(job)
            }
            self.save()
        })();
        if result.is_err() {
            self.jobs.truncate(old);
            for key in keys {
                let _ = self.vault.erase(&key);
            }
        }
        result
    }
    fn command(&mut self, r: Command) -> Result<()> {
        if r.action == "delivery.add" {
            return self.enqueue(&r.paths, r.target.ok_or(Error::InvalidConfig)?);
        }
        if r.action == "delivery.limits" {
            if !(1..=4).contains(&r.workers) || r.limit > 1_048_576 {
                return Err(Error::InvalidConfig);
            }
            self.workers = r.workers;
            self.limit = r.limit;
            return Ok(());
        }
        let i = self
            .jobs
            .iter()
            .position(|j| j.id == r.id)
            .ok_or(Error::NotFound)?;
        let job = &mut self.jobs[i];
        let ctrl = self.active.get(&job.id);
        match r.action.as_str() {
            "delivery.up" if matches!(job.state, State::Queued | State::Waiting) => {
                let j = self.jobs.remove(i);
                self.jobs.insert(0, j);
            }
            "delivery.pause" | "delivery.cancel"
                if !matches!(job.state, State::Done | State::Cancelled) =>
            {
                if let Some(c) = ctrl {
                    c.stop.store(true, Relaxed)
                }
                job.state = if r.action == "delivery.cancel" {
                    State::Cancelled
                } else {
                    State::Paused
                };
                if job.state == State::Cancelled && ctrl.is_none() {
                    job.error = self
                        .vault
                        .erase(&reference(&self.root, job)?)
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default()
                }
            }
            "delivery.resume"
                if ctrl.is_none()
                    && matches!(job.state, State::Failed | State::Paused | State::Waiting) =>
            {
                job.state = State::Queued;
                job.next = 0;
                job.retries = 0;
                job.error.clear()
            }
            "delivery.clear"
                if ctrl.is_none() && matches!(job.state, State::Cancelled | State::Done) =>
            {
                if job.error == "Keyring" {
                    self.vault.erase(&reference(&self.root, job)?)?
                }
                self.jobs.remove(i);
            }
            _ => return Err(Error::Locked),
        }
        self.save()
    }

    fn tick(&mut self) -> Result<()> {
        while let Ok((id, result)) = self.rx.try_recv() {
            let Some(c) = self.active.remove(&id) else {
                continue;
            };
            let job = self
                .jobs
                .iter_mut()
                .find(|j| j.id == id)
                .ok_or(Error::NotFound)?;
            job.sent = c.sent.load(Relaxed);
            if result.is_ok() {
                job.sent = job.bytes;
                job.completed = now();
                job.uploaded_sha256 = std::mem::take(&mut *c.uploaded_sha256.lock().unwrap());
                job.page = c.page.lock().unwrap().take();
                job.state = State::Done;
            }
            if matches!(job.state, State::Cancelled | State::Done) {
                job.error = self
                    .vault
                    .erase(&reference(&self.root, job)?)
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_default();
            } else if job.state != State::Paused {
                if let Err(e) = result {
                    job.error = e.to_string();
                    if matches!(e, Error::Network | Error::RateLimit) && job.retries < 4 {
                        job.next = now() + (2u64 << job.retries);
                        job.retries += 1;
                        job.state = State::Waiting;
                    } else {
                        job.state = State::Failed;
                    }
                }
            }
            self.save()?;
        }
        for job in &mut self.jobs {
            if self.active.len() >= self.workers as usize {
                break;
            }
            if !(job.state == State::Queued || (job.state == State::Waiting && job.next <= now())) {
                continue;
            }
            let key = reference(&self.root, job)?;
            job.state = State::Running;
            job.error.clear();
            let ctrl = Arc::new(Control {
                stop: AtomicBool::new(false),
                sent: AtomicU64::new(0),
                page: Mutex::new(None),
                uploaded_sha256: Mutex::new(String::new()),
            });
            let progress = Progress {
                ctrl: ctrl.clone(),
                key,
                job: job.clone(),
                root: self.root.clone(),
                vault: self.vault.clone(),
                rate: self.limit as u64 * 1024,
            };
            let tx = self.tx.clone();
            let lease = self.lease.clone();
            self.active.insert(job.id.clone(), ctrl);
            std::thread::spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    use nx_core::diagnostics::{Area, Operation};
                    let op = Operation::start(Area::Delivery, "upload");
                    let result = progress.run();
                    op.finish(result.is_ok());
                    result
                }))
                .unwrap_or(Err(Error::LocalIo));
                drop(lease);
                let _ = tx.send((progress.job.id, result));
            });
        }
        Ok(())
    }
    fn snapshot(&self) -> Value {
        let mut jobs = self.jobs.clone();
        for job in &mut jobs {
            if let Some(ctrl) = self.active.get(&job.id) {
                job.sent = ctrl.sent.load(Relaxed)
            }
        }
        json!({"jobs":jobs,"workers":self.workers,"limit":self.limit,"active":self.active.keys().collect::<Vec<_>>()})
    }
}

pub(super) struct Delivery {
    accounts: account::Sessions,
    app: &'static str,
    probe: Arc<Mutex<Value>>,
    status: Arc<Mutex<Value>>,
    tx: mpsc::SyncSender<Command>,
}
impl Delivery {
    pub fn new(app: &'static str) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Command>(12);
        let status = Arc::new(Mutex::new(json!({})));
        let shared = status.clone();
        std::thread::spawn(move || {
            let vault = Arc::new(System(app));
            let mut queue: Option<Queue> = None;
            let mut notice = String::new();
            let mut selected = PathBuf::new();
            loop {
                let busy = queue.as_ref().is_some_and(|q| {
                    !q.active.is_empty()
                        || q.jobs
                            .iter()
                            .any(|j| matches!(j.state, State::Queued | State::Waiting))
                });
                let r = if busy {
                    rx.recv_timeout(Duration::from_millis(100))
                } else {
                    rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                };
                match r {
                    Ok(cmd) => {
                        let result = (|| {
                            if cmd.action == "delivery.open" {
                                if cmd.root == selected && queue.is_some() {
                                    return Ok(());
                                }
                                if queue.as_ref().is_some_and(|q| !q.active.is_empty()) {
                                    for c in queue.as_ref().unwrap().active.values() {
                                        c.stop.store(true, Relaxed)
                                    }
                                    for j in &mut queue.as_mut().unwrap().jobs {
                                        if matches!(
                                            j.state,
                                            State::Running | State::Queued | State::Waiting
                                        ) {
                                            j.state = State::Paused
                                        }
                                    }
                                    return Err(Error::Locked);
                                }
                                queue = None;
                                selected = cmd.root;
                                if !selected.as_os_str().is_empty() {
                                    queue = Some(Queue::open(&selected, vault.clone())?)
                                }
                                return Ok(());
                            }
                            if cmd.root != selected {
                                return Err(Error::InvalidPath);
                            }
                            if cmd.action == "delivery.add" {
                                if let Some(t) =
                                    cmd.target.as_ref().filter(|t| t.mode == Mode::Sftp)
                                {
                                    pin(app, &validate(t)?, &t.pin, true)?;
                                }
                            }
                            queue.as_mut().ok_or(Error::InvalidPath)?.command(cmd)
                        })();
                        notice = result.err().map(|e| e.to_string()).unwrap_or_default()
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                }
                let mut view = if let Some(q) = queue.as_mut() {
                    if let Err(e) = q.tick() {
                        notice = e.to_string()
                    }
                    q.snapshot()
                } else {
                    json!({"jobs":[]})
                };
                view["root"] = json!(selected);
                view["error"] = json!(notice);
                *shared.lock().unwrap() = view;
            }
        });
        Self {
            app,
            accounts: account::Sessions::new(app),
            probe: Arc::new(Mutex::new(json!({}))),
            status,
            tx,
        }
    }
    pub(super) fn call(&self, input: &str) -> Result<Value> {
        if input.len() > 128 * 1024 {
            return Err(Error::TooLarge);
        }
        let cmd: Command = serde_json::from_str(input)?;
        if cmd.action.starts_with("account.") {
            return self.accounts.call(input);
        }
        if cmd.action == "delivery.probe" {
            let probe = self.probe.clone();
            let app = self.app;
            {
                let mut result = probe.lock().unwrap();
                if result["busy"] == true {
                    return Err(Error::Locked);
                }
                *result = json!({"busy":true});
            }
            std::thread::spawn(move || {
                let result = files::probe(&cmd.endpoint, &cmd.proxy).and_then(|(host, actual)| {
                    let trusted = pin(app, &host, &actual, false)?;
                    Ok(json!({"url":cmd.endpoint,"proxy":cmd.proxy,"host":host,"pin":actual,"trusted":trusted}))
                });
                *probe.lock().unwrap() = result.unwrap_or_else(|e| json!({"error":e.to_string()}));
            });
            return Ok(json!({"accepted":true}));
        }
        if matches!(cmd.action.as_str(), "delivery.add" | "delivery.review") {
            if let Some(t) = cmd.target.as_ref().filter(|t| t.mode == Mode::Sftp) {
                let proof = self.probe.lock().unwrap();
                if proof["url"] != t.url
                    || proof["proxy"] != t.proxy
                    || proof["pin"] != t.pin
                    || proof["host"] != validate(t)?
                {
                    return Err(Error::HostKey);
                }
            }
        }
        if cmd.action == "delivery.review" {
            let target = cmd.target.ok_or(Error::InvalidConfig)?;
            if cmd.paths.is_empty()
                || cmd.paths.len() > 32
                || (target.mode == Mode::Put && cmd.paths.len() != 1)
            {
                return Err(Error::InvalidConfig);
            }
            return Ok(json!({"host":validate(&target)?}));
        }
        if cmd.action == "delivery.status" {
            let mut data = self.status.lock().unwrap().clone();
            data["probe"] = self.probe.lock().unwrap().clone();
            return Ok(data);
        }
        self.tx.try_send(cmd).map_err(|_| Error::Locked)?;
        Ok(json!({"accepted":true}))
    }
}
#[cfg(test)]
mod tests;

//! The native shells exchange typed requests with one worker per camera.
use crate::{
    ptp::{Camera, CameraError, Event, Photo, PROPERTIES},
    ptpip::{Direct, PtpIp, SocketFactory},
    transfer::receive,
};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

pub trait Platform: SocketFactory + Send + 'static {
    fn radio(&self, _: &Value) -> Result<Value> {
        bail!("Radio controls need Android. Connect on the same Wi-Fi network.")
    }
}
impl Platform for Direct {}

fn write(path: &Path, data: &impl Serialize) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    serde_json::to_writer(&mut tmp, data)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}
fn load<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    if !path.try_exists()? {
        return Ok(T::default());
    }
    ensure!(
        !path.is_symlink() && path.metadata()?.len() <= 4 << 20,
        "Invalid camera record"
    );
    Ok(serde_json::from_reader(fs::File::open(path)?)?)
}
#[derive(Serialize, Deserialize, Clone)]
struct Target {
    address: SocketAddr,
    alias: String,
    model: String,
    serial: String,
}
#[derive(Serialize, Deserialize, Default)]
struct Registry {
    guid: Option<[u8; 16]>,
    cameras: BTreeMap<String, Target>,
    presets: BTreeMap<String, BTreeMap<u16, i64>>,
}
#[derive(Serialize, Deserialize, Default)]
struct Queue {
    pending: VecDeque<Photo>,
    failed: Vec<Photo>,
    paused: bool,
    reserve: u64,
}

struct Timer {
    next: Instant,
    interval: u64,
    left: u32,
}
struct Worker<P: Platform> {
    platform: P,
    dir: PathBuf,
    registry: Registry,
    device: String,
    target: Option<Target>,
    link: Option<Camera<PtpIp>>,
    queue: Queue,
    timer: Option<Timer>,
    retry: u8,
    next: Instant,
    events: mpsc::SyncSender<String>,
    stop: Arc<AtomicBool>,
    photos: Vec<Photo>,
    settings: BTreeMap<u16, i64>,
}
impl<P: Platform> Worker<P> {
    fn send(&self, event: Value) {
        let _ = self.events.try_send(event.to_string());
    }
    fn status(&self, text: &str) {
        self.send(json!({"status":text}));
    }
    fn registry(&self) -> Result<()> {
        write(&self.dir.join("devices.json"), &self.registry)?;
        self.send(json!({"cameras":self.registry.cameras,"presets":self.registry.presets.keys().collect::<Vec<_>>()}));
        Ok(())
    }
    fn queue(&self) -> Result<()> {
        ensure!(!self.device.is_empty(), "Connect to a camera first");
        write(
            &self.dir.join(format!("{}.queue", self.device)),
            &self.queue,
        )?;
        self.send(json!({"queue":self.queue}));
        Ok(())
    }
    fn init(&mut self, root: &str) -> Result<()> {
        let path = Path::new(root);
        ensure!(path.is_absolute(), "Enter an absolute library path");
        fs::create_dir_all(path)?;
        let dir = path.canonicalize()?.join(".znsh-camera");
        ensure!(!dir.is_symlink(), "Unexpected device directory");
        fs::create_dir_all(&dir)?;
        let mut registry = load::<Registry>(&dir.join("devices.json"))?;
        if registry.guid.is_none() {
            let mut guid = [0; 16];
            getrandom::fill(&mut guid).map_err(|_| anyhow::anyhow!("Device ID unavailable"))?;
            registry.guid = Some(guid);
        }
        self.close();
        self.dir = dir;
        self.registry = registry;
        self.registry()?;
        self.send(json!({"root":self.dir.parent().unwrap()}));
        Ok(())
    }
    fn close(&mut self) {
        self.timer = None;
        self.target = None;
        self.photos.clear();
        self.settings.clear();
        self.device.clear();
        self.queue = Queue::default();
        if let Some(mut link) = self.link.take() {
            let _ = link.close();
        }
        self.send(json!({"connected":false,"status":"Disconnected"}));
    }
    fn connect(&mut self, mut target: Target) -> Result<()> {
        let began = Instant::now();
        let link = Camera::open(PtpIp::connect(
            &self.platform,
            target.address,
            self.registry.guid.context("Choose a library")?,
        )?)?;
        ensure!(
            target.model.is_empty()
                || (target.model == link.info.model && target.serial == link.info.serial),
            "Different camera at this address. Add it separately."
        );
        target.model = link.info.model.clone();
        target.serial = link.info.serial.clone();
        if target.alias.trim().is_empty() {
            target.alias = target.model.clone();
        }
        use sha2::{Digest, Sha256};
        let id = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                &link.info.make,
                &target.model,
                &target.serial,
                target.serial.is_empty().then_some(target.address)
            ))?)
        );
        self.queue = load(&self.dir.join(format!("{id}.queue")))?;
        self.device = id.clone();
        self.registry.cameras.insert(id.clone(), target.clone());
        self.registry()?;
        self.queue()?;
        self.send(json!({"connected":true,"id":id,"info":link.info,"status":"Connected","address":target.address,"connect_ms":began.elapsed().as_millis()}));
        self.retry = 0;
        self.target = Some(target);
        self.link = Some(link);
        self.settings()
    }
    fn link(&mut self) -> Result<&mut Camera<PtpIp>> {
        self.link.as_mut().context("Connect a camera first")
    }
    fn settings(&mut self) -> Result<()> {
        let mut controls = vec![];
        let mut settings = BTreeMap::new();
        let link = self.link()?;
        if link.info.operations.contains(&0x1014) {
            for &(code, _) in PROPERTIES {
                if link.info.properties.contains(&code) {
                    match link.property(code) {
                        Ok(p) => {
                            if p.writable {
                                settings.insert(code, p.current);
                            }
                            controls.push(p);
                        }
                        Err(e) if e.is::<CameraError>() => continue,
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        self.settings = settings;
        self.send(json!({"controls":controls}));
        Ok(())
    }
    fn browse(&mut self, offset: usize) -> Result<()> {
        let link = self.link()?;
        let ids = link.handles()?;
        let total = ids.len();
        let mut photos = vec![];
        for id in ids.into_iter().rev().skip(offset).take(24) {
            let photo = link.photo(id)?;
            if photo.format != 0x3001 {
                photos.push(photo);
            }
        }
        self.send(json!({"files":photos,"total":total,"offset":offset}));
        self.photos = photos.clone();
        for photo in photos {
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            if photo.thumb > 0 && photo.thumb <= 2 << 20 {
                if let Ok(data) = self.link()?.thumbnail(photo.handle) {
                    self.send(json!({"handle":photo.handle,"preview":format!("data:image/jpeg;base64,{}",STANDARD.encode(data))}));
                }
            }
        }
        Ok(())
    }
    fn execute(&mut self, r: &Value) -> Result<()> {
        let text = |k: &str| r[k].as_str().unwrap_or("");
        let number = |k: &str| r[k].as_u64().context("Enter a nonnegative number");
        let id = text("id");
        match text("action") {
            "radio" => {
                self.send(json!({"radio":self.platform.radio(r)?}));
                return Ok(());
            }
            "init" => return self.init(text("root")),
            "disconnect" => {
                self.close();
                return Ok(());
            }
            _ => ensure!(self.registry.guid.is_some(), "Choose a library first"),
        }
        match text("action") {
            "connect" => {
                let t = if id.is_empty() {
                    Target {
                        address: SocketAddr::new(
                            text("host")
                                .parse()
                                .context("Enter the camera IP address")?,
                            r.get("port")
                                .map(|_| number("port"))
                                .transpose()?
                                .unwrap_or(nx_contract::DEFAULT_PTP_PORT.into())
                                .try_into()?,
                        ),
                        alias: text("name").to_owned(),
                        model: String::new(),
                        serial: String::new(),
                    }
                } else {
                    self.registry
                        .cameras
                        .get(id)
                        .context("Unknown camera")?
                        .clone()
                };
                self.close();
                self.status("Connecting…");
                self.connect(t)?;
            }
            "forget" => {
                ensure!(
                    self.registry.cameras.contains_key(id)
                        && id.len() == 64
                        && id.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Unknown camera"
                );
                if self.device == id {
                    self.close();
                }
                self.registry.cameras.remove(id);
                let path = self.dir.join(format!("{id}.queue"));
                if path.try_exists()? {
                    fs::remove_file(path)?;
                }
                self.registry()?;
            }
            "rename" => {
                ensure!(!text("name").trim().is_empty(), "Enter a camera name");
                self.registry
                    .cameras
                    .get_mut(id)
                    .context("Unknown camera")?
                    .alias = text("name").into();
                self.registry()?;
            }
            "capture" => {
                let count = number("count")?;
                let seconds = number("interval")?;
                let delay = number("delay")?;
                ensure!(
                    (1..=10000).contains(&count)
                        && (1..=86400).contains(&seconds)
                        && matches!(delay, 0 | 2 | 5 | 10),
                    "Invalid shooting schedule"
                );
                ensure!(self.timer.is_none(), "Stop the current sequence first");
                self.link()?.require(0x100e)?;
                self.timer = Some(Timer {
                    next: Instant::now() + Duration::from_secs(delay),
                    interval: seconds,
                    left: count as u32,
                });
                self.status("Shutter scheduled");
            }
            "stop" => {
                self.timer = None;
                self.status("Shooting stopped");
            }
            "controls" => self.settings()?,
            "set" => {
                self.link()?.set(
                    number("code")?.try_into()?,
                    r["value"].as_i64().context("Enter a setting")?,
                )?;
                self.settings()?;
            }
            "savePreset" => {
                ensure!(
                    !self.settings.is_empty() && !text("name").is_empty(),
                    "Enter a preset name with a connected camera"
                );
                self.registry
                    .presets
                    .insert(text("name").into(), self.settings.clone());
                self.registry()?;
            }
            "loadPreset" => {
                let values = self
                    .registry
                    .presets
                    .get(text("name"))
                    .context("Unknown preset")?
                    .clone();
                ensure!(
                    values.keys().all(|k| self.settings.contains_key(k)),
                    "Preset requires unsupported settings"
                );
                for (code, value) in values {
                    self.link()?.set(code, value)?;
                }
                self.settings()?;
            }
            "browse" => self.browse(number("offset")?.try_into()?)?,
            "download" => {
                self.link()?;
                let ids = r["ids"].as_array().context("Select camera files")?;
                ensure!(!ids.is_empty(), "Select camera files");
                self.queue.reserve = number("reserve")?
                    .checked_mul(1048576)
                    .context("Invalid reserve")?;
                for photo in &self.photos {
                    if ids.contains(&json!(photo.handle)) && !self.queue.pending.contains(photo) {
                        self.queue.pending.push_back(photo.clone());
                    }
                }
                self.queue.paused = false;
                self.queue()?;
            }
            "resume" | "pause" | "retry" => {
                self.link()?;
                if text("action") == "retry" {
                    self.queue.pending.extend(self.queue.failed.drain(..));
                }
                self.queue.paused = text("action") == "pause";
                self.queue()?;
            }
            _ => bail!("Unknown camera action"),
        }
        Ok(())
    }
    fn tick(&mut self) -> Result<()> {
        if self.link.is_none() {
            if let Some(target) = self.target.clone() {
                if Instant::now() >= self.next {
                    if self.retry >= crate::RECONNECT_LIMIT {
                        self.target = None;
                        bail!("Camera unavailable. Check Wi-Fi and reconnect.");
                    }
                    self.retry += 1;
                    if let Err(e) = self.connect(target) {
                        self.next = Instant::now() + Duration::from_secs(1 << self.retry.min(3));
                        return Err(e);
                    }
                }
            }
            return Ok(());
        }
        for event in self.link()?.events()? {
            if let Event::Change { code, parameter } = event {
                self.send(json!({"event":code,"parameter":parameter}));
            }
        }
        if self
            .timer
            .as_ref()
            .is_some_and(|t| Instant::now() >= t.next)
        {
            let mut timer = self.timer.take().unwrap();
            self.link()?.capture()?;
            timer.left -= 1;
            self.send(json!({"status":"Shutter acknowledged","remaining":timer.left}));
            if timer.left > 0 {
                timer.next = Instant::now() + Duration::from_secs(timer.interval);
                self.timer = Some(timer);
            }
        }
        if self.timer.is_some() || self.queue.paused || self.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let Some(photo) = self.queue.pending.front().cloned() else {
            return Ok(());
        };
        let stop = self.stop.clone();
        let tx = self.events.clone();
        let root = self.dir.parent().unwrap().to_owned();
        let reserve = self.queue.reserve;
        let mut last = Instant::now();
        let link = self.link.as_mut().context("Camera disconnected")?;
        let platform = &self.platform;
        let mut notification = Instant::now();
        let foreground =
            cfg!(target_os = "android") && platform.radio(&json!({"operation":"transfer"})).is_ok();
        let result = receive(link, &photo, &root, reserve, |n, total| {
            if foreground && notification.elapsed() >= Duration::from_secs(1) {
                let _ = platform.radio(
                    &json!({"operation":"transfer","percent":u64::from(n)*100/u64::from(total)}),
                );
                notification = Instant::now();
            }
            if n == 0 || n == total || last.elapsed() >= Duration::from_millis(150) {
                let _ =
                    tx.try_send(json!({"file":photo.name,"received":n,"bytes":total}).to_string());
                last = Instant::now();
            }
            !stop.load(Ordering::Acquire)
        });
        if foreground {
            let _ = platform.radio(&json!({"operation":"finished"}));
        }
        match result {
            Ok(download) => {
                self.queue.pending.pop_front();
                self.send(json!({"downloaded":download,"status":"Download verified"}));
            }
            Err(e)
                if stop.load(Ordering::Acquire)
                    || e.to_string().starts_with("Insufficient storage") =>
            {
                self.queue.paused = true;
                self.queue()?;
                return Err(e);
            }
            Err(e) if network_error(&e) => return Err(e),
            Err(e) => {
                self.queue.pending.pop_front();
                self.queue.failed.push(photo);
                self.queue()?;
                return Err(e);
            }
        }
        self.queue()
    }
    fn error(&mut self, error: anyhow::Error) {
        if self.link.is_some() && network_error(&error) {
            self.link = None;
            self.timer = None;
            self.next = Instant::now() + Duration::from_secs(1);
            self.send(json!({"connected":false,"status":"Camera disconnected. Retrying…"}));
        }
        self.send(json!({"error":error.to_string()}));
    }
}
fn network_error(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>().is_some_and(|io| {
        matches!(
            io.kind(),
            std::io::ErrorKind::UnexpectedEof
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::WouldBlock
        )
    }) || matches!(
        e.to_string().as_str(),
        "Camera event channel disconnected"
            | "Camera stopped responding"
            | "PTP transaction timeout"
    )
}

pub struct Controller {
    requests: mpsc::SyncSender<Value>,
    events: mpsc::Receiver<String>,
    stop: Arc<AtomicBool>,
}
impl Controller {
    pub fn start(platform: impl Platform) -> Self {
        let (requests, rx) = mpsc::sync_channel(32);
        let (tx, events) = mpsc::sync_channel(128);
        let stop = Arc::new(AtomicBool::new(false));
        let mut worker = Worker {
            platform,
            dir: PathBuf::new(),
            registry: Registry::default(),
            device: String::new(),
            target: None,
            link: None,
            queue: Queue::default(),
            timer: None,
            retry: 0,
            next: Instant::now(),
            events: tx,
            stop: stop.clone(),
            photos: vec![],
            settings: BTreeMap::new(),
        };
        std::thread::spawn(move || loop {
            match rx.recv_timeout(Duration::from_millis(60)) {
                Ok(r) => {
                    worker.stop.store(false, Ordering::Release);
                    if let Err(error) = worker.execute(&r) {
                        worker.error(error);
                    }
                    worker.send(json!({"idle":true}));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    worker.close();
                    return;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
            if let Err(e) = worker.tick() {
                worker.error(e);
            }
        });
        Self {
            requests,
            events,
            stop,
        }
    }
    pub fn command(&self, text: &str) -> String {
        if text == "poll" {
            return self.events.try_recv().unwrap_or_default();
        }
        if text == "config" {
            return json!({"port":nx_contract::DEFAULT_PTP_PORT,"android":cfg!(target_os="android")}).to_string();
        }
        let Ok(r) = serde_json::from_str::<Value>(text) else {
            return "Invalid request".into();
        };
        if matches!(r["action"].as_str(), Some("pause" | "disconnect" | "init")) {
            self.stop.store(true, Ordering::Release);
        }
        if self.requests.try_send(r).is_err() {
            return "Camera is busy".into();
        }
        String::new()
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

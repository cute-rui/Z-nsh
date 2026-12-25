//! The native shells exchange typed requests with one worker per camera.
use crate::{
    conditions::{Bandwidth, History, Outcome, Power},
    live::FrameSource,
    profile::Profile,
    ptp::{Camera, CameraError, Event, Photo, PROPERTIES},
    ptpip::{Direct, PtpIp, SocketFactory},
    rules::{self, Rule},
    transfer::receive_events,
};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use nx_core::diagnostics::{Area, Operation};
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
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

#[path = "preset_group.rs"]
mod preset_group;

pub trait CameraStore {
    fn request(&self, request: Value) -> Result<Value>;
}

pub trait Platform: SocketFactory + Send + 'static {
    fn camera_store(&self) -> Option<&dyn CameraStore> {
        None
    }
    fn usb(&self, _device: u32) -> Result<Box<dyn crate::ptp::Transport + Send>> {
        bail!("USB camera control requires the Android USB host")
    }
    fn external(&self, _id: &str, _edge: u32) -> Result<Box<dyn FrameSource + Send>> {
        bail!("External video requires an Android camera provider")
    }
    fn conditions(&self) -> Value {
        Value::Null
    }
    fn wifi(&self) -> bool {
        false
    }
    fn interval_service(&self, _: &Value) -> Result<Value> {
        bail!("Background interval shooting requires Android")
    }
    fn radio(&self, _: &Value) -> Result<Value> {
        bail!("Radio controls need Android. Connect on the same Wi-Fi network.")
    }
}
impl Platform for Direct {}

fn scope(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()))
}

fn write(
    store: Option<&dyn CameraStore>,
    path: &Path,
    data: &impl Serialize,
    forget: Option<&Path>,
) -> Result<()> {
    if let Some(store) = store {
        let mut command = json!({"action":"write","scope":scope(path),"registry":path.ends_with("devices.json"),"data":data});
        if let Some(queue) = forget {
            command["forget"] = json!(scope(queue));
        }
        store.request(command)?;
        return Ok(());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    serde_json::to_writer(&mut tmp, data)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

fn load<T: serde::de::DeserializeOwned + Serialize + Default>(
    store: Option<&dyn CameraStore>,
    path: &Path,
) -> Result<T> {
    let read =
        || json!({"action":"read","scope":scope(path),"registry":path.ends_with("devices.json")});
    if !path.try_exists()? {
        if let Some(store) = store {
            let record = store.request(read())?;
            if let Some(data) = record.get("data") {
                return Ok(serde_json::from_value(data.clone())?);
            }
        }
        return Ok(T::default());
    }
    ensure!(
        !path.is_symlink() && path.metadata()?.len() <= 4 << 20,
        "Invalid camera record"
    );
    let record: T = serde_json::from_reader(fs::File::open(path)?)?;
    if let Some(store) = store {
        // Never remove legacy state until a separate transaction returns the
        // exact same typed registry/queue. Older records can omit defaults.
        write(Some(store), path, &record, None)?;
        let restored: T = serde_json::from_value(store.request(read())?["data"].take())?;
        ensure!(
            serde_json::to_value(&record)? == serde_json::to_value(restored)?,
            "Camera migration failed"
        );
        fs::remove_file(path)?;
    }
    Ok(record)
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
struct Target {
    address: Option<SocketAddr>,
    #[serde(default)]
    usb_device: Option<u32>,
    alias: String,
    model: String,
    serial: String,
}
#[derive(Serialize, Deserialize, Default, Clone)]
struct Registry {
    guid: Option<[u8; 16]>,
    cameras: BTreeMap<String, Target>,
    presets: BTreeMap<String, BTreeMap<u16, i64>>,
}
#[derive(Serialize, Deserialize, Default)]
struct Queue {
    #[serde(default)]
    history: History,
    pending: VecDeque<Photo>,
    failed: Vec<Photo>,
    paused: bool,
    reserve: u64,
    #[serde(default)]
    rule: Rule,
    #[serde(default)]
    receipts: std::collections::BTreeSet<String>,
}

struct Timer {
    next: Instant,
    interval: u64,
    left: u32,
    background: Option<String>,
    check: Instant,
}
// Both controller threads use the same saved-camera registry. Only the primary
// writes it. Each active camera has an exclusive lease on its own queue.
fn camera_lease(dir: &Path, id: &str) -> Result<fs::File> {
    ensure!(
        id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Unknown camera"
    );
    let path = dir.join(format!("{id}.session"));
    ensure!(!path.is_symlink(), "Unexpected session link");
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    // A busy local file lock is not a failure on the active PTP socket.
    lock.try_lock()
        .map_err(|_| anyhow::anyhow!("This camera is already active in another session"))?;
    Ok(lock)
}
struct Worker<P: Platform> {
    import_only: bool,
    secondary: bool,
    lease: Option<fs::File>,
    platform: P,
    dir: PathBuf,
    registry: Registry,
    group: Option<preset_group::Plan>,
    device: String,
    target: Option<Target>,
    link: Option<Camera<Box<dyn crate::ptp::Transport + Send>>>,
    queue: Queue,
    timer: Option<Timer>,
    live: bool,
    external: Option<Box<dyn FrameSource + Send>>,
    last_image: Instant,
    restore_view: bool,
    interactive: bool,
    power: Power,
    next_power: Instant,
    bandwidth: Bandwidth,
    next_frame: Instant,
    focus_area: Option<crate::live::Area>,
    bad_frames: usize,
    movie_ack: bool,
    candidates: VecDeque<u32>,
    busy_until: Instant,
    busy: u8,
    retry: u8,
    next: Instant,
    events: mpsc::SyncSender<String>,
    stop: Arc<AtomicBool>,
    stop_shutter: Arc<AtomicBool>,
    stop_group: Arc<AtomicBool>,
    stop_index: Arc<AtomicBool>,
    cancelling: Arc<AtomicBool>,
    monitor: crate::monitor::Monitor,
    photos: Vec<Photo>,
    card_revision: u64,
    card_index: Option<crate::card::Index>,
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
        if !self.secondary {
            write(
                self.platform.camera_store(),
                &self.dir.join("devices.json"),
                &self.registry,
                None,
            )?;
        }
        self.send(json!({"cameras":self.registry.cameras}));
        Ok(())
    }
    fn queue(&self) -> Result<()> {
        ensure!(!self.device.is_empty(), "Connect to a camera first");
        write(
            self.platform.camera_store(),
            &self.dir.join(format!("{}.queue", self.device)),
            &self.queue,
            None,
        )?;
        self.send(json!({"queue":{"pending":self.queue.pending,"failed":self.queue.failed,
            "paused":self.queue.paused,"records":self.queue.history.count(),"remaining":self.candidates.len(),"enabled":self.queue.rule.enabled}}));
        Ok(())
    }
    fn init(&mut self, root: &str) -> Result<()> {
        let path = Path::new(root);
        ensure!(path.is_absolute(), "Enter an absolute library path");
        fs::create_dir_all(path)?;
        let dir = path.canonicalize()?.join(if self.import_only {
            ".znsh-camera-desktop"
        } else {
            ".znsh-camera"
        });
        ensure!(!dir.is_symlink(), "Unexpected device directory");
        fs::create_dir_all(&dir)?;
        let mut registry =
            load::<Registry>(self.platform.camera_store(), &dir.join("devices.json"))?;
        if registry.guid.is_none() {
            ensure!(!self.secondary, "Open this library in Cameras first");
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
    fn shooting(&self, on: bool) {
        if !self.secondary {
            let _ = self
                .platform
                .radio(&json!({"operation":"shooting","active":on}));
        }
    }
    fn end_interval(&self, timer: &Timer) {
        if let Some(id) = timer.background.as_ref() {
            let _ = self
                .platform
                .interval_service(&json!({"action":"end","id":id}));
        }
    }
    fn cancel_interval(&mut self) {
        if let Some(job) = self.timer.take() {
            self.end_interval(&job);
            self.send(json!({"remaining":0}));
        }
    }
    fn close(&mut self) {
        self.group = None;
        self.shooting(false);
        self.external.take();
        if self.live && !self.movie_ack {
            if let Some(link) = self.link.as_mut() {
                let _ = link.live_view(false);
            }
        }
        self.live = false;
        self.movie_ack = false;
        self.restore_view = false;
        self.reset_frame();
        self.cancel_interval();
        self.target = None;
        self.photos.clear();
        self.card_index = None;
        self.candidates.clear();
        self.busy = 0;
        self.settings.clear();
        self.device.clear();
        self.power = Power::Normal;
        self.next_power = Instant::now();
        self.bandwidth = Bandwidth::default();
        self.queue = Queue::default();
        if let Some(mut link) = self.link.take() {
            let _ = link.close();
        }
        self.lease.take();
        self.send(json!({"connected":false,"usb":false,"external":false,"status":"Disconnected"}));
    }
    fn connect(&mut self, mut target: Target) -> Result<()> {
        let began = Instant::now();
        let transport: Box<dyn crate::ptp::Transport + Send> =
            match (target.address, target.usb_device) {
                (Some(addr), None) => Box::new(PtpIp::connect(
                    &self.platform,
                    addr,
                    self.registry.guid.context("Choose a library")?,
                )?),
                (None, Some(device)) => self.platform.usb(device)?,
                _ => bail!("Select one camera transport"),
            };
        let link = Camera::open(transport)?;
        let endpoint = target
            .address
            .map(|addr| addr.to_string())
            .unwrap_or_else(|| format!("USB {}", target.usb_device.unwrap()));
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
                target.serial.is_empty().then_some(&endpoint)
            ))?)
        );
        ensure!(
            self.device.is_empty() || self.device == id,
            "Different camera at this address. Add it separately."
        );
        if self.lease.is_none() {
            self.lease = Some(camera_lease(&self.dir, &id)?);
        }
        self.photos.clear();
        self.card_index = None;
        self.queue = load(
            self.platform.camera_store(),
            &self.dir.join(format!("{id}.queue")),
        )?;
        self.queue.rule.validate()?;
        if self.import_only {
            self.queue.rule.enabled = false;
            // An explicit connection can resume interrupted desktop transfers.
            // Never pick up mobile automatic-download policies or jobs.
        }
        self.device = id.clone();
        if target.address.is_some()
            || !self
                .registry
                .cameras
                .get(&id)
                .is_some_and(|p| p.address.is_some())
        {
            self.registry.cameras.insert(id.clone(), target.clone());
        }
        self.registry()?;
        self.queue()?;
        self.send(json!({"connected":true,"id":id,"liveControls":link.info.live_controls(),"info":link.info,"status":"Connected","address":endpoint,"usb":target.usb_device.is_some(),"connect_ms":began.elapsed().as_millis()}));
        self.retry = 0;
        self.target = Some(target);
        self.link = Some(link);
        if self.import_only {
            return Ok(());
        }
        self.settings()?;
        if self.restore_view {
            self.restore_view = false;
            self.preview(true)?;
        }
        self.start_rules()
    }
    fn link(&mut self) -> Result<&mut Camera<Box<dyn crate::ptp::Transport + Send>>> {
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
        let brackets = if link.bracket_supported() {
            crate::bracket::steps(&controls)
        } else {
            vec![]
        };
        self.settings = settings;
        self.send(json!({"controls":controls,"brackets":brackets}));
        self.profiles()?;
        Ok(())
    }
    fn profiles(&self) -> Result<()> {
        let link = self.link.as_ref().context("Connect to a camera first")?;
        let profiles = Profile::list(self.dir.parent().unwrap(), &link.info)?;
        self.send(json!({"presets":profiles.keys().collect::<Vec<_>>(),"legacy":self.registry.presets.len()}));
        Ok(())
    }
    fn scan_card(&mut self) -> Result<()> {
        ensure!(
            !self.live
                && !self.movie_ack
                && self.timer.is_none()
                && (self.queue.paused || self.queue.pending.is_empty()),
            "Finish capture or pause downloads before scanning the card"
        );
        let ids = self.link()?.handles()?;
        let total = ids.len();
        let mut next = Instant::now();
        let index = crate::card::Index::scan(ids, |i, id| {
            ensure!(
                !self.stop.load(Ordering::Acquire) && !self.stop_index.load(Ordering::Acquire),
                "Card scan stopped"
            );
            if Instant::now() >= next {
                self.send(json!({"cardScan":[i,total]}));
                next = Instant::now() + Duration::from_millis(300);
            }
            self.link()?.card_photo(id)
        })?;
        self.card_index = Some(index);
        self.browse(0, true)
    }
    fn browse(&mut self, offset: usize, indexed: bool) -> Result<()> {
        let ids = self.link()?.handles()?;
        let (photos, groups, total) = if indexed {
            let index = self.card_index.take().context("Scan the card again")?;
            let result = index.page(&ids, offset, |id| self.link()?.card_photo(id));
            self.card_index = Some(index);
            result?
        } else {
            self.card_index = None;
            let total = ids.len();
            let mut photos = vec![];
            let mut folders = vec![];
            for id in ids.into_iter().rev().skip(offset).take(24) {
                let (photo, parent) = self.link()?.card_photo(id)?;
                if photo.format != 0x3001 {
                    folders.push(parent);
                    photos.push(photo);
                }
            }
            let groups = rules::card_groups(
                photos
                    .iter()
                    .zip(folders)
                    .map(|(f, parent)| (f.storage, parent, f.name.as_str())),
            );
            (photos, groups, total)
        };
        self.card_revision += 1;
        self.send(
            json!({"files":photos,"cardGroups":groups,"cardIndexed":indexed,"total":total,"offset":offset,"cardRevision":self.card_revision}),
        );
        self.photos = photos.clone();
        for photo in photos {
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            if photo.thumb > 0 && photo.thumb <= 2 << 20 {
                let began = Instant::now();
                if let Ok(data) = self.link()?.thumbnail(photo.handle) {
                    self.bandwidth.observe(data.len(), began.elapsed());
                    let data = if self.bandwidth.reduced() {
                        crate::monitor::thumbnail(&data).unwrap_or(data)
                    } else {
                        data
                    };
                    self.send(json!({"handle":photo.handle,"preview":format!("data:image/jpeg;base64,{}",STANDARD.encode(data))}));
                }
            }
        }
        Ok(())
    }
    fn start_rules(&mut self) -> Result<()> {
        self.candidates.clear();
        let rule = self.queue.rule.clone();
        self.send(json!({"rule":rule,"reserve":self.queue.reserve/1048576}));
        if !rule.enabled {
            return Ok(());
        }
        if rule.rating > 0 && !self.link()?.info.operations.contains(&0x9803) {
            bail!("This camera does not provide file ratings. Change the automatic download rule.");
        }
        self.candidates = self.link()?.handles()?.into_iter().rev().collect();
        self.queue()
    }
    fn event(&mut self, event: Event) {
        if let Event::Heartbeat {
            rtt_ms,
            sent,
            missed,
        } = event
        {
            self.send(json!({"heartbeat":{"rtt":rtt_ms,"sent":sent,"missed":missed}}));
        }
        if let Event::Change {
            code, parameter, ..
        } = event
        {
            self.send(json!({"event":code,"parameter":parameter}));
            if self.queue.rule.enabled && code == 0x4002 {
                if let Some(id) = parameter {
                    self.candidates.push_front(id);
                }
            }
        }
    }
    fn inspect_next(&mut self) -> Result<()> {
        let Some(&id) = self.candidates.front() else {
            return Ok(());
        };
        let rule = self.queue.rule.clone();
        let wifi =
            self.target.as_ref().is_some_and(|t| t.address.is_some()) && self.platform.wifi();
        if !rule.enabled || (rule.wifi_only && !wifi) {
            self.busy_until = Instant::now() + Duration::from_secs(2);
            self.status("Waiting for Wi-Fi");
            return Ok(());
        }
        self.candidates.pop_front();
        let photo = match self.link()?.photo(id) {
            Err(e)
                if e.downcast_ref::<CameraError>()
                    .is_some_and(|e| e.0 == 0x2019)
                    && self.busy < 4 =>
            {
                self.busy_until = Instant::now() + Duration::from_secs(1 << self.busy);
                self.busy += 1;
                self.candidates.push_front(id);
                return Ok(());
            }
            other => other?,
        };
        self.busy = 0;
        if !rule.accepts(&photo, wifi, Some(5))
            || self.queue.receipts.contains(&rules::receipt(&photo))
            || self.queue.pending.contains(&photo)
            || self.queue.failed.contains(&photo)
        {
            return Ok(());
        }
        if rule.rating > 0 {
            let stars = self.link()?.stars(id)?;
            if !rule.accepts(&photo, wifi, stars) {
                if stars.is_none() {
                    self.status("Camera rating unavailable. File skipped.");
                }
                return Ok(());
            }
        }
        self.queue.pending.push_back(photo);
        self.queue()
    }
    fn reset_frame(&mut self) {
        self.focus_area = None;
        self.monitor.reset();
        self.send(json!({"monitor":"Original","logView":""}));
        self.bad_frames = 0;
    }
    fn stop_external(&mut self) {
        self.external.take();
        self.live = false;
        self.reset_frame();
        self.send(
            json!({"external":false,"live":false,"liveControls":null,"status":"Disconnected"}),
        );
    }
    fn preview(&mut self, on: bool) -> Result<()> {
        if self.external.is_some() {
            if !on {
                self.stop_external()
            }
            return Ok(());
        }
        ensure!(
            on || !self.movie_ack,
            "Stop camera recording before closing live view"
        );
        self.link()?.live_view(on)?;
        self.reset_frame();
        self.live = on;
        self.restore_view = false;
        self.next_frame = Instant::now();
        self.send(json!({"live":on,"recording":self.movie_ack}));
        Ok(())
    }
    fn refresh_frame(&mut self) -> Result<()> {
        if Instant::now() < self.next_frame {
            return Ok(());
        }
        self.next_frame = Instant::now()
            + if self.interactive {
                Duration::from_micros(33333)
            } else {
                Duration::from_secs(1)
            };
        let began = Instant::now();
        let poll = if let Some(source) = &mut self.external {
            source.next_frame()
        } else {
            self.link()?.next_frame()
        };
        match poll {
            Ok(None) if self.last_image.elapsed() < Duration::from_secs(4) => Ok(()),
            Ok(None) => {
                self.stop_external();
                bail!("No video frames. Reconnect the external camera.")
            }
            Err(e) if self.external.is_some() => {
                self.stop_external();
                Err(e)
            }
            Ok(Some(frame)) => {
                self.last_image = Instant::now();
                self.bad_frames = 0;
                self.focus_area = frame.area;
                let elapsed = began.elapsed();
                self.bandwidth.observe(frame.jpeg.len(), elapsed);
                self.monitor
                    .submit(frame, self.bandwidth.reduced(), elapsed.as_millis() as u64);
                Ok(())
            }
            Err(e) if network_error(&e) => Err(e),
            Err(e) => {
                self.bad_frames += 1;
                self.next_frame = Instant::now() + Duration::from_millis(150);
                // One bounded restart for malformed frames on an otherwise
                // responsive link. Never interrupt an acknowledged movie.
                if self.bad_frames == 5 && !self.movie_ack {
                    if let Err(restart) = self
                        .link()?
                        .live_view(false)
                        .and_then(|_| self.link()?.live_view(true))
                    {
                        if !network_error(&restart) {
                            self.live = false;
                            self.reset_frame();
                            self.send(json!({"live":false}));
                        }
                        return Err(restart);
                    }
                }
                if self.bad_frames < 12 {
                    return Ok(());
                }
                self.reset_frame();
                if !self.movie_ack {
                    let _ = self.link()?.live_view(false);
                    self.live = false;
                    self.send(json!({"live":false}));
                }
                Err(e)
            }
        }
    }
    fn execute(&mut self, r: &Value) -> Result<()> {
        let text = |k: &str| r[k].as_str().unwrap_or("");
        let number = |k: &str| r[k].as_u64().context("Enter a nonnegative number");
        let id = text("id");
        if self.movie_ack
            && matches!(
                text("action"),
                "init" | "disconnect" | "forget" | "connect" | "capture"
            )
        {
            bail!("Stop camera recording first");
        }
        if self.secondary {
            ensure!(
                matches!(
                    text("action"),
                    "init"
                        | "disconnect"
                        | "connect"
                        | "browse"
                        | "download"
                        | "pause"
                        | "resume"
                        | "retry"
                        | "cancelFile"
                        | "prioritize"
                ),
                "Use the main connection for camera control"
            );
        }
        if self.import_only {
            ensure!(
                matches!(
                    text("action"),
                    "init"
                        | "disconnect"
                        | "connect"
                        | "forget"
                        | "browse"
                        | "download"
                        | "pause"
                        | "resume"
                        | "retry"
                        | "prioritize"
                        | "cancelFile"
                ),
                "Only camera import is available"
            );
        }
        match text("action") {
            "radio" => {
                let response = self.platform.radio(r)?;
                if text("operation") == "notice" {
                    return Ok(());
                }
                if text("operation") == "updates" {
                    self.interactive = response["interactive"].as_bool().unwrap_or(true);
                    self.send(json!({"updates":response,"remaining":self.timer.as_ref().map_or(0,|timer|timer.left)}));
                } else if matches!(text("operation"), "externalList" | "directAccess") {
                    self.send(json!({"videoSources":response}));
                } else if text("operation") == "locate" {
                    self.send(json!({"location":response}));
                } else if matches!(text("operation"), "usbList" | "usbAccess") {
                    self.send(json!({"usbList":response}));
                } else {
                    self.send(json!({"radio":response}));
                }
                return Ok(());
            }
            "init" => {
                self.secondary = r["transferOnly"] == true;
                return self.init(text("root"));
            }
            "disconnect" => {
                self.close();
                return Ok(());
            }
            _ => ensure!(self.registry.guid.is_some(), "Choose a library first"),
        }
        match text("action") {
            "external" => {
                ensure!(
                    self.link.is_none() && self.target.is_none() && self.external.is_none(),
                    "Disconnect the current camera first"
                );
                ensure!(
                    self.dir.is_dir() && !id.is_empty(),
                    "Open a library and choose an external camera"
                );
                let edge = number("edge")?;
                ensure!(matches!(edge, 1280 | 1920), "Choose HD or Full HD");
                self.external = Some(self.platform.external(id, edge as u32)?);
                self.reset_frame();
                self.live = true;
                self.last_image = Instant::now();
                self.next_frame = Instant::now();
                self.bandwidth = Bandwidth::default();
                self.send(json!({"external":true,"live":true,"liveControls":{"view":true},"status":"External video"}));
            }
            "connect" => {
                ensure!(self.external.is_none(), "Stop external video first");
                let t = if r.get("usb").is_some() {
                    Target {
                        address: None,
                        usb_device: Some(number("usb")?.try_into()?),
                        model: String::new(),
                        serial: String::new(),
                        alias: text("name").to_owned(),
                    }
                } else if id.is_empty() {
                    Target {
                        usb_device: None,
                        address: Some(SocketAddr::new(
                            text("host")
                                .parse()
                                .context("Enter the camera IP address")?,
                            r.get("port")
                                .map(|_| number("port"))
                                .transpose()?
                                .unwrap_or(nx_contract::DEFAULT_PTP_PORT.into())
                                .try_into()?,
                        )),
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
                if !text("expectedAddress").is_empty() {
                    ensure!(
                        !id.is_empty()
                            && t.address
                                .is_some_and(|v| v.to_string() == text("expectedAddress")),
                        "Check the saved camera address"
                    );
                }
                ensure!(
                    !self.secondary
                        || (!id.is_empty() && t.address.is_some() && !t.model.is_empty()),
                    "Choose a saved Wi-Fi camera"
                );
                self.close();
                if !id.is_empty() {
                    self.lease = Some(camera_lease(&self.dir, id)?);
                    self.device = id.to_owned();
                }
                self.status("Connecting…");
                if let Err(e) = self.connect(t) {
                    if self.link.is_none() {
                        self.close();
                    }
                    return Err(e);
                }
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
                let _exclusive = camera_lease(&self.dir, id)?;
                let path = self.dir.join(format!("{id}.queue"));
                if path.try_exists()? {
                    fs::remove_file(&path)?;
                }
                let mut remaining = self.registry.clone();
                remaining.cameras.remove(id);
                write(
                    self.platform.camera_store(),
                    &self.dir.join("devices.json"),
                    &remaining,
                    Some(&path),
                )?;
                self.registry = remaining;
                self.send(json!({"cameras":self.registry.cameras}));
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
            "live" => self.preview(r["on"].as_bool().context("Expected a preview state")?)?,
            "focus" => {
                ensure!(self.live, "Start live view first");
                let point = if r.get("x").is_some() || r.get("y").is_some() {
                    Some(
                        self.focus_area
                            .context("Position data unavailable")?
                            .coordinates(
                                r["x"].as_f64().context("Choose a point")?,
                                r["y"].as_f64().context("Choose a point")?,
                            )?,
                    )
                } else {
                    None
                };
                self.link()?.autofocus(point)?;
                self.status("Focus requested");
            }
            "movie" => {
                let record = r["on"].as_bool().context("Expected a recording state")?;
                ensure!(
                    !record || self.live && self.timer.is_none() && !self.movie_ack,
                    "Check the camera recording mode"
                );
                self.link()?.movie(record)?;
                self.movie_ack = record;
                self.shooting(record);
                self.send(json!({"recording":record,"status":if record{"Recording start acknowledged"}else{"Recording stop acknowledged"}}));
            }
            "bracket" => {
                ensure!(
                    !self.live
                        && !self.movie_ack
                        && self.timer.is_none()
                        && self.external.is_none(),
                    "Stop the current session before bracketing"
                );
                ensure!(
                    id == self.device && self.link.is_some(),
                    "Reopen camera controls"
                );
                let plan: [i64; 3] = serde_json::from_value(r["values"].clone())?;
                let stop = self.stop.clone();
                let shutter = self.stop_shutter.clone();
                let tx = self.events.clone();
                let mut deferred = vec![];
                self.shooting(true);
                self.send(json!({"bracketing":true,"bracketDone":0}));
                let result = self.link()?.bracket(
                    plan,
                    || stop.load(Ordering::Acquire) || shutter.load(Ordering::Acquire),
                    |event| {
                        if deferred.len() < 4096 {
                            deferred.push(event)
                        }
                    },
                    |n| {
                        let _ = tx.try_send(json!({"bracketDone":n}).to_string());
                    },
                );
                self.shooting(false);
                self.send(json!({"bracketing":false}));
                for event in deferred {
                    self.event(event);
                }
                result?;
                self.settings()?;
                self.status("Bracket confirmed. Compensation restored.");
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
                let background = if r["background"] == true {
                    ensure!(
                        count >= 2 && !self.movie_ack && !self.secondary,
                        "Choose at least two shots on the primary camera"
                    );
                    let reply = self.platform.interval_service(
                        &json!({"action":"start","remaining":count,"language":text("language")}),
                    )?;
                    Some(
                        reply["id"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .context("Enable camera notifications or turn off background shooting")?
                            .to_owned(),
                    )
                } else {
                    None
                };
                self.timer = Some(Timer {
                    background,
                    check: Instant::now(),
                    next: Instant::now() + Duration::from_secs(delay),
                    interval: seconds,
                    left: count as u32,
                });
                self.shooting(true);
                self.send(json!({"status":"Shutter scheduled","remaining":count}));
            }
            "stop" => {
                self.stop_shutter.store(false, Ordering::Release);
                self.cancel_interval();
                self.shooting(self.movie_ack);
                self.send(json!({"remaining":0,"status":"Shooting stopped"}));
            }
            "controls" => self.settings()?,
            "set" => {
                self.link()?.set(
                    number("code")?.try_into()?,
                    r["value"].as_i64().context("Enter a setting")?,
                )?;
                self.settings()?;
            }
            "clock" => {
                ensure!(
                    !self.live && !self.movie_ack && self.timer.is_none(),
                    "Stop capture before setting the camera clock"
                );
                let platform = &self.platform;
                let after = self
                    .link
                    .as_mut()
                    .context("Connect a camera first")?
                    .sync_clock(|zoned| {
                        let values = platform.radio(&json!({"operation":"clock","zoned":zoned}))?;
                        Ok((
                            values["now"]
                                .as_str()
                                .context("Clock unavailable")?
                                .to_owned(),
                            values["next"]
                                .as_str()
                                .context("Clock unavailable")?
                                .to_owned(),
                        ))
                    })?;
                self.send(json!({"clock":after,"status":"Camera time verified"}));
            }
            "reviewGroup" | "applyGroup" => self.preset_group(r)?,
            "savePreset" => {
                self.settings()?;
                let root = self.dir.parent().unwrap();
                let info = &self.link.as_ref().context("Connect a camera first")?.info;
                Profile::save(root, info, text("name"), self.settings.clone())?;
                self.profiles()?;
                self.status("Camera preset saved");
            }
            "loadPreset" => {
                ensure!(
                    !self.live && self.timer.is_none() && !self.movie_ack,
                    "Stop shooting before applying a preset"
                );
                let mut presets = Profile::list(
                    self.dir.parent().unwrap(),
                    &self.link.as_ref().context("Connect a camera first")?.info,
                )?;
                let profile = presets
                    .remove(text("name"))
                    .context("Refresh controls and select a preset for this model")?;
                let changed = profile.apply(self.link()?);
                if let Err(error) = changed {
                    let _ = self.settings();
                    return Err(error);
                }
                self.settings()?;
                self.status("Camera preset verified");
            }
            "saveView" => {
                ensure!(self.live, "Start live view first");
                let data = text("src")
                    .strip_prefix("data:image/jpeg;base64,")
                    .context("Choose a preview frame")?;
                ensure!(data.len() <= 16 << 20, "Preview exceeds size limit");
                let frame = crate::live::Frame::parse(STANDARD.decode(data)?)?;
                let root = self.dir.parent().context("Open a library")?;
                let folder = root.join("Monitor");
                ensure!(!folder.is_symlink(), "Invalid monitor directory");
                fs::create_dir_all(&folder)?;
                let mut staged = tempfile::NamedTempFile::new_in(&folder)?;
                staged.write_all(&frame.jpeg)?;
                staged.as_file().sync_all()?;
                let name = format!(
                    "Monitor-{}.jpg",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)?
                        .as_millis()
                );
                staged.persist_noclobber(folder.join(&name))?;
                self.send(json!({"snapshot":name,"status":"Saved preview in Monitor"}));
            }
            "monitor" => {
                ensure!(self.live, "Start live view first");
                self.monitor.set(
                    self.dir.parent().context("Open a library")?,
                    text("mode"),
                    text("path"),
                )?;
                self.send(json!({"monitor":text("mode"),"logView":text("path").strip_prefix("monitor:").unwrap_or("")}));
            }
            "scanCard" => {
                let result = self.scan_card();
                self.send(json!({"cardScan":null}));
                result?;
            }
            "browse" => self.browse(number("offset")?.try_into()?, r["indexed"] == true)?,
            "deleteFile" | "protectFile" => {
                let expected: Photo = serde_json::from_value(r["photo"].clone())?;
                ensure!(
                    id == self.device
                        && number("revision")? == self.card_revision
                        && self.photos.contains(&expected),
                    "Refresh this camera card and choose a single file"
                );
                ensure!(
                    !self.movie_ack
                        && self.timer.is_none()
                        && !self
                            .queue
                            .pending
                            .iter()
                            .chain(self.queue.failed.iter())
                            .any(|p| p.handle == expected.handle),
                    "Finish capture and downloads for this file first"
                );
                let delete = text("action") == "deleteFile";
                ensure!(
                    !delete || r["confirmed"] == true,
                    "Confirm permanent deletion first"
                );
                // Consume the reviewed list before sending a command, including
                // when a write succeeds but its acknowledgement is lost.
                self.photos.clear();
                self.card_index = None;
                self.send(json!({"files":[],"cardGroups":[],"cardIndexed":false,"cardRevision":0,"total":0}));
                if delete {
                    self.link()?.delete_file(&expected)?;
                    self.candidates.retain(|id| *id != expected.handle);
                    self.status("Camera file deleted");
                } else {
                    self.link()?.protect_file(&expected, !expected.protected)?;
                    self.status("Camera file protection verified");
                }
                self.browse(0, false)?;
            }
            "rule" => {
                self.link()?;
                let rule: Rule = serde_json::from_value(r["rule"].clone())?;
                rule.validate()?;
                if rule.rating > 0 && rule.enabled {
                    self.link()?.require(0x9803)?;
                }
                self.queue.reserve = number("reserve")?
                    .checked_mul(1048576)
                    .context("Invalid reserve")?;
                self.queue.rule = rule;
                self.queue()?;
                self.start_rules()?;
            }
            "prioritize" | "cancelFile" => {
                self.link()?;
                let handle = u32::try_from(number("handle")?)?;
                let index = self
                    .queue
                    .pending
                    .iter()
                    .position(|p| p.handle == handle)
                    .context("File already completed")?;
                let photo = self.queue.pending.remove(index).unwrap();
                if text("action") == "prioritize" {
                    self.queue.pending.push_front(photo);
                } else {
                    self.candidates.retain(|id| *id != handle);
                }
                self.queue()?;
            }
            "download" => {
                self.link()?;
                let ids = r["ids"].as_array().context("Select camera files")?;
                ensure!(!ids.is_empty(), "Select camera files");
                self.queue.reserve = number("reserve")?
                    .checked_mul(1048576)
                    .context("Invalid reserve")?;
                ensure!(
                    self.queue.pending.len() + self.queue.failed.len() + ids.len() <= 512,
                    "Finish the current downloads first"
                );
                for photo in &self.photos {
                    if ids.contains(&json!(photo.handle)) && !self.queue.pending.contains(photo) {
                        self.queue.failed.retain(|failed| failed != photo);
                        self.queue.pending.push_back(photo.clone());
                    }
                }
                self.queue.paused = false;
                self.queue()?;
            }
            "exportTransfers" => {
                ensure!(
                    !self.device.is_empty() && self.queue.history.count() > 0,
                    "No camera transfers recorded"
                );
                self.platform.radio(
                    &json!({"operation":"report","csv":true,"report":self.queue.history.csv()}),
                )?;
            }
            "clearTransfers" => {
                self.queue.history = History::default();
                self.queue()?;
            }
            "resume" | "pause" | "retry" => {
                self.next_power = Instant::now();
                self.link()?;
                if !id.is_empty() {
                    ensure!(id == self.device, "Open the matching camera to retry");
                }
                if text("action") == "retry" {
                    self.queue.pending.extend(self.queue.failed.drain(..));
                }
                self.queue.paused = text("action") == "pause";
                self.busy = 0;
                self.busy_until = Instant::now();
                self.queue()?;
            }
            _ => bail!("Unknown camera action"),
        }
        Ok(())
    }
    fn tick(&mut self) -> Result<()> {
        if self.external.is_some() {
            return self.refresh_frame();
        }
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
            self.event(event);
        }
        if let Some(timer) = self.timer.as_mut() {
            let now = Instant::now();
            if let Some(id) = &timer.background {
                if now >= timer.check || now >= timer.next {
                    timer.check = now + Duration::from_millis(400);
                    let running = self
                        .platform
                        .interval_service(&json!({"action":"poll","id":id,"remaining":timer.left}));
                    if !running.is_ok_and(|r| r["active"] == true) {
                        self.cancel_interval();
                        self.shooting(false);
                        self.status("Background shooting stopped");
                        return Ok(());
                    }
                }
            }
        }
        if !self.stop_shutter.load(Ordering::Acquire)
            && self
                .timer
                .as_ref()
                .is_some_and(|t| Instant::now() >= t.next)
        {
            let mut timer = self.timer.take().unwrap();
            let shutter = self.link()?.capture();
            if shutter.is_err() || timer.left == 1 {
                self.end_interval(&timer);
                self.shooting(false);
            }
            if shutter.is_err() {
                self.send(json!({"remaining":0}));
            }
            shutter?;
            timer.left -= 1;
            self.send(json!({"status":"Shutter acknowledged","remaining":timer.left}));
            if timer.left > 0 {
                timer.next = Instant::now() + Duration::from_secs(timer.interval);
                self.timer = Some(timer);
            }
        }
        if self.live {
            return self.refresh_frame();
        }
        if self.timer.is_some() || self.queue.paused || self.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if Instant::now() < self.busy_until {
            return Ok(());
        }
        if (!self.queue.pending.is_empty() || !self.candidates.is_empty())
            && Instant::now() >= self.next_power
        {
            self.next_power = Instant::now() + Duration::from_secs(3);
            let power = Power::read(&self.platform.conditions());
            if self.power != power {
                self.power = power;
                self.send(json!({"protection":power.label(),"clear_progress":power.blocked()}));
            }
        }
        if self.power.blocked() {
            return Ok(());
        }
        if self.queue.pending.is_empty()
            && !self.candidates.is_empty()
            && self.queue.failed.len() < 512
        {
            let left = self.candidates.len();
            self.inspect_next()?;
            if self.candidates.len() != left && self.candidates.len() % 24 == 0 {
                self.queue()?;
            }
        }
        let Some(photo) = self.queue.pending.front().cloned() else {
            return Ok(());
        };
        let stop = self.stop.clone();
        let tx = self.events.clone();
        let root = match rules::destination(
            self.dir.parent().unwrap(),
            &self.link.as_ref().unwrap().info.model,
            &self.device,
            &photo,
        ) {
            Ok(path) => path,
            Err(e) => {
                self.queue.paused = true;
                self.queue()?;
                return Err(e);
            }
        };
        let mut deferred = vec![];
        let reserve = self.queue.reserve;
        let mut last = Instant::now();
        let link = self.link.as_mut().context("Camera disconnected")?;
        let platform = &self.platform;
        let mut notification = Instant::now();
        let notification_device = self.device.clone();
        let foreground = cfg!(target_os = "android")
            && platform
                .radio(&json!({"operation":"transfer","device":notification_device}))
                .is_ok();
        let transfer = Operation::start(Area::Transfer, "download");
        let started = Instant::now();
        let mut sampled = started;
        let mut power = self.power;
        let mut offset = 0;
        let mut previous = None;
        let result = receive_events(
            link,
            &photo,
            &root,
            reserve,
            |n, total| {
                offset = n;
                if n < total && sampled.elapsed() >= Duration::from_secs(2) {
                    sampled = Instant::now();
                    let current = Power::read(&platform.conditions());
                    if current != power {
                        power = current;
                        let _ = tx.try_send(
                            json!({"protection":power.label(),"clear_progress":power.blocked()})
                                .to_string(),
                        );
                    }
                }
                if power.blocked() {
                    return false;
                }
                if power == Power::Warm && n < total {
                    if let Some((prev, at)) = previous {
                        let target =
                            Duration::from_secs_f64(f64::from(n.saturating_sub(prev)) / 4_194_304.);
                        std::thread::sleep(
                            target
                                .saturating_sub(Instant::now().saturating_duration_since(at))
                                .min(Duration::from_millis(250)),
                        );
                    }
                }
                previous = Some((n, Instant::now()));
                if foreground && notification.elapsed() >= Duration::from_secs(1) {
                    let _ = platform.radio(
                    &json!({"operation":"transfer","device":notification_device,"percent":u64::from(n)*100/u64::from(total)}),
                );
                    notification = Instant::now();
                }
                if n == 0 || n == total || last.elapsed() >= Duration::from_millis(150) {
                    let _ = tx.try_send(
                        json!({"file":photo.name,"received":n,"bytes":total}).to_string(),
                    );
                    last = Instant::now();
                }
                !stop.load(Ordering::Acquire)
            },
            |event| {
                if deferred.len() < 4096 {
                    deferred.push(event)
                }
            },
        );
        transfer.finish(result.is_ok());
        self.power = power;
        let stopped = stop.load(Ordering::Acquire);
        let code = result
            .as_ref()
            .err()
            .and_then(|e| e.downcast_ref::<CameraError>())
            .map(|e| e.0);
        let outcome = match &result {
            Ok(_) => Outcome::Complete,
            Err(_) if power == Power::Low => Outcome::Battery,
            Err(_) if power == Power::Critical => Outcome::Thermal,
            Err(_) if stopped => Outcome::Interrupted,
            Err(e) if network_error(e) => Outcome::Network,
            Err(e) if e.to_string().starts_with("Insufficient storage") => Outcome::Storage,
            Err(_) if code == Some(0x2019) => Outcome::Busy,
            _ => Outcome::Failed,
        };
        self.queue
            .history
            .record(&photo, offset, started.elapsed(), outcome, code);
        for event in deferred {
            self.event(event);
        }
        if foreground {
            let outcome = if stopped || power.blocked() {
                "paused"
            } else if result.is_ok() {
                "complete"
            } else {
                "failed"
            };
            let _ = self
                .platform
                .radio(&json!({"operation":"finished","outcome":outcome,"device":self.device}));
        }
        if result.is_err() {
            self.queue()?;
            if power.blocked() {
                return Ok(());
            }
        }
        match result {
            Ok(download) => {
                self.queue.pending.pop_front();
                self.busy = 0;
                if self.queue.receipts.len() >= 32000 {
                    self.queue.receipts.pop_first();
                }
                self.queue.receipts.insert(rules::receipt(&photo));
                self.send(json!({"downloaded":download,"status":"Download verified"}));
            }
            Err(_) if stop.load(Ordering::Acquire) && self.cancelling.load(Ordering::Acquire) => {
                self.send(json!({"status":"Download interrupted","clear_progress":true}));
                return Ok(());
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
            Err(e)
                if self.busy < 4
                    && e.downcast_ref::<CameraError>()
                        .is_some_and(|e| e.0 == 0x2019) =>
            {
                self.busy_until = Instant::now() + Duration::from_secs(1 << self.busy);
                self.busy += 1;
                self.status("Camera busy. Retrying…");
                return Ok(());
            }
            Err(e) => {
                self.queue.pending.pop_front();
                self.busy = 0;
                self.queue.failed.push(photo);
                self.queue()?;
                return Err(e);
            }
        }
        self.queue()
    }
    fn error(&mut self, error: anyhow::Error) {
        if self.link.is_some() && network_error(&error) {
            self.restore_view = self.live && !self.movie_ack;
            self.shooting(false);
            let recording_unknown = self.movie_ack;
            self.movie_ack = false;
            self.live = false;
            self.reset_frame();
            self.link = None;
            self.cancel_interval();
            self.next = Instant::now()
                + if self.restore_view {
                    Duration::from_millis(200)
                } else {
                    Duration::from_secs(1)
                };
            let _ = self
                .platform
                .radio(&json!({"operation":"notice","unknown":recording_unknown}));
            self.send(json!({"connected":false,"unknownRecording":recording_unknown,"status":"Camera disconnected. Retrying…"}));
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
    stop_shutter: Arc<AtomicBool>,
    stop_group: Arc<AtomicBool>,
    stop_index: Arc<AtomicBool>,
    cancelling: Arc<AtomicBool>,
    frame: Arc<Mutex<Option<String>>>,
}
impl Controller {
    pub fn start(platform: impl Platform) -> Self {
        Self::spawn(platform, false)
    }
    /// Desktop sessions share the transfer engine but use a separate local
    /// device registry. They never run mobile import rules or issue settings queries.
    pub fn desktop_import() -> Self {
        Self::spawn(Direct, true)
    }
    fn spawn(platform: impl Platform, import_only: bool) -> Self {
        let (requests, rx) = mpsc::sync_channel::<Value>(32);
        let (tx, events) = mpsc::sync_channel(128);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_shutter = Arc::new(AtomicBool::new(false));
        let stop_group = Arc::new(AtomicBool::new(false));
        let stop_index = Arc::new(AtomicBool::new(false));
        let cancelling = Arc::new(AtomicBool::new(false));
        let frame = Arc::new(Mutex::new(None));
        let mut worker = Worker {
            import_only,
            platform,
            dir: PathBuf::new(),
            registry: Registry::default(),
            group: None,
            secondary: false,
            lease: None,
            device: String::new(),
            target: None,
            link: None,
            queue: Queue::default(),
            timer: None,
            live: false,
            external: None,
            last_image: Instant::now(),
            restore_view: false,
            interactive: true,
            power: Power::Normal,
            next_power: Instant::now(),
            bandwidth: Bandwidth::default(),
            next_frame: Instant::now(),
            monitor: crate::monitor::Monitor::new(frame.clone()),
            focus_area: None,
            bad_frames: 0,
            movie_ack: false,
            candidates: VecDeque::new(),
            busy_until: Instant::now(),
            busy: 0,
            retry: 0,
            next: Instant::now(),
            events: tx,
            stop: stop.clone(),
            stop_shutter: stop_shutter.clone(),
            stop_group: stop_group.clone(),
            stop_index: stop_index.clone(),
            cancelling: cancelling.clone(),
            photos: vec![],
            card_revision: 0,
            card_index: None,
            settings: BTreeMap::new(),
        };
        std::thread::spawn(move || loop {
            let wait = if worker.live {
                worker
                    .next_frame
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(34))
            } else {
                Duration::from_millis(60)
            };
            match rx.recv_timeout(wait) {
                Ok(r) => {
                    if matches!(
                        r["action"].as_str(),
                        Some("pause" | "cancelFile" | "disconnect" | "init")
                    ) {
                        worker.stop.store(false, Ordering::Release);
                        worker.cancelling.store(false, Ordering::Release);
                    }
                    let operation = (!matches!(
                        r["operation"].as_str(),
                        Some("status" | "updates")
                    ))
                    .then(|| {
                        Operation::start(Area::Camera, r["action"].as_str().unwrap_or_default())
                    });
                    let result = worker.execute(&r);
                    if let Some(op) = operation {
                        op.finish(result.is_ok());
                    }
                    if let Err(error) = result {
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
            stop_shutter,
            stop_group,
            stop_index,
            cancelling,
            frame,
        }
    }
    pub fn command(&self, text: &str) -> String {
        if text == "poll" {
            return self.events.try_recv().unwrap_or_default();
        }
        if text == "frame" {
            return self.frame.lock().unwrap().take().unwrap_or_default();
        }
        if text == "config" {
            return json!({"port":nx_contract::DEFAULT_PTP_PORT,"android":cfg!(target_os="android"),"logViews":crate::log_views::list()}).to_string();
        }
        let Ok(r) = serde_json::from_str::<Value>(text) else {
            return "Invalid request".into();
        };
        if r["action"] == "cancelCardScan" {
            self.stop_index.store(true, Ordering::Release);
            return String::new();
        }
        if r["action"] == "scanCard" {
            self.stop_index.store(false, Ordering::Release);
        }
        if r["action"] == "cancelGroup" {
            self.stop_group.store(true, Ordering::Release);
            return String::new();
        }
        let stopping = matches!(
            r["action"].as_str(),
            Some("pause" | "cancelFile" | "disconnect" | "init")
        );
        if stopping {
            self.cancelling
                .store(r["action"] == "cancelFile", Ordering::Release);
            self.stop.store(true, Ordering::Release);
        }
        let stop_shutter = r["action"] == "stop";
        if stop_shutter {
            self.stop_shutter.store(true, Ordering::Release);
        }
        if self.requests.try_send(r).is_err() {
            if stop_shutter {
                self.stop_shutter.store(false, Ordering::Release);
            }
            if stopping {
                self.stop.store(false, Ordering::Release);
            }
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

#[cfg(test)]
mod migration_tests {
    use super::*;
    use std::cell::RefCell;
    #[derive(Default)]
    struct MemoryStore {
        drop_write: bool,
        records: RefCell<BTreeMap<String, Value>>,
    }
    impl CameraStore for MemoryStore {
        fn request(&self, request: Value) -> Result<Value> {
            let mut rows = self.records.borrow_mut();
            let scope = request["scope"].as_str().unwrap().to_string();
            if request["action"] == "read" {
                return Ok(rows
                    .get(&scope)
                    .map(|row| json!({"data":row}))
                    .unwrap_or_else(|| json!({})));
            }
            if !self.drop_write {
                rows.insert(scope, request["data"].clone());
                if let Some(key) = request["forget"].as_str() {
                    rows.remove(key);
                }
            }
            Ok(json!({}))
        }
    }
    #[test]
    fn legacy_queue_is_kept_until_readback_and_scoped_to_its_library() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("a.queue");
        let other = root.path().join("other/a.queue");
        let mut store = MemoryStore::default();
        let initial = Queue {
            paused: true,
            reserve: 1234,
            ..Default::default()
        };
        write(None, &path, &initial, None)?;
        store.drop_write = true;
        assert!(load::<Queue>(Some(&store), &path).is_err());
        assert!(path.exists());
        store.drop_write = false;
        assert!(load::<Queue>(Some(&store), &path)?.paused);
        assert!(!path.exists());
        assert_eq!(load::<Queue>(Some(&store), &path)?.reserve, 1234);
        assert!(!load::<Queue>(Some(&store), &other)?.paused);
        write(
            Some(&store),
            &root.path().join("devices.json"),
            &Registry::default(),
            Some(&path),
        )?;
        assert!(!load::<Queue>(Some(&store), &path)?.paused);
        Ok(())
    }
}

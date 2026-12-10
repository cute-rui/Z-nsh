use std::env;
use std::fs;

use nsh_core::prelude::*;
use nx_camera::{
    Aperture, CameraId, FocusMode, FrameCap, Interval, IntervalRun, Iso, Objects, Pairing, Radio,
    Recording, SelfTimer, ShutterSpeed, WhiteBalance,
};
use nx_contract::{NetworkConfig, Nxa, PASSPHRASE_OCTETS, SSID_OCTETS};
use nx_library::{Library, TaskState};
use nx_render::{Image, OutputSize, render_nxa};

const MID_GRAY: u8 = 118;
const SIDECAR_STARS: i64 = 4;
const STYLE_ID: &str = "standard";
const CAPTION: &str = "Dawn";
const AUTHOR: &str = "Ada";
const HEADLINE: &str = "Harbor";
const RIGHTS: &str = "CC-BY";
const SUBJECT: &str = "bird";
const LABEL: &str = "red";
const CAPTURE_SECONDS: u64 = 1_710_000_000;
const GPS_LATITUDE: i64 = 37_774_900;
const GPS_LONGITUDE: i64 = -122_419_400;
const CROP: &str = "10,20,30,40,0";
const ADJUST: &str = r#"{"exposure":1}"#;
const TASK_PROGRESS: u8 = 40;
const TASK_BYTES: u64 = 4096;
const TASK_RETRIES: u32 = 2;
const TASK_ELAPSED_MS: u64 = 1500;
const TASK_ERROR: &str = "NETWORK";
const APERTURE_TENTHS: u16 = 28;
const SHUTTER_DENOMINATOR: u16 = 125;
const ISO_STOP: u16 = 3200;
const FINE_TUNE_AMBER: i8 = 3;
const FINE_TUNE_GREEN: i8 = -2;
const FOCUS_POINT_X: u16 = 250;
const FOCUS_POINT_Y: u16 = 750;
const COMPENSATION_STOPS: f64 = 5.0;
const FLASH_COMPENSATION_STOPS: f64 = 1.0;
const ELAPSED_SECONDS: u64 = 12;
const SELF_TIMER_SECONDS: u16 = 10;
const INTERVAL_SECONDS: u32 = 2;
const FRAME_CAP_FRAMES: u32 = 24;
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xD9];

/// One rendered pixel for the workstation home.
#[class]
pub struct ExposurePreview;

#[class]
impl ExposurePreview {
    /// The home's exposure preview.
    pub fn new() -> Self {
        Self
    }

    /// Renders one mid-gray pixel at exposure +1 and returns its first channel.
    pub fn channel(&self) -> u16 {
        let source = Image::new(1, 1, vec![MID_GRAY; 3]).expect("one pixel");
        let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":1}}"#)
            .expect("exposure +1");
        let rgb = render_nxa(
            &source,
            &nxa,
            OutputSize {
                width: 1,
                height: 1,
            },
        );
        u16::from(rgb[0])
    }
}

/// The star rating, style id, caption, author, headline, rights, subject, protect flag, color label, capture time, gps point, crop, and adjust read back from one scanned jpeg.
#[class]
pub struct ScannedRating {
    rating: String,
    style_id: String,
    caption: String,
    author: String,
    headline: String,
    rights: String,
    subject: String,
    protect: String,
    label: String,
    capture_time: String,
    gps: String,
    crop: String,
    adjust: String,
}

#[class]
impl ScannedRating {
    /// The home's scanned rating.
    pub fn new() -> Result<Self, String> {
        let dir = env::temp_dir().join("workstation-scanned-rating");
        fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        let jpeg = dir.join("photo.jpg");
        fs::write(&jpeg, JPEG).map_err(|err| err.to_string())?;
        Library::set_rating(&jpeg, SIDECAR_STARS).map_err(|err| err.to_string())?;
        Library::set_style(&jpeg, STYLE_ID).map_err(|err| err.to_string())?;
        Library::set_caption(&jpeg, CAPTION).map_err(|err| err.to_string())?;
        Library::set_author(&jpeg, AUTHOR).map_err(|err| err.to_string())?;
        Library::set_headline(&jpeg, HEADLINE).map_err(|err| err.to_string())?;
        Library::set_rights(&jpeg, RIGHTS).map_err(|err| err.to_string())?;
        Library::set_subject(&jpeg, &[SUBJECT]).map_err(|err| err.to_string())?;
        Library::set_protect(&jpeg, true).map_err(|err| err.to_string())?;
        Library::set_label(&jpeg, LABEL).map_err(|err| err.to_string())?;
        Library::set_capture_time(&jpeg, CAPTURE_SECONDS).map_err(|err| err.to_string())?;
        Library::set_gps(&jpeg, GPS_LATITUDE, GPS_LONGITUDE).map_err(|err| err.to_string())?;
        Library::set_crop(&jpeg, CROP).map_err(|err| err.to_string())?;
        Library::set_adjust(&jpeg, ADJUST).map_err(|err| err.to_string())?;
        let mut library = Library::new();
        library.scan(&dir).map_err(|err| err.to_string())?;
        let file = library.files().find(|file| file.name == "photo.jpg");
        let rating = file
            .and_then(|file| file.rating)
            .ok_or_else(|| "scan returned no rating".to_owned())?;
        let style_id = file
            .and_then(|file| file.style_id.clone())
            .ok_or_else(|| "scan returned no style id".to_owned())?;
        let caption = file
            .and_then(|file| file.caption.clone())
            .ok_or_else(|| "scan returned no caption".to_owned())?;
        let author = file
            .and_then(|file| file.author.clone())
            .ok_or_else(|| "scan returned no author".to_owned())?;
        let headline = file
            .and_then(|file| file.headline.clone())
            .ok_or_else(|| "scan returned no headline".to_owned())?;
        let rights = file
            .and_then(|file| file.rights.clone())
            .ok_or_else(|| "scan returned no rights".to_owned())?;
        let subject = file
            .and_then(|file| file.subject.first().cloned())
            .ok_or_else(|| "scan returned no subject".to_owned())?;
        let protect = match file.and_then(|file| file.protect) {
            Some(true) => "protected".to_owned(),
            Some(false) | None => return Err("scan returned no protect".to_owned()),
        };
        let label = file
            .and_then(|file| file.label)
            .ok_or_else(|| "scan returned no label".to_owned())?;
        let capture_time = file
            .and_then(|file| file.capture_time)
            .ok_or_else(|| "scan returned no capture time".to_owned())?;
        let gps = file
            .and_then(|file| file.gps)
            .ok_or_else(|| "scan returned no gps".to_owned())?;
        let crop = file
            .and_then(|file| file.crop)
            .ok_or_else(|| "scan returned no crop".to_owned())?;
        let adjust = file
            .and_then(|file| file.adjust.as_ref())
            .ok_or_else(|| "scan returned no adjust".to_owned())?
            .to_json()
            .map_err(|err| err.to_string())?;
        Ok(Self {
            rating: rating.value().to_string(),
            style_id,
            caption,
            author,
            headline,
            rights,
            subject,
            protect,
            label: label.as_str().to_owned(),
            capture_time: capture_time.seconds().to_string(),
            gps: gps.to_string(),
            crop: crop.to_string(),
            adjust,
        })
    }

    /// Returns the scanned rating as text.
    pub fn text(&self) -> String {
        self.rating.clone()
    }

    /// Returns the stored style id as text.
    pub fn style_id(&self) -> String {
        self.style_id.clone()
    }

    /// Returns the stored caption as text.
    pub fn caption(&self) -> String {
        self.caption.clone()
    }

    /// Returns the stored author as text.
    pub fn author(&self) -> String {
        self.author.clone()
    }

    /// Returns the stored headline as text.
    pub fn headline(&self) -> String {
        self.headline.clone()
    }

    /// Returns the stored rights as text.
    pub fn rights(&self) -> String {
        self.rights.clone()
    }

    /// Returns the stored subject keyword as text.
    pub fn subject(&self) -> String {
        self.subject.clone()
    }

    /// Returns the stored protect flag as text.
    pub fn protect(&self) -> String {
        self.protect.clone()
    }

    /// Returns the stored color label as text.
    pub fn label(&self) -> String {
        self.label.clone()
    }

    /// Returns the stored capture time as seconds.
    pub fn capture_time(&self) -> String {
        self.capture_time.clone()
    }

    /// Returns the stored gps point as text.
    pub fn gps(&self) -> String {
        self.gps.clone()
    }

    /// Returns the stored crop as text.
    pub fn crop(&self) -> String {
        self.crop.clone()
    }

    /// Returns the stored adjust as text.
    pub fn adjust(&self) -> String {
        self.adjust.clone()
    }
}

/// The file names in one manual album.
#[class]
pub struct ManualAlbum;

#[class]
impl ManualAlbum {
    /// The home's manual album.
    pub fn new() -> Self {
        Self
    }

    /// Returns the manual album's file names as text.
    pub fn text(&self) -> Result<Vec<String>, String> {
        let dir = env::temp_dir().join("workstation-manual-album");
        fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        let one = dir.join("one.jpg");
        let two = dir.join("two.jpg");
        fs::write(&one, JPEG).map_err(|err| err.to_string())?;
        fs::write(&two, JPEG).map_err(|err| err.to_string())?;
        let mut library = Library::new();
        library.scan(&dir).map_err(|err| err.to_string())?;
        let album = library.add_manual_album("roll");
        library
            .add_album_file(album, &one)
            .map_err(|err| err.to_string())?;
        library
            .add_album_file(album, &two)
            .map_err(|err| err.to_string())?;
        let mut names = library
            .album_files(album)
            .map(|file| file.name.clone())
            .collect::<Vec<_>>();
        names.sort();
        Ok(names)
    }
}

/// The progress, transferred bytes, retry count, elapsed milliseconds, error, and log line of one failed library task.
#[class]
pub struct FailedTask {
    progress: String,
    bytes: String,
    retries: String,
    elapsed: String,
    error: String,
    line: String,
}

#[class]
impl FailedTask {
    pub fn new() -> Result<Self, String> {
        let mut library = Library::new();
        let id = library.enqueue_task("export");
        library
            .set_task_progress(id, TASK_PROGRESS)
            .map_err(|err| err.to_string())?;
        library
            .set_task_bytes(id, TASK_BYTES)
            .map_err(|err| err.to_string())?;
        library
            .set_task_retries(id, TASK_RETRIES)
            .map_err(|err| err.to_string())?;
        library
            .set_task_elapsed(id, TASK_ELAPSED_MS)
            .map_err(|err| err.to_string())?;
        library
            .fail_task(id, TASK_ERROR)
            .map_err(|err| err.to_string())?;
        let line = library.task_line(id).map_err(|err| err.to_string())?;
        let task = library
            .tasks()
            .find(|task| task.id == id)
            .expect("enqueued task");
        let error = match &task.state {
            TaskState::Failed { error_code } => error_code.clone(),
            TaskState::Queued => return Err("task is still queued".to_owned()),
            TaskState::Skipped => return Err("task is skipped".to_owned()),
        };
        Ok(Self {
            progress: task.progress.value().to_string(),
            bytes: task.bytes.to_string(),
            retries: task.retries.to_string(),
            elapsed: task.elapsed_ms.to_string(),
            error,
            line,
        })
    }

    /// Returns the stored progress as text.
    pub fn progress(&self) -> String {
        self.progress.clone()
    }

    /// Returns the stored byte count as text.
    pub fn bytes(&self) -> String {
        self.bytes.clone()
    }

    /// Returns the stored retry count as text.
    pub fn retries(&self) -> String {
        self.retries.clone()
    }

    /// Returns the stored elapsed milliseconds as text.
    pub fn elapsed(&self) -> String {
        self.elapsed.clone()
    }

    /// Returns the stored error code as text.
    pub fn error(&self) -> String {
        self.error.clone()
    }

    /// Returns the stored task log line as text.
    pub fn line(&self) -> String {
        self.line.clone()
    }
}

/// The shutter speed stored on the paired camera.
#[class]
pub struct StoredShutter;

#[class]
impl StoredShutter {
    /// The home's shutter speed.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores a reciprocal of 125, and returns that stored speed as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_shutter_speed(ShutterSpeed::Reciprocal(SHUTTER_DENOMINATOR))
            .map_err(|err| err.to_string())?;
        Ok(match objects.shutter_speed() {
            ShutterSpeed::Auto => "Auto".to_owned(),
            ShutterSpeed::Reciprocal(denominator) => format!("1/{denominator}"),
        })
    }
}

/// The aperture stored on the paired camera.
#[class]
pub struct StoredAperture;

#[class]
impl StoredAperture {
    /// The home's aperture.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores a stop of 28 tenths, and returns that stored stop as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_aperture(Aperture::Stop(APERTURE_TENTHS))
            .map_err(|err| err.to_string())?;
        Ok(match objects.aperture() {
            Aperture::Auto => "Auto".to_owned(),
            Aperture::Stop(tenths) => format!("{}.{}", tenths / 10, tenths % 10),
        })
    }
}

/// The white balance stored on the paired camera.
#[class]
pub struct StoredWhiteBalance;

#[class]
impl StoredWhiteBalance {
    /// The home's white balance.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores Daylight, and returns that stored mode as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_white_balance(WhiteBalance::Daylight)
            .map_err(|err| err.to_string())?;
        Ok(match objects.white_balance() {
            WhiteBalance::Auto => "Auto".to_owned(),
            WhiteBalance::Daylight => "Daylight".to_owned(),
            WhiteBalance::Cloudy => "Cloudy".to_owned(),
            WhiteBalance::Tungsten => "Tungsten".to_owned(),
            WhiteBalance::Fluorescent => "Fluorescent".to_owned(),
            WhiteBalance::Custom(kelvin) => kelvin.to_string(),
        })
    }
}

/// The focus mode stored on the paired camera.
#[class]
pub struct StoredFocusMode;

#[class]
impl StoredFocusMode {
    /// The home's focus mode.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores MF, and returns that stored mode as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_focus_mode("MF")
            .map_err(|err| err.to_string())?;
        Ok(match objects.focus_mode() {
            FocusMode::AfS => "AF-S".to_owned(),
            FocusMode::AfC => "AF-C".to_owned(),
            FocusMode::Mf => "MF".to_owned(),
        })
    }
}

/// The ISO stored on the paired camera.
#[class]
pub struct StoredIso;

#[class]
impl StoredIso {
    /// The home's ISO.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores ISO 3200, and returns that stored stop as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_iso(Iso::Stop(ISO_STOP))
            .map_err(|err| err.to_string())?;
        Ok(match objects.iso() {
            Iso::Auto => "Auto".to_owned(),
            Iso::Stop(stop) => stop.to_string(),
        })
    }
}

/// The white-balance fine tune stored on the paired camera.
#[class]
pub struct StoredFineTune;

#[class]
impl StoredFineTune {
    /// The home's fine tune.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores amber 3 and green -2, and returns that stored pair as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_white_balance_fine_tune(FINE_TUNE_AMBER, FINE_TUNE_GREEN)
            .map_err(|err| err.to_string())?;
        let tune = objects.white_balance_fine_tune();
        Ok(format!("a{:+} g{:+}", tune.amber, tune.green))
    }
}

/// The focus point stored on the paired camera.
#[class]
pub struct StoredFocusPoint;

#[class]
impl StoredFocusPoint {
    /// The home's focus point.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores x 250 and y 750, and returns that stored point as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_focus_point(FOCUS_POINT_X, FOCUS_POINT_Y)
            .map_err(|err| err.to_string())?;
        let point = objects.focus_point();
        Ok(format!("{},{}", point.x, point.y))
    }
}

/// The exposure compensation stored on the paired camera.
#[class]
pub struct StoredExposure;

#[class]
impl StoredExposure {
    /// The home's exposure compensation.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 5.0 stops, and returns that stored exposure as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_compensation(COMPENSATION_STOPS)
            .map_err(|err| err.to_string())?;
        Ok(format!("{:+}", objects.compensation()))
    }
}

/// The flash compensation stored on the paired camera.
#[class]
pub struct StoredFlash;

#[class]
impl StoredFlash {
    /// The home's flash compensation.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 1.0 stops, and returns that stored flash compensation as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_flash_compensation(FLASH_COMPENSATION_STOPS)
            .map_err(|err| err.to_string())?;
        Ok(format!("flash{:+}", objects.flash_compensation()))
    }
}

/// The elapsed seconds stored on the paired camera.
#[class]
pub struct StoredElapsed;

#[class]
impl StoredElapsed {
    /// The home's elapsed seconds.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 12 seconds, and returns that stored elapsed seconds as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects.start_recording().map_err(|err| err.to_string())?;
        objects
            .set_elapsed_seconds(ELAPSED_SECONDS)
            .map_err(|err| err.to_string())?;
        Ok(format!("{}s", objects.elapsed_seconds()))
    }
}

/// The self-timer stored on the paired camera.
#[class]
pub struct StoredSelfTimer;

#[class]
impl StoredSelfTimer {
    /// The home's self-timer.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 10 seconds, and returns that stored self-timer as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_self_timer(SelfTimer::Seconds(SELF_TIMER_SECONDS))
            .map_err(|err| err.to_string())?;
        Ok(match objects.self_timer() {
            SelfTimer::Off => "off".to_owned(),
            SelfTimer::Seconds(seconds) => format!("{seconds}s"),
        })
    }
}

/// The interval stored on the paired camera.
#[class]
pub struct StoredInterval;

#[class]
impl StoredInterval {
    /// The home's interval.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, and returns that stored interval as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        Ok(match objects.interval() {
            Interval::Off => "off".to_owned(),
            Interval::Seconds(seconds) => format!("every {seconds}s"),
        })
    }
}

/// The frame cap stored on the paired camera.
#[class]
pub struct StoredFrameCap;

#[class]
impl StoredFrameCap {
    /// The home's frame cap.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 24 frames, and returns that stored frame cap as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_frame_cap(FrameCap::Frames(FRAME_CAP_FRAMES))
            .map_err(|err| err.to_string())?;
        Ok(match objects.frame_cap() {
            FrameCap::None => String::new(),
            FrameCap::Frames(frames) => format!("cap {frames}"),
        })
    }
}

/// The recording state stored on the paired camera.
#[class]
pub struct StoredRecording;

#[class]
impl StoredRecording {
    /// The home's recording state.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, starts recording, and returns that stored recording state as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects.start_recording().map_err(|err| err.to_string())?;
        Ok(match objects.recording() {
            Recording::Stopped => String::new(),
            Recording::Recording => "recording".to_owned(),
        })
    }
}

/// The interval run stored on the paired camera.
#[class]
pub struct StoredIntervalRun;

#[class]
impl StoredIntervalRun {
    /// The home's interval run.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, and returns that stored interval run as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        Ok(match objects.interval_run() {
            IntervalRun::Idle => "idle".to_owned(),
            IntervalRun::Running => "running".to_owned(),
        })
    }
}

/// The interval frames stored on the paired camera.
#[class]
pub struct StoredIntervalFrames;

#[class]
impl StoredIntervalFrames {
    /// The home's interval frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts one frame, and returns that stored interval frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval two frames stored on the paired camera.
#[class]
pub struct StoredIntervalTwoFrames;

#[class]
impl StoredIntervalTwoFrames {
    /// The home's interval two frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts two frames, and returns that stored interval two frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval three frames stored on the paired camera.
#[class]
pub struct StoredIntervalThreeFrames;

#[class]
impl StoredIntervalThreeFrames {
    /// The home's interval three frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts three frames, and returns that stored interval three frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval four frames stored on the paired camera.
#[class]
pub struct StoredIntervalFourFrames;

#[class]
impl StoredIntervalFourFrames {
    /// The home's interval four frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts four frames, and returns that stored interval four frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval five frames stored on the paired camera.
#[class]
pub struct StoredIntervalFiveFrames;

#[class]
impl StoredIntervalFiveFrames {
    /// The home's interval five frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts five frames, and returns that stored interval five frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval six frames stored on the paired camera.
#[class]
pub struct StoredIntervalSixFrames;

#[class]
impl StoredIntervalSixFrames {
    /// The home's interval six frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts six frames, and returns that stored interval six frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval seven frames stored on the paired camera.
#[class]
pub struct StoredIntervalSevenFrames;

#[class]
impl StoredIntervalSevenFrames {
    /// The home's interval seven frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts seven frames, and returns that stored interval seven frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval eight frames stored on the paired camera.
#[class]
pub struct StoredIntervalEightFrames;

#[class]
impl StoredIntervalEightFrames {
    /// The home's interval eight frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts eight frames, and returns that stored interval eight frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval nine frames stored on the paired camera.
#[class]
pub struct StoredIntervalNineFrames;

#[class]
impl StoredIntervalNineFrames {
    /// The home's interval nine frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts nine frames, and returns that stored interval nine frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval ten frames stored on the paired camera.
#[class]
pub struct StoredIntervalTenFrames;

#[class]
impl StoredIntervalTenFrames {
    /// The home's interval ten frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts ten frames, and returns that stored interval ten frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval eleven frames stored on the paired camera.
#[class]
pub struct StoredIntervalElevenFrames;

#[class]
impl StoredIntervalElevenFrames {
    /// The home's interval eleven frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts eleven frames, and returns that stored interval eleven frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

/// The interval twelve frames stored on the paired camera.
#[class]
pub struct StoredIntervalTwelveFrames;

#[class]
impl StoredIntervalTwelveFrames {
    /// The home's interval twelve frames.
    pub fn new() -> Self {
        Self
    }

    /// Pairs the camera, stores 2 seconds, starts the interval, counts twelve frames, and returns that stored interval twelve frames as text.
    pub fn text(&self) -> Result<String, String> {
        let mut objects = open_objects()?;
        objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        objects.start_interval().map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("frames {}", objects.interval_frames()))
    }
}

fn open_objects() -> Result<Objects, String> {
    let radio = Radio::ready();
    let camera_id = CameraId::new("workstation").expect("camera id");
    let network = NetworkConfig {
        ssid: [1; SSID_OCTETS],
        passphrase: [2; PASSPHRASE_OCTETS],
        mode: 1,
    };
    let mut pairing = Pairing::start(camera_id);
    pairing.auth(&radio).map_err(|err| err.to_string())?;
    pairing
        .network(&network, &network.passphrase)
        .map_err(|err| err.to_string())?;
    let paired = pairing.confirm().map_err(|err| err.to_string())?;
    Ok(Objects::open(&paired))
}

#[native_module("workstation-render")]
fn native(registry: &mut Registry) {
    registry.class::<ExposurePreview>();
    registry.class::<ScannedRating>();
    registry.class::<ManualAlbum>();
    registry.class::<FailedTask>();
    registry.class::<StoredShutter>();
    registry.class::<StoredAperture>();
    registry.class::<StoredWhiteBalance>();
    registry.class::<StoredFocusMode>();
    registry.class::<StoredIso>();
    registry.class::<StoredFineTune>();
    registry.class::<StoredFocusPoint>();
    registry.class::<StoredExposure>();
    registry.class::<StoredFlash>();
    registry.class::<StoredElapsed>();
    registry.class::<StoredSelfTimer>();
    registry.class::<StoredInterval>();
    registry.class::<StoredFrameCap>();
    registry.class::<StoredRecording>();
    registry.class::<StoredIntervalRun>();
    registry.class::<StoredIntervalFrames>();
    registry.class::<StoredIntervalTwoFrames>();
    registry.class::<StoredIntervalThreeFrames>();
    registry.class::<StoredIntervalFourFrames>();
    registry.class::<StoredIntervalFiveFrames>();
    registry.class::<StoredIntervalSixFrames>();
    registry.class::<StoredIntervalSevenFrames>();
    registry.class::<StoredIntervalEightFrames>();
    registry.class::<StoredIntervalNineFrames>();
    registry.class::<StoredIntervalTenFrames>();
    registry.class::<StoredIntervalElevenFrames>();
    registry.class::<StoredIntervalTwelveFrames>();
}

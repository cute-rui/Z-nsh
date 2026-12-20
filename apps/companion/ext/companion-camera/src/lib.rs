use std::env;
use std::fs;

use nsh_core::prelude::*;
use nx_camera::{
    Aperture, CameraId, FocusMode, FrameCap, Interval, IntervalRun, Iso, Objects, Pairing,
    PtpSession, Radio, Recording, SelfTimer, SessionConfig, ShutterSpeed, WhiteBalance, handoff,
};
use nx_contract::{NetworkConfig, PASSPHRASE_OCTETS, SSID_OCTETS};
use nx_core::UploadQueue;
use nx_library::Library;

const MOCK_ID: &str = "mock";
const SIDECAR_STARS: i64 = 4;
const COMPENSATION_STOPS: f64 = 5.0;
const FLASH_COMPENSATION_STOPS: f64 = 1.0;
const ISO_STOP: u16 = 3200;
const SHUTTER_DENOMINATOR: u16 = 125;
const APERTURE_TENTHS: u16 = 28;
const FINE_TUNE_AMBER: i8 = 3;
const FINE_TUNE_GREEN: i8 = -2;
const SELF_TIMER_SECONDS: u16 = 10;
const FOCUS_POINT_X: u16 = 250;
const FOCUS_POINT_Y: u16 = 750;
const ELAPSED_SECONDS: u64 = 12;
const INTERVAL_SECONDS: u32 = 2;
const FRAME_CAP: u32 = 24;
const PRESET_NAME: &str = "day";
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xD9];

struct OpenCamera {
    camera: String,
    objects: Objects,
    queue: UploadQueue,
    session: PtpSession,
}

/// The in-memory camera behind the companion home.
#[class]
pub struct MockCamera {
    open: Option<OpenCamera>,
}

#[class]
impl MockCamera {
    /// A home with no camera paired.
    pub fn new() -> Self {
        Self { open: None }
    }

    /// Pairs the mock camera and returns its id.
    pub fn pair(&mut self) -> Result<String, String> {
        if let Some(open) = &self.open {
            return Ok(open.camera.clone());
        }
        let open = open_mock()?;
        let camera = open.camera.clone();
        self.open = Some(open);
        Ok(camera)
    }

    /// Starts recording and returns the stored state.
    pub fn start_recording(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .start_recording()
            .map_err(|err| err.to_string())?;
        Ok(match open.objects.recording() {
            Recording::Recording => "recording".to_owned(),
            Recording::Stopped => String::new(),
        })
    }

    pub fn recording(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(match open.objects.recording() {
            Recording::Recording => "recording".to_owned(),
            Recording::Stopped => String::new(),
        })
    }

    /// Sets the elapsed seconds and returns the stored count.
    pub fn set_elapsed_seconds(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_elapsed_seconds(ELAPSED_SECONDS)
            .map_err(|err| err.to_string())?;
        Ok(format!("{}s", open.objects.elapsed_seconds()))
    }

    pub fn elapsed_seconds(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(format!("{}s", open.objects.elapsed_seconds()))
    }

    /// Sets compensation and returns the stored stops.
    pub fn set_compensation(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_compensation(COMPENSATION_STOPS)
            .map_err(|err| err.to_string())?;
        Ok(format!("{:+}", open.objects.compensation()))
    }

    pub fn compensation(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(format!("{:+}", open.objects.compensation()))
    }

    /// Sets ISO and returns the stored value.
    pub fn set_iso(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_iso(Iso::Stop(ISO_STOP))
            .map_err(|err| err.to_string())?;
        Ok(match open.objects.iso() {
            Iso::Auto => "auto".to_owned(),
            Iso::Stop(stop) => stop.to_string(),
        })
    }

    pub fn iso(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(match open.objects.iso() {
            Iso::Auto => "auto".to_owned(),
            Iso::Stop(stop) => stop.to_string(),
        })
    }

    /// Sets the shutter speed and returns the stored value.
    pub fn set_shutter_speed(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_shutter_speed(ShutterSpeed::Reciprocal(SHUTTER_DENOMINATOR))
            .map_err(|err| err.to_string())?;
        Ok(match open.objects.shutter_speed() {
            ShutterSpeed::Auto => "Auto".to_owned(),
            ShutterSpeed::Reciprocal(denominator) => format!("1/{denominator}"),
        })
    }

    pub fn shutter_speed(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(match open.objects.shutter_speed() {
            ShutterSpeed::Auto => "Auto".to_owned(),
            ShutterSpeed::Reciprocal(denominator) => format!("1/{denominator}"),
        })
    }

    /// Sets the aperture and returns the stored value.
    pub fn set_aperture(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_aperture(Aperture::Stop(APERTURE_TENTHS))
            .map_err(|err| err.to_string())?;
        Ok(match open.objects.aperture() {
            Aperture::Auto => "Auto".to_owned(),
            Aperture::Stop(tenths) => {
                let whole = tenths / 10;
                let tenth = tenths % 10;
                if tenth == 0 {
                    whole.to_string()
                } else {
                    format!("{whole}.{tenth}")
                }
            }
        })
    }

    pub fn aperture(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(match open.objects.aperture() {
            Aperture::Auto => "Auto".to_owned(),
            Aperture::Stop(tenths) => {
                let whole = tenths / 10;
                let tenth = tenths % 10;
                if tenth == 0 {
                    whole.to_string()
                } else {
                    format!("{whole}.{tenth}")
                }
            }
        })
    }

    /// Sets white balance and returns the stored mode.
    pub fn set_white_balance(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_white_balance(WhiteBalance::Daylight)
            .map_err(|err| err.to_string())?;
        Ok(match open.objects.white_balance() {
            WhiteBalance::Auto => "Auto".to_owned(),
            WhiteBalance::Daylight => "Daylight".to_owned(),
            WhiteBalance::Cloudy => "Cloudy".to_owned(),
            WhiteBalance::Tungsten => "Tungsten".to_owned(),
            WhiteBalance::Fluorescent => "Fluorescent".to_owned(),
            WhiteBalance::Custom(kelvin) => kelvin.to_string(),
        })
    }

    pub fn white_balance(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(match open.objects.white_balance() {
            WhiteBalance::Auto => "Auto".to_owned(),
            WhiteBalance::Daylight => "Daylight".to_owned(),
            WhiteBalance::Cloudy => "Cloudy".to_owned(),
            WhiteBalance::Tungsten => "Tungsten".to_owned(),
            WhiteBalance::Fluorescent => "Fluorescent".to_owned(),
            WhiteBalance::Custom(kelvin) => kelvin.to_string(),
        })
    }

    /// Sets the white-balance fine tune and returns the stored pair.
    pub fn set_white_balance_fine_tune(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_white_balance_fine_tune(FINE_TUNE_AMBER, FINE_TUNE_GREEN)
            .map_err(|err| err.to_string())?;
        let tune = open.objects.white_balance_fine_tune();
        Ok(format!("a{:+} g{:+}", tune.amber, tune.green))
    }

    pub fn white_balance_fine_tune(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        let tune = open.objects.white_balance_fine_tune();
        Ok(format!("a{:+} g{:+}", tune.amber, tune.green))
    }

    /// Sets the focus mode and returns the stored mode.
    pub fn set_focus_mode(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_focus_mode("MF")
            .map_err(|err| err.to_string())?;
        Ok(match open.objects.focus_mode() {
            FocusMode::AfS => "AF-S".to_owned(),
            FocusMode::AfC => "AF-C".to_owned(),
            FocusMode::Mf => "MF".to_owned(),
        })
    }

    pub fn focus_mode(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(match open.objects.focus_mode() {
            FocusMode::AfS => "AF-S".to_owned(),
            FocusMode::AfC => "AF-C".to_owned(),
            FocusMode::Mf => "MF".to_owned(),
        })
    }

    /// Sets the focus point and returns the stored point.
    pub fn set_focus_point(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_focus_point(FOCUS_POINT_X, FOCUS_POINT_Y)
            .map_err(|err| err.to_string())?;
        let point = open.objects.focus_point();
        Ok(format!("{},{}", point.x, point.y))
    }

    pub fn focus_point(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        let point = open.objects.focus_point();
        Ok(format!("{},{}", point.x, point.y))
    }

    /// Sets the self-timer and returns the stored delay.
    pub fn set_self_timer(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_self_timer(SelfTimer::Seconds(SELF_TIMER_SECONDS))
            .map_err(|err| err.to_string())?;
        Ok(match open.objects.self_timer() {
            SelfTimer::Off => "off".to_owned(),
            SelfTimer::Seconds(seconds) => format!("{seconds}s"),
        })
    }

    pub fn self_timer(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(match open.objects.self_timer() {
            SelfTimer::Off => "off".to_owned(),
            SelfTimer::Seconds(seconds) => format!("{seconds}s"),
        })
    }

    /// Sets the interval and returns the stored spacing.
    pub fn set_interval(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_interval(Interval::Seconds(INTERVAL_SECONDS))
            .map_err(|err| err.to_string())?;
        Ok(match open.objects.interval() {
            Interval::Off => "off".to_owned(),
            Interval::Seconds(seconds) => format!("every {seconds}s"),
        })
    }

    pub fn interval(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(match open.objects.interval() {
            Interval::Off => "off".to_owned(),
            Interval::Seconds(seconds) => format!("every {seconds}s"),
        })
    }

    /// Sets the frame cap and returns the stored cap.
    pub fn set_frame_cap(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_frame_cap(FrameCap::Frames(FRAME_CAP))
            .map_err(|err| err.to_string())?;
        Ok(match open.objects.frame_cap() {
            FrameCap::None => String::new(),
            FrameCap::Frames(frames) => format!("cap {frames}"),
        })
    }

    pub fn frame_cap(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(match open.objects.frame_cap() {
            FrameCap::None => String::new(),
            FrameCap::Frames(frames) => format!("cap {frames}"),
        })
    }

    /// Starts the interval, counts one frame, and returns the stored count.
    pub fn start_and_count_interval_frame(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .start_interval()
            .map_err(|err| err.to_string())?;
        open.objects
            .count_interval_frame()
            .map_err(|err| err.to_string())?;
        Ok(format!("taken {}", open.objects.interval_frames()))
    }

    /// Returns `taken {n}` for the frames already stored.
    pub fn interval_frames(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(format!("taken {}", open.objects.interval_frames()))
    }

    pub fn interval_run(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(match open.objects.interval_run() {
            IntervalRun::Running => "interval on".to_owned(),
            IntervalRun::Idle => String::new(),
        })
    }

    /// Saves the day preset, recalls it, and returns its readout.
    pub fn save_and_recall_preset(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .save_preset(PRESET_NAME)
            .map_err(|err| err.to_string())?;
        open.objects
            .recall_preset(PRESET_NAME)
            .map_err(|err| err.to_string())?;
        Ok(format!("preset {PRESET_NAME}"))
    }

    /// Sets flash compensation and returns the stored stops.
    pub fn set_flash_compensation(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        open.objects
            .set_flash_compensation(FLASH_COMPENSATION_STOPS)
            .map_err(|err| err.to_string())?;
        Ok(format!("flash{:+}", open.objects.flash_compensation()))
    }

    pub fn flash_compensation(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_ref() else {
            return Err("no camera is paired".to_owned());
        };
        Ok(format!("flash{:+}", open.objects.flash_compensation()))
    }

    /// Returns how many frames the burst captured.
    pub fn burst(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        let frames = open
            .objects
            .burst(&open.session)
            .map_err(|err| err.to_string())?;
        Ok(frames.len().to_string())
    }

    /// Returns the debug text of the put handle.
    pub fn shutter(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        let shot = open
            .objects
            .shutter(&open.session)
            .map_err(|err| err.to_string())?;
        let put = handoff(&mut open.queue, &shot, |_meta, _body| Ok(()))
            .map_err(|retry| format!("{retry:?}"))?;
        Ok(format!("{:?}", put.handle))
    }
}

fn open_mock() -> Result<OpenCamera, String> {
    let radio = Radio::ready();
    let camera_id = CameraId::new(MOCK_ID).expect("mock id");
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
    let session =
        PtpSession::open(SessionConfig::default(), &radio).map_err(|err| err.to_string())?;
    let objects = Objects::open(&paired);
    Ok(OpenCamera {
        camera: paired.id().as_str().to_owned(),
        objects,
        queue: UploadQueue::default(),
        session,
    })
}

/// Rating text and protect text from one library scan.
#[derive(JsObject)]
pub struct ScannedRatingText {
    /// The star count as text.
    pub rating: String,
    /// Empty unless the stored protect bit is true.
    pub protect: String,
}

/// The star rating and protect bit read back from a scanned jpeg sidecar.
#[class]
pub struct ScannedRating;

#[class]
impl ScannedRating {
    /// The home's scanned rating.
    pub fn new() -> Self {
        Self
    }

    /// Returns the rating text and the protect text from one scan.
    pub fn text(&self) -> Result<ScannedRatingText, String> {
        let dir = env::temp_dir().join("companion-scanned-rating");
        fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        let jpeg = dir.join("photo.jpg");
        fs::write(&jpeg, JPEG).map_err(|err| err.to_string())?;
        Library::set_rating(&jpeg, SIDECAR_STARS).map_err(|err| err.to_string())?;
        Library::set_protect(&jpeg, true).map_err(|err| err.to_string())?;
        let mut library = Library::new();
        library.scan(&dir).map_err(|err| err.to_string())?;
        let file = library
            .files()
            .find(|file| file.name == "photo.jpg")
            .ok_or_else(|| "scan returned no rating".to_owned())?;
        let rating = file
            .rating
            .ok_or_else(|| "scan returned no rating".to_owned())?;
        let protect = match file.protect {
            Some(true) => "protected".to_owned(),
            Some(false) | None => String::new(),
        };
        Ok(ScannedRatingText {
            rating: rating.value().to_string(),
            protect,
        })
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

    /// Returns the file names in the manual album.
    pub fn text(&self) -> Result<Vec<String>, String> {
        let dir = env::temp_dir().join("companion-manual-album");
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

/// Encrypted library sync on a dedicated worker.
#[class]
pub struct CloudSync {
    service: nx_sync::SyncService,
}

#[class]
impl CloudSync {
    /// Start an idle worker. It connects only to a configured library.
    pub fn new() -> Self {
        Self { service: nx_sync::SyncService::new("companion") }
    }

    /// Enqueue an operation or read the most recent public status.
    pub fn command(&mut self, request:String) -> String {
        self.service.command(request)
    }
}

#[native_module("companion-camera")]
fn native(registry: &mut Registry) {
    registry.class::<CloudSync>();
    registry.class::<MockCamera>();
    registry.class::<ScannedRating>();
    registry.class::<ManualAlbum>();
}

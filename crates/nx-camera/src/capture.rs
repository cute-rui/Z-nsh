use std::collections::BTreeMap;
use std::fmt::{self, Write};

use sha2::{Digest, Sha256};

use crate::discovery::CameraId;
use crate::failure::LinkFailure;
use crate::pairing::Paired;
use crate::session::PtpSession;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId(u64);

impl ObjectId {
    pub fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

const DOWNLOAD_CHUNK_LEN: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedChunk {
    pub index: u64,
    pub len: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadRange {
    pub offset: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub received: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shot {
    camera: CameraId,
    id: ObjectId,
    body: Vec<u8>,
}

impl Shot {
    pub fn camera(&self) -> &CameraId {
        &self.camera
    }

    pub fn id(&self) -> ObjectId {
        self.id
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn name(&self) -> String {
        format!("DSC_{:04}", self.id.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureError {
    Link(LinkFailure),
    UnknownObject,
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CaptureError::Link(failure) => write!(f, "{failure}"),
            CaptureError::UnknownObject => f.write_str("unknown object"),
        }
    }
}

impl std::error::Error for CaptureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CaptureError::Link(failure) => Some(failure),
            CaptureError::UnknownObject => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompensationError {
    OutOfRange,
    NotThird,
}

impl fmt::Display for CompensationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            CompensationError::OutOfRange => "compensation out of range",
            CompensationError::NotThird => "compensation is not a third stop",
        };
        f.write_str(text)
    }
}

impl std::error::Error for CompensationError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Iso {
    Auto,
    Stop(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsoError {
    Unsupported,
}

impl fmt::Display for IsoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IsoError::Unsupported => f.write_str("iso is not a supported stop"),
        }
    }
}

impl std::error::Error for IsoError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aperture {
    Auto,
    Stop(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApertureError {
    Unsupported,
}

impl fmt::Display for ApertureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApertureError::Unsupported => f.write_str("aperture is not a supported stop"),
        }
    }
}

impl std::error::Error for ApertureError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutterSpeed {
    Auto,
    Reciprocal(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutterSpeedError {
    Unsupported,
}

impl fmt::Display for ShutterSpeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShutterSpeedError::Unsupported => {
                f.write_str("shutter speed is not a supported reciprocal")
            }
        }
    }
}

impl std::error::Error for ShutterSpeedError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ShootingPreset {
    iso: Iso,
    shutter_speed: ShutterSpeed,
    aperture: Aperture,
    white_balance: WhiteBalance,
    white_balance_fine_tune: WhiteBalanceFineTune,
    focus_mode: FocusMode,
    focus_point: FocusPoint,
    self_timer: SelfTimer,
    interval: Interval,
    frame_cap: FrameCap,
    compensation: Compensation,
    flash_compensation: Compensation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShootingPresetError {
    EmptyName,
    Missing,
}

impl fmt::Display for ShootingPresetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            ShootingPresetError::EmptyName => "preset name is empty",
            ShootingPresetError::Missing => "preset is missing",
        };
        f.write_str(text)
    }
}

impl std::error::Error for ShootingPresetError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteBalance {
    Auto,
    Daylight,
    Cloudy,
    Tungsten,
    Fluorescent,
    Custom(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteBalanceError {
    OutOfRange,
}

impl fmt::Display for WhiteBalanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WhiteBalanceError::OutOfRange => f.write_str("white balance kelvin is out of range"),
        }
    }
}

impl std::error::Error for WhiteBalanceError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WhiteBalanceFineTune {
    pub amber: i8,
    pub green: i8,
}

impl WhiteBalanceFineTune {
    const MIN: i8 = -6;
    const MAX: i8 = 6;

    fn in_range(step: i8) -> bool {
        (Self::MIN..=Self::MAX).contains(&step)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteBalanceFineTuneError {
    OutOfRange,
}

impl fmt::Display for WhiteBalanceFineTuneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WhiteBalanceFineTuneError::OutOfRange => {
                f.write_str("white balance fine tune is out of range")
            }
        }
    }
}

impl std::error::Error for WhiteBalanceFineTuneError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusMode {
    AfS,
    AfC,
    Mf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusModeError {
    Unknown,
}

impl fmt::Display for FocusModeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FocusModeError::Unknown => f.write_str("focus mode is not a known label"),
        }
    }
}

impl std::error::Error for FocusModeError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusPoint {
    pub x: u16,
    pub y: u16,
}

impl FocusPoint {
    const MAX: u16 = 1000;

    fn in_range(axis: u16) -> bool {
        axis <= Self::MAX
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPointError {
    OutOfRange,
}

impl fmt::Display for FocusPointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FocusPointError::OutOfRange => f.write_str("focus point is out of range"),
        }
    }
}

impl std::error::Error for FocusPointError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfTimer {
    Off,
    Seconds(u16),
}

impl SelfTimer {
    pub fn delay_ms(self) -> u64 {
        match self {
            SelfTimer::Seconds(seconds @ (2 | 5 | 10)) => u64::from(seconds) * 1000,
            SelfTimer::Off | SelfTimer::Seconds(_) => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfTimerError {
    Unsupported,
}

impl fmt::Display for SelfTimerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SelfTimerError::Unsupported => f.write_str("self-timer is not a supported delay"),
        }
    }
}

impl std::error::Error for SelfTimerError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interval {
    Off,
    Seconds(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntervalError {
    OutOfRange,
}

impl fmt::Display for IntervalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IntervalError::OutOfRange => f.write_str("interval is out of range"),
        }
    }
}

impl std::error::Error for IntervalError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntervalRun {
    Idle,
    Running,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntervalRunError {
    IntervalOff,
    AlreadyRunning,
    AlreadyIdle,
}

impl fmt::Display for IntervalRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            IntervalRunError::IntervalOff => "interval is off",
            IntervalRunError::AlreadyRunning => "interval is already running",
            IntervalRunError::AlreadyIdle => "interval is already idle",
        };
        f.write_str(text)
    }
}

impl std::error::Error for IntervalRunError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntervalTimer {
    Off,
    Idle(u32),
    Running(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameCap {
    None,
    Frames(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameCapError {
    OutOfRange,
}

impl fmt::Display for FrameCapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameCapError::OutOfRange => f.write_str("frame cap is out of range"),
        }
    }
}

impl std::error::Error for FrameCapError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recording {
    Stopped,
    Recording,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingError {
    AlreadyRecording,
    AlreadyStopped,
    NotRecording,
}

impl fmt::Display for RecordingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            RecordingError::AlreadyRecording => "camera is already recording",
            RecordingError::AlreadyStopped => "camera is already stopped",
            RecordingError::NotRecording => "camera is not recording",
        };
        f.write_str(text)
    }
}

impl std::error::Error for RecordingError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveFrameError {
    Empty,
    Length,
}

impl LiveFrame {
    pub fn new(width: u32, height: u32, rgb: Vec<u8>) -> Result<Self, LiveFrameError> {
        if width == 0 || height == 0 {
            return Err(LiveFrameError::Empty);
        }
        let bytes = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(3))
            .and_then(|bytes| usize::try_from(bytes).ok());
        if bytes != Some(rgb.len()) {
            return Err(LiveFrameError::Length);
        }
        Ok(Self { width, height, rgb })
    }
}

impl fmt::Display for LiveFrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            LiveFrameError::Empty => "live frame width or height is zero",
            LiveFrameError::Length => "live frame byte length is not width times height times 3",
        };
        f.write_str(text)
    }
}

impl std::error::Error for LiveFrameError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Compensation(i8);

impl Compensation {
    const MIN: f64 = -5.0;
    const MAX: f64 = 5.0;
    const PER_STOP: f64 = 3.0;

    fn new(stops: f64) -> Result<Self, CompensationError> {
        if !stops.is_finite() || !(Self::MIN..=Self::MAX).contains(&stops) {
            return Err(CompensationError::OutOfRange);
        }
        let scaled = stops * Self::PER_STOP;
        let nearest = scaled.round();
        if scaled != nearest {
            return Err(CompensationError::NotThird);
        }
        Ok(Self(nearest as i8))
    }

    fn stops(self) -> f64 {
        f64::from(self.0) / Self::PER_STOP
    }
}

#[derive(Debug)]
pub struct Objects {
    camera: CameraId,
    next: u64,
    shots: BTreeMap<ObjectId, Vec<u8>>,
    received: BTreeMap<ObjectId, u64>,
    compensation: Compensation,
    flash_compensation: Compensation,
    iso: Iso,
    aperture: Aperture,
    shutter_speed: ShutterSpeed,
    presets: BTreeMap<String, ShootingPreset>,
    white_balance: WhiteBalance,
    white_balance_fine_tune: WhiteBalanceFineTune,
    focus_mode: FocusMode,
    focus_point: FocusPoint,
    self_timer: SelfTimer,
    interval: IntervalTimer,
    interval_frames: u32,
    frame_cap: FrameCap,
    recording: Recording,
    elapsed_seconds: u64,
    live: Option<LiveFrame>,
}

impl Objects {
    pub fn open(paired: &Paired) -> Self {
        Self {
            camera: paired.id().clone(),
            next: 1,
            shots: BTreeMap::new(),
            received: BTreeMap::new(),
            compensation: Compensation(0),
            flash_compensation: Compensation(0),
            iso: Iso::Auto,
            aperture: Aperture::Auto,
            shutter_speed: ShutterSpeed::Auto,
            presets: BTreeMap::new(),
            white_balance: WhiteBalance::Auto,
            white_balance_fine_tune: WhiteBalanceFineTune { amber: 0, green: 0 },
            focus_mode: FocusMode::AfS,
            focus_point: FocusPoint { x: 500, y: 500 },
            self_timer: SelfTimer::Off,
            interval: IntervalTimer::Off,
            interval_frames: 0,
            frame_cap: FrameCap::None,
            recording: Recording::Stopped,
            elapsed_seconds: 0,
            live: None,
        }
    }

    pub fn compensation(&self) -> f64 {
        self.compensation.stops()
    }

    pub fn set_compensation(&mut self, stops: f64) -> Result<(), CompensationError> {
        self.compensation = Compensation::new(stops)?;
        Ok(())
    }

    pub fn flash_compensation(&self) -> f64 {
        self.flash_compensation.stops()
    }

    pub fn set_flash_compensation(&mut self, stops: f64) -> Result<(), CompensationError> {
        self.flash_compensation = Compensation::new(stops)?;
        Ok(())
    }

    pub fn iso(&self) -> Iso {
        self.iso
    }

    pub fn set_iso(&mut self, iso: Iso) -> Result<(), IsoError> {
        self.iso = match iso {
            Iso::Auto | Iso::Stop(100 | 200 | 400 | 800 | 1600 | 3200) => iso,
            Iso::Stop(_) => return Err(IsoError::Unsupported),
        };
        Ok(())
    }

    pub fn aperture(&self) -> Aperture {
        self.aperture
    }

    pub fn set_aperture(&mut self, aperture: Aperture) -> Result<(), ApertureError> {
        self.aperture = match aperture {
            Aperture::Auto | Aperture::Stop(14 | 20 | 28 | 40 | 56 | 80 | 110 | 160) => aperture,
            Aperture::Stop(_) => return Err(ApertureError::Unsupported),
        };
        Ok(())
    }

    pub fn shutter_speed(&self) -> ShutterSpeed {
        self.shutter_speed
    }

    pub fn set_shutter_speed(&mut self, speed: ShutterSpeed) -> Result<(), ShutterSpeedError> {
        self.shutter_speed = match speed {
            ShutterSpeed::Auto | ShutterSpeed::Reciprocal(30 | 60 | 125 | 250 | 500 | 1000) => {
                speed
            }
            ShutterSpeed::Reciprocal(_) => return Err(ShutterSpeedError::Unsupported),
        };
        Ok(())
    }

    pub fn save_preset(&mut self, name: &str) -> Result<(), ShootingPresetError> {
        if name.is_empty() {
            return Err(ShootingPresetError::EmptyName);
        }
        self.presets.insert(
            name.to_owned(),
            ShootingPreset {
                iso: self.iso,
                shutter_speed: self.shutter_speed,
                aperture: self.aperture,
                white_balance: self.white_balance,
                white_balance_fine_tune: self.white_balance_fine_tune,
                focus_mode: self.focus_mode,
                focus_point: self.focus_point,
                self_timer: self.self_timer,
                interval: self.interval(),
                frame_cap: self.frame_cap,
                compensation: self.compensation,
                flash_compensation: self.flash_compensation,
            },
        );
        Ok(())
    }

    pub fn recall_preset(&mut self, name: &str) -> Result<(), ShootingPresetError> {
        if name.is_empty() {
            return Err(ShootingPresetError::EmptyName);
        }
        match self.presets.get(name).copied() {
            Some(preset) => {
                self.iso = preset.iso;
                self.shutter_speed = preset.shutter_speed;
                self.aperture = preset.aperture;
                self.white_balance = preset.white_balance;
                self.white_balance_fine_tune = preset.white_balance_fine_tune;
                self.focus_mode = preset.focus_mode;
                self.focus_point = preset.focus_point;
                self.self_timer = preset.self_timer;
                self.compensation = preset.compensation;
                self.flash_compensation = preset.flash_compensation;
                self.interval = match (preset.interval, self.interval) {
                    (Interval::Off, _) => IntervalTimer::Off,
                    (Interval::Seconds(seconds), IntervalTimer::Running(_)) => {
                        IntervalTimer::Running(seconds)
                    }
                    (Interval::Seconds(seconds), IntervalTimer::Off | IntervalTimer::Idle(_)) => {
                        IntervalTimer::Idle(seconds)
                    }
                };
                self.frame_cap = preset.frame_cap;
                self.stop_interval_if_frame_cap_met();
                Ok(())
            }
            None => Err(ShootingPresetError::Missing),
        }
    }

    pub fn white_balance(&self) -> WhiteBalance {
        self.white_balance
    }

    pub fn set_white_balance(
        &mut self,
        white_balance: WhiteBalance,
    ) -> Result<(), WhiteBalanceError> {
        self.white_balance = match white_balance {
            WhiteBalance::Auto
            | WhiteBalance::Daylight
            | WhiteBalance::Cloudy
            | WhiteBalance::Tungsten
            | WhiteBalance::Fluorescent
            | WhiteBalance::Custom(2500..=10000) => white_balance,
            WhiteBalance::Custom(_) => return Err(WhiteBalanceError::OutOfRange),
        };
        Ok(())
    }

    pub fn white_balance_fine_tune(&self) -> WhiteBalanceFineTune {
        self.white_balance_fine_tune
    }

    pub fn set_white_balance_fine_tune(
        &mut self,
        amber: i8,
        green: i8,
    ) -> Result<(), WhiteBalanceFineTuneError> {
        if !WhiteBalanceFineTune::in_range(amber) || !WhiteBalanceFineTune::in_range(green) {
            return Err(WhiteBalanceFineTuneError::OutOfRange);
        }
        self.white_balance_fine_tune = WhiteBalanceFineTune { amber, green };
        Ok(())
    }

    pub fn focus_mode(&self) -> FocusMode {
        self.focus_mode
    }

    pub fn set_focus_mode(&mut self, mode: &str) -> Result<(), FocusModeError> {
        self.focus_mode = match mode {
            "AF-S" => FocusMode::AfS,
            "AF-C" => FocusMode::AfC,
            "MF" => FocusMode::Mf,
            _ => return Err(FocusModeError::Unknown),
        };
        Ok(())
    }

    pub fn focus_point(&self) -> FocusPoint {
        self.focus_point
    }

    pub fn set_focus_point(&mut self, x: u16, y: u16) -> Result<(), FocusPointError> {
        if !FocusPoint::in_range(x) || !FocusPoint::in_range(y) {
            return Err(FocusPointError::OutOfRange);
        }
        self.focus_point = FocusPoint { x, y };
        Ok(())
    }

    pub fn self_timer(&self) -> SelfTimer {
        self.self_timer
    }

    pub fn shutter_delay_ms(&self) -> u64 {
        self.self_timer.delay_ms()
    }

    pub fn set_self_timer(&mut self, timer: SelfTimer) -> Result<(), SelfTimerError> {
        self.self_timer = match timer {
            SelfTimer::Off | SelfTimer::Seconds(2 | 5 | 10) => timer,
            SelfTimer::Seconds(_) => return Err(SelfTimerError::Unsupported),
        };
        Ok(())
    }

    pub fn set_live(&mut self, frame: LiveFrame) {
        self.live = Some(frame);
    }

    pub fn live(&self) -> Option<&LiveFrame> {
        self.live.as_ref()
    }

    pub fn interval(&self) -> Interval {
        match self.interval {
            IntervalTimer::Off => Interval::Off,
            IntervalTimer::Idle(seconds) | IntervalTimer::Running(seconds) => {
                Interval::Seconds(seconds)
            }
        }
    }

    pub fn set_interval(&mut self, interval: Interval) -> Result<(), IntervalError> {
        self.interval = match (interval, self.interval) {
            (Interval::Off, _) => IntervalTimer::Off,
            (Interval::Seconds(seconds @ 1..=86400), IntervalTimer::Running(_)) => {
                IntervalTimer::Running(seconds)
            }
            (Interval::Seconds(seconds @ 1..=86400), _) => IntervalTimer::Idle(seconds),
            (Interval::Seconds(_), _) => return Err(IntervalError::OutOfRange),
        };
        Ok(())
    }

    pub fn interval_run(&self) -> IntervalRun {
        match self.interval {
            IntervalTimer::Off | IntervalTimer::Idle(_) => IntervalRun::Idle,
            IntervalTimer::Running(_) => IntervalRun::Running,
        }
    }

    pub fn start_interval(&mut self) -> Result<(), IntervalRunError> {
        match self.interval {
            IntervalTimer::Off => Err(IntervalRunError::IntervalOff),
            IntervalTimer::Idle(seconds) => {
                self.interval = IntervalTimer::Running(seconds);
                self.interval_frames = 0;
                Ok(())
            }
            IntervalTimer::Running(_) => Err(IntervalRunError::AlreadyRunning),
        }
    }

    pub fn stop_interval(&mut self) -> Result<(), IntervalRunError> {
        match self.interval {
            IntervalTimer::Running(seconds) => {
                self.interval = IntervalTimer::Idle(seconds);
                Ok(())
            }
            IntervalTimer::Off | IntervalTimer::Idle(_) => Err(IntervalRunError::AlreadyIdle),
        }
    }

    pub fn interval_frames(&self) -> u32 {
        self.interval_frames
    }

    pub fn count_interval_frame(&mut self) -> Result<(), IntervalRunError> {
        match self.interval {
            IntervalTimer::Off => Err(IntervalRunError::IntervalOff),
            IntervalTimer::Idle(_) => Err(IntervalRunError::AlreadyIdle),
            IntervalTimer::Running(seconds) => {
                self.interval_frames += 1;
                if let FrameCap::Frames(cap) = self.frame_cap {
                    if self.interval_frames >= cap {
                        self.interval = IntervalTimer::Idle(seconds);
                    }
                }
                Ok(())
            }
        }
    }

    pub fn frame_cap(&self) -> FrameCap {
        self.frame_cap
    }

    pub fn set_frame_cap(&mut self, cap: FrameCap) -> Result<(), FrameCapError> {
        self.frame_cap = match cap {
            FrameCap::None | FrameCap::Frames(1..=10000) => cap,
            FrameCap::Frames(_) => return Err(FrameCapError::OutOfRange),
        };
        self.stop_interval_if_frame_cap_met();
        Ok(())
    }

    fn stop_interval_if_frame_cap_met(&mut self) {
        if let IntervalTimer::Running(seconds) = self.interval {
            if let FrameCap::Frames(frames) = self.frame_cap {
                if self.interval_frames >= frames {
                    self.interval = IntervalTimer::Idle(seconds);
                }
            }
        }
    }

    pub fn recording(&self) -> Recording {
        self.recording
    }

    pub fn elapsed_seconds(&self) -> u64 {
        self.elapsed_seconds
    }

    pub fn set_elapsed_seconds(&mut self, seconds: u64) -> Result<(), RecordingError> {
        match self.recording {
            Recording::Recording => {
                self.elapsed_seconds = seconds;
                Ok(())
            }
            Recording::Stopped => Err(RecordingError::NotRecording),
        }
    }

    pub fn start_recording(&mut self) -> Result<(), RecordingError> {
        match self.recording {
            Recording::Stopped => {
                self.recording = Recording::Recording;
                self.elapsed_seconds = 0;
                Ok(())
            }
            Recording::Recording => Err(RecordingError::AlreadyRecording),
        }
    }

    pub fn stop_recording(&mut self) -> Result<(), RecordingError> {
        match self.recording {
            Recording::Recording => {
                self.recording = Recording::Stopped;
                Ok(())
            }
            Recording::Stopped => Err(RecordingError::AlreadyStopped),
        }
    }

    pub fn shutter(&mut self, session: &PtpSession) -> Result<Shot, CaptureError> {
        if !session.is_up() {
            return Err(CaptureError::Link(LinkFailure::Timeout));
        }
        let id = ObjectId(self.next);
        self.next += 1;
        let body = self.image(id);
        self.shots.insert(id, body.clone());
        Ok(Shot {
            camera: self.camera.clone(),
            id,
            body,
        })
    }

    pub fn burst(&mut self, session: &PtpSession) -> Result<[Shot; 3], CaptureError> {
        Ok([
            self.shutter(session)?,
            self.shutter(session)?,
            self.shutter(session)?,
        ])
    }

    pub fn download(
        &self,
        id: ObjectId,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<u8>, CaptureError> {
        let Some(body) = self.shots.get(&id) else {
            return Err(CaptureError::UnknownObject);
        };
        let start = offset.min(body.len());
        let end = start.saturating_add(limit).min(body.len());
        Ok(body[start..end].to_vec())
    }

    pub fn note_received(&mut self, id: ObjectId, n: u64) {
        let Some(total) = self.shots.get(&id).map(|body| body.len() as u64) else {
            return;
        };
        let received = self.received.entry(id).or_insert(0);
        *received = received.saturating_add(n).min(total);
    }

    pub fn download_progress(&self, id: ObjectId) -> Option<DownloadProgress> {
        let total = self.shots.get(&id)?.len() as u64;
        let received = self.received.get(&id).copied().unwrap_or(0);
        Some(DownloadProgress { received, total })
    }

    pub fn next_read(
        &self,
        id: ObjectId,
        finished: &[FinishedChunk],
    ) -> Result<Option<ReadRange>, CaptureError> {
        let Some(body) = self.shots.get(&id) else {
            return Err(CaptureError::UnknownObject);
        };
        let mut offset = 0;
        let mut index = 0;
        while offset < body.len() {
            let limit = DOWNLOAD_CHUNK_LEN.min(body.len() - offset);
            let digest = sha256_hex(&body[offset..offset + limit]);
            let matched = finished.iter().any(|chunk| {
                chunk.index == index && chunk.len == limit && chunk.sha256 == digest
            });
            if !matched {
                return Ok(Some(ReadRange { offset, limit }));
            }
            offset += limit;
            index += 1;
        }
        Ok(None)
    }

    fn image(&self, id: ObjectId) -> Vec<u8> {
        let mut body = self.camera.as_str().as_bytes().to_vec();
        body.extend_from_slice(&id.0.to_le_bytes());
        body
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use nx_contract::{NetworkConfig, PASSPHRASE_OCTETS, SSID_OCTETS};
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::discovery::CameraId;
    use crate::failure::Radio;
    use crate::pairing::Pairing;

    const MIB: usize = 1024 * 1024;

    fn hex_sha256(bytes: &[u8]) -> String {
        let mut text = String::with_capacity(64);
        for byte in Sha256::digest(bytes) {
            let _ = write!(text, "{byte:02x}");
        }
        text
    }

    fn objects_holding(body: Vec<u8>) -> (Objects, ObjectId) {
        let network = NetworkConfig {
            ssid: [1; SSID_OCTETS],
            passphrase: [2; PASSPHRASE_OCTETS],
            mode: 1,
        };
        let mut pairing = Pairing::start(CameraId::new("cam").expect("id"));
        pairing.auth(&Radio::ready()).expect("auth");
        pairing
            .network(&network, &network.passphrase)
            .expect("network");
        let paired = pairing.confirm().expect("confirm");
        let mut objects = Objects::open(&paired);
        let id = ObjectId(objects.next);
        objects.next += 1;
        objects.shots.insert(id, body);
        (objects, id)
    }

    #[test]
    fn next_read_skips_a_finished_mib_chunk_and_keeps_a_bad_hash() {
        for len in [MIB, MIB + 1] {
            let mut body = vec![0u8; len];
            for (i, byte) in body.iter_mut().enumerate() {
                *byte = (i % 251) as u8;
            }
            let first_hash = hex_sha256(&body[..MIB]);
            let last = body[len - 1];
            let (objects, id) = objects_holding(body);

            assert_eq!(
                objects.next_read(ObjectId::from_raw(0), &[]),
                Err(CaptureError::UnknownObject)
            );

            let first = objects.next_read(id, &[]).expect("plan").expect("chunk");
            assert_eq!(first.offset, 0);
            assert_eq!(first.limit, MIB);
            let copied = objects
                .download(id, first.offset, first.limit)
                .expect("copy");
            assert_eq!(hex_sha256(&copied), first_hash);

            let done = [FinishedChunk {
                index: 0,
                len: MIB,
                sha256: first_hash.clone(),
            }];
            let next = objects.next_read(id, &done).expect("resume");
            if len == MIB {
                assert_eq!(next, None);
            } else {
                let next = next.expect("tail");
                assert_eq!(next.offset, MIB);
                assert_eq!(next.limit, 1);
                let tail = objects.download(id, next.offset, next.limit).expect("tail");
                assert_eq!(tail.as_slice(), &[last]);
            }

            let mut bad_hash = first_hash;
            let flipped = if bad_hash.as_bytes()[0] == b'0' {
                "1"
            } else {
                "0"
            };
            bad_hash.replace_range(0..1, flipped);
            let bad = [FinishedChunk {
                index: 0,
                len: MIB,
                sha256: bad_hash,
            }];
            let again = objects.next_read(id, &bad).expect("plan").expect("refetch");
            assert_eq!(again.offset, 0);
            assert_eq!(again.limit, MIB);
        }
    }

    #[test]
    fn shutter_delay_ms_follows_the_stored_self_timer() {
        let cases = [
            (SelfTimer::Off, 0),
            (SelfTimer::Seconds(2), 2000),
            (SelfTimer::Seconds(5), 5000),
            (SelfTimer::Seconds(10), 10000),
        ];
        let (mut objects, _) = objects_holding(Vec::new());
        for (timer, delay) in cases {
            assert_eq!(timer.delay_ms(), delay);
            objects.set_self_timer(timer).expect("supported");
            assert_eq!(objects.shutter_delay_ms(), delay);
        }
        assert_eq!(
            objects.set_self_timer(SelfTimer::Seconds(3)),
            Err(SelfTimerError::Unsupported)
        );
        assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
        assert_eq!(objects.shutter_delay_ms(), 10000);
        assert_eq!(SelfTimer::Seconds(3).delay_ms(), 0);
    }

    #[test]
    fn live_replaces_the_stored_frame() {
        let rejected = [
            (0, 0, vec![], LiveFrameError::Empty),
            (0, 1, vec![], LiveFrameError::Empty),
            (1, 0, vec![], LiveFrameError::Empty),
            (1, 1, vec![0, 0], LiveFrameError::Length),
            (1, 1, vec![0, 0, 0, 0], LiveFrameError::Length),
        ];
        for (width, height, rgb, err) in rejected {
            assert_eq!(LiveFrame::new(width, height, rgb), Err(err));
        }

        let (mut objects, _) = objects_holding(Vec::new());
        assert_eq!(objects.live(), None);
        objects.set_live(LiveFrame::new(1, 1, vec![9, 8, 7]).expect("frame"));
        objects.set_live(LiveFrame::new(1, 1, vec![4, 5, 6]).expect("frame"));
        let frame = objects.live().expect("latest");
        assert_eq!((frame.width, frame.height), (1, 1));
        assert_eq!(frame.rgb.as_slice(), &[4, 5, 6]);
    }

    #[test]
    fn download_progress_caps_received_at_the_object_length() {
        let (mut objects, id) = objects_holding(vec![0; 3]);
        assert_eq!(objects.download_progress(ObjectId::from_raw(0)), None);

        let start = objects.download_progress(id).expect("object");
        assert_eq!(start.received, 0);
        assert_eq!(start.total, 3);

        objects.note_received(id, 2);
        let partial = objects.download_progress(id).expect("partial");
        assert_eq!(partial.received, 2);
        assert_eq!(partial.total, 3);

        objects.note_received(id, 5);
        let done = objects.download_progress(id).expect("capped");
        assert_eq!(done.received, 3);
        assert_eq!(done.total, 3);
    }
}

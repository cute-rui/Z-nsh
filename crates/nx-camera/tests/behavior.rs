use std::collections::HashSet;

use nx_camera::{
    handoff, put_meta, Advertisement, Aperture, ApertureError, CameraId, CaptureError,
    CompensationError, Discovery, FocusMode, FocusModeError, FocusPoint, FocusPointError, FrameCap,
    FrameCapError, Interval, IntervalError, IntervalRun, IntervalRunError, Iso, IsoError,
    LinkFailure, LinkMode, ObjectId, Objects, PairError, Paired, Pairing, PairingStore, PtpSession,
    Radio, Recording, RecordingError, SelfTimer, SelfTimerError, SessionConfig, ShootingPresetError,
    ShutterSpeed, ShutterSpeedError, WhiteBalance, WhiteBalanceError, WhiteBalanceFineTune,
    WhiteBalanceFineTuneError, RECONNECT_LIMIT,
};
use nx_contract::{
    ConfigCharacteristic, NetworkConfig, Retry, UploadErrorCode, BLE_CONFIG_BASE, BLE_DEVICE_INFO,
    DEFAULT_PTP_PORT, PASSPHRASE_OCTETS, SSID_OCTETS,
};
use nx_core::{AttemptAction, UploadQueue};

fn id(raw: &str) -> CameraId {
    CameraId::new(raw).expect("camera id")
}

fn config(ssid: u8, pass: u8, mode: u8) -> NetworkConfig {
    NetworkConfig {
        ssid: [ssid; SSID_OCTETS],
        passphrase: [pass; PASSPHRASE_OCTETS],
        mode,
    }
}

fn sight(name: &str, model: &str, firmware: &str, service: u16) -> Advertisement {
    Advertisement {
        id: id(name),
        model: model.to_owned(),
        firmware: firmware.to_owned(),
        service,
    }
}

fn finish_pairing(name: &str, network: &NetworkConfig) -> Paired {
    let mut pairing = Pairing::start(id(name));
    pairing.auth(&Radio::ready()).expect("auth");
    pairing
        .network(network, &network.passphrase)
        .expect("network");
    pairing.confirm().expect("confirm")
}

#[test]
fn discover_collapses_two_advertisements_of_one_camera() {
    let mut discovery = Discovery::default();
    let ads = [
        sight("cam-1", "Z 9", "1.00", BLE_CONFIG_BASE),
        sight("cam-1", "Z 9", "1.01", BLE_CONFIG_BASE),
        sight("cam-2", "Z 8", "3.00", BLE_CONFIG_BASE),
        sight("cam-3", "Z 7", "1.00", BLE_DEVICE_INFO),
    ];
    discovery.scan(&Radio::ready(), &ads).expect("scan");
    assert_eq!(discovery.len(), 2);
    let first = discovery.get(&id("cam-1")).expect("cam-1");
    assert_eq!(first.model, "Z 9");
    assert_eq!(first.firmware, "1.01");
    assert!(discovery.get(&id("cam-2")).is_some());
    assert!(discovery.get(&id("cam-3")).is_none());
}

#[test]
fn empty_camera_id_is_rejected() {
    assert!(CameraId::new("").is_none());
    assert_eq!(CameraId::new("cam-1").expect("id").as_str(), "cam-1");
}

#[test]
fn pairing_walks_auth_network_and_confirm() {
    let secret = config(8, 3, 1);
    let mut pairing = Pairing::start(id("cam"));
    assert_eq!(pairing.characteristic(), Some(ConfigCharacteristic::Auth));
    pairing.auth(&Radio::ready()).expect("auth");
    pairing.auth(&Radio::ready()).expect("auth again");
    assert_eq!(
        pairing.characteristic(),
        Some(ConfigCharacteristic::Network)
    );
    pairing
        .network(&secret, &secret.passphrase)
        .expect("network");
    assert_eq!(
        pairing.characteristic(),
        Some(ConfigCharacteristic::Confirm)
    );
    let paired = pairing.confirm().expect("confirm");
    let again = pairing.confirm().expect("confirm again");
    assert_eq!(pairing.characteristic(), None);
    assert_eq!(paired.id().as_str(), "cam");
    assert_eq!(paired.network().ssid, secret.ssid);
    assert_eq!(paired.network().passphrase, secret.passphrase);
    assert_eq!(again.network().passphrase, secret.passphrase);
    assert_eq!(paired.network().mode, 1);
}

#[test]
fn a_bad_passphrase_fails_and_a_later_attempt_succeeds() {
    let good = config(1, 2, 1);
    let bad = config(1, 9, 1);
    let mut pairing = Pairing::start(id("cam"));
    pairing.auth(&Radio::ready()).expect("auth");
    assert_eq!(
        pairing.network(&bad, &good.passphrase),
        Err(PairError::Link(LinkFailure::BadPassword))
    );
    assert_eq!(
        pairing.characteristic(),
        Some(ConfigCharacteristic::Network)
    );
    pairing.network(&good, &good.passphrase).expect("retry");
    let paired = pairing.confirm().expect("confirm");
    assert_eq!(paired.network().passphrase, good.passphrase);
    assert_eq!(paired.network().ssid, good.ssid);
    assert_eq!(paired.network().mode, good.mode);
}

#[test]
fn six_link_failures_are_distinct() {
    let mut seen = HashSet::new();

    let mut discovery = Discovery::default();
    let advertised = [sight("cam", "Z 9", "1.00", BLE_CONFIG_BASE)];
    let bluetooth_off = Radio {
        bluetooth_on: false,
        ..Radio::ready()
    };
    let failure = discovery
        .scan(&bluetooth_off, &advertised)
        .expect_err("bluetooth");
    assert_eq!(failure, LinkFailure::BluetoothOff);
    assert!(discovery.is_empty());
    seen.insert(failure);

    let mut discovery = Discovery::default();
    let location_off = Radio {
        location_on: false,
        ..Radio::ready()
    };
    let failure = discovery
        .scan(&location_off, &advertised)
        .expect_err("location");
    assert_eq!(failure, LinkFailure::LocationOff);
    assert!(discovery.is_empty());
    seen.insert(failure);

    let wifi_denied = Radio {
        wifi_permitted: false,
        ..Radio::ready()
    };
    let failure = PtpSession::open(SessionConfig::default(), &wifi_denied).expect_err("wifi");
    assert_eq!(failure, LinkFailure::WifiDenied);
    seen.insert(failure);

    let mut pairing = Pairing::start(id("busy"));
    let busy = Radio {
        camera_busy: true,
        ..Radio::ready()
    };
    let failure = pairing.auth(&busy).expect_err("busy");
    assert_eq!(failure, PairError::Link(LinkFailure::CameraBusy));
    assert_eq!(pairing.characteristic(), Some(ConfigCharacteristic::Auth));
    seen.insert(LinkFailure::CameraBusy);

    let mut pairing = Pairing::start(id("password"));
    pairing.auth(&Radio::ready()).expect("auth");
    let failure = pairing
        .network(&config(1, 9, 1), &config(1, 2, 1).passphrase)
        .expect_err("password");
    assert_eq!(failure, PairError::Link(LinkFailure::BadPassword));
    seen.insert(LinkFailure::BadPassword);

    let mut pairing = Pairing::start(id("timeout"));
    let timed_out = Radio {
        timed_out: true,
        ..Radio::ready()
    };
    let failure = pairing.auth(&timed_out).expect_err("timeout");
    assert_eq!(failure, PairError::Link(LinkFailure::Timeout));
    assert_eq!(pairing.characteristic(), Some(ConfigCharacteristic::Auth));
    seen.insert(LinkFailure::Timeout);

    assert_eq!(seen.len(), 6);
}

#[test]
fn session_port_comes_from_config() {
    let session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("default");
    assert_eq!(session.port(), DEFAULT_PTP_PORT);
    assert_eq!(session.port(), 15740);
    let session = PtpSession::open(SessionConfig { port: 4400 }, &Radio::ready()).expect("custom");
    assert_eq!(session.port(), 4400);
}

#[test]
fn tcp_port_is_in_use_only_on_wifi_ptp() {
    let mut session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    assert_eq!(session.port(), 15740);
    assert_eq!(session.port_in_use(), Some(15740));
    for mode in [LinkMode::UsbPtp, LinkMode::Ble, LinkMode::Btc] {
        session.set_mode(mode);
        assert_eq!(session.port_in_use(), None);
        assert_eq!(session.port(), 15740);
    }
    session.set_mode(LinkMode::WifiPtp);
    assert_eq!(session.port_in_use(), Some(15740));
}

#[test]
fn reconnect_stops_at_five_after_the_link_drops() {
    assert_eq!(RECONNECT_LIMIT, 5);
    let mut session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    assert!(session.is_up());
    session.reconnect().expect("still up");
    assert_eq!(session.attempts(), 0);
    session.heartbeat(9999).expect("inside the timeout");
    assert!(session.is_up());
    session.drop_link();
    assert!(!session.is_up());
    assert_eq!(session.attempts(), 0);
    for expected in 1..=5 {
        session.reconnect().expect("restore");
        assert_eq!(session.attempts(), expected);
        assert!(session.is_up());
        if expected == 1 {
            assert_eq!(session.backoff_ms(), 1000);
        }
        if expected == 5 {
            assert_eq!(session.backoff_ms(), 16000);
        }
    }
    assert_eq!(session.reconnect(), Err(LinkFailure::Timeout));
    assert_eq!(session.attempts(), 5);
    assert!(!session.is_up());
    session.drop_link();
    assert_eq!(session.attempts(), 0);
    session.reconnect().expect("new outage");
    assert!(session.is_up());
    let attempts = session.attempts();
    session.close();
    assert!(!session.is_up());
    assert_eq!(session.reconnect(), Err(LinkFailure::Timeout));
    assert_eq!(session.attempts(), attempts);
    let mut session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("reopen");
    assert_eq!(session.heartbeat(10000), Err(LinkFailure::Timeout));
    assert!(!session.is_up());
    assert_eq!(session.attempts(), 0);
}

#[test]
fn usb_ptp_mode_survives_a_dropped_link() {
    let mut session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    assert!(session.is_up());
    assert_eq!(session.mode(), LinkMode::WifiPtp);
    session.set_mode(LinkMode::UsbPtp);
    assert!(session.is_up());
    assert_eq!(session.mode(), LinkMode::UsbPtp);
    session.drop_link();
    assert!(!session.is_up());
    assert_eq!(session.mode(), LinkMode::UsbPtp);
}

#[test]
fn deleting_a_pairing_removes_the_passphrase() {
    let keep = config(4, 5, 1);
    let dropped = config(6, 7, 2);
    let mut store = PairingStore::default();
    store.save(&finish_pairing("keep", &keep));
    store.save(&finish_pairing("drop", &dropped));
    assert!(store
        .records()
        .any(|(_, network)| network.passphrase == dropped.passphrase));
    store.delete(&id("drop"));
    store.delete(&id("drop"));
    assert!(store.get(&id("drop")).is_none());
    let left: Vec<_> = store
        .records()
        .map(|(_, network)| network.passphrase)
        .collect();
    assert!(!left.contains(&dropped.passphrase));
    assert!(left.contains(&keep.passphrase));
    assert!(store.get(&id("keep")).is_some());
}

#[test]
fn shutter_after_pairing_returns_a_body_and_a_new_id() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    let session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    let first = objects.shutter(&session).expect("shutter");
    assert!(!first.body().is_empty());
    let second = objects.shutter(&session).expect("second");
    assert_ne!(first.id(), second.id());
    let got = objects
        .download(first.id(), 0, usize::MAX)
        .expect("download");
    assert_eq!(got, first.body());
    let got = objects
        .download(second.id(), 0, usize::MAX)
        .expect("second download");
    assert_eq!(got, second.body());
}

#[test]
fn exposure_compensation_after_pairing_stores_third_stops() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    let third = 1.0 / 3.0;
    for stops in [0.0, third, 5.0, -5.0] {
        objects.set_compensation(stops).expect("set");
        assert_eq!(objects.compensation(), stops);
    }
    assert_eq!(
        objects.set_compensation(5.5),
        Err(CompensationError::OutOfRange)
    );
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(
        objects.set_compensation(0.5),
        Err(CompensationError::NotThird)
    );
    assert_eq!(objects.compensation(), -5.0);
    for step in -15..=15 {
        let stops = f64::from(step) / 3.0;
        objects.set_compensation(stops).expect("third stop");
        assert_eq!(objects.compensation(), stops);
    }
}

#[test]
fn flash_compensation_after_pairing_stores_third_stops_apart_from_exposure() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.flash_compensation(), 0.0);
    assert_eq!(objects.compensation(), 0.0);

    objects.set_flash_compensation(5.0).expect("set");
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), 0.0);

    assert_eq!(
        objects.set_flash_compensation(5.5),
        Err(CompensationError::OutOfRange)
    );
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(
        objects.set_flash_compensation(0.5),
        Err(CompensationError::NotThird)
    );
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), 0.0);

    for step in -15..=15 {
        let stops = f64::from(step) / 3.0;
        objects.set_flash_compensation(stops).expect("third stop");
        assert_eq!(objects.flash_compensation(), stops);
        assert_eq!(objects.compensation(), 0.0);
    }

    objects.set_compensation(-5.0).expect("exposure");
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.flash_compensation(), 5.0);

    objects.set_flash_compensation(1.0).expect("flash");
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), -5.0);
}

#[test]
fn iso_after_pairing_stores_auto_or_a_stop() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.iso(), Iso::Auto);
    objects.set_iso(Iso::Stop(100)).expect("100");
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.set_iso(Iso::Stop(150)), Err(IsoError::Unsupported));
    assert_eq!(objects.iso(), Iso::Stop(100));
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    assert_eq!(objects.iso(), Iso::Stop(3200));
    objects.set_iso(Iso::Auto).expect("auto");
    assert_eq!(objects.iso(), Iso::Auto);
    for stop in [200, 400, 800, 1600] {
        objects.set_iso(Iso::Stop(stop)).expect("stop");
        assert_eq!(objects.iso(), Iso::Stop(stop));
    }
}

#[test]
fn aperture_after_pairing_stores_auto_or_a_stop() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.aperture(), Aperture::Auto);
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    assert_eq!(objects.aperture(), f_stop(2.8));
    objects.set_aperture(f_stop(16.0)).expect("16");
    assert_eq!(objects.aperture(), f_stop(16.0));
    assert_eq!(
        objects.set_aperture(f_stop(3.5)),
        Err(ApertureError::Unsupported)
    );
    assert_eq!(objects.aperture(), f_stop(16.0));
    objects.set_aperture(Aperture::Auto).expect("auto");
    assert_eq!(objects.aperture(), Aperture::Auto);
    for f_number in [1.4, 2.0, 4.0, 5.6, 8.0, 11.0] {
        objects.set_aperture(f_stop(f_number)).expect("stop");
        assert_eq!(objects.aperture(), f_stop(f_number));
    }
}

fn f_stop(f_number: f64) -> Aperture {
    let scaled = f_number * 10.0;
    let tenths = scaled.round();
    assert_eq!(scaled, tenths);
    Aperture::Stop(tenths as u16)
}

#[test]
fn shutter_speed_after_pairing_stores_auto_or_a_reciprocal() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Auto);
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    assert_eq!(
        objects.set_shutter_speed(ShutterSpeed::Reciprocal(40)),
        Err(ShutterSpeedError::Unsupported)
    );
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    objects.set_shutter_speed(ShutterSpeed::Auto).expect("auto");
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Auto);
    for denominator in [30, 60, 250, 500] {
        objects
            .set_shutter_speed(ShutterSpeed::Reciprocal(denominator))
            .expect("reciprocal");
        assert_eq!(
            objects.shutter_speed(),
            ShutterSpeed::Reciprocal(denominator)
        );
    }
}

#[test]
fn white_balance_after_pairing_stores_auto_a_preset_or_kelvin() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.white_balance(), WhiteBalance::Auto);
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    objects
        .set_white_balance(WhiteBalance::Custom(5200))
        .expect("5200");
    assert_eq!(objects.white_balance(), WhiteBalance::Custom(5200));
    assert_eq!(
        objects.set_white_balance(WhiteBalance::Custom(2000)),
        Err(WhiteBalanceError::OutOfRange)
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Custom(5200));
    objects
        .set_white_balance(WhiteBalance::Custom(10000))
        .expect("10000");
    assert_eq!(objects.white_balance(), WhiteBalance::Custom(10000));
    assert_eq!(
        objects.set_white_balance(WhiteBalance::Custom(10001)),
        Err(WhiteBalanceError::OutOfRange)
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Custom(10000));
    objects
        .set_white_balance(WhiteBalance::Custom(2500))
        .expect("2500");
    assert_eq!(objects.white_balance(), WhiteBalance::Custom(2500));
    objects.set_white_balance(WhiteBalance::Auto).expect("auto");
    assert_eq!(objects.white_balance(), WhiteBalance::Auto);
    for preset in [
        WhiteBalance::Cloudy,
        WhiteBalance::Tungsten,
        WhiteBalance::Fluorescent,
    ] {
        objects.set_white_balance(preset).expect("preset");
        assert_eq!(objects.white_balance(), preset);
    }
}

#[test]
fn white_balance_fine_tune_after_pairing_stores_amber_and_green() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Auto);
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(
        objects.set_white_balance_fine_tune(7, 4),
        Err(WhiteBalanceFineTuneError::OutOfRange)
    );
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Auto);
}

#[test]
fn focus_mode_after_pairing_stores_a_known_label() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    objects.set_focus_mode("AF-C").expect("AF-C");
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    for label in ["af-c", "", "AF", "MF "] {
        assert_eq!(objects.set_focus_mode(label), Err(FocusModeError::Unknown));
        assert_eq!(objects.focus_mode(), FocusMode::AfC);
    }
    objects.set_focus_mode("MF").expect("MF");
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.set_focus_mode("mf"), Err(FocusModeError::Unknown));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    objects.set_focus_mode("AF-S").expect("AF-S");
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
}

#[test]
fn focus_point_after_pairing_stores_thousandths_and_keeps_af_s() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.focus_point(), FocusPoint { x: 500, y: 500 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    objects.set_focus_point(250, 750).expect("point");
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(
        objects.set_focus_point(1001, 0),
        Err(FocusPointError::OutOfRange)
    );
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
}

#[test]
fn recording_after_pairing_starts_stopped_and_keeps_the_focus_point() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.recording(), Recording::Stopped);
    assert_eq!(objects.focus_point(), FocusPoint { x: 500, y: 500 });
    objects.start_recording().expect("start");
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(
        objects.start_recording(),
        Err(RecordingError::AlreadyRecording)
    );
    assert_eq!(objects.recording(), Recording::Recording);
    objects.stop_recording().expect("stop");
    assert_eq!(objects.recording(), Recording::Stopped);
    assert_eq!(
        objects.stop_recording(),
        Err(RecordingError::AlreadyStopped)
    );
    assert_eq!(objects.recording(), Recording::Stopped);
    assert_eq!(objects.focus_point(), FocusPoint { x: 500, y: 500 });
}

#[test]
fn recording_stores_elapsed_seconds_the_caller_sets() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.focus_point(), FocusPoint { x: 500, y: 500 });
    objects.start_recording().expect("start");
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 0);
    objects.set_elapsed_seconds(12).expect("set");
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(
        objects.start_recording(),
        Err(RecordingError::AlreadyRecording)
    );
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    objects.stop_recording().expect("stop");
    assert_eq!(objects.recording(), Recording::Stopped);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(
        objects.set_elapsed_seconds(13),
        Err(RecordingError::NotRecording)
    );
    assert_eq!(objects.recording(), Recording::Stopped);
    assert_eq!(objects.elapsed_seconds(), 12);
    objects.start_recording().expect("later start");
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.focus_point(), FocusPoint { x: 500, y: 500 });
}

#[test]
fn interval_after_pairing_stores_a_day_and_leaves_elapsed_seconds() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.elapsed_seconds(), 0);
    objects
        .set_interval(Interval::Seconds(86400))
        .expect("86400");
    assert_eq!(objects.interval(), Interval::Seconds(86400));
    assert_eq!(
        objects.set_interval(Interval::Seconds(0)),
        Err(IntervalError::OutOfRange)
    );
    assert_eq!(objects.interval(), Interval::Seconds(86400));
    assert_eq!(
        objects.set_interval(Interval::Seconds(86401)),
        Err(IntervalError::OutOfRange)
    );
    assert_eq!(objects.interval(), Interval::Seconds(86400));
    assert_eq!(objects.elapsed_seconds(), 0);
}

#[test]
fn frame_cap_after_pairing_stores_a_count_and_leaves_the_interval_off() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.frame_cap(), FrameCap::None);
    assert_eq!(objects.interval(), Interval::Off);
    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.frame_cap(), FrameCap::None);
    for frames in 1..=10000 {
        objects
            .set_frame_cap(FrameCap::Frames(frames))
            .expect("in range");
        assert_eq!(objects.frame_cap(), FrameCap::Frames(frames));
    }
    objects.set_frame_cap(FrameCap::Frames(100)).expect("100");
    assert_eq!(objects.frame_cap(), FrameCap::Frames(100));
    assert_eq!(
        objects.set_frame_cap(FrameCap::Frames(0)),
        Err(FrameCapError::OutOfRange)
    );
    assert_eq!(objects.frame_cap(), FrameCap::Frames(100));
    assert_eq!(
        objects.set_frame_cap(FrameCap::Frames(10001)),
        Err(FrameCapError::OutOfRange)
    );
    assert_eq!(objects.frame_cap(), FrameCap::Frames(100));
    assert_eq!(objects.interval(), Interval::Off);
}

#[test]
fn shooting_preset_after_pairing_recalls_the_saved_exposure_and_leaves_the_interval_off() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("1/125");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    assert_eq!(objects.save_preset(""), Err(ShootingPresetError::EmptyName));
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    objects.save_preset("day").expect("day");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects.set_white_balance(WhiteBalance::Auto).expect("auto");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.recall_preset("day").expect("recall");
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(
        objects.recall_preset("missing"),
        Err(ShootingPresetError::Missing)
    );
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
}

#[test]
fn shooting_preset_after_pairing_recalls_the_saved_focus_mode() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    assert_eq!(objects.save_preset(""), Err(ShootingPresetError::EmptyName));
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    objects.save_preset("day").expect("day");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects.set_white_balance(WhiteBalance::Auto).expect("auto");
    objects.recall_preset("day").expect("recall");
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
}

#[test]
fn shooting_preset_after_pairing_recalls_the_saved_self_timer() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    assert_eq!(objects.save_preset(""), Err(ShootingPresetError::EmptyName));
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    objects.save_preset("day").expect("day");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_focus_mode("MF").expect("MF");
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    objects.recall_preset("day").expect("recall");
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
}

#[test]
fn shooting_preset_after_pairing_recalls_the_saved_exposure_compensation() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_compensation(5.0).expect("+5");
    assert_eq!(objects.save_preset(""), Err(ShootingPresetError::EmptyName));
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    objects.save_preset("day").expect("day");
    objects.set_compensation(0.0).expect("0");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    objects.recall_preset("day").expect("recall");
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
}

#[test]
fn shooting_preset_after_pairing_recalls_the_saved_flash_compensation() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    assert_eq!(objects.save_preset(""), Err(ShootingPresetError::EmptyName));
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    objects.save_preset("day").expect("day");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(0.0).expect("0");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.flash_compensation(), 0.0);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    objects.recall_preset("day").expect("recall");
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
}

#[test]
fn shooting_preset_after_pairing_recalls_the_saved_focus_point() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects.set_focus_point(250, 750).expect("point");
    assert_eq!(objects.save_preset(""), Err(ShootingPresetError::EmptyName));
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    objects.save_preset("day").expect("day");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(0.0).expect("0");
    objects.set_focus_point(500, 500).expect("point");
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.flash_compensation(), 0.0);
    assert_eq!(objects.focus_point(), FocusPoint { x: 500, y: 500 });
    objects.recall_preset("day").expect("recall");
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
}

#[test]
fn shooting_preset_after_pairing_recalls_the_saved_interval_and_leaves_the_run_idle() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_focus_point(250, 750).expect("point");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    assert_eq!(objects.save_preset(""), Err(ShootingPresetError::EmptyName));
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    objects.save_preset("day").expect("day");
    objects.set_interval(Interval::Off).expect("off");
    objects.set_focus_point(500, 500).expect("point");
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.focus_point(), FocusPoint { x: 500, y: 500 });
    objects.recall_preset("day").expect("recall");
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
}

#[test]
fn shooting_preset_after_pairing_recalls_the_saved_frame_cap_and_leaves_the_run_idle() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(24)).expect("24");
    assert_eq!(objects.save_preset(""), Err(ShootingPresetError::EmptyName));
    assert_eq!(objects.frame_cap(), FrameCap::Frames(24));
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    objects.save_preset("day").expect("day");
    objects.set_frame_cap(FrameCap::None).expect("none");
    objects.set_interval(Interval::Off).expect("off");
    assert_eq!(objects.frame_cap(), FrameCap::None);
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    objects.recall_preset("day").expect("recall");
    assert_eq!(objects.frame_cap(), FrameCap::Frames(24));
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
}

#[test]
fn shooting_preset_after_pairing_recalls_the_saved_frame_cap_and_leaves_recording_and_elapsed_seconds(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("start");
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 0);
    objects.set_elapsed_seconds(12).expect("set");
    objects.set_frame_cap(FrameCap::Frames(24)).expect("24");
    assert_eq!(objects.save_preset(""), Err(ShootingPresetError::EmptyName));
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(24));
    objects.save_preset("day").expect("day");
    objects.stop_recording().expect("stop");
    assert_eq!(objects.recording(), Recording::Stopped);
    assert_eq!(objects.elapsed_seconds(), 12);
    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.frame_cap(), FrameCap::None);
    objects.recall_preset("day").expect("recall");
    assert_eq!(objects.frame_cap(), FrameCap::Frames(24));
    assert_eq!(objects.recording(), Recording::Stopped);
    assert_eq!(objects.elapsed_seconds(), 12);
}

#[test]
fn interval_run_starts_after_an_interval_is_set_and_stops_back_to_idle() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.start_interval(), Err(IntervalRunError::IntervalOff));
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval(), Interval::Off);

    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(100)).expect("100");
    objects.start_interval().expect("start");
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.frame_cap(), FrameCap::Frames(100));
    assert_eq!(
        objects.start_interval(),
        Err(IntervalRunError::AlreadyRunning)
    );
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.stop_interval().expect("stop");
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.frame_cap(), FrameCap::Frames(100));
    assert_eq!(objects.stop_interval(), Err(IntervalRunError::AlreadyIdle));
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(
        objects.download(ObjectId::from_raw(1), 0, usize::MAX),
        Err(CaptureError::UnknownObject)
    );
}

#[test]
fn interval_frames_count_up_to_the_cap_and_a_restart_clears_them() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::IntervalOff)
    );
    assert_eq!(objects.interval_frames(), 0);

    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 0);

    objects.start_interval().expect("start");
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("first");
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("second");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval(), Interval::Seconds(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);

    objects.start_interval().expect("again");
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.set_frame_cap(FrameCap::None).expect("none");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 2);

    objects.stop_interval().expect("stop");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval(), Interval::Seconds(2));

    objects.save_preset("day").expect("day");
    objects.start_interval().expect("after stop");
    objects.count_interval_frame().expect("kept");
    assert_eq!(objects.interval_frames(), 1);
    objects.recall_preset("day").expect("recall");
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.frame_cap(), FrameCap::None);
}

#[test]
fn lowering_the_frame_cap_to_a_taken_count_stops_the_interval() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);

    objects.set_frame_cap(FrameCap::Frames(1)).expect("1");
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.frame_cap(), FrameCap::Frames(1));

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.frame_cap(), FrameCap::None);

    let mut separate = Objects::open(&paired);
    separate.set_interval(Interval::Seconds(2)).expect("2");
    separate.set_frame_cap(FrameCap::Frames(4)).expect("4");
    separate.start_interval().expect("start");
    separate.count_interval_frame().expect("one");
    separate.set_frame_cap(FrameCap::Frames(2)).expect("2");
    assert_eq!(separate.interval_run(), IntervalRun::Running);
    assert_eq!(separate.interval_frames(), 1);
    assert_eq!(separate.interval(), Interval::Seconds(2));
    assert_eq!(separate.frame_cap(), FrameCap::Frames(2));
}

#[test]
fn recalling_a_met_frame_cap_stops_the_interval_and_an_unmet_cap_leaves_it_running() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(1)).expect("1");
    objects.save_preset("tight").expect("tight");

    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);

    objects.recall_preset("tight").expect("tight");
    assert_eq!(objects.frame_cap(), FrameCap::Frames(1));
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval(), Interval::Seconds(2));

    let mut fresh = Objects::open(&paired);
    fresh.set_interval(Interval::Seconds(2)).expect("2");
    fresh.set_frame_cap(FrameCap::Frames(4)).expect("4");
    fresh.save_preset("loose").expect("loose");
    fresh.start_interval().expect("start");
    fresh.count_interval_frame().expect("one");
    assert_eq!(fresh.interval_run(), IntervalRun::Running);
    assert_eq!(fresh.interval_frames(), 1);

    fresh.recall_preset("loose").expect("loose");
    assert_eq!(fresh.frame_cap(), FrameCap::Frames(4));
    assert_eq!(fresh.interval_run(), IntervalRun::Running);
    assert_eq!(fresh.interval_frames(), 1);
    assert_eq!(fresh.interval(), Interval::Seconds(2));
}

#[test]
fn turning_the_interval_off_keeps_the_frame_count() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);

    objects.set_interval(Interval::Off).expect("off");
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval_frames(), 1);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::IntervalOff)
    );
    assert_eq!(objects.interval_frames(), 1);

    objects.set_interval(Interval::Seconds(2)).expect("2 again");
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));

    objects.start_interval().expect("restart");
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
}

#[test]
fn changing_the_interval_keeps_the_frame_count() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);

    objects.set_interval(Interval::Seconds(5)).expect("5");
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));

    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.set_interval(Interval::Seconds(2)).expect("2 again");
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn recalling_an_interval_keeps_the_frame_count() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
    objects.save_preset("slow").expect("slow");

    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);

    objects.recall_preset("slow").expect("slow");
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);

    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
}

#[test]
fn starting_and_stopping_a_recording_leaves_the_interval_run() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);

    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);

    objects.stop_recording().expect("stop");
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
    assert_eq!(objects.recording(), Recording::Stopped);
    assert_eq!(objects.elapsed_seconds(), 12);
}

#[test]
fn changing_the_interval_leaves_the_recording() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);

    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
    assert_eq!(objects.interval_frames(), 1);

    objects.stop_interval().expect("stop");
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);

    objects.set_interval(Interval::Off).expect("off");
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval_frames(), 1);
}

#[test]
fn setting_the_self_timer_leaves_the_recording_and_the_interval() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));

    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_the_focus_point_leaves_the_recording_the_self_timer_and_the_interval() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_focus_point(250, 750).expect("point");
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn a_focus_point_outside_the_range_changes_nothing() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.set_focus_point(250, 750).expect("point");

    assert_eq!(
        objects.set_focus_point(1001, 750),
        Err(FocusPointError::OutOfRange)
    );
    assert_eq!(
        objects.set_focus_point(250, 1001),
        Err(FocusPointError::OutOfRange)
    );
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn focus_points_on_the_edges_are_stored_and_leave_the_recording_and_the_interval() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_focus_point(0, 0).expect("0");
    assert_eq!(objects.focus_point(), FocusPoint { x: 0, y: 0 });
    objects.set_focus_point(1000, 1000).expect("1000");
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_exposure_compensation_leaves_the_recording_the_focus_point_and_the_interval() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_compensation(5.0).expect("+5");
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_flash_compensation_leaves_the_recording_the_exposure_the_focus_point_and_the_interval() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_flash_compensation(1.0).expect("+1");
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_white_balance_to_daylight_leaves_the_recording_the_exposure_the_flash_the_focus_point_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_iso_leaves_the_recording_the_exposure_the_flash_the_white_balance_the_focus_point_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_iso(Iso::Stop(100)).expect("100");
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_shutter_speed_leaves_the_recording_the_exposure_the_flash_the_white_balance_the_iso_the_focus_point_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_aperture_leaves_the_recording_the_exposure_the_flash_the_white_balance_the_iso_the_shutter_the_focus_point_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_aperture(Aperture::Stop(28)).expect("28");
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_focus_mode_leaves_the_recording_the_exposure_the_flash_the_white_balance_the_iso_the_shutter_the_aperture_the_focus_point_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_focus_mode("AF-C").expect("AF-C");
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_self_timer_leaves_the_recording_the_exposure_the_flash_the_white_balance_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects.set_focus_mode("AF-C").expect("AF-C");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_white_balance_fine_tune_leaves_the_recording_the_exposure_the_flash_the_white_balance_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects.set_focus_mode("AF-C").expect("AF-C");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_white_balance_to_cloudy_leaves_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects.set_focus_mode("AF-C").expect("AF-C");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_white_balance_fine_tune_again_leaves_cloudy_white_balance_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects.set_focus_mode("AF-C").expect("AF-C");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_exposure_compensation_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(5.0).expect("+5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects.set_focus_mode("AF-C").expect("AF-C");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_compensation(-5.0).expect("-5");
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_flash_compensation_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects.set_focus_mode("AF-C").expect("AF-C");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_flash_compensation(5.0).expect("+5");
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_iso_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects.set_focus_mode("AF-C").expect("AF-C");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_iso(Iso::Stop(3200)).expect("3200");
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_shutter_speed_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_aperture_the_focus_mode_the_focus_point_the_self_timer_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects.set_focus_mode("AF-C").expect("AF-C");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    assert_eq!(objects.aperture(), Aperture::Stop(28));
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_aperture_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_focus_mode_the_focus_point_the_self_timer_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    objects.set_aperture(Aperture::Stop(28)).expect("28");
    objects.set_focus_mode("AF-C").expect("AF-C");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_aperture(f_stop(16.0)).expect("16");
    assert_eq!(objects.aperture(), f_stop(16.0));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.focus_mode(), FocusMode::AfC);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_focus_mode_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_focus_point_the_self_timer_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    objects.set_aperture(f_stop(16.0)).expect("16");
    objects.set_focus_mode("AF-C").expect("AF-C");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_focus_mode("MF").expect("MF");
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.aperture(), f_stop(16.0));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn setting_self_timer_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    objects.set_aperture(f_stop(16.0)).expect("16");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.aperture(), f_stop(16.0));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
    assert_eq!(objects.interval(), Interval::Seconds(2));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
}

#[test]
fn changing_the_interval_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_and_the_self_timer(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    objects.set_aperture(f_stop(16.0)).expect("16");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(2)).expect("2");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_interval(Interval::Seconds(5)).expect("5");
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(4));
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.aperture(), f_stop(16.0));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
}

#[test]
fn changing_the_frame_cap_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_and_the_interval(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    objects.set_aperture(f_stop(16.0)).expect("16");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(4)).expect("4");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.aperture(), f_stop(16.0));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
    assert_eq!(objects.focus_point(), FocusPoint { x: 1000, y: 1000 });
}

#[test]
fn changing_the_focus_point_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_self_timer_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    objects.set_aperture(f_stop(16.0)).expect("16");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(1000, 1000).expect("1000");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_focus_point(250, 750).expect("point");
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.aperture(), f_stop(16.0));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune { amber: 0, green: 0 }
    );
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
}

#[test]
fn changing_the_white_balance_fine_tune_again_leaves_cloudy_white_balance_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects.set_white_balance_fine_tune(0, 0).expect("zero");
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    objects.set_aperture(f_stop(16.0)).expect("16");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.aperture(), f_stop(16.0));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    assert_eq!(objects.iso(), Iso::Stop(3200));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
}

#[test]
fn changing_the_iso_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(3200)).expect("3200");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    objects.set_aperture(f_stop(16.0)).expect("16");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_iso(Iso::Stop(100)).expect("100");
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.aperture(), f_stop(16.0));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(1000));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
}

#[test]
fn changing_the_shutter_speed_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_aperture_the_focus_mode_the_focus_point_the_self_timer_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(1000))
        .expect("1000");
    objects.set_aperture(f_stop(16.0)).expect("16");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.aperture(), f_stop(16.0));
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
}

#[test]
fn changing_the_aperture_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_focus_mode_the_focus_point_the_self_timer_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(16.0)).expect("16");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_aperture(f_stop(2.8)).expect("2.8");
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.compensation(), -5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
}

#[test]
fn changing_the_exposure_compensation_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(-5.0).expect("-5");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_compensation(0.0).expect("0");
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.flash_compensation(), 5.0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
}

#[test]
fn changing_the_flash_compensation_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(5.0).expect("+5");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_flash_compensation(1.0).expect("+1");
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.elapsed_seconds(), 12);
}

#[test]
fn changing_the_elapsed_seconds_again_leaves_cloudy_white_balance_the_fine_tune_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(12).expect("12");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_elapsed_seconds(0).expect("0");
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.white_balance(), WhiteBalance::Cloudy);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
}

#[test]
fn changing_the_white_balance_again_leaves_the_fine_tune_the_recording_the_elapsed_seconds_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_focus_mode_the_focus_point_the_self_timer_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Cloudy)
        .expect("cloudy");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    assert_eq!(objects.focus_mode(), FocusMode::Mf);
}

#[test]
fn changing_the_focus_mode_again_leaves_the_focus_point_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_self_timer_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("MF").expect("MF");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_focus_mode("AF-S").expect("AF-S");
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
}

#[test]
fn turning_the_self_timer_off_leaves_the_focus_point_the_focus_mode_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_the_interval_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_self_timer(SelfTimer::Off).expect("off");
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);
}

#[test]
fn turning_the_interval_off_leaves_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_iso_the_shutter_the_aperture_and_the_frame_cap(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");

    objects.set_interval(Interval::Off).expect("off");
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval_frames(), 1);
}

#[test]
fn clearing_the_frame_cap_leaves_the_focus_point_the_interval_the_run_the_count_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_iso_the_shutter_and_the_aperture(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Off).expect("off");
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval_frames(), 0);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.set_interval(Interval::Off).expect("off");
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.frame_cap(), FrameCap::None);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.interval(), Interval::Off);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn reaching_the_frame_cap_stops_the_interval_and_leaves_the_focus_point_the_cap_the_interval_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 1);

    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn counting_again_after_the_frame_cap_does_not_add_a_frame_and_leaves_the_run_idle_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_the_frame_cap_does_not_add_a_frame_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_cap_stops_the_restarted_interval_at_two_frames_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 0);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn counting_again_after_the_restarted_cap_does_not_add_a_frame_and_leaves_the_run_idle_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.interval_frames(), 0);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_the_second_stop_clears_the_count_and_leaves_the_run_running_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_cap_stops_the_second_restart_at_two_frames_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn counting_again_after_the_second_stop_does_not_add_a_frame_and_leaves_the_run_idle_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn clearing_the_frame_cap_after_the_second_stop_leaves_the_count_and_the_run_idle_and_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::None);
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_clearing_the_frame_cap_counts_from_zero_and_leaves_the_run_running_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::None);
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn a_second_count_after_restarting_with_no_cap_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::None);
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn a_third_count_after_restarting_with_no_cap_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::None);
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn putting_the_frame_cap_back_at_three_stops_the_run_and_leaves_the_count_and_a_further_count_stays_idle_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_the_cap_stops_at_three_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_cap_stops_the_run_that_started_after_three_at_two_frames_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn counting_again_after_the_run_that_started_after_three_stops_does_not_add_a_frame_and_leaves_the_run_idle_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_the_extra_count_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_the_restart_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_the_stop_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_the_refused_count_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_of_this_run_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_of_this_run_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_refused_count_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_restart_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_this_stop_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_extra_count_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_start_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}
#[test]
fn the_extra_count_after_this_start_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_latest_extra_count_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_latest_start_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_this_latest_stop_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_latest_refusal_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_refusal_restart_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_this_refusal_stop_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_refused_extra_count_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_cleared_start_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_this_cleared_stop_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two again");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    objects.count_interval_frame().expect("two of this run");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    objects.set_frame_cap(FrameCap::None).expect("none");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Running);
    assert_eq!(objects.frame_cap(), FrameCap::None);

    objects.set_frame_cap(FrameCap::Frames(2)).expect("2 again");
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);
    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 3);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_cleared_refusal_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_cleared_restart_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_this_cleared_restart_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_second_refusal_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_second_restart_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_this_second_stop_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_third_refusal_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_third_restart_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_this_third_stop_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_fourth_refusal_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_fourth_restart_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_this_fourth_stop_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_fifth_refusal_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}


#[test]
fn the_next_count_after_this_fifth_restart_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_this_fifth_stop_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_sixth_refusal_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_sixth_restart_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_extra_count_after_this_sixth_stop_stays_idle_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn starting_again_after_this_seventh_refusal_clears_the_count_and_the_next_count_stays_running_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn the_next_count_after_this_seventh_restart_stops_at_two_and_leaves_the_cap_the_interval_the_focus_point_the_focus_mode_the_self_timer_daylight_white_balance_the_fine_tune_the_elapsed_seconds_the_recording_the_exposure_the_flash_the_aperture_the_shutter_and_the_iso(
) {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    objects.start_recording().expect("record");
    objects.set_elapsed_seconds(0).expect("0");
    objects.set_compensation(0.0).expect("0");
    objects.set_flash_compensation(1.0).expect("+1");
    objects
        .set_white_balance(WhiteBalance::Daylight)
        .expect("daylight");
    objects
        .set_white_balance_fine_tune(3, -2)
        .expect("fine tune");
    objects.set_iso(Iso::Stop(100)).expect("100");
    objects
        .set_shutter_speed(ShutterSpeed::Reciprocal(125))
        .expect("125");
    objects.set_aperture(f_stop(2.8)).expect("2.8");
    objects.set_focus_mode("AF-S").expect("AF-S");
    objects.set_focus_point(250, 750).expect("point");
    objects.set_self_timer(SelfTimer::Off).expect("off");
    objects.set_interval(Interval::Seconds(5)).expect("5");
    objects.set_frame_cap(FrameCap::Frames(2)).expect("2");
    objects.start_interval().expect("start");
    objects.count_interval_frame().expect("one");
    objects.count_interval_frame().expect("two");
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(
        objects.count_interval_frame(),
        Err(IntervalRunError::AlreadyIdle)
    );
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.start_interval(), Ok(()));
    assert_eq!(objects.interval_frames(), 0);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 1);
    assert_eq!(objects.interval_run(), IntervalRun::Running);

    assert_eq!(objects.count_interval_frame(), Ok(()));
    assert_eq!(objects.interval_frames(), 2);
    assert_eq!(objects.interval_run(), IntervalRun::Idle);

    assert_eq!(objects.frame_cap(), FrameCap::Frames(2));
    assert_eq!(objects.interval(), Interval::Seconds(5));
    assert_eq!(objects.focus_point(), FocusPoint { x: 250, y: 750 });
    assert_eq!(objects.focus_mode(), FocusMode::AfS);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    assert_eq!(objects.white_balance(), WhiteBalance::Daylight);
    assert_eq!(
        objects.white_balance_fine_tune(),
        WhiteBalanceFineTune {
            amber: 3,
            green: -2
        }
    );
    assert_eq!(objects.elapsed_seconds(), 0);
    assert_eq!(objects.recording(), Recording::Recording);
    assert_eq!(objects.flash_compensation(), 1.0);
    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.aperture(), f_stop(2.8));
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Reciprocal(125));
    assert_eq!(objects.iso(), Iso::Stop(100));
}

#[test]
fn self_timer_after_pairing_stores_off_or_a_delay() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    assert_eq!(objects.self_timer(), SelfTimer::Off);
    objects.set_self_timer(SelfTimer::Seconds(2)).expect("2");
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    for seconds in [0, 1, 3, 4, 6, 9, 11, 15] {
        assert_eq!(
            objects.set_self_timer(SelfTimer::Seconds(seconds)),
            Err(SelfTimerError::Unsupported)
        );
        assert_eq!(objects.self_timer(), SelfTimer::Seconds(2));
    }
    objects.set_self_timer(SelfTimer::Seconds(5)).expect("5");
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(5));
    objects.set_self_timer(SelfTimer::Seconds(10)).expect("10");
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    objects.set_self_timer(SelfTimer::Off).expect("off");
    assert_eq!(objects.self_timer(), SelfTimer::Off);

    assert_eq!(objects.compensation(), 0.0);
    assert_eq!(objects.iso(), Iso::Auto);
    assert_eq!(objects.aperture(), Aperture::Auto);
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Auto);
    assert_eq!(objects.white_balance(), WhiteBalance::Auto);
    assert_eq!(objects.focus_mode(), FocusMode::AfS);

    let session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    objects
        .set_self_timer(SelfTimer::Seconds(10))
        .expect("10 again");
    let shot = objects.shutter(&session).expect("shutter");
    assert!(!shot.body().is_empty());
    let shots = objects.burst(&session).expect("burst");
    let ids: HashSet<ObjectId> = shots.iter().map(|shot| shot.id()).collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(objects.self_timer(), SelfTimer::Seconds(10));
    assert_eq!(objects.iso(), Iso::Auto);
    assert_eq!(objects.shutter_speed(), ShutterSpeed::Auto);
}

#[test]
fn a_burst_after_pairing_returns_three_distinct_downloadable_shots() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    let session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    let shots = objects.burst(&session).expect("burst");
    let ids: HashSet<ObjectId> = shots.iter().map(|shot| shot.id()).collect();
    assert_eq!(ids.len(), 3);
    for shot in &shots {
        assert!(!shot.body().is_empty());
        let got = objects
            .download(shot.id(), 0, usize::MAX)
            .expect("download");
        assert_eq!(got, shot.body());
    }
}

#[test]
fn download_resumes_from_the_offset_after_the_link_drops() {
    let paired = finish_pairing("cam", &config(4, 5, 1));
    let mut objects = Objects::open(&paired);
    let mut session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    let shot = objects.shutter(&session).expect("shutter");
    let offset = 4;
    assert!(shot.body().len() > offset);
    let head = objects.download(shot.id(), 0, offset).expect("head");
    assert_eq!(head.len(), offset);
    session.drop_link();
    assert_eq!(
        objects.shutter(&session),
        Err(CaptureError::Link(LinkFailure::Timeout))
    );
    let tail = objects
        .download(shot.id(), offset, usize::MAX)
        .expect("tail");
    let again = objects
        .download(shot.id(), offset, usize::MAX)
        .expect("retry");
    assert_eq!(again, tail);
    let mut stored = head;
    stored.extend(tail);
    assert_eq!(stored, shot.body());
}

#[test]
fn download_of_an_unknown_object_fails() {
    let paired = finish_pairing("cam", &config(6, 7, 1));
    let mut objects = Objects::open(&paired);
    let session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    let shot = objects.shutter(&session).expect("shutter");
    let missing = ObjectId::from_raw(0);
    assert_ne!(missing, shot.id());
    let err = objects
        .download(missing, 0, usize::MAX)
        .expect_err("missing");
    assert_eq!(err, CaptureError::UnknownObject);
    let got = objects.download(shot.id(), 0, usize::MAX).expect("known");
    assert_eq!(got, shot.body());
}

#[test]
fn a_handed_off_shot_is_stored_as_its_body() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    let session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    let shot = objects.shutter(&session).expect("shutter");
    let meta = put_meta(&shot);
    assert_eq!(meta.name, "DSC_0001");
    assert_eq!(meta.size, shot.body().len() as u64);
    assert_eq!(
        meta.sha256,
        "1e8a82ca0e4ca96b40c38163c9590d1d917428a064c3cd1076b803843a548fdf"
    );
    assert_eq!(meta.content_type, "application/octet-stream");
    assert_eq!(meta.tags, ["cam"]);
    let mut queue = UploadQueue::default();
    let put = handoff(&mut queue, &shot, |_, _| Ok(())).expect("handoff");
    assert!(put.wrote);
    assert_eq!(queue.body(put.handle), Some(shot.body()));
    assert!(queue.attempts().is_empty());
}

#[test]
fn a_second_handoff_of_the_same_shot_does_not_write_again() {
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    let session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    let shot = objects.shutter(&session).expect("shutter");
    let mut queue = UploadQueue::default();
    let first = handoff(&mut queue, &shot, |_, _| Ok(())).expect("first");
    let second = handoff(&mut queue, &shot, |_, _| Ok(())).expect("second");
    assert!(first.wrote);
    assert!(!second.wrote);
    assert_eq!(second.handle, first.handle);
    assert_eq!(queue.body(first.handle), Some(shot.body()));
    let next = objects.shutter(&session).expect("next");
    let other = handoff(&mut queue, &next, |_, _| Ok(())).expect("next handoff");
    assert!(other.wrote);
    assert_ne!(other.handle, first.handle);
    assert_eq!(put_meta(&next).name, "DSC_0002");
}

#[test]
fn a_network_failure_records_backoff_and_a_later_handoff_writes() {
    assert_eq!(UploadErrorCode::Network.retry(), Retry::Backoff);
    let paired = finish_pairing("cam", &config(1, 2, 1));
    let mut objects = Objects::open(&paired);
    let session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    let shot = objects.shutter(&session).expect("shutter");
    let mut queue = UploadQueue::default();
    let failed = handoff(&mut queue, &shot, |_, _| Err(UploadErrorCode::Network));
    assert_eq!(failed, Err(Retry::Backoff));
    assert_eq!(queue.attempts(), &[AttemptAction::Backoff]);
    let put = handoff(&mut queue, &shot, |_, _| Ok(())).expect("later");
    assert!(put.wrote);
    assert_eq!(queue.body(put.handle), Some(shot.body()));
}

use anyhow::Result;
use nx_camera::{
    ptp::{Camera, Event, Transport},
    ptpip::{Direct, PtpIp},
    transfer::receive,
};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};

fn string(data: &mut Vec<u8>, text: &str) {
    data.push(text.encode_utf16().count() as u8 + 1);
    data.extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
}
fn capabilities() -> Vec<u8> {
    capabilities_for("1234")
}
fn capabilities_for(serial: &str) -> Vec<u8> {
    device_info(serial, false)
}
fn device_info(serial: &str, preview: bool) -> Vec<u8> {
    let mut d = vec![0; 11];
    let mut ops = vec![
        0x1007u16, 0x1008, 0x100b, 0x1012, 0x100e, 0x1014, 0x1016, 0x101b, 0x9803,
    ];
    if preview {
        d[2] = 10;
        ops.extend([0x9201, 0x9202, 0x9203]);
    }
    for list in [&ops[..], &[], &[0x500f], &[], &[]] {
        d.extend((list.len() as u32).to_le_bytes());
        for n in list {
            d.extend(n.to_le_bytes());
        }
    }
    for s in [
        if preview { "Nikon" } else { "CI" },
        "Camera α",
        "1.0",
        serial,
    ] {
        string(&mut d, s);
    }
    d
}

fn send(s: &mut TcpStream, kind: u32, data: &[u8]) {
    s.write_all(&(data.len() as u32 + 8).to_le_bytes()).unwrap();
    s.write_all(&kind.to_le_bytes()).unwrap();
    s.write_all(data).unwrap();
}
fn packet(s: &mut TcpStream, kind: u32) -> Vec<u8> {
    s.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    let mut h = [0; 8];
    s.read_exact(&mut h).unwrap();
    assert_eq!(h[4..], kind.to_le_bytes());
    let n = u32::from_le_bytes(h[..4].try_into().unwrap());
    assert!((8..4096).contains(&n));
    let mut data = vec![0; n as usize - 8];
    s.read_exact(&mut data).unwrap();
    data
}

#[test]
fn ptp_ip_binds_events_and_verifies_property_readback_over_two_sockets() -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    let server = std::thread::spawn(move || {
        let (mut command, _) = listener.accept().unwrap();
        assert_eq!(packet(&mut command, 1)[..16], [8; 16]);
        let mut ack = vec![0; 26];
        ack[0] = 37;
        send(&mut command, 2, &ack);
        let (mut events, _) = listener.accept().unwrap();
        assert_eq!(packet(&mut events, 3), [37, 0, 0, 0]);
        send(&mut events, 4, &[]);
        send(&mut events, 13, &[]);
        assert!(packet(&mut events, 14).is_empty());
        let mut current = 100;
        for (i, op) in [0x1002u16, 0x1001, 0x1014, 0x1016, 0x1014, 0x100e, 0x1003]
            .into_iter()
            .enumerate()
        {
            let req = packet(&mut command, 6);
            assert_eq!(req[4..6], op.to_le_bytes());
            let tx = (i as u32).to_le_bytes();
            assert_eq!(req[6..10], tx);
            if op == 0x1016 {
                assert_eq!(req[0], 2);
                assert_eq!(packet(&mut command, 9)[4], 2);
                current = packet(&mut command, 12)[4];
                assert_eq!(current, 200);
            }
            if op == 0x1001 || op == 0x1014 {
                assert_eq!(req[0], 3);
                let bytes = if op == 0x1001 {
                    capabilities()
                } else {
                    vec![15, 80, 4, 0, 1, 100, 0, current, 0, 2, 2, 0, 100, 0, 200, 0]
                };
                send(
                    &mut command,
                    9,
                    &[&tx[..], &(bytes.len() as u64).to_le_bytes()].concat(),
                );
                send(&mut command, 10, &[&tx[..], &bytes[..5]].concat());
                send(&mut command, 12, &[&tx[..], &bytes[5..]].concat());
            }
            send(&mut command, 7, &[&[1, 32][..], &tx].concat());
        }
    });
    let mut camera = Camera::open(PtpIp::connect(&Direct, addr, [8; 16])?)?;
    assert_eq!(camera.info.model, "Camera α");
    assert!(camera.property(0x500d).is_err());
    assert_eq!(camera.set(0x500f, 200)?.current, 200);
    camera.capture()?;
    camera.close()?;
    server.join().unwrap();
    Ok(())
}

#[derive(Default)]
struct Card {
    offsets: Vec<u32>,
    protected: bool,
    deleted: bool,
}
impl Transport for &mut Card {
    fn operation(
        &mut self,
        op: u16,
        params: &[u32],
        _: Option<&[u8]>,
        _: usize,
    ) -> Result<Vec<u8>> {
        Ok(match op {
            0x1002 => vec![],
            0x1001 => capabilities(),
            0x1007 => {
                if self.deleted {
                    vec![0; 4]
                } else {
                    vec![1, 0, 0, 0, 13, 0, 0, 0]
                }
            }
            0x1012 => {
                assert_eq!(params[0], 13);
                self.protected = params[1] == 1;
                vec![]
            }
            0x100b => {
                assert_eq!(params, &[13, 0]);
                assert!(!self.protected && !self.deleted);
                self.deleted = true;
                vec![]
            }
            0x1008 => {
                let mut d = vec![0; 52];
                d[6] = u8::from(self.protected);
                d[8] = 9;
                string(&mut d, "image.jpg");
                string(&mut d, "20261215T123456");
                d
            }
            0x9803 => {
                assert_eq!(params[1], 0xdc8a);
                (params[0] as u16).to_le_bytes().to_vec()
            }
            0x101b => {
                self.offsets.push(params[1]);
                let start = params[1] as usize;
                b"abcdefghi"[start..start + 3].to_vec()
            }
            _ => panic!("unexpected operation"),
        })
    }
    fn poll(&mut self) -> Result<Vec<Event>> {
        Ok(vec![])
    }
}
#[test]
fn transfer_reopens_received_chunks_and_preserves_existing_original() -> Result<()> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("image.jpg"), b"existing")?;
    let mut card = Card::default();
    let mut c = Camera::open(&mut card)?;
    let photo = c.photo(13)?;
    assert!(receive(&mut c, &photo, root.path(), u64::MAX, |_, _| true).is_err());
    assert!(receive(&mut c, &photo, root.path(), 0, |offset, _| offset < 6).is_err());
    let mut c = Camera::open(&mut card)?;
    let saved = receive(&mut c, &photo, root.path(), 0, |_, _| true)?;
    assert_eq!(saved.name, "image_2.jpg");
    assert_eq!(card.offsets, [0, 3, 6]);
    assert_eq!(fs::read(root.path().join(saved.name))?, b"abcdefghi");
    assert_eq!(fs::read(root.path().join("image.jpg"))?, b"existing");
    Ok(())
}

#[test]
fn download_rules_require_known_matching_properties_and_valid_dates() -> Result<()> {
    use nx_camera::rules::{Kind, Rule};
    let mut card = Card::default();
    let mut camera = Camera::open(&mut card)?;
    let mut photo = camera.photo(13)?;
    assert!(!Rule::default().accepts(&photo, true, None));
    let mut rule = Rule {
        enabled: true,
        rating: 3,
        protected: true,
        from: "2026-12-15".into(),
        until: "2026-12-15".into(),
        ..Default::default()
    };
    rule.validate()?;
    assert!(!rule.accepts(&photo, true, Some(5)));
    photo.protected = true;
    for (code, expected) in [
        (0, false),
        (37, false),
        (38, true),
        (99, true),
        (100, false),
    ] {
        assert_eq!(rule.accepts(&photo, true, camera.stars(code)?), expected);
    }
    assert!(!rule.accepts(&photo, false, Some(5)));
    rule.wifi_only = false;
    assert!(rule.accepts(&photo, false, Some(5)));
    rule.kind = Kind::RAW;
    assert!(!rule.accepts(&photo, true, Some(5)));
    photo.name = "IMG.NEF".into();
    assert!(rule.accepts(&photo, true, Some(5)));
    photo.captured = "20261216T000000".into();
    assert!(!rule.accepts(&photo, true, Some(5)));
    photo.captured.clear();
    assert!(!rule.accepts(&photo, true, Some(5)));
    rule.from = "2025-02-29".into();
    assert!(rule.validate().is_err());
    rule.from = "2024-02-29".into();
    rule.validate()?;
    Ok(())
}

#[test]
fn camera_card_mutations_reject_wildcards_reuse_and_protection() -> Result<()> {
    let mut card = Card::default();
    let mut camera = Camera::open(&mut card)?;
    let file = camera.photo(13)?;
    for id in [0, u32::MAX] {
        let mut wildcard = file.clone();
        wildcard.handle = id;
        assert!(camera.delete_file(&wildcard).is_err());
        assert!(camera.protect_file(&wildcard, true).is_err());
    }
    let mut stale = file.clone();
    stale.name = "previous.jpg".into();
    assert!(camera.delete_file(&stale).is_err());
    camera.protect_file(&file, true)?;
    assert!(camera.delete_file(&file).is_err());
    let protected = camera.photo(13)?;
    assert!(camera.delete_file(&protected).is_err());
    camera.protect_file(&protected, false)?;
    camera.delete_file(&file)?;
    assert!(card.deleted);
    Ok(())
}

#[test]
fn two_camera_queues_read_in_parallel_and_cannot_claim_each_other() -> Result<()> {
    transfer_sessions(false, false)
}
#[test]
fn desktop_import_uses_a_private_registry_and_never_mutates_the_card() -> Result<()> {
    transfer_sessions(true, false)
}
#[test]
#[ignore = "CI release throughput measurement"]
fn single_ptpip_transfer_rate() -> Result<()> {
    transfer_sessions(false, true)
}

// An Android notification stop arrives before a delayed exposure. The
// loopback card intentionally implements no shutter request for this case.
struct CancelFromNotification(std::sync::mpsc::Sender<String>);
impl nx_camera::ptpip::SocketFactory for CancelFromNotification {
    fn connect(&self, address: std::net::SocketAddr) -> Result<TcpStream> {
        Direct.connect(address)
    }
}
impl nx_camera::controller::Platform for CancelFromNotification {
    fn interval_service(&self, r: &serde_json::Value) -> Result<serde_json::Value> {
        use serde_json::json;
        let action = r["action"].as_str().unwrap();
        if action != "start" {
            assert_eq!(r["id"], "sequence");
        }
        self.0.send(action.to_owned()).unwrap();
        Ok(match action {
            "start" => json!({"id":"sequence"}),
            "poll" => json!({"active":false}),
            "end" => json!({}),
            _ => panic!("Unknown interval operation"),
        })
    }
}
fn transfer_sessions(desktop: bool, measure: bool) -> Result<()> {
    const PAYLOAD: u32 = 64 << 20;
    let paired = !desktop && !measure;
    use nx_camera::controller::Controller;
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use std::sync::mpsc;
    use std::time::Instant;
    fn request(link: &Controller, event: Value) {
        assert_eq!(link.command(&event.to_string()), "");
    }
    fn wait(link: &Controller, field: &str) -> Value {
        let start = Instant::now();
        loop {
            let raw = link.command("poll");
            if !raw.is_empty() {
                let v: Value = serde_json::from_str(&raw).unwrap();
                if !v[field].is_null() && v[field] != false {
                    return v;
                }
                assert!(v["error"].is_null(), "{v}");
            }
            assert!(
                start.elapsed() < Duration::from_secs(if field == "downloaded" { 60 } else { 8 }),
                "Timeout waiting for {field}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    let root = tempfile::tempdir()?;
    let dir = root.path().join(if desktop {
        ".znsh-camera-desktop"
    } else {
        ".znsh-camera"
    });
    fs::create_dir(&dir)?;
    let mut registry = json!({"guid":[8,8,8,8,8,8,8,8,8,8,8,8,8,8,8,8],"cameras":{},"presets":{}});
    let (arrived, reads) = mpsc::channel();
    let mut peers = vec![];
    let (actions, interval_events) = mpsc::channel();
    for serial in ["1234", "4321"]
        .into_iter()
        .take(if paired { 2 } else { 1 })
    {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let id = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&json!([
                "CI",
                "Camera α",
                serial,
                null
            ]))?)
        );
        registry["cameras"][&id] = json!({"address":listener.local_addr()?,"model":"Camera α","serial":serial,"alias":serial});
        let (resume, gate) = mpsc::channel();
        let arrived = arrived.clone();
        let server = std::thread::spawn(move || {
            let sessions = if serial == "4321" { 2 } else { 1 };
            let mut iso = if sessions == 2 { 200u8 } else { 100 };
            for _ in 0..sessions {
                let (mut command, _) = listener.accept().unwrap();
                assert_eq!(packet(&mut command, 1)[..16], [8; 16]);
                let mut ack = vec![0; 26];
                ack[0] = 37;
                send(&mut command, 2, &ack);
                let (mut events, _) = listener.accept().unwrap();
                assert_eq!(packet(&mut events, 3), [37, 0, 0, 0]);
                send(&mut events, 4, &[]);
                let mut card = Card::default();
                command.set_nodelay(true).unwrap();
                loop {
                    let req = packet(&mut command, 6);
                    let op = u16::from_le_bytes(req[4..6].try_into().unwrap());
                    let tx = &req[6..10];
                    let params = req[10..]
                        .chunks_exact(4)
                        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                        .collect::<Vec<_>>();
                    if op == 0x101b && params[1] == 0 {
                        arrived.send(serial).unwrap();
                        gate.recv_timeout(Duration::from_secs(4)).unwrap();
                    }
                    let data = match op {
                        0x1001 => capabilities_for(serial),
                        0x1003 => vec![],
                        0x1014 => vec![15, 80, 4, 0, 1, 100, 0, iso, 0, 2, 2, 0, 100, 0, 200, 0],
                        0x1016 => {
                            assert_eq!(serial, "4321");
                            assert_eq!(packet(&mut command, 9)[4], 2);
                            iso = packet(&mut command, 12)[4];
                            assert_eq!(iso, 100);
                            vec![]
                        }
                        0x1008 if measure => {
                            let mut d = (&mut card).operation(op, &params, None, 8192).unwrap();
                            d[8..12].copy_from_slice(&PAYLOAD.to_le_bytes());
                            d
                        }
                        0x101b if measure => {
                            assert_eq!(params[0], 13);
                            assert_eq!(params[1] % (1 << 20), 0);
                            assert_eq!(params[2], 1 << 20);
                            vec![(params[1] >> 20) as u8; params[2] as usize]
                        }
                        _ => (&mut card).operation(op, &params, None, 8192).unwrap(),
                    };
                    if !data.is_empty() {
                        send(
                            &mut command,
                            9,
                            &[tx, &(data.len() as u64).to_le_bytes()].concat(),
                        );
                        send(&mut command, 12, &[tx, &data[..]].concat());
                    }
                    send(&mut command, 7, &[&[1, 32][..], tx].concat());
                    if op == 0x1003 {
                        break;
                    }
                }
            }
            assert_eq!(iso, 100);
        });
        peers.push((
            if desktop {
                Controller::desktop_import()
            } else if paired && serial == "1234" {
                Controller::start(CancelFromNotification(actions.clone()))
            } else {
                Controller::start(Direct)
            },
            id,
            resume,
            server,
        ));
    }
    fs::write(dir.join("devices.json"), serde_json::to_vec(&registry)?)?;
    for (i, (controller, id, _, _)) in peers.iter().enumerate() {
        request(
            controller,
            json!({"action":"init","root":root.path(),"transferOnly":i==1}),
        );
        wait(controller, "root");
        if desktop {
            request(controller, json!({"action":"deleteFile","handle":13}));
            assert!(wait(controller, "error")["error"]
                .as_str()
                .unwrap()
                .contains("Only camera import"));
            assert!(!root.path().join(".znsh-camera").exists());
        }
        if i == 1 {
            request(controller, json!({"action":"connect","id":peers[0].1}));
            assert!(wait(controller, "error")["error"]
                .as_str()
                .unwrap()
                .contains("already active"));
        }
        request(controller, json!({"action":"connect","id":id}));
        assert_eq!(wait(controller, "connected")["id"], *id);
        if paired && i == 0 {
            request(
                controller,
                json!({"action":"capture","count":3,"delay":2,"interval":1,"background":true}),
            );
            for expected in ["start", "poll", "end"] {
                assert_eq!(
                    interval_events.recv_timeout(Duration::from_secs(3))?,
                    expected
                );
            }
        }
        request(controller, json!({"action":"browse","offset":0}));
        assert_eq!(wait(controller, "files")["files"][0]["handle"], 13);
        if paired && i == 0 {
            request(controller, json!({"action":"scanCard"}));
            let indexed = wait(controller, "files");
            assert_eq!(indexed["cardIndexed"], true);
            assert_eq!(indexed["cardGroups"], json!([[0]]));
            assert_eq!(indexed["files"][0]["handle"], 13);
            request(controller, json!({"action":"savePreset","name":"Linked"}));
            assert_eq!(wait(controller, "status")["status"], "Camera preset saved");
            request(
                controller,
                json!({"action":"reviewGroup","name":"Linked","ids":[peers[0].1,peers[1].1]}),
            );
            let review = wait(controller, "groupReview");
            request(
                controller,
                json!({"action":"applyGroup","token":review["groupReview"]["token"]}),
            );
            let first = wait(controller, "groupResults");
            assert_eq!(first["groupResults"][0]["changed"], 0);
            let second = wait(controller, "groupResults");
            assert_eq!(second["groupResults"][1]["changed"], 1, "{second}");
        }
    }
    if paired {
        let main = &peers[0].0;
        let review = |ids: Value| {
            request(
                main,
                json!({"action":"reviewGroup","name":"Linked","ids":ids}),
            );
            wait(main, "groupReview")["groupReview"].clone()
        };
        let group = review(json!([peers[0].1, peers[1].1]));
        assert_eq!(group["cameras"].as_array().unwrap().len(), 2);
        assert_eq!(group["controls"][0]["code"], 0x500f);
        request(main, json!({"action":"applyGroup","token":group["token"]}));
        assert!(wait(main, "error")["error"]
            .as_str()
            .unwrap()
            .contains("already active"));
        let one = review(json!([peers[0].1]));
        request(main, json!({"action":"applyGroup","token":one["token"]}));
        assert_eq!(
            wait(main, "groupResults")["groupResults"][0]["verified"],
            true
        );
        request(main, json!({"action":"applyGroup","token":one["token"]}));
        assert_eq!(wait(main, "error")["error"], "Review the cameras again");
    }
    let start = Instant::now();
    for (controller, _, _, _) in &peers {
        request(
            controller,
            json!({"action":"download","ids":[13],"reserve":0}),
        );
    }
    // Neither server releases the first chunk until both reads are in flight.
    let a = reads.recv_timeout(Duration::from_secs(4))?;
    if paired {
        let b = reads.recv_timeout(Duration::from_secs(4))?;
        assert_ne!(a, b);
    }
    for (_, _, resume, _) in &peers {
        resume.send(())?;
    }
    for (controller, id, _, server) in peers {
        wait(&controller, "downloaded");
        let file = format!("Pictures/Z-nsh/Cameraα-{}/2026-12-15/image.jpg", &id[..8]);
        if measure {
            let seconds = start.elapsed().as_secs_f64();
            let mut stored = fs::File::open(root.path().join(file))?;
            assert_eq!(stored.metadata()?.len(), PAYLOAD as u64);
            let mut buf = vec![0; 1 << 20];
            for index in 0..64u8 {
                stored.read_exact(&mut buf)?;
                assert!(buf.iter().all(|b| *b == index));
            }
            let rate = f64::from(PAYLOAD) / 1_000_000. / seconds;
            let report = json!({"source":"Linux loopback PTP/IP","bytes":PAYLOAD,"seconds":seconds,
              "MBps":rate,"includes":"controller, TCP, chunk sync, journal and SHA-256 readback"});
            println!("{report}");
            if let Some(path) = std::env::var_os("NX_TRANSFER_REPORT") {
                fs::write(path, report.to_string())?;
            }
            assert!(rate >= 8.0, "Loopback throughput fell below 8 MB/s");
        } else {
            assert_eq!(fs::read(root.path().join(file))?, b"abcdefghi");
        }
        assert!(dir.join(format!("{id}.queue")).is_file());
        request(&controller, json!({"action":"disconnect"}));
        server.join().unwrap();
    }
    Ok(())
}

#[test]
#[ignore = "CI release preview latency measurement"]
fn preview_recovers_when_a_live_socket_stalls_mid_frame() -> Result<()> {
    use nx_camera::controller::Controller;
    use serde_json::{json, Value};
    use std::time::Instant;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let mut frames = Vec::new();
    for width in [128, 160] {
        let mut jpg = vec![];
        image::codecs::jpeg::JpegEncoder::new(&mut jpg)
            .encode_image(&image::RgbImage::new(width, 96))?;
        frames.push(jpg);
    }
    let (stalled, when) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        for (session, jpg) in frames.iter().enumerate() {
            let (mut control, _) = listener.accept().unwrap();
            control.set_nodelay(true).unwrap();
            packet(&mut control, 1);
            let mut ack = vec![0; 26];
            ack[0] = 37;
            send(&mut control, 2, &ack);
            let (mut events, _) = listener.accept().unwrap();
            packet(&mut events, 3);
            send(&mut events, 4, &[]);
            let mut live = false;
            let mut sent = false;
            loop {
                let request = packet(&mut control, 6);
                let code = u16::from_le_bytes(request[4..6].try_into().unwrap());
                let tx = &request[6..10];
                let data = match code {
                    0x1001 => device_info("preview", true),
                    0x1002 | 0x1003 => vec![],
                    0x1014 => vec![15, 80, 4, 0, 1, 100, 0, 100, 0, 2, 2, 0, 100, 0, 200, 0],
                    0x9201 | 0x9202 => {
                        live = code == 0x9201;
                        vec![]
                    }
                    0x9203 => {
                        assert!(live);
                        if session == 0 && sent {
                            // Send only the beginning of the next header. The
                            // camera keeps the event channel open throughout.
                            control.write_all(&[20, 0]).unwrap();
                            stalled.send(Instant::now()).unwrap();
                            let mut byte = [0];
                            assert_eq!(control.read(&mut byte).unwrap(), 0);
                            break;
                        }
                        sent = true;
                        jpg.clone()
                    }
                    other => panic!("Unexpected preview operation {other:x}"),
                };
                if !data.is_empty() {
                    send(
                        &mut control,
                        9,
                        &[tx, &(data.len() as u64).to_le_bytes()].concat(),
                    );
                    send(&mut control, 12, &[tx, &data[..]].concat());
                }
                send(&mut control, 7, &[&[1, 32][..], tx].concat());
                if code == 0x1003 {
                    break;
                }
            }
        }
    });
    let controller = Controller::start(Direct);
    let root = tempfile::tempdir()?;
    for event in [
        json!({"action":"init","root":root.path()}),
        json!({"action":"connect","host":"127.0.0.1","port":port}),
    ] {
        assert_eq!(controller.command(&event.to_string()), "");
    }
    let mut start = Instant::now();
    loop {
        let raw = controller.command("poll");
        if !raw.is_empty() {
            let status: Value = serde_json::from_str(&raw)?;
            assert!(status["error"].is_null(), "{status}");
            if status["connected"] == true {
                break;
            }
        }
        assert!(start.elapsed() < Duration::from_secs(4));
        std::thread::sleep(Duration::from_millis(2));
    }
    start = Instant::now();
    assert_eq!(
        controller.command(&json!({"action":"live","on":true}).to_string()),
        ""
    );
    let mut first = None;
    loop {
        let frame = controller.command("frame");
        if !frame.is_empty() {
            let view: Value = serde_json::from_str(&frame)?;
            if view["width"] == 128 {
                first = Some(start.elapsed());
            }
            if view["width"] == 160 {
                break;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "Preview never resumed"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let recovery = when.recv_timeout(Duration::from_secs(1))?.elapsed();
    let first = first.expect("First preview");
    println!("PTP/IP preview, first frame {first:?}, stalled connection to replacement frame {recovery:?}");
    assert!(first < Duration::from_millis(180));
    assert!(recovery < Duration::from_secs(2));
    assert_eq!(
        controller.command(&json!({"action":"disconnect"}).to_string()),
        ""
    );
    server.join().unwrap();
    Ok(())
}

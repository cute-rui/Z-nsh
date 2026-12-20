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
    let mut d = vec![0; 11];
    for list in [
        &[
            0x1007u16, 0x1008, 0x100b, 0x1012, 0x100e, 0x1014, 0x1016, 0x101b, 0x9803,
        ][..],
        &[],
        &[0x500f],
        &[],
        &[],
    ] {
        d.extend((list.len() as u32).to_le_bytes());
        for n in list {
            d.extend(n.to_le_bytes());
        }
    }
    for s in ["CI", "Camera α", "1.0", "1234"] {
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

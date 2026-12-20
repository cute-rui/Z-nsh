use super::*;
use std::time::Instant;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
};

#[derive(Default)]
struct MockVault(Mutex<HashMap<String, Vec<u8>>>);
impl Vault for MockVault {
    fn store(&self, key: &str, target: &Target) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert(key.into(), serde_json::to_vec(target)?);
        Ok(())
    }
    fn load(&self, key: &str) -> Result<Target> {
        let map = self.0.lock().unwrap();
        Ok(serde_json::from_slice(map.get(key).ok_or(Error::Keyring)?)?)
    }
    fn erase(&self, key: &str) -> Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}
fn target(mode: Mode, url: &str) -> Target {
    let mut t = Target::default();
    t.url = url.to_owned();
    t.mode = mode;
    t.auth = "Bearer test-secret".into();
    t.header = "X-Token".into();
    t.value = "more-secret".into();
    t
}
fn serve<F: FnMut(usize, &str, &[u8]) -> String + Send + 'static>(
    n: usize,
    mut respond: F,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://{}/upload?ticket=temporary-secret",
        listener.local_addr().unwrap()
    );
    (
        url,
        thread::spawn(move || {
            for i in 0..n {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut head).unwrap(), 0);
                }
                let head = head.to_lowercase();
                assert!(head.contains("authorization: bearer test-secret"));
                assert!(head.contains("x-token: more-secret"));
                let n = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .unwrap_or("0")
                    .parse::<usize>()
                    .unwrap();
                let mut data = vec![0; n];
                reader.read_exact(&mut data).unwrap();
                let response = respond(i, &head, &data);
                if !response.is_empty() {
                    write!(
                        stream,
                        "HTTP/1.1 {response}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap()
                }
            }
        }),
    )
}
fn drive(q: &mut Queue) -> Result<()> {
    let started = Instant::now();
    loop {
        q.tick()?;
        if q.active.is_empty() {
            return Ok(());
        }
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "stalled upload"
        );
        thread::sleep(Duration::from_millis(10))
    }
}
fn command(q: &mut Queue, action: &str, i: usize) -> Result<()> {
    q.command(Command {
        action: format!("delivery.{action}"),
        id: q.jobs[i].id.clone(),
        ..Default::default()
    })
}

#[test]
fn tus_reconciles_lost_ack_after_process_restart_and_clears_secrets() -> Result<()> {
    let root = tempfile::tempdir()?;
    let len = (4 << 20) + 35;
    fs::write(root.path().join("photo.nef"), vec![7u8; len])?;
    let vault = Arc::new(MockVault::default());
    let (url, worker) = serve(4, move |i, h, b| {
        assert!(h.contains("tus-resumable: 1.0.0"));
        match i {
            0 => {
                assert!(h.starts_with("post /upload?ticket=temporary-secret "));
                assert!(h.contains(&format!("upload-length: {len}")));
                "201 Created\r\nTus-Resumable: 1.0.0\r\nLocation: /id?token=private-ticket".into()
            }
            1 => {
                assert!(h.starts_with("patch /id?token=private-ticket "));
                assert!(h.contains("upload-offset: 0\r\n"));
                assert_eq!(b.len(), 4 << 20);
                assert!(b.iter().all(|&byte| byte == 7));
                String::new()
            }
            2 => {
                assert!(h.starts_with("head /id?token=private-ticket "));
                format!("200 OK\r\nTus-Resumable: 1.0.0\r\nUpload-Length: {len}\r\nUpload-Offset: 4194304")
            }
            _ => {
                assert!(h.contains("upload-offset: 4194304\r\n"));
                assert_eq!(b, &[7; 35]);
                format!("204 No Content\r\nTus-Resumable: 1.0.0\r\nUpload-Offset: {len}")
            }
        }
    });
    {
        let mut q = Queue::open(root.path(), vault.clone())?;
        q.enqueue(&["photo.nef".into()], target(Mode::Tus, &url))?;
        drive(&mut q)?;
        assert_eq!(q.jobs[0].state, State::Waiting);
        let text = format!("{} {}", fs::read_to_string(&q.file)?, q.snapshot());
        assert!(!text.contains("secret") && !text.contains("ticket") && !text.contains("Bearer"));
    }
    let mut q = Queue::open(root.path(), vault.clone())?;
    assert_eq!(q.jobs[0].state, State::Paused);
    command(&mut q, "resume", 0)?;
    drive(&mut q)?;
    assert_eq!(q.jobs[0].state, State::Done);
    assert!(vault.0.lock().unwrap().is_empty());
    worker.join().unwrap();
    Ok(())
}
#[test]
fn put_form_retry_policy_and_redirect_refusal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("photo.jpg"), b"pixels")?;
    for (code, mode, state) in [
        (200, Mode::Put, State::Done),
        (201, Mode::Form, State::Done),
        (302, Mode::Put, State::Failed),
        (400, Mode::Form, State::Failed),
        (403, Mode::Put, State::Failed),
        (408, Mode::Put, State::Waiting),
        (429, Mode::Put, State::Waiting),
        (503, Mode::Put, State::Waiting),
    ] {
        let (url, worker) = serve(1, move |_, head, body| {
            if mode == Mode::Form {
                assert!(head.contains("idempotency-key: "));
                assert!(head.contains("multipart/form-data"));
                assert!(String::from_utf8_lossy(body).contains("filename=\"photo.jpg\""));
                assert!(String::from_utf8_lossy(body).contains("pixels"));
            } else {
                assert!(head.starts_with("put "));
                assert_eq!(body, b"pixels")
            }
            format!("{code} Reply\r\nLocation: https://example.invalid")
        });
        let mut q = Queue::open(dir.path(), Arc::new(MockVault::default()))?;
        q.enqueue(&["photo.jpg".into()], target(mode, &url))?;
        drive(&mut q)?;
        assert_eq!(q.jobs[0].state, state, "code {code}");
        if state != State::Done {
            assert!(q.jobs[0].uploaded_sha256.is_empty());
            command(&mut q, "cancel", 0)?;
        } else {
            let expected = format!("{:x}", Sha256::digest(b"pixels"));
            assert_eq!(q.snapshot()["jobs"][0]["uploaded_sha256"], expected);
            drop(q);
            q = Queue::open(dir.path(), Arc::new(MockVault::default()))?;
            assert_eq!(q.jobs[0].uploaded_sha256, expected);
        }
        command(&mut q, "clear", 0)?;
        worker.join().unwrap();
    }
    Ok(())
}
#[test]
fn reject_unsafe_requests_and_queue_tampering() -> Result<()> {
    let good = "https://example.org/post";
    for url in [
        "http://example.org/",
        "ftp://example.org/",
        "https://token@example.org/",
        "https://example.org/#bad",
    ] {
        assert_eq!(
            http::validate(&target(Mode::Put, url)),
            Err(Error::InvalidConfig)
        )
    }
    let mut t = target(Mode::Tus, good);
    t.resource = "https://foreign.invalid/1".into();
    assert!(http::validate(&t).is_err());
    t.resource.clear();
    t.auth = "test\r\nfoo: bar".into();
    assert!(http::validate(&t).is_err());
    let dir = tempfile::tempdir()?;
    let vault = Arc::new(MockVault::default());
    let mut q = Queue::open(dir.path(), vault.clone())?;
    for name in ["1.jpg", "2.jpg", "3.jpg"] {
        fs::write(dir.path().join(name), b"data")?
    }
    for name in ["../1.jpg", "1.nxs", ".znsh/1.jpg"] {
        assert!(q.enqueue(&[name.into()], target(Mode::Put, good)).is_err())
    }
    q.enqueue(&["1.jpg".into(), "2.jpg".into()], target(Mode::Form, good))?;
    command(&mut q, "up", 1)?;
    assert_eq!(q.jobs[0].path, "2.jpg");
    command(&mut q, "pause", 0)?;
    command(&mut q, "cancel", 1)?;
    assert_eq!(vault.0.lock().unwrap().len(), 1);
    q.jobs[0].path = "3.jpg".into();
    command(&mut q, "resume", 0)?;
    drive(&mut q)?;
    assert_eq!(q.jobs[0].error, "Keyring");
    Ok(())
}

fn file_target(mode: Mode, url: &str) -> Target {
    let mut t = Target::default();
    t.mode = mode;
    t.url = url.to_owned();
    t.user = "fixture".into();
    t.auth = "fixture-secret".into();
    t.camera = "Z9".into();
    t.date = "2026-01-02".into();
    t.folder = "drop/{camera}/{date}/{name}".into();
    t
}

#[test]
fn file_destination_policies_require_safe_paths_tls_and_a_pin() -> Result<()> {
    let mut t = file_target(Mode::Sftp, "sftp://example.org");
    assert_eq!(validate(&t), Err(Error::InvalidConfig));
    t.pin = format!("SHA256:{}", "X".repeat(43));
    assert_eq!(validate(&t)?, "sftp://example.org:22");
    assert_eq!(
        files::remote(&t, "a/frame.jpg", "ab")?,
        "drop/Z9/2026-01-02/frame/frame-ab.jpg"
    );
    t.replace = true;
    assert_eq!(
        files::remote(&t, "a/frame.jpg", "ab")?,
        "drop/Z9/2026-01-02/frame/frame.jpg"
    );
    t.folder = "../escape".into();
    assert!(files::remote(&t, "frame.jpg", "ab").is_err());
    for url in [
        "ftp://example.org",
        "ftps://user:pw@example.org",
        "ftps://example.org/path",
        "ftps://example.org?secret=x",
    ] {
        assert_eq!(
            validate(&file_target(Mode::Ftps, url)),
            Err(Error::InvalidConfig)
        )
    }
    let mut t = file_target(Mode::Ftps, "ftps://example.org");
    t.auth.push_str("\r\nSYST");
    assert_eq!(validate(&t), Err(Error::InvalidConfig));
    Ok(())
}

#[test]
#[ignore = "requires disposable SFTP and FTPS servers in the delivery job"]
fn real_file_delivery() -> Result<()> {
    let root = PathBuf::from(std::env::var_os("NX_UPLOAD_SERVICES").unwrap());
    let dir = tempfile::tempdir()?;
    let pixels: Vec<u8> = (0..1024 * 100).map(|i| (i % 253) as u8).collect();
    fs::write(dir.path().join("shot.nef"), &pixels)?;
    let mut q = Queue::open(dir.path(), Arc::new(MockVault::default()))?;
    let pin = format!("{:x}", Sha256::digest(fs::read(root.join("server.der"))?));
    let wrong = "0".repeat(64);
    for scheme in ["http", "socks5"] {
        let mut t = target(Mode::Put, "https://127.0.0.1:17946/shot");
        t.proxy = format!("{scheme}://127.0.0.1:17945");
        t.certificates = wrong.clone();
        let failed = route::agent(&t)?
            .put(&t.url)
            .send_bytes(b"must never arrive");
        assert!(failed.is_err() && !root.join(format!("{scheme}.nef")).exists());
        t.certificates = format!("{wrong},{pin}");
        q.enqueue(&["shot.nef".into()], t)?;
        drive(&mut q)?;
        assert_eq!(
            q.jobs[0].state,
            State::Done,
            "{} {}",
            scheme,
            q.jobs[0].error
        );
        assert_eq!(fs::read(root.join(format!("{scheme}.nef")))?, pixels);
        command(&mut q, "clear", 0)?;
    }
    assert!(root.join("rejected").exists());
    let url = "sftp://127.0.0.1:17943";
    let (_, fingerprint) = files::probe(url, "")?;
    assert_eq!(fingerprint, std::env::var("NX_SFTP_PIN").unwrap());
    let mut bad = file_target(Mode::Sftp, url);
    bad.pin = format!("SHA256:{}", "A".repeat(43));
    q.enqueue(&["shot.nef".into()], bad)?;
    drive(&mut q)?;
    assert_eq!(q.jobs[0].error, "HostKey");
    assert!(!root.join("sftp/drop").exists());
    command(&mut q, "cancel", 0)?;
    command(&mut q, "clear", 0)?;
    for (mode, endpoint, name) in [
        (Mode::Sftp, url, "sftp"),
        (Mode::Ftps, "ftps://127.0.0.1:17944", "ftps"),
    ] {
        for (index, scheme) in ["", "http", "socks5"].into_iter().enumerate() {
            let mut t = file_target(mode, endpoint);
            if !scheme.is_empty() {
                t.proxy = format!("{scheme}://127.0.0.1:17945");
            }
            if mode == Mode::Sftp {
                assert_eq!(files::probe(url, &t.proxy)?.1, fingerprint);
                t.pin = fingerprint.clone()
            } else {
                t.certificates = pin.clone();
            }
            q.enqueue(&["shot.nef".into()], t)?;
            drive(&mut q)?;
            let job = &q.jobs[0];
            assert_eq!(job.state, State::Done, "{name} {}", job.error);
            let folder = root.join(name).join("drop/Z9/2026-01-02/shot");
            assert_eq!(
                fs::read(folder.join(format!("shot-{}.nef", job.id)))?,
                pixels
            );
            assert_eq!(fs::read_dir(folder)?.count(), index + 1);
            if !scheme.is_empty() {
                let connections = fs::read(root.join(format!("{scheme}-{name}")))?.len();
                if mode == Mode::Sftp {
                    assert_eq!(connections, 2);
                } else {
                    assert_eq!(connections, 1);
                    assert!(root.join(format!("{scheme}-passive")).exists());
                }
            }
            command(&mut q, "clear", 0)?;
        }
    }
    Ok(())
}

#[test]
fn lease_survives_the_queue_until_the_final_transfer_exits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let open = || Queue::open(root.path(), Arc::new(MockVault::default()));
    let first = open()?;
    let inflight = first.lease.clone();
    drop(first);
    assert!(matches!(open(), Err(Error::Locked)));
    drop(inflight);
    drop(open()?);
    Ok(())
}

#[test]
fn network_settings_reject_ambiguous_and_credential_bearing_routes() {
    for value in [
        "http://u:pass@proxy:1",
        "http://host",
        "http://host:80/x",
        "socks4://host:1",
        "socks5://host:0",
        "http://x:123\r\n",
    ] {
        assert!(route::proxy(value).is_err());
    }
    assert!(route::proxy("socks5://127.0.0.1:1080").is_ok());
    for text in [
        "bad".to_owned(),
        "a".repeat(63),
        "z".repeat(64),
        vec!["a".repeat(64); 3].join(","),
    ] {
        assert!(route::fingerprints(&text).is_err());
    }
    let mut t = file_target(Mode::Ftps, "ftps://127.0.0.1:123");
    t.proxy = "http://host:1".to_owned();
    assert!(validate(&t).is_ok());
    t.proxy = "http://host:0".to_owned();
    assert!(validate(&t).is_err());
}

#[test]
fn cloud_parts_resume_after_restart_without_forwarding_control_credentials() -> Result<()> {
    let root = tempfile::tempdir()?;
    let fixture = vec![51; (8 << 20) + 7];
    fs::write(root.path().join("clip.mp4"), &fixture)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = format!("http://{}", listener.local_addr()?);
    let site = address.clone();
    let server = thread::spawn(move || {
        let mut upload = None;
        for (turn, action) in [
            "sign", "put", "commit", "busy", "sign", "put", "commit", "complete",
        ]
        .into_iter()
        .enumerate()
        {
            let (mut client, _) = listener.accept().unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            let mut reader = BufReader::new(&client);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut head).unwrap(), 0)
            }
            let head = head.to_lowercase();
            let n = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; n];
            reader.read_exact(&mut body).unwrap();
            let part = if turn < 3 { 1 } else { 2 };
            if action == "put" {
                assert!(!head.contains("authorization") && !head.contains("x-token"));
                assert!(head.starts_with(&format!("put /part/{part}?ticket=secret ")));
                assert_eq!(body.len(), if part == 1 { 8 << 20 } else { 7 });
                assert!(body.iter().all(|v| *v == 51));
                write!(client,"HTTP/1.1 200 OK\r\nETag: \"stored\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                continue;
            }
            assert!(
                head.starts_with("post /control ")
                    && head.contains("authorization: bearer test-secret")
            );
            let command: Value = serde_json::from_slice(&body).unwrap();
            let id = command["upload"].as_str().unwrap();
            assert_eq!(upload.get_or_insert_with(|| id.to_owned()), id);
            if action == "busy" {
                assert_eq!(command["detail"]["part"], 2);
                write!(
                    client,
                    "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                continue;
            }
            assert_eq!(command["action"], action);
            let reply=match action{
                "sign"=>json!({"upload":id,"part":part,"url":format!("{site}/part/{part}?ticket=secret")}),
                "commit"=>{
                    assert_eq!(command["detail"]["etag"],"\"stored\"");
                    json!({"upload":id,"part":part,"stored":true})
                },
                _=>{
                    assert_eq!(command["detail"]["visibility"],"private");
                    assert_eq!(command["detail"]["title"],"Studio clip");
                    json!({"upload":id,"completed":true,"sha256":format!("{:x}",Sha256::digest(&fixture)),"page":format!("{site}/view/7")})
                },
            }.to_string();
            write!(
                client,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                reply.len(),
                reply
            )
            .unwrap();
        }
    });
    let mut destination = target(Mode::Cloud, &format!("{address}/control"));
    destination.storage = address.clone();
    destination.title = "Studio clip".into();
    destination.visibility = "private".into();
    let vault = Arc::new(MockVault::default());
    {
        let mut q = Queue::open(root.path(), vault.clone())?;
        q.enqueue(&["clip.mp4".into()], destination)?;
        drive(&mut q)?;
        assert_eq!(q.jobs[0].state, State::Waiting);
        assert!(!fs::read_to_string(&q.file)?.contains("Studio clip"));
    }
    let mut q = Queue::open(root.path(), vault.clone())?;
    command(&mut q, "resume", 0)?;
    drive(&mut q)?;
    assert_eq!(q.jobs[0].state, State::Done);
    assert_eq!(q.jobs[0].page, Some(format!("{address}/view/7")));
    assert!(vault.0.lock().unwrap().is_empty());
    server.join().unwrap();
    Ok(())
}

#[test]
#[ignore = "CI timing at two simultaneous loopback destinations"]
fn concurrent_upload_budget() -> Result<()> {
    let limits = |shared, limit| Command {
        action: "delivery.limits".into(),
        shared,
        limit,
        workers: 2,
        ..Default::default()
    };
    let dir = tempfile::tempdir()?;
    let vault = Arc::new(MockVault::default());
    // Include connection setup, queue persistence and teardown. Measure
    // for eight seconds so a single slow fsync cannot dominate the rate.
    const SIZE: usize = 1024 * 1024;
    for shared in [false, true] {
        let mut q = Queue::open(dir.path(), vault.clone())?;
        let limit = if shared { 256 } else { 128 };
        q.command(limits(shared, limit))?;
        assert!(q.command(limits(shared, u32::MAX)).is_err());
        drop(q);
        let mut q = Queue::open(dir.path(), vault.clone())?;
        assert_eq!(q.snapshot()["limit"], limit);
        assert_eq!(q.snapshot()["shared"], shared);
        let mut destinations = vec![];
        for i in 0..2 {
            let name = format!("image{shared}{i}.jpg");
            fs::write(dir.path().join(&name), vec![i; SIZE])?;
            let (url, worker) = serve(1, move |_, _, body| {
                assert_eq!(body.len(), SIZE);
                assert!(body.iter().all(|&b| b == i));
                "200 OK".to_owned()
            });
            q.enqueue(&[name], target(Mode::Put, &url))?;
            destinations.push(worker);
        }
        let began = Instant::now();
        q.tick()?;
        assert_eq!(q.active.len(), 2);
        drive(&mut q)?;
        let actual = 2. * SIZE as f64 / 1024. / began.elapsed().as_secs_f64();
        for worker in destinations {
            worker.join().unwrap();
        }
        assert!(q.jobs.iter().all(|j| j.state == State::Done));
        println!("Concurrent uploads shared={shared} combined target=256 KiB/s observed={actual:.2} KiB/s");
        assert!((actual / 256. - 1.).abs() <= 0.10);
    }
    Ok(())
}

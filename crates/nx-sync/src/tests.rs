use super::*;
use crate::git::Files;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
};

#[derive(Default)]
struct Memory(Option<Files>, bool);
impl ConfigStore for Memory {
    fn pull(&mut self) -> Result<Option<Files>> {
        Ok(self.0.clone())
    }
    fn publish(&mut self, files: &Files) -> Result<()> {
        if std::mem::take(&mut self.1) {
            return Err(Error::RemoteChanged);
        }
        self.0 = Some(files.clone());
        Ok(())
    }
}
#[derive(Default)]
struct Media(RefCell<BTreeMap<String, Vec<u8>>>);
impl MediaStore for Media {
    fn put(&self, object: &str, path: &Path, _: &Path) -> Result<()> {
        self.0.borrow_mut().insert(object.into(), fs::read(path)?);
        Ok(())
    }
    fn get(&self, object: &str, part: &Path, _: u64) -> Result<()> {
        fs::write(part, self.0.borrow().get(object).ok_or(Error::NotFound)?)?;
        Ok(())
    }
    fn remove(&self, object: &str) -> Result<()> {
        self.0.borrow_mut().remove(object);
        Ok(())
    }
}
fn write(root: &Path, doc: Value) {
    fs::write(root.join("photo.nxs"), doc.to_string()).unwrap()
}
fn read(root: &Path) -> Value {
    serde_json::from_slice(&fs::read(root.join("photo.nxs")).unwrap()).unwrap()
}

#[test]
fn encrypted_round_trip_and_concurrent_edits() -> Result<()> {
    let one = tempfile::tempdir()?;
    let two = tempfile::tempdir()?;
    let mut remote = Memory(None, true);
    let key = Recovery::generate();
    let secret = key.expose();
    assert!(key.qr_svg()?.contains("<svg"));
    let mut a = LibrarySync::open(one.path(), key)?;
    let mut b = LibrarySync::open(two.path(), Recovery::import(&secret)?)?;
    let mut doc = json!({"schema":1,"editor":"studio","rating":2,"caption":"private"});
    write(one.path(), doc.clone());
    assert!(a.sync(&mut remote, None, true)?.published);
    let first = remote.0.clone().unwrap();
    assert_eq!(first.len(), 2);
    for (name, bytes) in &first {
        assert!(!name.contains("photo"));
        for text in ["private", "photo.nxs", secret.as_str()] {
            assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()));
        }
    }
    let incoming = b.sync(&mut remote, None, false)?;
    assert!(!incoming.published);
    assert_eq!((incoming.applied, incoming.downloaded), (1, 0));
    assert_eq!(b.sync(&mut remote, None, false)?.applied, 0);
    assert_eq!(read(two.path()), doc);
    assert_eq!(remote.0.as_ref(), Some(&first));
    doc["rating"] = json!(4);
    write(one.path(), doc.clone());
    a.sync(&mut remote, None, false)?;
    let mut other = read(two.path());
    other["caption"] = json!("other");
    write(two.path(), other);
    assert!(b.sync(&mut remote, None, false)?.conflicts.is_empty());
    doc["caption"] = json!("other");
    assert_eq!(read(two.path()), doc);
    doc["rating"] = json!(5);
    write(two.path(), doc.clone());
    b.sync(&mut remote, None, false)?;
    let mut local = read(one.path());
    local["rating"] = json!(1);
    write(one.path(), local);
    let conflict = a.sync(&mut remote, None, false)?.conflicts;
    assert_eq!(conflict.len(), 1);
    assert_eq!(read(one.path()), doc);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(one.path().join(&conflict[0]))?)?["rating"],
        1
    );
    assert!(!a.sync(&mut remote, None, false)?.published);
    a.trash("photo.nxs")?;
    a.sync(&mut remote, None, false)?;
    assert!(!one.path().join("photo.nxs").exists());
    let removal = b.sync(&mut remote, None, false)?;
    assert_eq!(removal.trash, vec!["photo.nxs"]);
    assert!(removal.applied > 0);
    assert_eq!(b.purge("photo.nxs"), Err(Error::Conflict));
    b.restore("photo.nxs")?;
    b.sync(&mut remote, None, false)?;
    a.sync(&mut remote, None, false)?;
    assert_eq!(read(one.path()), doc);
    drop(a);
    assert_eq!(
        LibrarySync::open(one.path(), Recovery::generate()).err(),
        Some(Error::WrongKey)
    );
    assert_eq!(
        b.sync(&mut Memory::default(), None, true).err(),
        Some(Error::VaultMismatch)
    );
    Ok(())
}

#[test]
fn originals_are_opt_in_plaintext_verified_and_recoverable() -> Result<()> {
    let one = tempfile::tempdir()?;
    let two = tempfile::tempdir()?;
    let key = Recovery::generate();
    let mut b = LibrarySync::open(two.path(), Recovery::import(&key.expose())?)?;
    let mut a = LibrarySync::open(one.path(), key)?;
    let mut remote = Memory::default();
    let media = Media::default();
    let name = "Trips/photo.NEF";
    let data = b"untouched original";
    fs::create_dir(one.path().join("Trips"))?;
    fs::write(one.path().join(name), data)?;
    fs::write(one.path().join("private.mp4"), data)?;
    fs::write(one.path().join("database.sqlite"), data)?;
    a.sync(&mut remote, Some(&media), true)?;
    assert!(media.0.borrow().is_empty());
    a.policy("Trips", Policy::OnDemand)?;
    assert_eq!(a.sync(&mut remote, Some(&media), false)?.uploaded, 1);
    assert_eq!(media.0.borrow().len(), 1);
    assert_eq!(media.0.borrow().values().next().unwrap(), data);
    assert_eq!(b.sync(&mut remote, Some(&media), false)?.online, vec![name]);
    let target = two.path().join(name);
    assert!(!target.exists());
    struct ConcurrentCreate<'a>(&'a Media, &'a Path);
    impl MediaStore for ConcurrentCreate<'_> {
        fn get(&self, object: &str, part: &Path, size: u64) -> Result<()> {
            self.0.get(object, part, size)?;
            fs::create_dir_all(self.1.parent().unwrap())?;
            fs::write(self.1, b"another photo")?;
            Ok(())
        }
        fn put(&self, _: &str, _: &Path, _: &Path) -> Result<()> {
            unreachable!()
        }
        fn remove(&self, _: &str) -> Result<()> {
            unreachable!()
        }
    }
    assert_eq!(
        b.download(name, &ConcurrentCreate(&media, &target)),
        Err(Error::Conflict)
    );
    assert_eq!(fs::read(&target)?, b"another photo");
    fs::remove_file(&target)?;
    // No network source is available. The fully verified part is enough.
    b.download(name, &Media::default())?;
    assert_eq!(fs::read(&target)?, data);
    b.evict(name, &media)?;
    assert!(!target.exists());
    let checkpoint = two
        .path()
        .join(".znsh")
        .join(format!("{}.part", media.0.borrow().keys().next().unwrap()));
    fs::write(&checkpoint, vec![0; data.len()])?;
    b.policy("Trips", Policy::Offline)?;
    assert_eq!(b.sync(&mut remote, Some(&media), false)?.downloaded, 1);
    assert_eq!(b.evict(name, &media), Err(Error::Conflict));
    a.trash(name)?;
    a.sync(&mut remote, Some(&media), false)?;
    b.sync(&mut remote, Some(&media), false)?;
    assert!(!target.exists());
    b.restore(name)?;
    b.sync(&mut remote, Some(&media), false)?;
    assert_eq!(fs::read(&target)?, data);
    b.policy("Trips", Policy::OnDemand)?;
    b.evict(name, &media)?;
    media.0.borrow_mut().values_mut().next().unwrap()[0] ^= 1;
    assert_eq!(b.download(name, &media), Err(Error::Integrity));
    assert!(!target.exists());
    Ok(())
}

#[test]
fn reject_unsafe_paths_endpoints_and_credentials_before_publishing() -> Result<()> {
    for p in [
        "../photo.nxs",
        "/tmp/a",
        "c:/pic",
        "x\\..\\y",
        ".znsh/state.age",
        "dir//x",
    ] {
        assert!(relative(p).is_err())
    }
    for url in [
        "http://example.org",
        "https://user:secret@host.test",
        "https://host.test?token=x",
    ] {
        assert!(endpoint(url).is_err())
    }
    let dir = tempfile::tempdir()?;
    let mut engine = LibrarySync::open(dir.path(), Recovery::generate())?;
    fs::create_dir(dir.path().join("settings"))?;
    for value in [
        json!({"inside":{"git_token":"secret"}}),
        json!({"root":"/home/alice"}),
    ] {
        fs::write(dir.path().join("settings/app.json"), value.to_string())?;
        let mut remote = Memory::default();
        assert_eq!(
            engine.sync(&mut remote, None, true).err(),
            Some(Error::InvalidDocument)
        );
        assert!(remote.0.is_none());
    }
    Ok(())
}

// Run an isolated smart-HTTP Git server on loopback, backed by the runner's Git.
fn git_fixture() -> Result<String> {
    let bare = tempfile::tempdir()?;
    assert!(Command::new("git")
        .args(["init", "--bare", "--quiet"])
        .arg(bare.path())
        .status()?
        .success());
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/repo.git", listener.local_addr()?);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let get = line.starts_with("GET");
            let method = if line.contains("receive-pack") {
                "receive-pack"
            } else {
                "upload-pack"
            };
            let mut length = 0;
            let mut auth = false;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = size.trim().parse::<usize>().unwrap();
                }
                if line.trim() == format!("Authorization: {}", basic("user", "token").unwrap()) {
                    auth = true
                }
            }
            assert!(auth);
            let mut data = vec![0; length];
            reader.read_exact(&mut data).unwrap();
            let mut cmd = Command::new("git");
            cmd.args([method, "--stateless-rpc"]);
            if get {
                cmd.arg("--advertise-refs");
            }
            let mut child = cmd
                .arg(bare.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(&data).unwrap();
            let result = child.wait_with_output().unwrap();
            assert!(result.status.success());
            let mut body = vec![];
            if get {
                let header = format!("# service=git-{method}\n");
                body.extend(format!("{:04x}{header}0000", header.len() + 4).as_bytes());
            }
            body.extend(result.stdout);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    Ok(url)
}

#[test]
fn git_transport_round_trips_and_rejects_stale_heads() -> Result<()> {
    let url = git_fixture()?;
    let mut a = GitStore::new(&url, "znsh-sync", "user", "token")?;
    let mut b = GitStore::new(&url, "znsh-sync", "user", "token")?;
    assert_eq!(a.pull()?, None);
    assert_eq!(b.pull()?, None);
    let mut files = Files::from([("vault.age".into(), vec![1, 2, 3])]);
    a.publish(&files)?;
    assert_eq!(b.publish(&files), Err(Error::RemoteChanged));
    assert_eq!(b.pull()?, Some(files.clone()));
    files.insert("other.age".into(), vec![4, 5]);
    b.publish(&files)?;
    assert_eq!(a.pull()?, Some(files));
    Ok(())
}

/// Step through real HTTP requests on loopback. Large part bodies are drained
/// directly into a sink, keeping memory use independent of original size.
fn serve(
    steps: Vec<(&'static str, u16, &'static str, &'static str)>,
) -> Result<(String, std::thread::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}", listener.local_addr()?);
    let thread = std::thread::spawn(move || {
        for (expected, status, header, body) in steps {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut len = 0;
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = size.trim().parse::<u64>().unwrap();
                }
                headers.push_str(&line.to_lowercase());
            }
            assert!(request.starts_with(expected));
            if request.contains("/bucket/") {
                assert!(request.contains("X-Amz-Signature="));
                assert!(!request.contains("test-secret"));
            } else {
                assert!(headers.contains("authorization: basic "));
                if expected == "MOVE " {
                    assert!(headers.contains("overwrite: f"));
                    assert!(headers.contains("destination: http://127.0.0.1:"));
                }
            }
            if status == 206 {
                assert!(headers.contains("range: bytes=2-"))
            }
            let mut payload = reader.take(len);
            if len <= 2048 {
                let mut bytes = Vec::new();
                payload.read_to_end(&mut bytes).unwrap();
                if expected.starts_with("PUT ") && !request.contains("partNumber=") {
                    assert_eq!(bytes, b"media")
                }
            } else {
                assert_eq!(
                    std::io::copy(&mut payload, &mut std::io::sink()).unwrap(),
                    len
                );
            }
            write!(stream,"HTTP/1.1 {status} Reply\r\nConnection: close\r\nContent-Length: {}\r\n{header}\r\n{body}",body.len()).unwrap();
        }
    });
    Ok((url, thread))
}

#[test]
fn signed_s3_and_staged_dav_keep_original_bytes_and_resume_ranges() -> Result<()> {
    for dav in [true, false] {
        let mut steps = if dav {
            vec![
                ("PROPFIND /dav", 207, "", ""),
                ("MKCOL /dav/photos", 405, "", ""),
                ("MKCOL /dav/photos/znsh", 201, "", ""),
                ("PUT /dav/photos/znsh/", 201, "", ""),
                ("MOVE ", 201, "", ""),
            ]
        } else {
            vec![("PUT /bucket/photos/znsh/", 200, "", "")]
        };
        steps.extend([
            ("GET ", 206, "Content-Range: bytes 2-4/6\r\n", "bad"),
            ("GET ", 206, "Content-Range: bytes 2-4/5\r\n", "dia"),
            ("DELETE ", 204, "", ""),
        ]);
        let (url, server) = serve(steps)?;
        let remote = if dav {
            RemoteMedia::webdav(&format!("{url}/dav"), "photos", "account", "test-secret")?
        } else {
            RemoteMedia::s3(
                &url,
                "bucket",
                "region",
                true,
                "photos",
                "account",
                "test-secret",
            )?
        };
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("photo.jpg");
        fs::write(&src, b"media")?;
        let object = id();
        remote.put(&object, &src, &tmp.path().join("resume"))?;
        let part = tmp.path().join("partial");
        fs::write(&part, b"me")?;
        assert_eq!(remote.get(&object, &part, 5), Err(Error::Integrity));
        assert_eq!(fs::read(&part)?, b"me");
        remote.get(&object, &part, 5)?;
        assert_eq!(fs::read(&part)?, b"media");
        remote.remove(&object)?;
        server.join().unwrap();
    }
    Ok(())
}

#[test]
fn multipart_upload_retries_only_missing_parts() -> Result<()> {
    let (url, server) = serve(vec![
        (
            "POST ",
            200,
            "",
            r#"<InitiateMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><UploadId>abc</UploadId></InitiateMultipartUploadResult>"#,
        ),
        ("PUT ", 200, "ETag: \"one\"\r\n", ""),
        ("PUT ", 503, "", ""),
        ("PUT ", 200, "ETag: \"two\"\r\n", ""),
        (
            "POST ",
            200,
            "",
            r#"<CompleteMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><ETag>completed</ETag></CompleteMultipartUploadResult>"#,
        ),
    ])?;
    let remote = RemoteMedia::s3(&url, "bucket", "region", true, "", "account", "test-secret")?;
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("video.mov");
    fs::File::create(&src)?.set_len((16 << 20) + 1)?;
    let checkpoint = tmp.path().join("checkpoint");
    let object = id();
    assert_eq!(remote.put(&object, &src, &checkpoint), Err(Error::Network));
    assert!(checkpoint.is_file());
    remote.put(&object, &src, &checkpoint)?;
    assert!(!checkpoint.exists());
    server.join().unwrap();
    Ok(())
}

#[test]
fn media_outage_does_not_block_portable_documents() -> Result<()> {
    struct Offline;
    impl MediaStore for Offline {
        fn put(&self, _: &str, _: &Path, _: &Path) -> Result<()> {
            Err(Error::Network)
        }
        fn get(&self, _: &str, _: &Path, _: u64) -> Result<()> {
            Err(Error::Network)
        }
        fn remove(&self, _: &str) -> Result<()> {
            Err(Error::Network)
        }
    }
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let mut git = Memory::default();
    let key = Recovery::generate();
    let mut b = LibrarySync::open(second.path(), Recovery::import(&key.expose())?)?;
    let mut a = LibrarySync::open(first.path(), key)?;
    a.save_document(
        "albums/trip.json",
        r#"{"name":"Trip","members":["photo.NEF"]}"#,
    )?;
    a.save_document(
        "presets/day.nxa",
        r#"{"schema":1,"name":"day","adjust":{"exposure":1}}"#,
    )?;
    a.save_document("settings/editor.json", r#"{"theme":"light"}"#)?;
    assert_eq!(
        a.save_document("settings/account.json", r#"{"refreshToken":"secret"}"#),
        Err(Error::InvalidDocument)
    );
    let file = first.path().join("photo.NEF");
    fs::write(&file, b"original")?;
    nx_library::Library::set_label(&file, 9).unwrap();
    a.policy("", Policy::OnDemand)?;
    let result = a.sync(&mut git, Some(&Offline), true)?;
    assert_eq!(result.deferred["photo.NEF"], "Network");
    let result = b.sync(&mut git, None, false)?;
    let synced =
        nx_contract::Nxa::from_json(&fs::read_to_string(second.path().join("presets/day.nxa"))?)
            .expect("load adjustment set on the second device");
    assert_eq!(synced.name, "day");
    assert_eq!(synced.adjust.unwrap().exposure.unwrap().value(), 1.);
    assert_eq!(result.items.len(), 4);
    assert_eq!(
        nx_core::read_sidecar(&second.path().join("photo.nxs"))
            .unwrap()
            .label
            .unwrap()
            .value(),
        9
    );
    let media = Media::default();
    assert_eq!(a.sync(&mut git, Some(&media), false)?.uploaded, 1);
    assert_eq!(b.sync(&mut git, None, false)?.online, vec!["photo.NEF"]);
    Ok(())
}

#[test]
#[ignore = "requires the isolated services started by the PR workflow"]
fn git_and_both_media_providers() -> Result<()> {
    let fixture = std::env::var("NX_SYNC_SERVICES").expect("missing PR provider fixture");
    for provider in ["dav", "buckets/library"] {
        eprintln!("Running two-device sync against {provider}");
        let media = if provider == "dav" {
            RemoteMedia::webdav(
                "http://127.0.0.1:17942/",
                "originals",
                "fixture",
                "fixture-secret",
            )?
        } else {
            RemoteMedia::s3(
                "http://127.0.0.1:17941",
                "library",
                "us-east-1",
                true,
                "originals",
                "fixture",
                "fixture-secret",
            )?
        };
        let remote = git_fixture()?;
        let mut origin = GitStore::new(&remote, "library", "user", "token")?;
        let mut receiver = GitStore::new(&remote, "library", "user", "token")?;
        let key = Recovery::generate();
        let phone = tempfile::tempdir()?;
        let desktop = tempfile::tempdir()?;
        let mut a = LibrarySync::open(phone.path(), Recovery::import(&key.expose())?)?;
        let reopen = Recovery::import(&key.expose())?;
        let mut b = LibrarySync::open(desktop.path(), key)?;
        let photo = "Card/IMG_1203.NEF";
        let side = "Card/IMG_1203.nxs";
        fs::create_dir(phone.path().join("Card"))?;
        let doc = json!({"schema":2,"editor":"Test","caption":"confidential-caption","rating":4,"label":0});
        nx_core::write_sidecar(&phone.path().join(side), doc.to_string().as_bytes()).unwrap();
        let bytes = b"camera bytes";
        fs::write(phone.path().join(photo), bytes)?;
        a.policy("Card", Policy::OnDemand)?;
        let initial = a.sync(&mut origin, Some(&media), true)?;
        assert_eq!(initial.uploaded, 1, "{:?}", initial.deferred);
        let dir = Path::new(&fixture).join(provider).join("originals/znsh");
        let files = fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
        assert_eq!(files.len(), 1);
        let object = files[0].file_name().into_string().unwrap();
        assert_eq!(fs::read(files[0].path())?, bytes);
        let catalog = b.sync(&mut receiver, Some(&media), false)?;
        assert_eq!(catalog.online, vec![photo]);
        assert!(!desktop.path().join(photo).exists());
        assert_eq!(
            nx_core::sidecar_value(&fs::read(desktop.path().join(side))?).unwrap(),
            doc
        );
        b.download(photo, &media)?;
        assert_eq!(fs::read(desktop.path().join(photo))?, bytes);
        let partial = desktop.path().join(".partial");
        fs::write(&partial, &bytes[..4])?;
        media.get(&object, &partial, bytes.len() as u64)?;
        assert_eq!(fs::read(&partial)?, bytes);
        for (_, blob) in receiver.pull()?.unwrap() {
            for marker in ["confidential-caption", "IMG_1203", "camera bytes"] {
                assert!(!blob
                    .windows(marker.len())
                    .any(|slice| slice == marker.as_bytes()));
            }
        }
        let mut change = doc.clone();
        change["label"] = json!(9);
        nx_core::write_sidecar(&desktop.path().join(side), change.to_string().as_bytes()).unwrap();
        b.sync(&mut receiver, Some(&media), false)?;
        a.sync(&mut origin, Some(&media), false)?;
        assert_eq!(
            nx_core::sidecar_value(&fs::read(phone.path().join(side))?).unwrap(),
            change
        );
        // Stream across two multipart boundaries with a non-aligned tail.
        // Seed a partial download between sessions, then repeat with the
        // whole part present and the original server object unavailable.
        use sha2::{Digest, Sha256};
        let movie = "Card/Clip.mp4";
        let src = phone.path().join(movie);
        let dst = desktop.path().join(movie);
        let size = (33u64 << 20) + 123;
        {
            let mut file = fs::File::create(&src)?;
            for n in 0..33 * 16 {
                file.write_all(&[n as u8; 65536])?;
            }
            file.write_all(&[51; 123])?;
        }
        let hash = |p: &Path| -> Result<_> {
            let mut digest = Sha256::new();
            assert_eq!(std::io::copy(&mut fs::File::open(p)?, &mut digest)?, size);
            Ok(digest.finalize())
        };
        let expected = hash(&src)?;
        let start = std::time::Instant::now();
        let sent = a.sync(&mut origin, Some(&media), false)?;
        assert_eq!(sent.uploaded, 1, "{:?}", sent.deferred);
        let movie_path = fs::read_dir(&dir)?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|p| p.metadata().is_ok_and(|m| m.len() == size))
            .expect("missing remote movie");
        assert_eq!(hash(&movie_path)?, expected);
        let name = movie_path.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            b.sync(&mut receiver, Some(&media), false)?.online,
            vec![movie]
        );
        assert!(!dst.exists());
        b.policy("Card", Policy::Offline)?;
        drop(b);
        let part = desktop.path().join(".znsh").join(format!("{name}.part"));
        let offset = (7u64 << 20) + 13;
        std::io::copy(
            &mut fs::File::open(&src)?.take(offset),
            &mut fs::File::create(&part)?,
        )?;
        let mut b = LibrarySync::open(desktop.path(), reopen)?;
        let received = b.sync(&mut receiver, Some(&media), false)?;
        assert_eq!(received.downloaded, 1, "{:?}", received.deferred);
        assert_eq!(hash(&dst)?, expected);
        assert!(!part.exists());
        b.policy("Card", Policy::OnDemand)?;
        b.evict(movie, &media)?;
        fs::copy(&src, &part)?;
        media.remove(name)?;
        b.download(movie, &media)?;
        assert!(!part.exists());
        assert_eq!(hash(&dst)?, expected);
        eprintln!("{provider} {size} bytes, range recovery after reopen and verified offline install in {:?}", start.elapsed());

        if provider == "buckets/library" {
            assert!(a.create_share(&media, photo, 0).is_err());
            assert!(a.create_share(&media, side, 900).is_err());
            assert!(a.revoke_share(&media, &object).is_err());
            let shared = a.create_share(&media, photo, 900)?;
            let link = a.share_url(&media, &shared)?;
            assert!(link.contains("/znsh/shares/") && link.contains("X-Amz-Expires="));
            let mut fetched = vec![];
            crate::client()
                .get(link.as_str())
                .call()?
                .into_reader()
                .read_to_end(&mut fetched)?;
            assert_eq!(fetched, bytes);
            assert_eq!(a.shares(&media, false)?.len(), 1);
            assert!(b.shares(&media, false)?.is_empty());
            assert!(b.revoke_share(&media, &shared).is_err());
            a.revoke_share(&media, &shared)?;
            assert!(a.share_url(&media, &shared).is_err());
            assert!(crate::client().get(link.as_str()).call().is_err());
            assert_eq!(fs::read(dir.join(&object))?, bytes);
            fs::write(phone.path().join(photo), b"changed after upload")?;
            assert!(matches!(
                a.create_share(&media, photo, 900),
                Err(Error::Conflict)
            ));
        } else {
            assert!(matches!(
                a.create_share(&media, photo, 900),
                Err(Error::Unsupported)
            ));
        }
        media.remove(&object)?;
        assert!(!dir.join(object).exists());
        large_object_boundary(&media, &dir, provider)?;
    }
    Ok(())
}

// Exercise the actual HTTP clients and providers at offsets that would
// wrap a 32-bit counter. Sparse local files keep runner disk use bounded.
// The remote receives every byte, including a distinct marker in each part.
fn large_object_boundary(media: &RemoteMedia, dir: &Path, provider: &str) -> Result<()> {
    use std::io::{Seek, SeekFrom};
    const OFFSET: u64 = (1u64 << 32) + 37;
    const SIZE: u64 = OFFSET + (1 << 20) + 123;
    let root = tempfile::tempdir()?;
    let object = crate::id();
    let source = root.path().join("video.mov");
    let checkpoint = root.path().join("upload");
    let partial = root.path().join("download");
    let start = std::time::Instant::now();
    for (path, length) in [(&source, SIZE), (&partial, OFFSET)] {
        let mut output = fs::File::create(path)?;
        output.set_len(length)?;
        for offset in (0..length).step_by(16 << 20) {
            output.seek(SeekFrom::Start(offset))?;
            output.write_all(&offset.to_be_bytes())?;
        }
        if length == SIZE {
            output.seek(SeekFrom::Start(OFFSET))?;
            output.write_all(b"first byte beyond checkpoint")?;
            output.seek(SeekFrom::End(-8))?;
            output.write_all(&SIZE.to_be_bytes())?;
        }
    }
    media.put(&object, &source, &checkpoint)?;
    assert!(!checkpoint.exists());
    let remote = dir.join(&object);
    let compare = |path: &Path| -> Result<()> {
        assert_eq!(path.metadata()?.len(), SIZE);
        assert!(Command::new("cmp")
            .arg(&source)
            .arg(path)
            .status()?
            .success());
        Ok(())
    };
    compare(&remote)?;
    // Confirm Range was honored. A full restart would also produce the
    // correct bytes, so require the sparse prefix to remain sparse.
    #[cfg(target_os = "linux")]
    let blocks = {
        use std::os::unix::fs::MetadataExt;
        partial.metadata()?.blocks()
    };
    media.get(&object, &partial, SIZE)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        assert!(partial.metadata()?.blocks() < blocks + (64 << 20) / 512);
    }
    compare(&partial)?;
    media.remove(&object)?;
    assert!(!remote.try_exists()?);
    eprintln!("{provider} uploaded {SIZE} bytes and resumed from {OFFSET} in {:?}. Byte comparisons passed.", start.elapsed());
    Ok(())
}

fn service_command(service: &mut SyncService, request: Value) -> Value {
    serde_json::from_str(&service.command(request.to_string())).unwrap()
}

#[test]
fn recovery_image_import_round_trips_without_polling_secrets() {
    let mut service = SyncService::new("fixture-qr");
    let generated = service_command(&mut service, json!({"action":"generate"}));
    let encoded = generated["qr"]
        .as_str()
        .unwrap()
        .strip_prefix("data:image/png;base64,")
        .unwrap();
    let restored = service_command(&mut service, json!({"action":"readQR","text":encoded}));
    assert!(restored["key"].is_string() && restored["key"] == generated["key"]);
    let status = service_command(&mut service, json!({"action":"status"}));
    assert!(status.get("key").is_none() && status.get("qr").is_none());
}

#[test]
#[ignore = "requires a private, disposable Secret Service session on the PR runner"]
fn credential_service_round_trip() -> Result<()> {
    use std::time::{Duration, Instant};
    assert_eq!(
        std::env::var("NX_KEYRING_FIXTURE").as_deref(),
        Ok("isolated")
    );
    let root = tempfile::tempdir()?;
    let url = git_fixture()?;
    let key = Recovery::generate().expose();
    let wait = |service: &mut SyncService, expected: &str, previous: &Value| {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            let status = service_command(service, json!({"action":"status"}));
            if status["state"] == expected && status != *previous {
                return status;
            }
            assert!(
                Instant::now() < until,
                "Expected {expected}, observed {}",
                status["state"]
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    let mut first = SyncService::new("fixture-keyring");
    let initial = service_command(&mut first, json!({"action":"poll"}));
    assert_eq!(initial["state"], "CheckingStorage");
    let empty = wait(&mut first, "NoProfile", &Value::Null);
    assert_eq!(service_command(&mut first, json!({"action":"poll"})), empty);
    write(root.path(), json!({"schema":1,"editor":"CI","rating":2}));
    service_command(
        &mut first,
        json!({"action":"create","profile":{
        "root":root.path(),"git":url,"user":"user","branch":"znsh-sync",
        "credentials":{"git_token":"token","recovery":key.as_str()}}}),
    );
    let ready = wait(&mut first, "Synced", &Value::Null);
    assert!(!ready.to_string().contains(key.as_str()));
    let brief = service_command(
        &mut first,
        json!({"action":"poll","known":ready["revision"]}),
    );
    assert!(brief.get("report").is_none());
    let probe = service_command(&mut first, json!({"action":"checkKeyring"}));
    assert_eq!(probe["state"], "Checking");
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let state = service_command(&mut first, json!({"action":"keyringStatus"}));
        if state["state"] != "Checking" {
            assert_eq!(state, json!({"state":"Verified"}));
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        service_command(&mut first, json!({"action":"status"})),
        ready
    );
    // A new repository and a different vault encrypted with the same
    // recovery key must both leave the working keyring profile untouched.
    let candidate = git_fixture()?;
    let mut different = GitStore::new(&candidate, "znsh-sync", "user", "token")?;
    let another = tempfile::tempdir()?;
    for action in ["create", "connect"] {
        if action == "connect" {
            LibrarySync::open(another.path(), Recovery::import(&key)?)?.sync(
                &mut different,
                None,
                true,
            )?;
        }
        service_command(
            &mut first,
            json!({"action":action,"profile":{
            "root":root.path(),"git":candidate,"user":"user","branch":"znsh-sync",
            "credentials":{"git_token":"token","recovery":key.as_str()}}}),
        );
        let refused = wait(&mut first, "VaultMismatch", &ready);
        service_command(&mut first, json!({"action":"sync"}));
        let working = wait(&mut first, "Synced", &refused);
        assert_eq!(working["git"], url);
        assert_eq!(working["report"]["items"], json!(["photo.nxs"]));
    }
    service_command(&mut first, json!({"action":"pause"}));
    wait(&mut first, "Paused", &ready);
    drop(first);
    let mut second = SyncService::new("fixture-keyring");
    service_command(&mut second, json!({"action":"poll"}));
    wait(&mut second, "Paused", &Value::Null);
    service_command(&mut second, json!({"action":"resume"}));
    let resumed = wait(&mut second, "Synced", &Value::Null);
    assert_eq!(resumed["root"], json!(root.path()));
    // Publish an original from another device. The receiving folder is
    // online-only, so the explicit download must survive both interruptions.
    let remote = tempfile::tempdir()?;
    let movie = "clip.mp4";
    let bytes = (0..262144).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    fs::write(remote.path().join(movie), &bytes)?;
    let media = Media::default();
    let mut writer = LibrarySync::open(remote.path(), Recovery::import(&key)?)?;
    let mut git = GitStore::new(&url, "znsh-sync", "user", "token")?;
    writer.policy("", Policy::OnDemand)?;
    writer.sync(&mut git, Some(&media), false)?;
    let object = media.0.borrow().keys().next().unwrap().clone();
    let partial = root.path().join(".znsh").join(format!("{object}.part"));
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let endpoint = format!("http://{}/", listener.local_addr()?);
    second.wifi_only = true;
    service_command(
        &mut second,
        json!({"action":"connect","wifi":true,"profile":{
        "root":root.path(),"git":url,"user":"user","branch":"znsh-sync",
        "media":"WebDAV","endpoint":endpoint,"account":"fixture",
        "credentials":{"git_token":"token","media_secret":"pass","recovery":key.as_str()}}}),
    );
    let connected = wait(&mut second, "Synced", &resumed);
    assert_eq!(connected["report"]["online"], json!([movie]));
    service_command(
        &mut second,
        json!({"action":"download","path":movie,"wifi":true}),
    );
    let mut start = 0;
    for attempt in 0..3 {
        let until = Instant::now() + Duration::from_secs(10);
        let mut stream = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < until, "No download on attempt {attempt}");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e.into()),
            }
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut reader = BufReader::new(&stream);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut head)?, 0);
        }
        assert!(head.starts_with(&format!("GET /znsh/{object} ")));
        if start == 0 {
            write!(stream, "HTTP/1.1 200 OK\r\n")?;
        } else {
            assert!(head
                .to_lowercase()
                .contains(&format!("range: bytes={start}-\r\n")));
            write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\n",
                bytes.len() - 1,
                bytes.len()
            )?;
        }
        write!(
            stream,
            "Connection: close\r\nContent-Length: {}\r\n\r\n",
            bytes.len() - start
        )?;
        if attempt == 2 {
            stream.write_all(&bytes[start..])?;
            drop(stream);
            let done = wait(&mut second, "Synced", &connected);
            assert_eq!(done["report"]["downloaded"], 1);
            assert_eq!(fs::read(root.path().join(movie))?, bytes);
            assert!(!partial.exists());
            break;
        }
        stream.write_all(&bytes[start..start + 65536])?;
        while fs::metadata(&partial).map(|m| m.len()).unwrap_or(0) <= start as u64 {
            assert!(Instant::now() < until, "No progress on attempt {attempt}");
            std::thread::sleep(Duration::from_millis(10));
        }
        let pause = attempt == 0;
        let action = if pause { "pause" } else { "poll" };
        service_command(&mut second, json!({"action":action,"wifi":pause}));
        // Let an outstanding socket read return after the policy changed.
        let _ = stream.write_all(&bytes[start + 65536..]);
        drop(stream);
        let state = wait(
            &mut second,
            if pause { "Paused" } else { "WaitingForWifi" },
            &connected,
        );
        assert!(!root.path().join(movie).exists());
        let offset = partial.metadata()?.len() as usize;
        assert!(offset > start && offset <= start + 65536);
        start = offset;
        if pause {
            service_command(&mut second, json!({"action":"resume","wifi":true}));
        } else {
            assert_eq!(state["report"]["downloaded"], 0);
            service_command(&mut second, json!({"action":"poll","wifi":true}));
        }
    }
    // Removing a saved profile outside the app must also drop the cached Git
    // connection. The next sync cannot keep presenting the previous report.
    let credential = crate::service::keyring("fixture-keyring")?;
    let saved = zeroize::Zeroizing::new(credential.get_password().unwrap());
    credential.delete_credential().unwrap();
    service_command(&mut second, json!({"action":"sync"}));
    let gone = wait(&mut second, "NoProfile", &Value::Null);
    assert!(gone.get("root").is_none() && gone.get("report").is_none());
    credential.set_password(&saved).unwrap();
    service_command(&mut second, json!({"action":"disconnect"}));
    wait(&mut second, "Disconnected", &resumed);
    assert!(crate::service::keyring("fixture-keyring")?
        .get_password()
        .is_err());
    Ok(())
}

#[test]
fn camera_codes_are_local_hints_without_credentials_or_recovery_data() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let mut service = SyncService::new("fixture-camera-qr");
    let generated = service_command(
        &mut service,
        json!({"action":"cameraCode","text":"Studio 1","path":"192.168.1.2:15740"}),
    );
    let encoded = generated["qr"].as_str().unwrap().split_once(',').unwrap().1;
    let data = STANDARD.decode(encoded).unwrap();
    let image = image::load_from_memory(&data).unwrap().into_luma8();
    let (w, h) = image.dimensions();
    assert_eq!(
        scan_luma(w, h, image.as_raw().clone(), false).unwrap(),
        json!({"host":"192.168.1.2","port":15740,"name":"Studio 1"})
    );
    assert!(scan_luma(w, h, image.into_raw(), true).is_err());
    assert!(scan_luma(u32::MAX, 10, vec![0], false).is_err());
    let mut tag = json!({"znshCamera":1,"address":"169.254.1.1:15740","name":"Camera"});
    assert!(camera_tag(tag.to_string().as_bytes()).is_ok());
    tag["password"] = json!("no");
    assert!(camera_tag(tag.to_string().as_bytes()).is_err());
    tag.as_object_mut().unwrap().remove("password");
    for invalid in [
        "192.168.1.1:0",
        "127.0.0.1:1",
        "example.org:443",
        "1.2.3.4:8080",
        "224.1.1.1:80",
    ] {
        tag["address"] = json!(invalid);
        assert!(camera_tag(tag.to_string().as_bytes()).is_err());
    }
}

#[test]
fn changed_envelopes_cannot_reuse_an_authenticated_local_record() -> Result<()> {
    let root = tempfile::tempdir()?;
    write(
        root.path(),
        json!({"schema":1,"editor":"studio","rating":3}),
    );
    let mut library = LibrarySync::open(root.path(), Recovery::generate())?;
    let mut remote = Memory::default();
    library.sync(&mut remote, None, true)?;
    assert_eq!(library.sync(&mut remote, None, false)?.reused, 1);
    let files = remote.0.as_mut().unwrap();
    let (_, payload) = files
        .iter_mut()
        .find(|(key, _)| key.as_str() != "vault.age")
        .unwrap();
    *payload.last_mut().unwrap() ^= 1;
    assert!(library.sync(&mut remote, None, false).is_err());
    assert_eq!(read(root.path())["rating"], 3);
    Ok(())
}

#[test]
#[ignore = "PR benchmark with disposable media and separate devices"]
fn encrypted_catalog_scale() -> Result<()> {
    use std::time::Instant;
    let one = tempfile::tempdir()?;
    let two = tempfile::tempdir()?;
    let key = Recovery::generate();
    let secret = key.expose();
    let mut a = LibrarySync::open(one.path(), key)?;
    let open = || LibrarySync::open(two.path(), Recovery::import(&secret)?);
    let mut remote = Memory::default();
    let media = Media::default();
    a.policy("", Policy::OnDemand)?;
    for i in 0..1000u32 {
        let ext = match i {
            0 => "NEFX",
            1 => "mpo",
            2 => "BMP",
            _ => "jpg",
        };
        fs::write(one.path().join(format!("photo-{i}.{ext}")), i.to_le_bytes())?;
    }
    write(one.path(), json!({"schema":1,"editor":"studio","rating":1}));
    let start = Instant::now();
    let first = a.sync(&mut remote, Some(&media), true)?;
    let publish = start.elapsed();
    assert_eq!(first.uploaded, 1000);
    assert_eq!(first.upload_checkpoints, 8);
    let start = Instant::now();
    let cold = open()?.sync(&mut remote, Some(&media), false)?;
    let cold_time = start.elapsed();
    assert_eq!(cold.online.len(), 1000);
    assert_eq!(cold.downloaded, 0);
    assert_eq!(cold.reused, 0);
    let start = Instant::now();
    let warm = open()?.sync(&mut remote, Some(&media), false)?;
    let warm_time = start.elapsed();
    assert_eq!(warm.reused, 1001);
    assert_eq!(warm.upload_checkpoints, 0);
    assert!(!warm.published);
    write(one.path(), json!({"schema":1,"editor":"studio","rating":5}));
    let change = a.sync(&mut remote, Some(&media), false)?;
    assert_eq!(change.uploaded, 0);
    assert_eq!(change.upload_checkpoints, 0);
    let start = Instant::now();
    let edited = open()?.sync(&mut remote, Some(&media), false)?;
    let changed_time = start.elapsed();
    assert_eq!(edited.reused, 1000);
    assert_eq!(read(two.path())["rating"], 5);
    println!("Encrypted sync, 1000 tiny files and one edit, in-memory transports, publish {publish:?}, 8 durable upload batches, cold metadata {cold_time:?}, unchanged reopen {warm_time:?}, one changed rating {changed_time:?}");
    Ok(())
}

#[test]
fn interrupted_batch_reuses_object_names_after_restart() -> Result<()> {
    struct Crash(RefCell<Vec<String>>);
    impl MediaStore for Crash {
        fn put(&self, object: &str, _: &Path, _: &Path) -> Result<()> {
            self.0.borrow_mut().push(object.to_owned());
            if self.0.borrow().len() == 2 {
                return Err(Error::LocalIo);
            }
            Ok(())
        }
        fn get(&self, _: &str, _: &Path, _: u64) -> Result<()> {
            unreachable!()
        }
        fn remove(&self, _: &str) -> Result<()> {
            unreachable!()
        }
    }
    let root = tempfile::tempdir()?;
    let key = Recovery::generate();
    let secret = key.expose();
    let mut remote = Memory::default();
    let crash = Crash(RefCell::default());
    let mut library = LibrarySync::open(root.path(), key)?;
    library.policy("", Policy::OnDemand)?;
    for item in ["a.jpg", "b.nef"] {
        fs::write(root.path().join(item), item)?;
    }
    assert!(matches!(
        library.sync(&mut remote, Some(&crash), true),
        Err(Error::LocalIo)
    ));
    assert!(remote.0.is_none());
    drop(library);
    let mut reopened = LibrarySync::open(root.path(), Recovery::import(&secret)?)?;
    let retry = Media::default();
    let result = reopened.sync(&mut remote, Some(&retry), true)?;
    assert_eq!((result.uploaded, result.upload_checkpoints), (2, 0));
    for object in crash.0.into_inner() {
        assert!(retry.0.borrow().contains_key(&object));
    }
    Ok(())
}

#[test]
fn late_purge_keeps_offline_edits_and_prevents_stale_uploads() -> Result<()> {
    use nx_library::recovery::Receipt;
    let purge_device = tempfile::tempdir()?;
    let offline = tempfile::tempdir()?;
    let excluded = tempfile::tempdir()?;
    let key = Recovery::generate();
    let secret = key.expose();
    let open = |root: &Path| LibrarySync::open(root, Recovery::import(&secret)?);
    let mut a = LibrarySync::open(purge_device.path(), key)?;
    let mut git = Memory::default();
    let store = Media::default();
    let raw = "Card/First.NEF";
    let video = "Card/Second.mp4";
    let doc = "Card/First.nxs";
    fs::create_dir(purge_device.path().join("Card"))?;
    fs::write(purge_device.path().join(raw), b"original")?;
    fs::write(purge_device.path().join(video), b"clip")?;
    let edit = |folder: &Path, rating| -> Result<()> {
        fs::write(
            folder.join(doc),
            json!({"schema":2,"editor":"Z-nsh","rating":rating}).to_string(),
        )?;
        Ok(())
    };
    edit(purge_device.path(), 1)?;
    a.policy("Card", Policy::Offline)?;
    a.sync(&mut git, Some(&store), true)?;
    for dir in [&offline, &excluded] {
        let mut receiver = open(dir.path())?;
        receiver.policy("Card", Policy::Offline)?;
        assert_eq!(receiver.sync(&mut git, Some(&store), false)?.downloaded, 2);
    }
    open(excluded.path())?.policy("Card", Policy::Off)?;
    edit(offline.path(), 5)?;
    fs::write(offline.path().join(video), b"edited clip")?;
    // Date the tombstones at creation. The other devices see only the
    // post-cleanup branch, as happens after an extended disconnection.
    for path in [raw, video, doc] {
        a.mark(path, Some(now() - 31 * 86400))?;
    }
    assert_eq!(a.sync(&mut git, Some(&store), false)?.trash.len(), 3);
    assert_eq!(store.0.borrow().len(), 2);
    for path in [raw, video, doc] {
        a.purge(path)?;
    }
    a.sync(&mut git, Some(&store), false)?;
    assert!(store.0.borrow().is_empty());
    let mut b = open(offline.path())?;
    let first = b.sync(&mut git, Some(&store), false)?;
    assert_eq!(
        (
            first.local_recoveries,
            first.uploaded,
            first.conflicts.len()
        ),
        (3, 1, 2)
    );
    for path in [raw, video, doc] {
        assert!(!offline.path().join(path).exists());
    }
    for copy in first.conflicts {
        let data = fs::read(offline.path().join(&copy))?;
        if copy.ends_with(".mp4") {
            assert_eq!(data, b"edited clip");
        } else {
            assert_eq!(nx_core::sidecar_value(&data).unwrap()["rating"], 5);
        }
    }
    drop(b);
    let again = open(offline.path())?.sync(&mut git, Some(&store), false)?;
    assert!(!again.published);
    assert_eq!((again.local_recoveries, again.uploaded), (0, 0));
    let folder = excluded.path();
    let skipped = open(folder)?.sync(&mut git, Some(&store), false)?;
    assert_eq!(skipped.local_recoveries, 1);
    assert_eq!(fs::read(folder.join(raw))?, b"original");
    assert_eq!(fs::read(folder.join(video))?, b"clip");
    open(folder)?.policy("Card", Policy::OnDemand)?;
    let after = open(folder)?.sync(&mut git, Some(&store), false)?;
    assert_eq!(
        (after.local_recoveries, after.uploaded, after.published),
        (2, 0, false)
    );
    assert_eq!(store.0.borrow().len(), 1);
    let mut paths = Vec::new();
    for entry in fs::read_dir(folder.join(".znsh/local-trash"))? {
        let dir = entry?.path();
        let receipt: Receipt = serde_json::from_slice(&fs::read(dir.join("receipt.json"))?)?;
        assert!(receipt.cloud_cleanup);
        assert_eq!(receipt.bytes, fs::metadata(dir.join("original"))?.len());
        paths.push(receipt.path);
    }
    paths.sort();
    assert_eq!(paths, [raw, doc, video]);
    assert!(!open(folder)?.sync(&mut git, Some(&store), false)?.published);
    Ok(())
}

#[test]
fn stale_trash_request_does_not_block_the_next_sync_after_reopening() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let key = Recovery::generate();
    let secret = key.expose();
    let mut git = Memory::default();
    let mut library = LibrarySync::open(dir.path(), key)?;
    write(dir.path(), json!({"schema":1,"editor":"A","rating":1}));
    library.sync(&mut git, None, true)?;
    library.trash("photo.nxs")?;
    write(dir.path(), json!({"schema":1,"editor":"A","rating":5}));
    assert!(matches!(
        library.sync(&mut git, None, false),
        Err(Error::Conflict)
    ));
    drop(library);
    let result =
        LibrarySync::open(dir.path(), Recovery::import(&secret)?)?.sync(&mut git, None, false)?;
    assert!(result.published && result.trash.is_empty());
    let other = tempfile::tempdir()?;
    LibrarySync::open(other.path(), Recovery::import(&secret)?)?.sync(&mut git, None, false)?;
    assert_eq!(read(other.path())["rating"], 5);
    Ok(())
}

#[test]
fn linked_raw_and_jpeg_use_one_record_across_device_spellings() -> Result<()> {
    use nx_library::Library;
    let one = tempfile::tempdir()?;
    let two = tempfile::tempdir()?;
    let key = Recovery::generate();
    let secret = key.expose();
    let mut a = LibrarySync::open(one.path(), key)?;
    let mut b = LibrarySync::open(two.path(), Recovery::import(&secret)?)?;
    let mut git = Memory::default();
    let jpeg = one.path().join("Port.JPG");
    let raw = two.path().join("port.NEF");
    fs::write(&jpeg, b"JPEG")?;
    fs::write(&raw, b"RAW")?;
    Library::set_rating(&jpeg, 4).unwrap();
    Library::set_label(&raw, 9).unwrap();
    Library::set_adjust(&raw, r#"{"exposure":0.5}"#).unwrap();
    let local = two.path().join("port.NXS");
    fs::rename(raw.with_extension("nxs"), &local)?;
    a.sync(&mut git, None, true)?;
    let report = b.sync(&mut git, None, false)?;
    assert_eq!(report.items, ["Port.nxs"]);
    assert!(report.conflicts.is_empty());
    assert_eq!(git.0.as_ref().unwrap().len(), 2);
    a.sync(&mut git, None, false)?;
    for file in [&jpeg.with_extension("nxs"), &local] {
        let doc = nx_core::sidecar_value(&fs::read(file)?).unwrap();
        assert_eq!(doc["rating"], 4);
        assert_eq!(doc["label"], 9);
        assert_eq!(doc["adjust"]["exposure"], 0.5);
    }
    assert_eq!(nx_library::shared_sidecar(&raw)?, local);
    drop(b);
    let mut b = LibrarySync::open(two.path(), Recovery::import(&secret)?)?;
    assert!(!b.sync(&mut git, None, false)?.published);
    Library::set_rating(&jpeg, 1).unwrap();
    Library::set_rating(&raw, 5).unwrap();
    a.sync(&mut git, None, false)?;
    let conflict = b.sync(&mut git, None, false)?.conflicts;
    assert_eq!(conflict.len(), 1);
    assert_eq!(
        nx_core::sidecar_value(&fs::read(&local)?).unwrap()["rating"],
        1
    );
    assert_eq!(
        nx_core::sidecar_value(&fs::read(two.path().join(&conflict[0]))?).unwrap()["rating"],
        5
    );
    b.trash("Port.nxs")?;
    b.sync(&mut git, None, false)?;
    assert!(!local.exists());
    b.restore("Port.nxs")?;
    b.sync(&mut git, None, false)?;
    assert_eq!(
        nx_core::sidecar_value(&fs::read(nx_library::shared_sidecar(&raw)?)?).unwrap()["rating"],
        1
    );
    #[cfg(target_os = "linux")]
    {
        // A genuine second sidecar is ambiguous, even if it has identical edits.
        fs::copy(two.path().join("Port.nxs"), &local)?;
        let before = git.0.clone();
        assert_eq!(b.sync(&mut git, None, false).err(), Some(Error::Conflict));
        assert_eq!(git.0, before);
        assert!(local.is_file() && two.path().join("Port.nxs").is_file());
    }
    assert_eq!(fs::read(&jpeg)?, b"JPEG");
    assert_eq!(fs::read(&raw)?, b"RAW");
    Ok(())
}

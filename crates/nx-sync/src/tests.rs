use super::*;
use crate::git::Files;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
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
    assert!(!b.sync(&mut remote, None, false)?.published);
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
    assert_eq!(b.sync(&mut remote, None, false)?.trash, vec!["photo.nxs"]);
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
    b.download(name, &media)?;
    assert_eq!(fs::read(&target)?, data);
    b.evict(name, &media)?;
    assert!(!target.exists());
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
#[test]
fn git_transport_round_trips_and_rejects_stale_heads() -> Result<()> {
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

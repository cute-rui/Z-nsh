//! Drive the same JSON workers used by both products. Only encrypted
//! configuration files cross this in-memory transport.
use nx_studio::Studio;
use nx_sync::{ConfigStore, LibrarySync, Recovery};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    time::{Duration, Instant},
};

type Files = BTreeMap<String, Vec<u8>>;
#[derive(Default)]
struct Branch(Option<Files>);
impl ConfigStore for Branch {
    fn pull(&mut self) -> nx_sync::Result<Option<Files>> {
        Ok(self.0.clone())
    }
    fn publish(&mut self, files: &Files) -> nx_sync::Result<()> {
        self.0 = Some(files.clone());
        Ok(())
    }
}

struct Device<'a> {
    worker: Studio,
    root: &'a Path,
    selected: &'a str,
}
impl Device<'_> {
    fn call(&self, action: &str, options: Value, field: &str) -> Value {
        let mut request = json!({"action":action,"root":self.root,"paths":[self.selected]});
        if let Some(arg) = options.as_object() {
            request.as_object_mut().unwrap().extend(arg.clone());
        }
        assert_eq!(self.worker.command(&request.to_string()), "");
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(Instant::now() < until, "No {field} for {action}");
            let data = self.worker.command("poll");
            if data.is_empty() {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            let mut event: Value = serde_json::from_str(&data).unwrap();
            if event.get(field).is_some() {
                return event[field].take();
            }
            assert!(event["error"].is_null(), "{event}");
        }
    }

    fn pair(&self, stem: &str) {
        for (ext, bytes) in [("jpg", "camera jpeg"), ("NEF", "camera raw")] {
            fs::write(self.root.join(format!("{stem}.{ext}")), bytes).unwrap();
        }
    }
}

#[test]
fn portable_versions_survive_an_encrypted_round_trip_and_recheck_the_entire_pair()
-> Result<(), Box<dyn std::error::Error>> {
    let camera = tempfile::tempdir()?;
    let laptop = tempfile::tempdir()?;
    let first = Device {
        worker: Studio::start(),
        root: camera.path(),
        selected: "frame.NEF",
    };
    first.pair("frame");
    first.call("open", Value::Null, "page");
    first.call(
        "edit",
        json!({"patch":{"rating":4,"caption":"private caption","adjust":{"exposure":0.5}}}),
        "page",
    );
    first.call("savePortable", json!({"name":"Golden evening"}), "page");
    first.call("edit", json!({"patch":{"adjust":{"exposure":1.2}}}), "page");
    first.call("savePortable", json!({"name":"Brighter"}), "page");
    let mut git = Branch::default();
    let key = Recovery::generate();
    let sent = LibrarySync::open(camera.path(), Recovery::import(&key.expose())?)?
        .sync(&mut git, None, true)?;
    assert_eq!(
        sent.items
            .iter()
            .filter(|p| p.starts_with("presets/versions/"))
            .count(),
        2
    );
    for (path, bytes) in git.0.as_ref().unwrap() {
        assert!(!path.contains("frame"));
        assert!(
            !bytes
                .windows(b"Golden evening".len())
                .any(|b| b == b"Golden evening")
        );
    }
    LibrarySync::open(laptop.path(), key)?.sync(&mut git, None, false)?;
    let second = Device {
        worker: Studio::start(),
        root: laptop.path(),
        selected: "renamed.jpg",
    };
    second.pair("renamed");
    second.call("open", Value::Null, "page");
    let list = || second.call("portableVersions", Value::Null, "portableVersions");
    let pick = |page: Value| {
        let items = page["items"].as_array().unwrap();
        assert_eq!(items.len(), 2, "{page}");
        let item = items
            .iter()
            .find(|i| i["name"] == "Golden evening")
            .unwrap();
        json!({"name":item["id"],"token":item["token"]})
    };
    let stale = pick(list());
    second.call(
        "edit",
        json!({"patch":{"caption":"preserve me","rating":2,"label":9,"adjust":{"exposure":-1.0}}}),
        "page",
    );
    second.call("restorePortable", stale, "error");
    let reviewed = pick(list());
    for (action, expected) in [("restorePortable", 0.5), ("undo", -1.), ("redo", 0.5)] {
        let page = second.call(action, reviewed.clone(), "page");
        let files = page["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        for file in files {
            let edit = &file["edits"];
            assert_eq!(edit["adjust"]["exposure"].as_f64(), Some(expected));
            assert_eq!(edit["caption"], "preserve me");
            assert_eq!(edit["label"], 9);
            assert_eq!(edit["rating"], 2);
        }
    }
    let fresh = pick(list());
    let group = fs::read_dir(laptop.path().join("presets/versions"))?
        .next()
        .unwrap()?
        .path();
    let version = group.join(fresh["name"].as_str().unwrap());
    let snapshot = fs::read_to_string(&version)?;
    assert!(!snapshot.contains("private caption") && !snapshot.contains("rating"));
    fs::write(&version, snapshot.replace("Golden evening", "Changed"))?;
    second.call("restorePortable", fresh, "error");
    let refreshed = second.call("portableVersions", Value::Null, "portableVersions");
    assert_eq!(refreshed["invalid"], 1);
    assert_eq!(refreshed["items"].as_array().unwrap().len(), 1);
    let item = &refreshed["items"][0];
    fs::write(laptop.path().join("renamed.NEF"), b"other data")?;
    second.call("scan", Value::Null, "page");
    assert_eq!(list()["items"], json!([]));
    second.call(
        "restorePortable",
        json!({"name":item["id"],"token":item["token"]}),
        "error",
    );
    Ok(())
}

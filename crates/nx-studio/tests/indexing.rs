//! Exercise the same bounded command and event queues used by both shells.
use anyhow::{ensure, Result};
use nx_studio::Studio;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    fs,
    time::{Duration, Instant},
};

fn send(worker: &Studio, value: Value) {
    assert_eq!(worker.command(&value.to_string()), "");
}
fn event(worker: &Studio, matches: impl Fn(&Value) -> bool) -> Result<Value> {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        ensure!(Instant::now() < deadline, "No matching catalog event");
        let text = worker.command("poll");
        if text.is_empty() {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        let value: Value = serde_json::from_str(&text)?;
        if matches(&value) {
            return Ok(value);
        }
        ensure!(value["error"].is_null(), "{value}");
    }
}

#[test]
fn switching_libraries_rejects_queued_actions_for_a_previous_grid() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let worker = Studio::start();
    let previous = temp.path().join("first");
    let next = temp.path().join("next");
    for folder in [&previous, &next] {
        fs::create_dir(folder)?;
        image::RgbImage::new(8, 8).save(folder.join("same.jpg"))?;
    }
    send(&worker, json!({"action":"open","root":previous}));
    event(&worker, |v| v["page"]["total"] == 1)?;
    send(&worker, json!({"action":"open","root":next}));
    // Both shells send the active grid's root even if a switch is pending.
    for action in ["list", "view", "edit"] {
        send(
            &worker,
            json!({"action":action,"root":previous,
            "paths":["same.jpg"],"patch":{"label":9}}),
        );
    }
    event(&worker, |v| v["page"]["total"] == 0)?;
    // Read commands can be serviced between batches, before the final grid.
    let mut errors = 0;
    for _ in 0..4 {
        let reply = event(&worker, |v| {
            v.get("error").is_some() || v.get("page").is_some()
        })?;
        if reply.get("error").is_some() {
            assert_eq!(reply["error"], "Choose the original library");
            errors += 1;
        } else {
            assert_eq!(reply["page"]["root"], json!(next.canonicalize()?));
            assert_eq!(reply["page"]["total"], 1);
        }
    }
    assert_eq!(errors, 3);
    assert!(!next.join("same.nxs").exists());
    assert!(!previous.join("same.nxs").exists());
    Ok(())
}

#[test]
fn rebuild_allows_browsing_and_preserves_edits_across_a_pause() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let source = root.join("lake.bmp");
    let write = |red| image::RgbImage::from_pixel(16, 12, image::Rgb([red, 0, 0])).save(&source);
    write(16)?;
    let original = source.metadata()?;
    let worker = Studio::start();
    let paths = ["lake.bmp"];
    let page = || event(&worker, |v| v.get("page").is_some());
    let view = || -> Result<Value> {
        send(&worker, json!({"action":"view","paths":paths}));
        Ok(event(&worker, |v| v.get("viewer").is_some())?["viewer"][0]["frame"]["src"].clone())
    };
    send(&worker, json!({"action":"open","root":root}));
    let first = page()?;
    let before = &first["page"]["files"][0]["exif"]["sha1_head"];
    assert!(before.is_string());
    send(
        &worker,
        json!({"action":"edit","paths":paths,"patch":{"rating":4}}),
    );
    page()?;
    let old = view()?;
    write(230)?;
    fs::File::options()
        .write(true)
        .open(&source)?
        .set_modified(original.modified()?)?;
    assert_eq!(source.metadata()?.len(), original.len());
    let db = Connection::open(root.join(".znsh/library.db"))?;
    // Force pause to arrive after the start event and before the first write.
    db.execute_batch("BEGIN IMMEDIATE")?;
    send(&worker, json!({"action":"rebuild","root":root}));
    let opened = event(&worker, |v| v["indexState"]["rebuild"] == true)?;
    let id = opened["indexState"]["id"].as_u64().unwrap();
    assert_eq!(worker.command(&format!("pauseIndex:{id}")), "");
    db.execute_batch("COMMIT")?;
    event(&worker, |v| v["indexState"]["paused"] == true)?;
    db.execute_batch("BEGIN IMMEDIATE;ROLLBACK")?;
    send(
        &worker,
        json!({"action":"list","filter":{"query":"lake","rating":4}}),
    );
    let partial = page()?;
    assert_eq!(partial["page"]["partial"], true);
    assert_eq!(partial["page"]["total"], 1);
    assert_ne!(view()?, old);
    send(
        &worker,
        json!({"action":"edit","paths":paths,"patch":{"label":9}}),
    );
    // A delayed click on the previous scan's Stop cannot cancel this rebuild.
    assert_eq!(worker.command(&format!("stopIndex:{}", id - 1)), "");
    assert_eq!(worker.command(&format!("resumeIndex:{id}")), "");
    let indexed = page()?;
    assert!(indexed["page"]["partial"].is_null());
    let after = &indexed["page"]["files"][0];
    assert_ne!(*before, after["exif"]["sha1_head"]);
    assert_eq!(after["edits"]["rating"], 4);
    assert!(after["edits"]["label"].is_null());
    assert_eq!(page()?["page"]["files"][0]["edits"]["label"], 9);
    for rating in [json!(4), Value::Null] {
        send(&worker, json!({"action":"undo","paths":paths}));
        let value = page()?;
        assert_eq!(value["page"]["files"][0]["edits"]["rating"], rating);
        assert!(value["page"]["files"][0]["edits"]["label"].is_null());
    }
    // Stopping a paused scan must release its queued edit without
    // cancelling it. A late click on the stopped scan is harmless.
    db.execute_batch("BEGIN IMMEDIATE")?;
    send(&worker, json!({"action":"rebuild","root":root}));
    let opened = event(&worker, |v| v["indexState"]["active"] == true)?;
    let current = opened["indexState"]["id"].as_u64().unwrap();
    assert_ne!(id, current);
    worker.command(&format!("pauseIndex:{current}"));
    db.execute_batch("COMMIT")?;
    event(&worker, |v| v["indexState"]["paused"] == true)?;
    send(
        &worker,
        json!({"action":"edit","paths":paths,"patch":{"rating":3}}),
    );
    worker.command(&format!("stopIndex:{current}"));
    let stopped = event(&worker, |v| v.get("error").is_some())?;
    assert_eq!(
        stopped["error"],
        "Indexing stopped. Refresh the library to continue."
    );
    worker.command(&format!("stopIndex:{current}"));
    assert_eq!(page()?["page"]["files"][0]["edits"]["rating"], 3);
    Ok(())
}

#[test]
#[ignore = "Dedicated CI runner for an unindexed directory with 100,000 real files"]
fn cold_directory_first_page() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let seed = root.join(".seed.jpg");
    image::RgbImage::from_pixel(32, 24, image::Rgb([130, 70, 90])).save(&seed)?;
    let bytes = fs::read(&seed)?;
    fs::remove_file(&seed)?;
    for n in (0..100_000).rev() {
        fs::write(root.join(format!("img-{n:05}.jpg")), &bytes)?;
    }
    assert!(!root.join(".znsh").exists());
    let start = Instant::now();
    let worker = Studio::start();
    send(
        &worker,
        json!({"action":"open","root":root,"filter":{"children":true,"sort":"Name"}}),
    );
    let first = event(&worker, |v| v.get("page").is_some())?;
    let rows = start.elapsed().as_millis();
    let page = &first["page"];
    assert_eq!(page["partial"], true);
    assert!(page["total"].as_u64().unwrap() < 100000);
    let names = (0..48)
        .map(|n| format!("img-{n:05}.jpg"))
        .collect::<Vec<_>>();
    let visible = |v: &Value| {
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["path"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(visible(page), names);
    let mut first_image = None;
    for expected in &names {
        let next = event(&worker, |v| {
            v.get("thumbnail").is_some() || v.get("page").is_some()
        })?;
        first_image.get_or_insert(start.elapsed().as_millis());
        assert_eq!(next["revision"], page["revision"]);
        assert_eq!(next["path"].as_str(), Some(expected.as_str()));
        assert!(next["thumbnail"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,"));
    }
    let ready = start.elapsed().as_millis();
    let first_image = first_image.unwrap();
    let final_page = loop {
        let v = event(&worker, |v| {
            v.get("page").is_some() || v.get("indexState").is_some()
        })?;
        if v.get("page").is_some() {
            break v["page"].clone();
        }
    };
    let full = start.elapsed().as_millis();
    assert_eq!(final_page["total"], 100_000);
    assert_eq!(visible(&final_page), names);
    let report = json!({"input":"100000 independent 32x24 JPEG files in a new folder",
        "surface":"Studio IPC, excludes shell layout and presentation","rowsMs":rows,
        "firstThumbnailMs":first_image,"all48ThumbnailsMs":ready,"completedMs":full,
        "targetMs":1000,"withinTarget":ready<=1000});
    println!("{report}");
    if let Some(path) = std::env::var_os("NX_COLD_OPEN_REPORT") {
        fs::write(path, serde_json::to_vec_pretty(&report)?)?;
    }
    ensure!(ready <= 1000, "First 48 thumbnails took {ready} ms");
    Ok(())
}

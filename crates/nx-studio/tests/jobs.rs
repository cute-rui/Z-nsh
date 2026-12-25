use anyhow::{ensure, Result};
use nx_studio::{
    catalog::{Catalog, Filter},
    imaging::Output,
    jobs::Import,
    Studio,
};
use serde_json::{json, Value};
use std::{
    fs,
    time::{Duration, Instant},
};

#[test]
fn ingest_verifies_a_second_copy_and_follows_the_paired_sidecar() -> Result<()> {
    let card = tempfile::tempdir()?;
    let root = tempfile::tempdir()?;
    let spare = tempfile::tempdir()?;
    let input = card.path().join("Trip.jpg");
    image::RgbImage::from_pixel(12, 16, image::Rgb([29, 70, 123])).save(&input)?;
    fs::write(card.path().join("trip.NEF"), b"paired original")?;
    nx_core::write_sidecar(
        &input.with_extension("nxs"),
        br#"{"schema":2,"editor":"Test","rating":5}"#,
    )?;
    let plan = Import {
        source: card.path().into(),
        backup: Some(spare.path().into()),
        folder: "Travel/{date}".into(),
        template: "{stem}".into(),
        edits: json!({"author":"Alice","label":9}),
        ..Default::default()
    };
    let mut library = Catalog::open(root.path())?;
    assert_eq!(plan.summary()?["files"], 2);
    assert_eq!(library.import(&plan, |_, _| true)?["imported"], 2);
    for name in ["Trip.jpg", "Trip.NEF", "Trip.nxs"] {
        let file = format!("Travel/undated/{name}");
        assert_eq!(
            fs::read(spare.path().join(&file))?,
            fs::read(
                card.path()
                    .join(if name == "Trip.NEF" { "trip.NEF" } else { name })
            )?
        );
        assert!(root.path().join(file).exists());
    }
    assert_eq!(library.import(&plan, |_, _| true)?["imported"], 0);
    let page = library.page(&Filter {
        children: true,
        ..Default::default()
    })?;
    assert_eq!(page["total"], 2);
    for asset in page["files"].as_array().unwrap() {
        assert_eq!(asset["linked"], true);
        assert_eq!(asset["edits"]["rating"], 5);
        assert_eq!(asset["edits"]["label"], 9);
        assert_eq!(asset["edits"]["author"], "Alice");
    }
    assert!(root.path().join(".znsh/import-report.json").is_file());
    Ok(())
}

#[test]
fn export_queue_retains_settings_cancels_and_retries_after_reopen() -> Result<()> {
    let root = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let file = root.path().join("snow.jpg");
    image::RgbImage::from_pixel(30, 24, image::Rgb([99, 87, 76])).save(&file)?;
    let original = fs::read(&file)?;
    let mut library = Catalog::open(root.path())?;
    library.scan(|_| true)?;
    let options = Output {
        format: "tiff16".into(),
        size: "percent".into(),
        length: 50,
        ..Default::default()
    };
    let items = ["snow.jpg".into()];
    library.enqueue(&items, out.path(), "{stem}", &options)?;
    drop(library);
    let library = Catalog::open(root.path())?;
    let mut calls = 0;
    assert_eq!(
        library.run_queue(|_, _| {
            calls += 1;
            calls < 2
        })?,
        0
    );
    assert_eq!(library.jobs()?[0]["state"], "cancelled");
    assert_eq!(fs::read_dir(out.path())?.count(), 0);
    library.change_job(1, true)?;
    fs::remove_file(&file)?;
    assert_eq!(library.run_queue(|_, _| true)?, 0);
    assert_eq!(library.jobs()?[0]["state"], "failed");
    assert_eq!(fs::read_dir(out.path())?.count(), 0);
    fs::write(&file, &original)?;
    fs::write(out.path().join("snow.tif"), b"existing")?;
    library.change_job(1, true)?;
    assert_eq!(library.run_queue(|_, _| true)?, 1);
    assert_eq!(library.jobs()?[0]["state"], "completed");
    assert_eq!(fs::read(out.path().join("snow.tif"))?, b"existing");
    assert_eq!(
        image::image_dimensions(out.path().join("snow_2.tif"))?,
        (15, 12)
    );
    assert_eq!(fs::read(file)?, original);
    Ok(())
}

fn receive(worker: &Studio, request: Value, key: &str) -> Result<Value> {
    assert_eq!(worker.command(&request.to_string()), "");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        ensure!(
            Instant::now() < deadline,
            "Worker did not respond to {request}"
        );
        let data = worker.command("poll");
        if data.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let event = serde_json::from_str::<Value>(&data)?;
        ensure!(key == "error" || event["error"].is_null(), "{event}");
        if let Some(value) = event.get(key) {
            return Ok(value.clone());
        }
    }
}

#[test]
fn studio_worker_opens_edits_previews_and_applies_an_adjustment_set() -> Result<()> {
    let root = tempfile::tempdir()?;
    image::RgbImage::from_pixel(24, 8, image::Rgb([30, 40, 50]))
        .save(root.path().join("sun.jpg"))?;
    let worker = Studio::start();
    let paths = ["sun.jpg"];
    let page = receive(&worker, json!({"action":"open","root":root.path()}), "page")?;
    assert_eq!(page["total"], 1);
    let patch = json!({"rating":3,"adjust":{"exposure":0.5}});
    let page = receive(
        &worker,
        json!({"action":"edit","paths":paths,"patch":patch}),
        "page",
    )?;
    assert_eq!(page["files"][0]["edits"]["rating"], 3);
    let command = |action: &str, name: &str, token: &str, key: &str| {
        receive(
            &worker,
            json!({"action":action,"root":root.path(),"paths":paths,"name":name,"token":token}),
            key,
        )
    };
    command("savePreset", "Light", "", "page")?;
    let list = receive(
        &worker,
        json!({"action":"presetList","root":root.path(),"pattern":"LiGh"}),
        "presetList",
    )?;
    assert_eq!(list["items"], json!(["Light.nxa"]));
    let file = root.path().join("presets/Light.nxa");
    let saved = fs::read(&file)?;
    let contents: Value = serde_json::from_slice(&saved)?;
    assert!(contents.get("rating").is_none());
    command("reset", "", "", "page")?;
    let review = command("reviewPreset", "Light.nxa", "", "presetReview")?;
    assert_eq!(review["groups"], 1);
    assert_eq!(review["fields"], json!(["exposure = 0.5"]));
    let token = review["token"].as_str().unwrap();
    assert!(command("savePreset", "light", "", "error")?
        .as_str()
        .unwrap()
        .contains("already exists"));
    fs::write(&file, br#"{"schema":1,"name":"Light","styleId":"missing"}"#)?;
    assert!(command("reviewPreset", "Light.nxa", "", "presetReview")?["problem"].is_string());
    for action in ["applyPreset", "replacePreset"] {
        assert!(command(action, "Light.nxa", token, "error")?
            .as_str()
            .unwrap()
            .contains("changed"));
    }
    fs::write(&file, &saved)?;
    let page = command("applyPreset", "Light.nxa", token, "page")?;
    let edits = &page["files"][0]["edits"];
    assert_eq!(edits["adjust"]["exposure"], 0.5);
    assert_eq!(edits["rating"], 3);
    assert!(command("replacePreset", "Light.nxa", token, "error")?
        .as_str()
        .unwrap()
        .contains("changed"));
    let viewer = receive(&worker, json!({"action":"view","paths":paths}), "viewer")?;
    let pair = receive(
        &worker,
        json!({"action":"view","paths":paths,"compare":true}),
        "viewer",
    )?;
    assert_eq!(pair.as_array().unwrap().len(), 2);
    assert_eq!(pair[0]["before"], true);
    assert_eq!(pair[1]["before"], false);
    assert_eq!(pair[1], viewer[0]);
    assert_ne!(pair[0]["frame"]["src"], pair[1]["frame"]["src"]);
    let frame = &viewer[0]["frame"];
    assert_eq!(frame["width"], 24);
    assert_eq!(
        frame["histogram"][0]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .sum::<u64>(),
        192
    );
    assert!(frame["src"]
        .as_str()
        .unwrap()
        .starts_with("data:image/jpeg;base64,"));
    let undone = command("undo", "", "", "page")?;
    assert!(undone["files"][0]["edits"]["adjust"]["exposure"].is_null());
    let review = command("reviewPreset", "Light.nxa", "", "presetReview")?;
    command(
        "replacePreset",
        "Light.nxa",
        review["token"].as_str().unwrap(),
        "page",
    )?;
    let replaced: Value = serde_json::from_slice(&fs::read(file)?)?;
    assert_eq!(replaced["adjust"], json!({}));
    Ok(())
}

#[test]
fn isolated_export_uses_the_queued_snapshot_and_rejects_traversal() -> Result<()> {
    use std::process::{Command, Stdio};
    let root = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let source = root.path().join("sample.jpg");
    image::RgbImage::from_pixel(50, 24, image::Rgb([8, 98, 34])).save(&source)?;
    let before = fs::read(&source)?;
    for (file, allowed) in [("sample.jpg", true), ("../sample.jpg", false)] {
        let stage = out
            .path()
            .join(if allowed { "image.tif" } else { "invalid.tif" });
        let job = nx_studio::jobs::Export {
            source: file.into(),
            destination: out.path().join("final.tif"),
            document: json!({"schema":2,"editor":"Z/2","orientation":"Rotate90"}),
            options: Output {
                format: "tiff16".into(),
                ..Default::default()
            },
        };
        let mut child = Command::new(env!("CARGO_BIN_EXE_nxexport"))
            .arg("--snapshot")
            .arg(&stage)
            .stdin(Stdio::piped())
            .spawn()?;
        serde_json::to_writer(child.stdin.take().unwrap(), &(root.path(), &job))?;
        assert_eq!(child.wait()?.success(), allowed);
        assert_eq!(stage.exists(), allowed);
        assert!(!job.destination.exists());
        if allowed {
            assert_eq!(image::image_dimensions(stage)?, (24, 50))
        }
    }
    assert_eq!(fs::read(source)?, before);
    Ok(())
}

#[test]
fn library_commands_and_exports_use_independent_connections() -> Result<()> {
    let root = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    image::RgbImage::from_pixel(160, 80, image::Rgb([80, 29, 77]))
        .save(root.path().join("test.jpg"))?;
    let worker = Studio::start();
    receive(&worker, json!({"action":"open","root":root.path()}), "page")?;
    let paths = ["test.jpg"];
    for command in [
        json!({"action":"export","target":out.path(),"paths":paths,"output":{"format":"tiff16"}}),
        json!({"action":"edit","paths":paths,"patch":{"orientation":"Rotate90"}}),
    ] {
        assert_eq!(worker.command(&command.to_string()), "");
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let (mut edited, mut finished) = (false, false);
    while !(edited && finished) {
        ensure!(Instant::now() < deadline, "Missing edit or export event");
        let data = worker.command("poll");
        if data.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let event: Value = serde_json::from_str(&data)?;
        ensure!(event["error"].is_null(), "{event}");
        edited |= event["page"]["files"][0]["edits"]["orientation"] == "Rotate90";
        if event["exporting"] == false {
            assert_eq!(event["jobs"][0]["state"], "completed", "{event}");
            assert_eq!(event["done"], 1);
            finished = true;
        }
    }
    assert_eq!(
        image::image_dimensions(out.path().join("test.tif"))?,
        (160, 80)
    );
    loop {
        let jobs: Value = serde_json::from_str(&worker.command("libraryTasks"))?;
        if jobs[0]["state"] == "done" {
            assert_eq!(jobs[0]["name"], "Rotate");
            assert_eq!(jobs[0]["done"], 1);
            break;
        }
        ensure!(Instant::now() < deadline, "Missing task status");
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[test]
fn preview_worker_prepares_both_sizes_and_reports_cache_use() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    for name in ["first.jpg", "second.jpg"] {
        image::RgbImage::from_pixel(26, 24, image::Rgb([78, 29, 20])).save(root.join(name))?;
    }
    fs::write(root.join("missing.jpg"), b"not decodable")?;
    let worker = Studio::start();
    let page = receive(&worker, json!({"action":"open","root":root}), "page")?;
    assert_eq!(worker.command(r#"{"action":"previews"}"#), "");
    let mut visible = 0;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        ensure!(Instant::now() < deadline, "Missing preview completion");
        let data = worker.command("poll");
        if data.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let event: Value = serde_json::from_str(&data)?;
        ensure!(event["error"].is_null(), "{event}");
        if event["thumbnail"].is_string() {
            assert_eq!(event["revision"], page["revision"]);
            visible += 1;
        }
        if event["preparing"] == false {
            assert_eq!(event["skipped"], 1);
            assert_eq!(event["done"], 3);
            let db = rusqlite::Connection::open(root.join(".znsh/library.db"))?;
            let (count, bytes): (i64, u64) =
                db.query_row("SELECT count(*),sum(bytes) FROM cache", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
            assert_eq!(count, 4);
            assert_eq!(event["cacheBytes"], bytes);
            break;
        }
    }
    assert_eq!(visible, 2);
    let library = Catalog::open(root)?;
    library.cache_limit(0)?;
    assert_eq!(library.usage()?, 0);
    assert_eq!(fs::read_dir(root.join(".znsh/Cache"))?.count(), 0);
    Ok(())
}

#[test]
fn import_conflicts_card_templates_presets_and_recovery() -> Result<()> {
    use nx_studio::jobs::Collision;
    let card = tempfile::tempdir()?;
    let root = tempfile::tempdir()?;
    fs::write(card.path().join("image.jpg"), b"new photo")?;
    fs::write(card.path().join("image.NEF"), b"raw")?;
    let folder = root.path().join("A");
    fs::create_dir(&folder)?;
    let old = folder.join("image.jpg");
    fs::write(&old, b"old photo")?;
    let mut db = Catalog::open(root.path())?;
    db.scan(|_| true)?;
    let mut plan = Import {
        source: card.path().to_owned(),
        folder: "{card}".into(),
        card: "A".into(),
        collision: Collision::Skip,
        ..Default::default()
    };
    let skipped = db.import(&plan, |_, _| true)?;
    assert_eq!(skipped["imported"], 0);
    assert!(!folder.join("image.NEF").exists());
    plan.collision = Collision::Replace;
    assert_eq!(db.import(&plan, |_, _| true)?["failed"], 2);
    assert_eq!(fs::read(&old)?, b"old photo");
    plan.collision = Collision::Rename;
    assert_eq!(db.import(&plan, |_, _| true)?["imported"], 2);
    assert_eq!(fs::read(folder.join("image_2.NEF"))?, b"raw");
    assert_eq!(fs::read(folder.join("image_2.jpg"))?, b"new photo");
    plan.collision = Collision::Replace;
    plan.confirmed = true;
    plan.preset = "Sun".into();
    fs::create_dir(root.path().join("presets"))?;
    fs::write(
        root.path().join("presets/Sun.nxa"),
        br#"{"schema":1,"name":"Sun","adjust":{"exposure":0.5}}"#,
    )?;
    assert_eq!(db.import(&plan, |_, _| true)?["imported"], 2);
    assert_eq!(fs::read(&old)?, b"new photo");
    let doc = nx_core::sidecar_value(&fs::read(folder.join("image.nxs"))?)?;
    assert_eq!(doc["adjust"]["exposure"], 0.5);
    let items = db.local_trash()?;
    assert_eq!(items[0]["path"], "A/image.jpg");
    fs::write(card.path().join("image.jpg"), b"third photo")?;
    assert_eq!(db.import(&plan, |_, _| true)?["failed"], 1);
    assert_eq!(fs::read(&old)?, b"new photo");
    assert!(db.restore_local(items[0]["id"].as_str().unwrap()).is_err());
    plan.card = "../unsafe".into();
    assert!(plan.summary().is_err());
    Ok(())
}

#[test]
fn shared_cache_import_is_limited_to_reviewed_media() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cache = tempfile::tempdir()?;
    let folder = cache.path().join("nsh-shared-files");
    let mut chosen = Vec::new();
    for (index, name) in ["first", "second", "unrelated"].iter().enumerate() {
        let dir = folder.join(name);
        fs::create_dir_all(&dir)?;
        let file = dir.join("same.jpg");
        image::RgbImage::from_pixel(8, 8, image::Rgb([index as u8 * 80, 20, 50])).save(&file)?;
        fs::write(file.with_extension("nxs"), "unexpected sidecar")?;
        if index < 2 {
            chosen.push(file.to_string_lossy().into_owned());
        }
    }
    let mut catalog = Catalog::open(root.path())?;
    let report = catalog.import_shared(&chosen, |_, _| true)?;
    assert_eq!(report["total"], 2);
    assert_eq!(report["imported"], 2);
    let page = catalog.page(&Filter {
        children: true,
        ..Default::default()
    })?;
    assert_eq!(page["total"], 2);
    for item in page["files"].as_array().unwrap() {
        assert!(item["path"]
            .as_str()
            .unwrap()
            .starts_with("Pictures/Shared/"));
        assert!(item["problem"].is_null());
    }
    for missing in [
        chosen[0].replace(".jpg", ".nxs"),
        chosen[0].replace("first", "expired"),
        chosen[1].clone(),
    ] {
        assert!(catalog
            .import_shared(&[missing, chosen[1].clone()], |_, _| true)
            .is_err());
    }
    Ok(())
}

#[test]
fn phone_settings_are_reviewable_bounded_and_survive_desktop_saves() -> Result<()> {
    use nx_studio::preferences::PhoneSettings;
    let root = tempfile::tempdir()?;
    let worker = Studio::start();
    receive(&worker, json!({"action":"open","root":root.path()}), "page")?;
    let phone = json!({"version":1,"language":"中文","quality":5,"reserve":128,"count":3,"interval":10,"grid":true});
    let encoded = receive(
        &worker,
        json!({"action":"exportPhoneSettings","patch":phone}),
        "phoneExport",
    )?;
    assert_eq!(
        serde_json::from_str::<Value>(encoded.as_str().unwrap())?,
        phone
    );
    let review = receive(
        &worker,
        json!({"action":"reviewPhoneSettings","patch":phone}),
        "phoneReview",
    )?;
    assert_eq!(review, phone);
    assert!(!root.path().join("settings/workstation.json").exists());
    receive(
        &worker,
        json!({"action":"phoneSettings","patch":review}),
        "preferences",
    )?;
    receive(
        &worker,
        json!({"action":"preferences","patch":{"language":"日本語","grid":"Map"}}),
        "message",
    )?;
    let prefs = Catalog::open(root.path())?.preferences()?;
    let saved = prefs.companion.unwrap();
    assert_eq!((saved.quality, saved.interval), (5, 10));
    assert_eq!(saved.language, "日本語");
    for (key, value) in [
        ("token", json!("private")),
        ("camera", json!("address")),
        ("root", json!("/data")),
        ("version", json!(2)),
        ("count", json!(0)),
        ("interval", json!(90000)),
    ] {
        let mut bad = phone.clone();
        bad[key] = value;
        if let Ok(settings) = serde_json::from_value::<PhoneSettings>(bad) {
            assert!(settings.validate().is_err());
        }
    }
    Ok(())
}

#[test]
fn queued_edit_survives_process_exit_and_requires_explicit_recovery() -> Result<()> {
    if let Some(path) = std::env::var_os("NX_CI_DRAFT_CHILD") {
        let root = std::path::PathBuf::from(path);
        let worker = Studio::start();
        receive(
            &worker,
            json!({"action":"open","root":root,"durable":true}),
            "page",
        )?;
        // Hold the sole SQLite writer to keep the catalog thread busy.
        let _lock = rusqlite::Connection::open(root.join(".znsh/library.db"))?;
        _lock.execute_batch("BEGIN IMMEDIATE")?;
        assert_eq!(
            worker.command(
                &json!({"action":"edit","paths":["still.jpg"],"patch":{"rating":5}}).to_string()
            ),
            ""
        );
        assert_eq!(worker.command(&json!({"action":"edit","root":root,"durable":true,"paths":["still.jpg"],"patch":{"label":9}}).to_string()),"");
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let mut inbox = fs::read_dir(root.join(".znsh/edit-inbox"))?;
            if inbox.any(|file| {
                file.unwrap()
                    .path()
                    .extension()
                    .is_some_and(|e| e == "json")
            }) {
                // Skip normal shutdown and all destructors, including the DB lock.
                std::process::exit(42);
            }
            ensure!(Instant::now() < deadline, "Edit was not staged");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let path = root.join("still.jpg");
    image::RgbImage::new(12, 12).save(&path)?;
    let before = fs::read(&path)?;
    let result = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "queued_edit_survives_process_exit_and_requires_explicit_recovery",
        ])
        .env("NX_CI_DRAFT_CHILD", &root)
        .status()?;
    assert_eq!(result.code(), Some(42));
    let worker = Studio::start();
    let name = receive(
        &worker,
        json!({"action":"open","root":root,"durable":true}),
        "pendingDraft",
    )?;
    assert!(!name.as_str().unwrap().is_empty());
    let review = receive(
        &worker,
        json!({"action":"reviewDraft","root":root,"name":name}),
        "draftReview",
    )?;
    assert_eq!(review["count"], 1);
    assert!(!root.join("still.nxs").exists());
    let next = receive(
        &worker,
        json!({"action":"applyDraft","root":root,"name":name,"token":review["token"]}),
        "pendingDraft",
    )?;
    assert_eq!(next, "");
    let page = receive(&worker, json!({"action":"list"}), "page")?;
    assert_eq!(page["files"][0]["edits"]["label"], 9);
    assert_ne!(page["files"][0]["edits"]["rating"], 5);
    assert_eq!(fs::read(&path)?, before);
    Ok(())
}

#[test]
#[ignore = "PR job supplies two standalone executables"]
fn private_image_plugins_survive_crashes_and_require_fresh_review() -> Result<()> {
    use sha2::{Digest, Sha256};
    let install = tempfile::tempdir()?;
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let file = root.join("portrait.jpg");
    image::RgbImage::from_pixel(24, 12, image::Rgb([195, 147, 33])).save(&file)?;
    let original = fs::read(&file)?;
    let worker = Studio::start();
    receive(&worker, json!({"action":"open","root":root}), "page")?;
    let service = install.path().join("report.nxsvc");
    let output = install.path().join("paper.nxout");
    let destination = root.join("proof.png");
    let manifest = |path: &std::path::Path,
                    program: &str,
                    format: &str,
                    version: &str|
     -> Result<()> {
        let digest = format!(
            "{:x}",
            Sha256::digest(fs::read(install.path().join(program))?)
        );
        fs::write(path,json!({"schema":1,"name":"Paper","version":version,"executable":program,"sha256":digest,"format":format}).to_string())?;
        Ok(())
    };
    let inspect = |manifest: &std::path::Path, copy: Option<&std::path::Path>| {
        receive(
            &worker,
            json!({"action":"inspectPlugin","paths":["portrait.jpg"],
            "tool":{"program":manifest,"copy":copy.unwrap_or(std::path::Path::new(""))}}),
            "plugin",
        )
    };
    let run = |preview: &Value| {
        receive(
            &worker,
            json!({"action":"runPlugin","root":root,"paths":["portrait.jpg"],"token":preview["token"]}),
            "pluginReport",
        )
    };
    fs::copy(std::env::var("NX_PLUGIN")?, install.path().join("worker"))?;
    fs::copy(
        std::env::var("NX_FAILED_PLUGIN")?,
        install.path().join("failed"),
    )?;
    manifest(&output, "failed", "png", "0.1")?;
    let crash = inspect(&output, Some(&destination))?;
    assert!(run(&crash)
        .unwrap_err()
        .to_string()
        .contains("Plug-in failed"));
    assert!(!destination.exists());

    manifest(&service, "worker", "receipt", "1.0")?;
    let review = inspect(&service, None)?;
    manifest(&service, "worker", "receipt", "1.1")?;
    assert!(run(&review)
        .unwrap_err()
        .to_string()
        .contains("Review the plug-in again"));
    let next = inspect(&service, None)?;
    assert_eq!(next["version"], "1.1");
    assert_eq!(run(&next)?["receipt"], "24 × 12 pixels");
    assert!(run(&next).is_err());

    manifest(&output, "worker", "png", "1.1")?;
    let review = inspect(&output, Some(&destination))?;
    fs::write(&destination, b"existing")?;
    assert!(run(&review).is_err());
    assert_eq!(fs::read(&destination)?, b"existing");
    fs::remove_file(&destination)?;
    assert_eq!(
        run(&inspect(&output, Some(&destination))?)?["saved"],
        json!(destination)
    );
    let gray = image::open(&destination)?;
    assert_eq!((gray.width(), gray.height()), (24, 12));
    assert_eq!(gray.color().channel_count(), 1);
    assert_eq!(fs::read(&file)?, original);
    fs::copy(&service, root.join("unsafe.nxsvc"))?;
    assert!(inspect(&root.join("unsafe.nxsvc"), None).is_err());
    fs::copy(install.path().join("failed"), install.path().join("worker"))?;
    assert!(inspect(&service, None).is_err());
    Ok(())
}

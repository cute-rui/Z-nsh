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
        ensure!(event["error"].is_null(), "{event}");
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
    for action in ["savePreset", "reset", "applyPreset"] {
        let page = receive(
            &worker,
            json!({"action":action,"paths":paths,"name":"Light"}),
            "page",
        )?;
        assert_eq!(
            page["files"][0]["edits"]["adjust"]["exposure"].as_f64(),
            (action != "reset").then_some(0.5)
        );
    }
    let viewer = receive(&worker, json!({"action":"view","paths":paths}), "viewer")?;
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
    Ok(())
}

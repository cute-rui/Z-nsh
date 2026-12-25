//! The dedicated Linux PR job places nxraw next to this executable,
//! exactly where an installed workstation locates its decoder.
#![cfg(target_os = "linux")]

#[path = "../../nx-raw/tests/support/mod.rs"]
mod sensor;
use anyhow::{Context, Result};
use nx_studio::catalog::Catalog;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, time::Instant};

fn fingerprint(path: &Path) -> Result<Vec<u8>> {
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(hash.finalize().to_vec())
}

fn frame(catalog: &Catalog, name: &str, edge: u32) -> Result<Value> {
    let value = catalog.preview(name, edge, false)?;
    let size = if edge == 0 { 10_000 } else { edge };
    assert_eq!(value["width"], size);
    assert_eq!(value["height"], size);
    assert!(value["src"]
        .as_str()
        .is_some_and(|s| s.starts_with("data:image/jpeg;base64,")));
    let hist = value["histogram"]
        .as_array()
        .context("Missing preview histogram")?;
    assert_eq!(hist.len(), 4);
    for channel in hist {
        let total: u64 = channel
            .as_array()
            .context("Missing histogram channel")?
            .iter()
            .map(|v| v.as_u64().unwrap())
            .sum();
        assert_eq!(total, u64::from(size).pow(2));
    }
    Ok(value)
}

// Measure actual changed edits, including the JPEG, histogram and cache write.
// This workload has a different budget from full-resolution inspection.
fn slider_latency() -> Result<Value> {
    let tmp = tempfile::tempdir()?;
    let name = "slide.jpg";
    image::RgbImage::from_fn(6000, 4000, |x, y| {
        image::Rgb([(x / 24) as u8, (y / 16) as u8, ((x + y) / 40) as u8])
    })
    .save(tmp.path().join(name))?;
    let mut catalog = Catalog::open(tmp.path())?;
    catalog.scan(|_| true)?;
    let mut previous = catalog.preview(name, 2048, false)?;
    let mut samples = vec![];
    for exposure in [-0.7, 0.3, 0.8] {
        let start = Instant::now();
        catalog.edit(
            &[name.into()],
            &json!({"adjust":{"exposure":exposure}}),
            "edit",
        )?;
        let next = catalog.preview(name, 2048, false)?;
        samples.push(start.elapsed().as_micros());
        assert_eq!(next["width"], 2048);
        assert!(previous["histogram"] != next["histogram"]);
        previous = next;
    }
    samples.sort_unstable();
    Ok(
        json!({"input":"24 MP JPEG", "edge":2048,"samplesUs":samples, "medianUs":samples[1],
        "targetUs":80000, "withinTarget":samples[1]<=80_000}),
    )
}

#[test]
#[ignore = "100 MP release fixture with the installed decoder on a dedicated PR runner"]
fn raw_catalog_edit_and_inspect() -> Result<()> {
    let start = Instant::now();
    let root = tempfile::tempdir()?;
    let name = "chart.dng";
    let source = root.path().join(name);
    sensor::bayer(&source, 10_000, 10_000, false)?;
    let original = fingerprint(&source)?;
    let mut catalog = Catalog::open(root.path())?;
    assert_eq!(catalog.scan(|_| true)?, 1);
    let loaded = Instant::now();
    let before = frame(&catalog, name, 2048)?;
    let opened = Instant::now();
    let patch = json!({"adjust":{"exposure":0.3,"contrast":8,"nr":{"luma":10,"chroma":15},
        "sharpen":{"amount":40,"radius":1.25,"threshold":2}}});
    assert_eq!(catalog.edit(&[name.into()], &patch, "edit")?, 1);
    let edited = frame(&catalog, name, 2048)?;
    let adjusted = Instant::now();
    assert!(before["histogram"] != edited["histogram"]);
    drop(before);
    drop(catalog);
    let catalog = Catalog::open(root.path())?;
    let reopened = frame(&catalog, name, 2048)?;
    assert!(reopened == edited);
    drop(reopened);
    drop(edited);
    let zoom = Instant::now();
    let full = frame(&catalog, name, 0)?;
    let inspected = Instant::now();
    assert_eq!(original, fingerprint(&source)?);
    let preview_bytes = full["src"].as_str().unwrap().len();
    drop(full);
    drop(catalog);
    let slider = slider_latency()?;
    let report = json!({
        "input":"Uncompressed RGGB DNG", "pixels":100_000_000, "edit":patch,
        "openPreviewMs":(opened-loaded).as_millis(), "editPreviewMs":(adjusted-opened).as_millis(),
        "reopenPreviewMs":(zoom-adjusted).as_millis(), "fullResolutionMs":(inspected-zoom).as_millis(),
        "fullResolutionPreviewBytes":preview_bytes,"interactiveEdit":slider,
        "totalMs":start.elapsed().as_millis()
    });
    fs::write(
        std::env::var("NX_RAW_CATALOG_REPORT")?,
        serde_json::to_vec(&report)?,
    )?;
    Ok(())
}

#[test]
#[ignore = "100 full-size 24 MP exports using the release queue and installed nxexport"]
fn full_size_batch() -> Result<()> {
    use image::ImageDecoder;
    use nx_studio::imaging::Output;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let dest = tempfile::tempdir()?;
    let sources: Vec<_> = (0..100).map(|n| format!("frame-{n:03}.jpg")).collect();
    let source = root.join(&sources[0]);
    image::RgbImage::from_fn(6000, 4000, |x, y| {
        image::Rgb([(x / 24) as u8, (y / 16) as u8, ((x + y) / 40) as u8])
    })
    .save(&source)?;
    for path in &sources[1..] {
        fs::copy(&source, root.join(path))?;
    }
    let input = fingerprint(&source)?;
    let mut catalog = Catalog::open(root)?;
    assert_eq!(catalog.scan(|_| true)?, sources.len());
    let edits = json!({"adjust":{"exposure":0.3,"contrast":8},"label":9});
    assert_eq!(catalog.edit(&sources, &edits, "edit")?, sources.len());
    let options = Output {
        keep_xmp: true,
        space: "sRGB".into(),
        ..Default::default()
    };
    let available = std::thread::available_parallelism()?.get();
    let start = Instant::now();
    catalog.enqueue(&sources, dest.path(), "{stem}", &options)?;
    let done = catalog.run_queue(|_, _| true)?;
    let elapsed = start.elapsed().as_millis();
    let report = json!({
        "input":"100 separate JPEGs of the same synthetic gradient",
        "width":6000,"height":4000,"edits":edits,"quality":options.quality,
        "availableProcessors":available,"encoderWorkers":available.min(8),
        "completed":done,"queued":sources.len(),"elapsedMs":elapsed,
        "targetMs":90_000,"referenceWorkers":8,"withinTarget":elapsed <= 90_000
    });
    println!("{report}");
    if let Some(path) = std::env::var_os("NX_BATCH_REPORT") {
        fs::write(path, serde_json::to_vec_pretty(&report)?)?;
    }
    assert_eq!(done, sources.len(), "{}", catalog.jobs()?);
    assert_eq!(fs::read_dir(dest.path())?.count(), sources.len());
    for name in &sources {
        let output = dest.path().join(name);
        assert_eq!(image::image_dimensions(&output)?, (6000, 4000));
        assert_eq!(fingerprint(&root.join(name))?, input);
    }
    // Decode both ends of the queue outside the timer. Check the actual
    // markers and visible exposure change as well as the sidecar content.
    for name in [&sources[0], sources.last().unwrap()] {
        let bytes = fs::read(dest.path().join(name))?;
        let mut decoder = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&bytes))?;
        assert!(!decoder.icc_profile()?.unwrap().is_empty());
        let packet = fs::read(root.join(name).with_extension("nxs"))?;
        assert!(bytes.windows(packet.len()).any(|window| window == packet));
        if available >= 2 {
            assert!(bytes.windows(2).any(|w| w == [0xff, 0xdd]));
        }
        let output = image::load_from_memory(&bytes)?.into_rgb8();
        assert!(output[(3000, 2000)][0] > 130);
    }
    if available >= 8 {
        assert!(
            elapsed <= 90_000,
            "Batch exceeded 90 seconds on eight encoder workers"
        );
    }
    Ok(())
}

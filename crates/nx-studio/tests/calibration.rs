use anyhow::Result;
use nx_studio::calibration::{fit, sample, verify, verify_suite, STYLES};
use serde_json::json;
use std::{fs, path::Path};
use tiff::encoder::{colortype::RGB16, TiffEncoder};

fn write(path: &Path, data: &[u16], repeat: usize, height: u32) -> Result<()> {
    let file = fs::File::create(path)?;
    let mut encoder = TiffEncoder::new(file)?;
    let mut image = encoder.new_image::<RGB16>((repeat * data.len() / 3) as u32, height)?;
    image.rows_per_strip(16)?;
    let block = data.repeat(16 * repeat);
    while image.next_strip_sample_count() != 0 {
        let n = image.next_strip_sample_count() as usize;
        image.write_strip(&block[..n])?;
    }
    image.finish()?;
    Ok(())
}

fn collect(dir: &Path, large: bool) -> Result<()> {
    for (style, order) in STYLES
        .into_iter()
        .zip([[0, 1, 2], [1, 2, 0], [2, 0, 1], [0, 2, 1]])
    {
        let mut pairs = vec![];
        for shot in 0..9u16 {
            let input = format!("{shot}.tif");
            let target = format!("{shot}-{style}.tif");
            let mut pixels = vec![shot, shot, shot];
            for i in 0..=64 {
                let p = ((i * 65535 + 32) / 64) as u16;
                let d = p.min(65535 - p);
                pixels.extend([p, p, p, p - d, p + d, p, p, p - d, p + d]);
            }
            let output: Vec<_> = pixels
                .chunks_exact(3)
                .flat_map(|p| order.map(|i| p[i]))
                .collect();
            let (repeat, rows) = match (large, shot) {
                (false, _) => (1, 1),
                (true, 0) => (35, 6600),
                (true, _) => (10, 1080),
            };
            if !dir.join(&input).exists() {
                write(&dir.join(&input), &pixels, repeat, rows)?;
            }
            write(&dir.join(&target), &output, repeat, rows)?;
            pairs.push(
                json!({"input":input,"target":target,"parameters":{"shot":shot,"style":style}}),
            );
        }
        fs::write(
            dir.join(format!("{style}.json")),
            json!({"version":"fixture-v1","camera":"synthetic RGB permutations","samples":pairs})
                .to_string(),
        )?;
        sample(dir, style)?;
    }
    Ok(())
}

#[test]
#[ignore = "Dedicated PR runner with large uncompressed TIFFs"]
fn four_style_fit_budget() -> Result<()> {
    use std::time::{Duration, Instant};
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    collect(dir, true)?;
    let start = Instant::now();
    for style in STYLES {
        fit(dir, style)?;
    }
    let elapsed = start.elapsed();
    let suite = verify_suite(dir)?;
    let report = json!({"fixture":"Generated RGB16 permutations","styles":4,"shotsPerStyle":9,
        "largestPixels":6860*6600,"pixelsPerStyle":6860*6600+8*1960*1080,
        "fitMs":elapsed.as_millis(),"budgetMs":60000,"verifyMs":(start.elapsed()-elapsed).as_millis(),
        "profiles":suite["profiles"]});
    println!("{report}");
    fs::write(
        std::env::var("NX_FIT_REPORT")?,
        serde_json::to_vec_pretty(&report)?,
    )?;
    assert!(elapsed <= Duration::from_secs(60));
    Ok(())
}

// Use the same worker as the desktop examiner. The selected files are
// evidence supplied by the user. Reviewing them must leave them untouched.
fn review(dir: &Path, expected: &serde_json::Value) -> Result<()> {
    use std::time::{Duration, Instant};
    let library = tempfile::tempdir()?;
    let studio = nx_studio::Studio::start();
    let source = dir.join("color-profiles/standard.json");
    fs::remove_file(dir.join("suite-report.json"))?;
    for id in STYLES {
        fs::remove_file(dir.join(format!("{id}-report.json")))?;
    }
    let request = |action: &str, token: &str, key: &str| -> Result<serde_json::Value> {
        let mut cmd = json!({"action":action,"root":library.path(),"token":token});
        if action != "open" {
            cmd["target"] = json!(source);
        }
        assert_eq!(studio.command(&cmd.to_string()), "");
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(30), "Missing {key}");
            let message = studio.command("poll");
            if message.is_empty() {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let event: serde_json::Value = serde_json::from_str(&message)?;
            if let Some(value) = event.get(key) {
                return Ok(value.clone());
            }
            assert!(event["error"].is_null(), "{event}");
        }
    };
    request("open", "", "page")?;
    let report = request("examineProfile", "review", "profileReport")?;
    assert_eq!(report["selected"], "standard");
    assert_eq!(report["profiles"], expected["profiles"]);
    assert!(!dir.join("suite-report.json").exists());
    for id in STYLES {
        assert!(!dir.join(format!("{id}-report.json")).exists());
    }
    let digest = report["profiles"][1]["profileSha256"].as_str().unwrap();
    assert_eq!(
        request("importProfile", digest, "importedProfile")?,
        "standard"
    );
    let installed = library.path().join("color-profiles/standard.json");
    assert!(fs::read(&source)? == fs::read(&installed)?);
    Ok(())
}

#[test]
fn cli_calibration_replays_known_channel_transforms_and_rejects_changes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    collect(dir, false)?;
    for style in STYLES {
        fit(dir, style)?;
    }
    let command = std::process::Command::new(env!("CARGO_BIN_EXE_nxcalib"))
        .arg("verify-suite")
        .arg(dir)
        .output()?;
    assert!(
        command.status.success(),
        "{}",
        String::from_utf8_lossy(&command.stderr)
    );
    let suite: serde_json::Value = serde_json::from_slice(&command.stdout)?;
    assert_eq!(suite["passed"], true);
    assert_eq!(suite["shots"], 9);
    assert_eq!(suite["profiles"].as_array().unwrap().len(), STYLES.len());
    for (style, result) in STYLES
        .into_iter()
        .zip(suite["profiles"].as_array().unwrap())
    {
        assert_eq!(result["style"], style);
        assert_eq!(result["passed"], true);
        assert_eq!(result["tablesReproduced"], true);
        assert!(result["neutralMaxLsb"].as_u64().unwrap() <= 1);
        assert!(result["rmse"].as_f64().unwrap() < 0.0001);
        if let Some(out) = std::env::var_os("NX_CALIB_REPORT_DIR") {
            fs::create_dir_all(&out)?;
            fs::copy(
                dir.join(format!("{style}-report.json")),
                Path::new(&out).join(format!("{style}.json")),
            )?;
        }
    }
    review(dir, &suite)?;
    let path = dir.join("standard.json");
    let saved = fs::read(&path)?;
    for field in ["camera", "version", "source"] {
        let mut doc: serde_json::Value = serde_json::from_slice(&saved)?;
        if field == "source" {
            doc["samples"][0]["source_sha256"] = json!("different");
        } else {
            doc[field] = json!("another");
        }
        fs::write(&path, serde_json::to_vec(&doc)?)?;
        let failure = verify_suite(dir).unwrap_err().to_string();
        assert!(
            failure.contains(if field == "source" {
                "exposures differ"
            } else {
                "version differs"
            }),
            "{failure}"
        );
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("suite-report.json"))?)?;
        assert_eq!(report["passed"], false);
    }
    fs::write(path, saved)?;
    // The synthetic shots do not sample every node. Changing even one
    // unsampled code must invalidate the frozen table during replay.
    let file = dir.join("color-profiles/auto.json");
    let mut profile: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
    let mut data = profile["lut3d"]["data"].as_str().unwrap().to_owned();
    data.replace_range(0..1, "1");
    profile["lut3d"]["data"] = json!(data);
    fs::write(file, serde_json::to_vec(&profile)?)?;
    assert!(verify(dir, "auto").is_err());
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("auto-report.json"))?)?;
    assert_eq!(report["tablesReproduced"], false);
    assert_eq!(report["passed"], false);
    fs::write(dir.join("0-vivid.tif"), b"modified")?;
    assert!(verify(dir, "vivid").is_err());
    Ok(())
}

/// An RGGB chart with two brightness levels for each chromatic direction,
/// neutral steps and a changing patch. Its targets are deliberately synthetic.
fn bayer(dir: &Path, shot: u16) -> Result<serde_json::Value> {
    use tiff::{
        encoder::{colortype::Gray16, Rational, SRational},
        tags::Tag,
    };
    const W: u32 = 160;
    const H: u32 = 96;
    let raw = format!("chart-{shot}.dng");
    let input = format!("encoded-{shot}.tif");
    let target = format!("target-{shot}.tif");
    let mut sensor = Vec::new();
    let mut expected = Vec::new();
    for y in 0..H {
        for x in 0..W {
            let p = [0u16, 4800, 16500, 37000, 63000][x as usize / 32];
            let d = p.min(65535 - p) / 2;
            let rgb = match (x / 32, y / 32) {
                (4, 2) => [p - 100 * shot, p, p],
                (_, 0) => [p, p, p],
                (_, 1) => [p - d, p + d, p],
                _ => [p, p - d, p + d],
            };
            sensor.push(rgb[((x & 1) + (y & 1)) as usize]);
            expected.extend(rgb.map(|code| {
                let x = f64::from(code) / 65535.;
                let v = if x <= 0.0031308 {
                    12.92 * x
                } else {
                    1.055 * x.powf(1. / 2.4) - 0.055
                };
                (65535. * v).round() as u16
            }));
        }
    }
    {
        let mut tiff = TiffEncoder::new(fs::File::create(dir.join(&raw))?)?;
        let mut image = tiff.new_image::<Gray16>(W, H)?;
        let tags = image.encoder();
        tags.write_tag(Tag::PhotometricInterpretation, 32803u16)?;
        tags.write_tag(Tag::Make, "Z-nsh")?;
        tags.write_tag(Tag::Model, "Bayer CI")?;
        tags.write_tag(Tag::Unknown(33421), &[2u16, 2][..])?;
        tags.write_tag(Tag::Unknown(33422), &[0u8, 1, 1, 2][..])?;
        tags.write_tag(Tag::Unknown(50706), &[1u8, 4, 0, 0][..])?;
        tags.write_tag(Tag::Unknown(50708), "Z-nsh Bayer CI")?;
        tags.write_tag(Tag::Unknown(50717), 65535u32)?;
        tags.write_tag(Tag::Unknown(50728), &vec![Rational { n: 1, d: 1 }; 3][..])?;
        tags.write_tag(Tag::Unknown(50778), 21u16)?;
        let matrix = [32405, -15371, -4985, -9693, 18760, 415, 557, -2040, 10570]
            .map(|n| SRational { n, d: 10000 });
        tags.write_tag(Tag::Unknown(50721), &matrix[..])?;
        image.write_data(&sensor)?;
    }
    for name in [&input, &target] {
        TiffEncoder::new(fs::File::create(dir.join(name))?)?
            .write_image::<RGB16>(W, H, &expected)?;
    }
    Ok(
        json!({"raw":raw,"input":input,"target":target,"holdout":shot>=9,
        "parameters":{"chart":shot,"wb":"as-shot"}}),
    )
}

#[test]
#[ignore = "PR runner supplies the LibRaw helper"]
fn linear_bayer_holdout() -> Result<()> {
    use nx_studio::calibration::{compare_linear, freeze_linear};
    let decoder = std::env::var("NX_LINEAR")?;
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let samples = (0..11)
        .map(|shot| bayer(dir, shot))
        .collect::<Result<Vec<_>>>()?;
    if let Some(output) = std::env::var_os("NX_CI_BAYER_CHART") {
        fs::copy(dir.join("chart-1.dng"), output)?;
    }
    let path = dir.join("standard-ab.json");
    let mut study = json!({"camera":"Z-nsh Bayer CI","version":"simulation-v1","samples":samples});
    fs::write(&path, study.to_string())?;
    freeze_linear(dir, "standard")?;
    let report = compare_linear(dir, "standard", Path::new(&decoder))?;
    println!("{report}");
    if let Some(out) = std::env::var_os("NX_CALIB_REPORT_DIR") {
        fs::create_dir_all(&out)?;
        fs::copy(
            dir.join("standard-ab-report.json"),
            Path::new(&out).join("linear-study.json"),
        )?;
    }
    assert_eq!(report["trainingShots"], 9);
    assert_eq!(report["holdout"].as_array().unwrap().len(), 2);
    assert_eq!(report["linear"]["pixels"], 160 * 96 * 2);
    assert!(report["encoded"]["fullRmse"].as_f64().unwrap() < 0.0001);
    assert!(report["linear"]["fullRmse"].as_f64().unwrap() < 0.25);
    assert!(!dir.join("color-profiles").exists());
    let destination = dir.join("target-1.tif");
    let unchanged = fs::read(&destination)?;
    assert!(!std::process::Command::new(&decoder)
        .arg(dir.join("chart-1.dng"))
        .arg(&destination)
        .status()?
        .success());
    assert_eq!(fs::read(&destination)?, unchanged);
    fs::write(dir.join("chart-10.dng"), b"changed")?;
    assert!(compare_linear(dir, "standard", Path::new(&decoder)).is_err());
    study["samples"][10]["raw"] = json!("chart-0.dng");
    fs::write(path, study.to_string())?;
    assert!(freeze_linear(dir, "standard").is_err());
    Ok(())
}

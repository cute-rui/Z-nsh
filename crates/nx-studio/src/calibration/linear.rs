//! Experimental paired holdout. This cannot install or replace a release profile.
use super::*;
use crate::picture::Transform;
use std::process::Command;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Study {
    version: String,
    camera: String,
    samples: Vec<Shot>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shot {
    input: String,
    raw: String,
    target: String,
    parameters: Value,
    holdout: bool,
    #[serde(default)]
    sha256: [String; 3],
}

fn study(dir: &Path, style: &str, freeze: bool) -> Result<Study> {
    ensure!(STYLES.contains(&style), "Unknown style");
    let path = relative(dir, &format!("{style}-ab.json"))?;
    let mut data: Study = serde_json::from_slice(&bounded(&path, 2 << 20)?)?;
    let test = data.samples.iter().filter(|item| item.holdout).count();
    ensure!(
        !data.version.trim().is_empty()
            && !data.camera.trim().is_empty()
            && test > 0
            && data.samples.len() - test >= 9,
        "Provide a version, a camera, nine training shots and at least one held-out shot"
    );
    let mut seen = [BTreeSet::new(), BTreeSet::new(), BTreeSet::new()];
    for shot in &mut data.samples {
        ensure!(
            shot.parameters.as_object().is_some_and(|p| !p.is_empty()),
            "Missing shot parameters"
        );
        nx_core::guard_document(&shot.parameters)?;
        for (index, name) in [&shot.input, &shot.raw, &shot.target]
            .into_iter()
            .enumerate()
        {
            let file = relative(dir, name)?;
            ensure!(
                file.is_file() && file.metadata()?.len() <= 1 << 30,
                "Invalid calibration file"
            );
            let digest = hash(&file)?;
            ensure!(
                seen[index].insert(digest.clone()),
                "Repeated input, RAW or target"
            );
            if freeze {
                shot.sha256[index] = digest;
            } else {
                ensure!(shot.sha256[index] == digest, "A calibration file changed");
            }
        }
        if freeze {
            let size = read16(&relative(dir, &shot.input)?)?.dimensions();
            ensure!(
                read16(&relative(dir, &shot.target)?)?.dimensions() == size,
                "Mismatched sample dimensions"
            );
        }
    }
    if freeze {
        install(&path, &serde_json::to_vec_pretty(&data)?)?;
    }
    Ok(data)
}

pub fn freeze_linear(dir: &Path, style: &str) -> Result<()> {
    study(dir, style, true).map(drop)
}

fn transfer(encode: bool) -> Vec<u16> {
    (0..=u16::MAX)
        .map(|v| {
            let x = f64::from(v) / 65535.;
            let y = match encode {
                true if x <= 0.0031308 => x * 12.92,
                true => 1.055 * x.powf(1. / 2.4) - 0.055,
                false if x <= 0.04045 => x / 12.92,
                false => ((x + 0.055) / 1.055).powf(2.4),
            };
            (y * 65535.).round() as u16
        })
        .collect()
}

fn accumulate(stats: &mut [Stats; BINS], source: [u16; 3], target: [u16; 3]) {
    let i = (basis(source)[0] * (BINS - 1) as f64 / 65535.).round() as usize;
    stats[i].add(source, target)
}

pub fn compare_linear(dir: &Path, style: &str, decoder: &Path) -> Result<Value> {
    ensure!(
        decoder.is_absolute() && decoder.is_file(),
        "Select the trusted nxlinear executable by absolute path"
    );
    let study = study(dir, style, false)?;
    let source = relative(dir, &format!("{style}-ab.json"))?;
    let manifest = hash(&source)?;
    let binary = hash(decoder)?;
    let mut encoded = [Stats::default(); BINS];
    let mut linear = [Stats::default(); BINS];
    let (decode, encode) = (transfer(false), transfer(true));
    let (mut a, mut b) = (Errors::default(), Errors::default());
    let mut models: Option<(Transform, Transform)> = None;
    let mut shots = Vec::new();
    let mut versions = BTreeSet::new();
    for holdout in [false, true] {
        if holdout {
            models = Some((
                Transform::fitted(tables(&encoded)?),
                Transform::fitted(tables(&linear)?),
            ));
        }
        for shot in study.samples.iter().filter(|s| s.holdout == holdout) {
            let temp = tempfile::tempdir()?;
            let output = temp.path().join("linear.tif");
            let result = Command::new(decoder)
                .arg(relative(dir, &shot.raw)?)
                .arg(&output)
                .output()?;
            ensure!(result.status.success(), "Linear RAW development failed");
            let info = std::str::from_utf8(&result.stdout)?.trim();
            ensure!(
                info.starts_with("LibRaw ") && info.len() <= 256,
                "Missing LibRaw version"
            );
            versions.insert(info.split(" linear RGB16").next().unwrap().to_owned());
            let raw = read16(&output)?;
            let input = read16(&relative(dir, &shot.input)?)?;
            let target = read16(&relative(dir, &shot.target)?)?;
            ensure!(
                input.dimensions() == target.dimensions() && input.dimensions() == raw.dimensions(),
                "RAW and both RGB16 files must share a registered crop and orientation"
            );
            let (a0, b0, n) = (a.sum, b.sum, a.count);
            for ((e, l), y) in input.pixels().zip(raw.pixels()).zip(target.pixels()) {
                if let Some((baseline, candidate)) = &models {
                    // Both errors use the same neutral and luminance masks.
                    a.add(e.0, baseline.sample16(e.0), y.0);
                    b.add(
                        e.0,
                        candidate.sample16(l.0).map(|x| encode[x as usize]),
                        y.0,
                    );
                } else {
                    accumulate(&mut encoded, e.0, y.0);
                    accumulate(&mut linear, l.0, y.0.map(|x| decode[x as usize]));
                }
            }
            if holdout {
                let rms = |err: f64| (err / (a.count - n) as f64).sqrt() / 65535.;
                shots.push(json!({"rawSha256":shot.sha256[1],"pixels":a.count-n,
                    "encodedFullRmse":rms(a.sum-a0),"linearFullRmse":rms(b.sum-b0)}));
            }
        }
    }
    ensure!(
        versions.len() == 1 && binary == hash(decoder)? && manifest == hash(&source)?,
        "Experiment changed during evaluation"
    );
    let (first, second) = (a.report()?, b.report()?);
    let delta = second["fullRmse"].as_f64().unwrap() - first["fullRmse"].as_f64().unwrap();
    let report = json!({"style":style,"version":study.version,"camera":study.camera,
        "decoder":versions,"decoderSha256":binary,"manifestSha256":manifest,
        "trainingShots":study.samples.len()-shots.len(),"holdout":shots,
        "encoded":first,"linear":second,"linearMinusEncodedFullRmse":delta});
    install(
        &dir.join(format!("{style}-ab-report.json")),
        &serde_json::to_vec_pretty(&report)?,
    )?;
    Ok(report)
}

//! Versioned, hash-checked RGB16 sample sets, deterministic fitting and release metrics.
use crate::{bounded, hash, install, relative};
use anyhow::{ensure, Context, Result};
use image::{ImageBuffer, Rgb};
use nx_contract::{ColorProfile, LUT_SIZE};
use nx_render::ProfileLut;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path};

mod linear;
pub use linear::{compare_linear, freeze_linear};

pub(crate) const BINS: usize = 65;
pub const STYLES: [&str; 4] = ["auto", "standard", "flat", "vivid"];
pub type Frame = ImageBuffer<Rgb<u16>, Vec<u16>>;

#[derive(Deserialize, Serialize)]
pub struct Pair {
    pub input: String,
    pub target: String,
    pub parameters: Value,
    #[serde(default)]
    pub source_sha256: String,
    #[serde(default)]
    pub target_sha256: String,
}
#[derive(Deserialize, Serialize)]
pub struct Manifest {
    pub version: String,
    pub camera: String,
    pub samples: Vec<Pair>,
}

fn load(dir: &Path, style: &str) -> Result<Manifest> {
    ensure!(
        STYLES.contains(&style),
        "Expected auto, standard, flat or vivid"
    );
    let list: Manifest = serde_json::from_slice(&bounded(
        &relative(dir, &format!("{style}.json"))?,
        2 << 20,
    )?)?;
    ensure!(
        !list.version.trim().is_empty() && !list.camera.trim().is_empty(),
        "Missing camera or version"
    );
    ensure!(
        list.samples.len() >= 9,
        "Provide at least nine sample pairs"
    );
    Ok(list)
}

fn read16(path: &Path) -> Result<Frame> {
    use tiff::{
        decoder::{Decoder, DecodingResult},
        tags::Tag,
    };
    let mut reader = Decoder::new(std::io::BufReader::new(fs::File::open(path)?))?;
    ensure!(
        reader.colortype()? == tiff::ColorType::RGB(16),
        "Expected RGB16 TIFF"
    );
    ensure!(
        reader.get_tag_unsigned::<u16>(Tag::Compression)? == 1,
        "Expected uncompressed TIFF"
    );
    let (w, h) = reader.dimensions()?;
    ensure!(
        w > 0 && h > 0 && w as u64 * h as u64 <= 100_000_000,
        "Invalid sample dimensions"
    );
    // A 45 MP RGB16 sample is already larger than the decoder's default
    // 256 MiB limit. Bound both buffers by the validated uncompressed frame.
    let mut limits = tiff::decoder::Limits::default();
    limits.decoding_buffer_size = w as usize * h as usize * 6;
    limits.intermediate_buffer_size = limits
        .intermediate_buffer_size
        .max(limits.decoding_buffer_size);
    reader = reader.with_limits(limits);
    let DecodingResult::U16(pixels) = reader.read_image()? else {
        anyhow::bail!("Invalid sample depth")
    };
    Frame::from_raw(w, h, pixels).context("Invalid sample data")
}

/// Freeze a manifest only after checking every pair, its parameters and scene coverage.
pub fn sample(dir: &Path, style: &str) -> Result<()> {
    let mut manifest = load(dir, style)?;
    let hashes = visit(dir, &manifest, false, |_| true, |_, _| {})?;
    for (pair, [source, target]) in manifest.samples.iter_mut().zip(hashes) {
        pair.source_sha256 = source;
        pair.target_sha256 = target;
    }
    install(
        &dir.join(format!("{style}.json")),
        &serde_json::to_vec_pretty(&manifest)?,
    )
}

// Recheck collection rules during fit and verification too. A hand-written
// manifest with correct hashes must still represent distinct, documented shots.
fn visit(
    dir: &Path,
    manifest: &Manifest,
    frozen: bool,
    progress: impl Fn(usize) -> bool,
    mut consume: impl FnMut([u16; 3], [u16; 3]),
) -> Result<Vec<[String; 2]>> {
    let mut sources = BTreeSet::new();
    let mut coverage = [false; 4];
    let mut hashes = vec![];
    for (index, pair) in manifest.samples.iter().enumerate() {
        ensure!(progress(index), "Cancelled");
        ensure!(
            pair.parameters.as_object().is_some_and(|m| !m.is_empty()),
            "Missing shot parameters"
        );
        nx_core::guard_document(&pair.parameters)?;
        let a = relative(dir, &pair.input)?;
        let b = relative(dir, &pair.target)?;
        ensure!(a.is_file() && b.is_file(), "Missing calibration image");
        let source = hash(&a)?;
        let target = hash(&b)?;
        if frozen {
            ensure!(
                source == pair.source_sha256 && target == pair.target_sha256,
                "Sample changed since collection"
            );
        }
        ensure!(
            sources.insert(source.clone()),
            "Repeated calibration source"
        );
        hashes.push([source, target]);
        let (input, target) = (read16(&a)?, read16(&b)?);
        ensure!(
            input.dimensions() == target.dimensions(),
            "Mismatched sample dimensions"
        );
        for (a, b) in input.pixels().zip(target.pixels()) {
            coverage[zone(a.0)] = true;
            coverage[3] |= spread(a.0) > 32767;
            consume(a.0, b.0)
        }
    }
    ensure!(
        coverage.iter().all(|x| *x),
        "Missing dark, midtone, highlight or saturated pixels"
    );
    Ok(hashes)
}

fn spread(v: [u16; 3]) -> u16 {
    v.iter().max().unwrap() - v.iter().min().unwrap()
}
fn zone(rgb: [u16; 3]) -> usize {
    rgb.into_iter().map(u32::from).sum::<u32>() as usize / 65536
}
fn basis(rgb: [u16; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(f64::from);
    [
        (r + g + b) / 3.,
        (r - g) / 2f64.sqrt(),
        (r + g - 2. * b) / 6f64.sqrt(),
    ]
}

#[derive(Default, Clone, Copy)]
struct Stats {
    neutral: u64,
    delta: f64,
    xx: f64,
    xy: f64,
    yy: f64,
    xu: f64,
    yu: f64,
    xv: f64,
    yv: f64,
}
impl Stats {
    fn add(&mut self, a: [u16; 3], b: [u16; 3]) {
        let [p, x, y] = basis(a);
        let [q, u, v] = basis(b);
        if spread(a) <= 16 {
            self.delta += q - p;
            self.neutral += 1;
        } else {
            self.xx += x * x;
            self.yy += y * y;
            self.xy += x * y;
            self.xu += x * u;
            self.yu += y * u;
            self.xv += x * v;
            self.yv += y * v;
        }
    }
    fn matrix(&self) -> Option<[f64; 4]> {
        let det = self.xx * self.yy - self.xy * self.xy;
        if det <= 1e-10 * self.xx * self.yy {
            return None;
        }
        let solve = |x: f64, y: f64| {
            [
                (self.yy * x - self.xy * y) / det,
                (self.xx * y - self.xy * x) / det,
            ]
        };
        let [a, b] = solve(self.xu, self.yu);
        let [c, d] = solve(self.xv, self.yv);
        Some([a, b, c, d])
    }
}

fn interpolate<const N: usize>(
    x: f64,
    lo: usize,
    hi: usize,
    left: [f64; N],
    right: [f64; N],
) -> [f64; N] {
    let w = if lo == hi {
        0.
    } else {
        (x - lo as f64) / (hi - lo) as f64
    };
    std::array::from_fn(|i| left[i] + (right[i] - left[i]) * w)
}

fn fill<const N: usize>(data: Vec<Option<[f64; N]>>) -> Result<Vec<[f64; N]>> {
    let available: Vec<_> = data
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.map(|v| (i, v)))
        .collect();
    ensure!(
        available.len() >= 2,
        "Insufficient neutral or chromatic coverage"
    );
    Ok((0..data.len())
        .map(|i| {
            let &(a, l) = available
                .iter()
                .rev()
                .find(|(j, _)| *j <= i)
                .unwrap_or(&available[0]);
            let &(b, r) = available
                .iter()
                .find(|(j, _)| *j >= i)
                .unwrap_or(available.last().unwrap());
            interpolate(i as f64, a, b, l, r)
        })
        .collect())
}

pub(crate) fn map(rgb: [u16; 3], tone: &[f64], matrix: &[[f64; 4]]) -> [u16; 3] {
    let [p, x, y] = basis(rgb);
    if tone.len() == 1 {
        return [tone[0].round() as u16; 3];
    }
    let k = p * (tone.len() - 1) as f64 / 65535.;
    let lo = (k as usize).min(tone.len() - 2);
    let hi = lo + 1;
    let [q] = interpolate(k, lo, hi, [tone[lo]], [tone[hi]]);
    let [a, b, c, d] = interpolate(k, lo, hi, matrix[lo], matrix[hi]);
    let u = (a * x + b * y) / 2f64.sqrt();
    let v = (c * x + d * y) / 6f64.sqrt();
    [q + u + v, q - u + v, q - 2. * v].map(|z| z.round().clamp(0., 65535.) as u16)
}

fn tables(stats: &[Stats; BINS]) -> Result<(Vec<f64>, Vec<[f64; 4]>)> {
    let delta = fill(
        stats
            .iter()
            .map(|s| (s.neutral > 0).then(|| [s.delta / s.neutral as f64]))
            .collect(),
    )?;
    let matrix = fill(stats.iter().map(Stats::matrix).collect())?;
    let mut last = 0f64;
    let tone: Vec<f64> = delta
        .iter()
        .enumerate()
        .map(|(i, d)| {
            last = (65535. * i as f64 / (BINS - 1) as f64 + d[0]).clamp(last, 65535.);
            last
        })
        .collect();
    Ok((tone, matrix))
}

fn accumulate(stats: &mut [Stats; BINS], source: [u16; 3], target: [u16; 3]) {
    let i = (basis(source)[0] * (BINS - 1) as f64 / 65535.).round() as usize;
    stats[i].add(source, target)
}

pub fn fit(dir: &Path, style: &str) -> Result<()> {
    let manifest = load(dir, style)?;
    let mut stats = [Stats::default(); BINS];
    visit(
        dir,
        &manifest,
        true,
        |_| true,
        |a, b| accumulate(&mut stats, a, b),
    )?;
    let (tone, matrix) = tables(&stats)?;
    let samples = lattice(&tone, &matrix);
    let profile = json!({"schema":1,"id":style,"bins":BINS,"matrix":matrix,"tone":tone,
        "camera":manifest.camera,"calibrationVersion":manifest.version,
        "manifestSha256":hash(&dir.join(format!("{style}.json")))?,
        "lut3d":{"size":LUT_SIZE,"encoding":"srgb16","data":ProfileLut::data(&samples)}});
    let profiles = relative(dir, "color-profiles")?;
    fs::create_dir_all(&profiles)?;
    install(
        &profiles.join(format!("{style}.json")),
        &serde_json::to_vec(&profile)?,
    )?;
    Ok(())
}

#[derive(Default)]
struct Errors {
    count: u64,
    sum: f64,
    neutral_count: u64,
    neutral_max: u16,
    zones: [(u64, f64); 3],
    peaks: Vec<u64>,
    squares: Vec<f64>,
}
impl Errors {
    fn add(&mut self, pixel: [u16; 3], pred: [u16; 3], target: [u16; 3]) {
        if self.peaks.is_empty() {
            self.peaks.resize(65536, 0);
            self.squares.resize(65536, 0.);
        }
        let d: [u16; 3] = std::array::from_fn(|c| pred[c].abs_diff(target[c]));
        let max = *d.iter().max().unwrap();
        let square = d.map(|v| f64::from(v).powi(2)).into_iter().sum::<f64>() / 3.;
        self.peaks[max as usize] += 1;
        self.squares[max as usize] += square;
        self.sum += square;
        self.count += 1;
        if spread(pixel) <= 16 {
            self.neutral_count += 1;
            self.neutral_max = self.neutral_max.max(max)
        }
        let z = &mut self.zones[zone(pixel)];
        z.0 += 1;
        z.1 += square;
    }
    fn report(&self) -> Result<Value> {
        ensure!(
            self.count > 0 && self.neutral_count > 0 && self.zones.iter().all(|v| v.0 > 0),
            "Incomplete verification coverage"
        );
        let quantile = |fraction: f64| {
            let mut total = 0;
            let end = (self.count as f64 * fraction).ceil() as u64;
            self.peaks
                .iter()
                .position(|&n| {
                    total += n;
                    total >= end
                })
                .unwrap()
        };
        let keep = self.count - self.count / 1000;
        let mut remaining = keep;
        let mut sum = 0.;
        for (&n, &square) in self.peaks.iter().zip(&self.squares) {
            if remaining == 0 {
                break;
            }
            if n > 0 {
                let used = remaining.min(n);
                sum += square * used as f64 / n as f64;
                remaining -= used;
            }
        }
        let rms = |n: u64, s: f64| (s / n as f64).sqrt() / 65535.;
        let rmse = rms(keep, sum);
        let full = rms(self.count, self.sum);
        let psnr = -20. * full.log10();
        let p50 = quantile(0.50) as f64 / 65535.;
        let passed =
            self.neutral_max <= 5 && p50 <= 0.01 && nx_render::passes_precision_gate(rmse, psnr);
        Ok(
            json!({"pixels":self.count,"neutralPixels":self.neutral_count,"neutralMaxLsb":self.neutral_max,
            "rmse":rmse,"fullRmse":full,"p50":p50,"p99":quantile(0.99) as f64/65535.,
            "psnrDb":if full==0.{json!("infinite")}else{json!(psnr)},
            "zoneRmse":self.zones.map(|(n,s)|rms(n,s)),"passed":passed}),
        )
    }
}
pub fn verify(dir: &Path, style: &str) -> Result<Value> {
    let samples = load(dir, style)?;
    verify_manifest(dir, style, &samples, true, |_| true)
}

fn verify_manifest(
    dir: &Path,
    style: &str,
    samples: &Manifest,
    write: bool,
    progress: impl Fn(usize) -> bool,
) -> Result<Value> {
    let path = relative(dir, &format!("color-profiles/{style}.json"))?;
    let text = String::from_utf8(bounded(&path, 12 << 20)?)?;
    let raw: Value = serde_json::from_str(&text)?;
    ensure!(
        raw["manifestSha256"] == hash(&dir.join(format!("{style}.json")))?
            && raw["camera"] == samples.camera
            && raw["calibrationVersion"] == samples.version,
        "Profile and sample set differ"
    );
    let profile = ColorProfile::from_json(&text)?;
    ensure!(
        profile.id == style && profile.schema.value() == 1,
        "Unexpected profile"
    );
    let lut = crate::picture::Transform::custom(profile)?;
    let mut stats = Errors::default();
    let mut buckets = [Stats::default(); BINS];
    visit(dir, samples, true, progress, |a, b| {
        accumulate(&mut buckets, a, b);
        stats.add(a, lut.sample16(a), b)
    })?;
    let (tone, matrix) = tables(&buckets)?;
    // Recreate all table entries, including unsampled colors. Compare
    // floating point tables after the same JSON round trip as the file.
    let roundtrip =
        |v: Value| -> Result<Value> { Ok(serde_json::from_slice(&serde_json::to_vec(&v)?)?) };
    let reproduced = raw["tone"] == roundtrip(json!(tone))?
        && raw["matrix"] == roundtrip(json!(matrix))?
        && raw["lut3d"]["data"] == ProfileLut::data(&lattice(&tone, &matrix));
    let mut report = stats.report()?;
    report["tablesReproduced"] = json!(reproduced);
    report["passed"] = json!(report["passed"] == true && reproduced);
    report["manifestSha256"] = raw["manifestSha256"].clone();
    report["shots"] = json!(samples.samples.len());
    report["version"] = json!(samples.version);
    report["camera"] = json!(samples.camera);
    report["style"] = json!(style);
    report["profileSha256"] = json!(format!("{:x}", Sha256::digest(text.as_bytes())));
    if write {
        install(
            &relative(dir, &format!("{style}-report.json"))?,
            &serde_json::to_vec_pretty(&report)?,
        )?;
    } else {
        ensure!(
            reproduced,
            "The {style} profile differs from the fitted tables"
        );
        ensure!(
            report["passed"] == true,
            "Color accuracy gate failed for {style} (neutral {} LSB, RMSE {}, median {}, PSNR {} dB)",
            report["neutralMaxLsb"], report["rmse"], report["p50"], report["psnrDb"]
        );
    }
    ensure!(
        report["passed"] == true,
        "Color accuracy gate failed, inspect {style}-report.json"
    );
    Ok(report)
}

/// One camera release must describe the same exposures in all four
/// renderings. Compare content hashes so that file names and order can vary.
fn check_suite(dir: &Path, write: bool, progress: impl Fn(usize, usize) -> bool) -> Result<Value> {
    let manifests = STYLES
        .iter()
        .map(|style| load(dir, style))
        .collect::<Result<Vec<_>>>()?;
    let first = &manifests[0];
    let shots = |manifest: &Manifest| {
        manifest
            .samples
            .iter()
            .map(|p| p.source_sha256.clone())
            .collect::<BTreeSet<_>>()
    };
    let baseline = shots(first);
    ensure!(
        baseline.len() == first.samples.len(),
        "Repeated calibration source"
    );
    for (style, m) in STYLES.iter().zip(&manifests) {
        ensure!(
            m.camera == first.camera && m.version == first.version,
            "Camera or calibration version differs for {style}"
        );
        ensure!(
            baseline == shots(m) && m.samples.len() == baseline.len(),
            "Source exposures differ for {style}"
        );
    }
    let mut profiles = Vec::new();
    let mut failures = Vec::new();
    let total = first.samples.len() * STYLES.len();
    for (index, (style, m)) in STYLES.iter().zip(&manifests).enumerate() {
        let check = |i| progress(index * first.samples.len() + i, total);
        match verify_manifest(dir, style, m, write, check) {
            Ok(report) => profiles.push(report),
            Err(problem) if !write => return Err(problem),
            Err(problem) => failures.push(format!("{style} - {problem}")),
        }
    }
    ensure!(progress(total, total), "Cancelled");
    ensure!(failures.is_empty(), "{}", failures.join("\n"));
    let digest = Sha256::digest(serde_json::to_vec(&baseline)?);
    Ok(
        json!({"camera":first.camera,"version":first.version,"shots":baseline.len(),
        "sourceSetSha256":format!("{digest:x}"),"profiles":profiles,"passed":true}),
    )
}

/// The desktop examiner never modifies the selected corpus. Its result
/// includes the exact digest the import action must match on a later click.
pub(crate) fn examine(profile: &Path, progress: impl Fn(usize, usize) -> bool) -> Result<Value> {
    let folder = profile.parent().context("Choose a calibration profile")?;
    ensure!(
        profile.is_absolute()
            && folder.ends_with("color-profiles")
            && !folder.is_symlink()
            && !profile.is_symlink(),
        "Choose a profile in color-profiles"
    );
    let style = STYLES
        .iter()
        .find(|id| profile.ends_with(format!("{id}.json")))
        .context("Choose a calibration profile")?;
    let mut report = check_suite(
        folder.parent().context("Choose a calibration folder")?,
        false,
        progress,
    )?;
    report["selected"] = json!(style);
    Ok(report)
}

pub fn verify_suite(dir: &Path) -> Result<Value> {
    let result = check_suite(dir, true, |_, _| true);
    // Replace an earlier pass even on incomplete input. The published
    // report includes no source names, shot parameters or private paths.
    let failure = json!({"passed":false});
    let report = result.as_ref().unwrap_or(&failure);
    install(
        &relative(dir, "suite-report.json")?,
        &serde_json::to_vec_pretty(report)?,
    )?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_gate_is_independent_of_the_global_residual() {
        for (error, want) in [(5, true), (6, false)] {
            let mut stats = Errors::default();
            for p in [0, 32000, 65000] {
                stats.add([p; 3], [p; 3], [p + error; 3]);
            }
            assert_eq!(stats.report().unwrap()["passed"], want);
        }
    }
}

pub(crate) fn lattice(tone: &[f64], matrix: &[[f64; 4]]) -> Vec<[u16; 3]> {
    let n = LUT_SIZE as usize;
    let mut samples = Vec::with_capacity(n.pow(3));
    for r in 0..n {
        for g in 0..n {
            for b in 0..n {
                let rgb = [r, g, b].map(|v| (65535. * v as f64 / (n - 1) as f64).round() as u16);
                samples.push(map(rgb, tone, matrix));
            }
        }
    }
    samples
}

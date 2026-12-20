//! Out-of-process HEVC stills. Map SDR white to 203 cd/m² for PQ and
//! 75% signal for HLG. The editable working space remains bounded sRGB.
use crate::{bounded, calibration::Frame, imaging};
use anyhow::{ensure, Context, Result};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn helper() -> Result<PathBuf> {
    #[cfg(test)]
    if let Some(path) = std::env::var_os("NX_HEIF_TEST") {
        return Ok(PathBuf::from(path));
    }
    let path =
        std::env::current_exe()?.with_file_name(format!("nxheif{}", std::env::consts::EXE_SUFFIX));
    ensure!(
        path.is_file() && !path.is_symlink(),
        "Install the nxheif desktop codec"
    );
    Ok(path)
}
pub fn available() -> bool {
    helper().is_ok()
}
fn run(dir: &Path, args: &[&str]) -> Result<()> {
    let mut cmd = Command::new(helper()?);
    cmd.args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "HEIF conversion failed. Check the image and installed codecs."
            );
            return Ok(());
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("HEIF conversion timed out")
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

const A: f64 = 0.17883277;
const B: f64 = 1. - 4. * A;
const C: f64 = 0.55991073;
const M1: f64 = 2610. / 16384.;
const M2: f64 = 2523. / 32.;
const C1: f64 = 3424. / 4096.;
const C2: f64 = 2413. / 128.;
const C3: f64 = 2392. / 128.;
fn hlg_scene(v: f64) -> f64 {
    if v <= 0.5 {
        v * v / 3.
    } else {
        (((v - C) / A).exp() + B) / 12.
    }
}
fn signal(l: f64, transfer: u32) -> f64 {
    if transfer == 18 {
        let scene = l * hlg_scene(0.75);
        if scene <= 1. / 12. {
            (3. * scene).sqrt()
        } else {
            A * (12. * scene - B).ln() + C
        }
    } else {
        let y = (l * 203. / 10000.).powf(M1);
        ((C1 + C2 * y) / (1. + C3 * y)).powf(M2)
    }
}
fn linear(v: f64, transfer: u32) -> f64 {
    match transfer {
        18 => hlg_scene(v) / hlg_scene(0.75),
        16 => {
            let e = v.powf(1. / M2);
            ((e - C1).max(0.) / (C2 - C3 * e)).powf(1. / M1) * 10000. / 203.
        }
        1 | 14 | 15 => {
            if v < 0.081 {
                v / 4.5
            } else {
                ((v + 0.099) / 1.099).powf(1. / 0.45)
            }
        }
        _ => imaging::decode(v),
    }
}
fn wide([r, g, b]: [f64; 3]) -> [f64; 3] {
    [
        0.627404 * r + 0.329283 * g + 0.043313 * b,
        0.069097 * r + 0.919540 * g + 0.011363 * b,
        0.016391 * r + 0.088013 * g + 0.895596 * b,
    ]
}
fn working(rgb: [f64; 3], primaries: u32, hdr: bool) -> [u16; 3] {
    let [r, g, b] = rgb;
    let rgb = match primaries {
        9 => [
            1.660491 * r - 0.587641 * g - 0.072850 * b,
            -0.124550 * r + 1.132900 * g - 0.008350 * b,
            -0.018151 * r - 0.100579 * g + 1.118730 * b,
        ],
        12 => [
            1.224745 * r - 0.224745 * g,
            -0.042058 * r + 1.042058 * g,
            -0.019642 * r - 0.078655 * g + 1.098297 * b,
        ],
        _ => rgb,
    };
    let peak = rgb.into_iter().fold(0.0, f64::max);
    let gain = if hdr && peak > 0.8 {
        (1. - 0.2 / (1. + 5. * (peak - 0.8))) / peak
    } else {
        1.
    };
    rgb.map(|l| (65535. * imaging::encode((l * gain).clamp(0., 1.))).round() as u16)
}

pub fn encode(pixels: &Frame, format: &str, quality: u8) -> Result<Vec<u8>> {
    let (w, h) = pixels.dimensions();
    ensure!(
        w <= 32768 && h <= 32768 && u64::from(w) * u64::from(h) <= 50_000_000,
        "HEIF is limited to 50 MP"
    );
    let transfer = if format == "heif-hlg" { 18 } else { 16 };
    let quality = [45, 60, 75, 88, 96]
        .get(quality.wrapping_sub(1) as usize)
        .context("Choose quality 1–5")?;
    let dir = tempfile::tempdir()?;
    let mut file = BufWriter::new(File::create(dir.path().join("pixels.rgb"))?);
    let curve: Vec<_> = (0..=65535)
        .map(|v| imaging::decode(v as f64 / 65535.))
        .collect();
    let code: Vec<_> = (0..=65535)
        .map(|v| (signal(v as f64 / 65535., transfer) * 1023.).round() as u16)
        .collect();
    for px in pixels.pixels() {
        for channel in wide(px.0.map(|n| curve[n as usize])) {
            let idx = (channel.clamp(0., 1.) * 65535.).round() as usize;
            file.write_all(&code[idx].to_le_bytes())?;
        }
    }
    file.flush()?;
    drop(file);
    run(
        dir.path(),
        &[
            "encode",
            &w.to_string(),
            &h.to_string(),
            &transfer.to_string(),
            &quality.to_string(),
        ],
    )?;
    let bytes = bounded(&dir.path().join("output.heic"), 256 << 20)?;
    ensure!(
        bytes.get(4..8) == Some(b"ftyp")
            && bytes
                .windows(10)
                .any(|v| v == [b'n', b'c', b'l', b'x', 0, 9, 0, transfer as u8, 0, 9]),
        "Missing HDR color information"
    );
    Ok(bytes)
}

fn read(dir: &Path) -> Result<(Frame, [u32; 3])> {
    let mut file = BufReader::new(File::open(dir.join("decoded.rgb"))?);
    let mut header = String::new();
    (&mut file).take(100).read_line(&mut header)?;
    let numbers = header
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<Vec<u32>, _>>()?;
    let [w, h, bits, primaries, transfer]: [u32; 5] = numbers
        .try_into()
        .map_err(|_| anyhow::anyhow!("Invalid HEIF response"))?;
    ensure!(
        (1..=32768).contains(&w)
            && (1..=32768).contains(&h)
            && u64::from(w) * u64::from(h) <= 50_000_000
            && matches!(bits, 8 | 10 | 12)
            && matches!(primaries, 1 | 2 | 9 | 12)
            && matches!(transfer, 1 | 2 | 13..=16 | 18),
        "Unsupported HEIF color space or size"
    );
    let maximum = (1 << bits) - 1;
    let values: Vec<_> = (0..=maximum)
        .map(|v| linear(v as f64 / maximum as f64, transfer))
        .collect();
    let mut pixels = Frame::new(w, h);
    let mut row = vec![0; w as usize * if bits == 8 { 3 } else { 6 }];
    for line in pixels.rows_mut() {
        file.read_exact(&mut row)?;
        let mut next = row.iter().copied();
        for pixel in line {
            let mut rgb = [0.; 3];
            for c in &mut rgb {
                let v = u16::from_le_bytes([
                    next.next().unwrap(),
                    if bits == 8 { 0 } else { next.next().unwrap() },
                ]);
                *c = *values.get(v as usize).context("Invalid HEIF code")?;
            }
            pixel.0 = working(rgb, primaries, matches!(transfer, 16 | 18));
        }
    }
    Ok((pixels, [bits, primaries, transfer]))
}

pub fn decode(path: &Path, edge: u32) -> Result<tempfile::TempPath> {
    let dir = tempfile::tempdir()?;
    ensure!(path.metadata()?.len() <= 256 << 20, "HEIF input too large");
    fs::copy(path, dir.path().join("input.heic"))?;
    run(dir.path(), &["decode"])?;
    let (frame, _) = read(dir.path())?;
    let output = tempfile::Builder::new()
        .prefix("znsh-decoded-")
        .suffix(".png")
        .tempfile()?
        .into_temp_path();
    if edge > 0 && frame.width().max(frame.height()) > edge {
        image::DynamicImage::ImageRgb16(frame)
            .thumbnail(edge, edge)
            .save(&output)?;
    } else {
        frame.save(&output)?;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_white_and_transfer_round_trips() {
        assert!((signal(1., 18) - 0.75).abs() < 0.000001);
        assert!((signal(1., 16) - 0.5807).abs() < 0.0002);
        for kind in [16, 18] {
            for n in 0..=1024 {
                let l = n as f64 / 1024.;
                assert!((linear(signal(l, kind), kind) - l).abs() < 1e-7);
            }
            let [r, g, b] = working(wide([0.2, 0.2, 0.2]), 9, true);
            assert_eq!(r, g);
            assert_eq!(r, b);
        }
    }
    #[test]
    #[ignore = "Requires the standalone libheif component and HEVC plugins on the PR runner"]
    fn real_heif_codec_round_trip() -> Result<()> {
        let work = tempfile::tempdir()?;
        let root = work.path();
        let pixels = Frame::from_fn(128, 96, |x, _| {
            image::Rgb(match x {
                0..=31 => [0; 3],
                32..=63 => [32768; 3],
                64..=95 => [57000, 22000, 6000],
                _ => [65535; 3],
            })
        });
        let input = root.join("source.tif");
        pixels.save(&input)?;
        for (format, transfer) in [("heif-hlg", 18), ("heif-pq", 16)] {
            let file = root.join("input.heic");
            let options = imaging::Output {
                format: format.into(),
                quality: 5,
                ..Default::default()
            };
            let bytes = imaging::export(
                root,
                &input,
                &serde_json::json!({"schema":2,"editor":"Test"}),
                &options,
                &file,
            )?;
            assert!(bytes > 100);
            run(root, &["decode"])?;
            let (frame, nclx) = read(root)?;
            assert_eq!(nclx, [10, 9, transfer]);
            assert_eq!(frame.dimensions(), pixels.dimensions());
            assert!(frame[(16, 40)][0] < 3000);
            assert!(frame[(112, 40)][0] > 60000);
            for x in [48, 80] {
                for channel in 0..3 {
                    assert!(
                        frame[(x, 40)][channel].abs_diff(pixels[(x, 40)][channel]) < 4500,
                        "{format} patch {x} {:?}",
                        frame[(x, 40)]
                    );
                }
            }
            let png = decode(&file, 64)?;
            assert_eq!(image::image_dimensions(&png)?, (64, 48));
            fs::remove_file(file)?;
        }
        Ok(())
    }
}

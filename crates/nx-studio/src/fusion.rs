//! Develop one exposure at a time. A displacement maps a source sample to the
//! reference in half-pixel units. Never interpolate a measured 2x grid sample.
use crate::{
    calibration::Frame,
    catalog::Catalog,
    imaging::{render, Output},
    relative,
};
use anyhow::{ensure, Context, Result};
use image::Rgb;
use std::{collections::BTreeSet, fs};

type Shift = (i32, i32);

fn sample(frame: &Frame, x: i32, y: i32) -> [u16; 3] {
    let (w, h) = frame.dimensions();
    let (x, y) = (
        x.clamp(0, 2 * w as i32 - 2) as u32,
        y.clamp(0, 2 * h as i32 - 2) as u32,
    );
    let (a, b) = (x / 2, y / 2);
    if x % 2 == 0 && y % 2 == 0 {
        return frame[(a, b)].0;
    }
    let (c, d) = (x.div_ceil(2), y.div_ceil(2));
    std::array::from_fn(|i| {
        let sum = [(a, b), (c, b), (a, d), (c, d)]
            .iter()
            .map(|&p| frame[p][i] as u32)
            .sum::<u32>();
        ((sum + 2) / 4) as u16
    })
}

fn displacement(reference: &Frame, source: &Frame) -> Shift {
    let (w, h) = reference.dimensions();
    let margin = 7.min((w.min(h) as i32 - 2) / 3);
    let step = w.max(h).div_ceil(40).max(1) as usize;
    // Limit the contribution of moving objects to the global alignment cost.
    let cost = |(dx, dy): Shift| {
        let mut score = 0u64;
        for y in (margin..h as i32 - margin).step_by(step) {
            for x in (margin..w as i32 - margin).step_by(step) {
                let a = sample(reference, x * 2 + dx, y * 2 + dy);
                let b = source[(x as u32, y as u32)];
                for i in 0..3 {
                    score += u64::from(a[i].abs_diff(b[i]).min(8000))
                }
            }
        }
        (score, dx.abs() + dy.abs())
    };
    let mut best = (0, 0);
    let mut min = cost(best);
    let limit = 2 * margin;
    for dy in -limit..=limit {
        for dx in -limit..=limit {
            let score = cost((dx, dy));
            if score < min {
                best = (dx, dy);
                min = score;
            }
        }
    }
    best
}

fn add(
    source: &Frame,
    reference: &Frame,
    dest: &mut Frame,
    count: &mut [u8],
    shift: Shift,
    doubled: bool,
    mut running: impl FnMut() -> bool,
) -> Result<usize> {
    let mut rejected = 0;
    let (w, h) = source.dimensions();
    let step = if doubled { 1 } else { 2 };
    let (dx, dy) = shift;
    let stride = dest.width() as usize;
    for y in 0..dest.height() {
        if y % 128 == 0 {
            ensure!(running(), "Cancelled");
        }
        let ry = y as i32 * step;
        let sy = ry - dy;
        if sy < 0 || sy > 2 * (h as i32 - 1) || doubled && sy % 2 != 0 {
            continue;
        }
        for x in 0..dest.width() {
            let rx = x as i32 * step;
            let sx = rx - dx;
            if sx < 0 || sx > 2 * (w as i32 - 1) || doubled && sx % 2 != 0 {
                continue;
            }
            let pixel = sample(source, sx, sy);
            let baseline = sample(reference, rx, ry);
            // Reject an inconsistent sample relative to a fixed reference.
            // This also prevents moving subjects drifting into later averages.
            if (0..3).any(|i| pixel[i].abs_diff(baseline[i]) > 9500) {
                rejected += 1;
                continue;
            }
            let n = &mut count[y as usize * stride + x as usize];
            let weight = u32::from(*n);
            let out = &mut dest[(x, y)];
            for i in 0..3 {
                out[i] = ((u32::from(out[i]) * weight + u32::from(pixel[i]) + (weight + 1) / 2)
                    / (weight + 1)) as u16;
            }
            *n += 1;
        }
    }
    Ok(rejected)
}

impl Catalog {
    pub fn combine(
        &self,
        paths: &[String],
        output: &str,
        doubled: bool,
        ordered: bool,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<usize> {
        let n = paths.len();
        ensure!(
            matches!(n, 1 | 2 | 4 | 8) && paths.iter().collect::<BTreeSet<_>>().len() == n,
            "Choose 1, 2, 4 or 8 distinct exposures"
        );
        let path = relative(&self.root, output)?;
        ensure!(
            path.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("tif") || s.eq_ignore_ascii_case("tiff"))
                && !path.try_exists()?,
            "Choose an unused TIFF filename in the library"
        );
        let settings = Output {
            format: "tiff16".into(),
            space: "sRGB".into(),
            ..Default::default()
        };
        let load = |name: &str| {
            let (_, document) = self.asset(name)?;
            render(
                &self.root,
                &relative(&self.root, name)?,
                &document,
                &settings,
            )
        };
        ensure!(progress(0, n), "Cancelled");
        let mut product = load(&paths[0])?;
        let (w, h) = product.pixels.dimensions();
        ensure!(w >= 8 && h >= 8, "Images too small for alignment");
        ensure!(
            !doubled || n >= 2 && u64::from(w) * u64::from(h) <= 25_000_000,
            "2× output needs 2–8 exposures of at most 25 MP"
        );
        let mut rejected = 0;
        if n > 1 {
            let reference = std::mem::replace(&mut product.pixels, Frame::new(0, 0));
            let mut count = if doubled {
                vec![0; (w * h * 4) as usize]
            } else {
                vec![1; (w * h) as usize]
            };
            product.pixels = if doubled {
                Frame::from_fn(w * 2, h * 2, |x, y| {
                    if x % 2 == 0 && y % 2 == 0 {
                        count[(y * 2 * w + x) as usize] = 1;
                    }
                    Rgb(sample(&reference, x as i32, y as i32))
                })
            } else {
                reference.clone()
            };
            for (i, name) in paths.iter().enumerate().skip(1) {
                ensure!(progress(i, n), "Cancelled");
                let image = load(name)?.pixels;
                ensure!(
                    image.dimensions() == (w, h),
                    "All developed frames must have identical dimensions"
                );
                let shift = if !ordered {
                    displacement(&reference, &image)
                } else if n == 2 {
                    (1, 1)
                } else {
                    [(0, 0), (1, 0), (0, 1), (1, 1)][i % 4]
                };
                rejected += add(
                    &image,
                    &reference,
                    &mut product.pixels,
                    &mut count,
                    shift,
                    doubled,
                    || progress(i, n),
                )?;
            }
        }
        ensure!(progress(n, n), "Cancelled");
        let dir = path.parent().context("Choose an output folder")?;
        fs::create_dir_all(dir)?;
        let mut staging = tempfile::NamedTempFile::new_in(dir)?;
        product.write_stack(staging.as_file_mut())?;
        staging.as_file().sync_all()?;
        ensure!(progress(n, n), "Cancelled");
        staging.persist_noclobber(path)?;
        Ok(rejected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn estimate_translation_in_half_pixels_with_moving_foreground() {
        let base = Frame::from_fn(84, 64, |x, y| {
            Rgb([((x * 1801 + y * 277 + 31 * x * y) % 60000) as u16; 3])
        });
        let shifted = Frame::from_fn(84, 64, |x, y| {
            if x < 12 && y < 12 {
                Rgb([30000; 3])
            } else {
                Rgb(sample(&base, x as i32 * 2 + 3, y as i32 * 2 - 4))
            }
        });
        assert_eq!(displacement(&base, &shifted), (3, -4));
    }
}

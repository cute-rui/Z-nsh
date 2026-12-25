//! Local, repeatable RGB16 corrections. Preserve a halo of unmodified rows
//! between strips so a seam never becomes input to a later strip.
use crate::{calibration::Frame, local::Brush, relative};
use anyhow::{ensure, Context, Result};
use image::{imageops, ImageReader};
use nx_contract::Adjust;
use serde_json::Value;
use std::path::Path;

pub(crate) fn strips(
    frame: &mut Frame,
    halo: u32,
    mut operation: impl FnMut(&Frame, u32, u32, u32, &mut Frame),
) {
    let (w, h) = frame.dimensions();
    let rows = (1_048_576 / w).max(halo).max(1);
    let mut original = Vec::new();
    for y in (0..h).step_by(rows as usize) {
        let top = y.saturating_sub(halo);
        let end = (y + rows).min(h);
        let bottom = (end + halo).min(h);
        let mut source = imageops::crop_imm(frame, 0, top, w, bottom - top).to_image();
        if !original.is_empty() {
            source.as_mut()[..original.len()].copy_from_slice(&original);
        }
        original.clear();
        if end < h {
            let stride = w as usize * 3;
            original.extend_from_slice(
                &source.as_raw()
                    [(end - top - halo) as usize * stride..(end - top) as usize * stride],
            );
        }
        operation(&source, top, y, end, frame);
    }
}

pub fn blur(
    frame: &mut Frame,
    sigma: f32,
    mut apply: impl FnMut(&mut image::Rgb<u16>, &image::Rgb<u16>),
) {
    let halo = (sigma * 4.).ceil() as u32 + 2;
    strips(frame, halo, |source, top, start, end, output| {
        let soft = imageops::blur(source, sigma);
        for y in start..end {
            for x in 0..source.width() {
                apply(&mut output[(x, y)], &soft[(x, y - top)]);
            }
        }
    });
}

fn blend(base: &mut [u16; 3], other: [f64; 3], amount: f64) {
    for i in 0..3 {
        base[i] = (base[i] as f64 * (1. - amount) + other[i] * amount).round() as u16;
    }
}
fn rgb(source: &Frame, x: u32, y: u32) -> [f64; 3] {
    source[(x, y)].0.map(f64::from)
}
fn light([r, g, b]: [f64; 3]) -> f64 {
    (r + 2. * g + b) * 0.25
}
fn adjacent(x: u32, y: u32, r: u32, w: u32, h: u32) -> [[(u32, u32); 2]; 4] {
    let (l, t) = (x.saturating_sub(r), y.saturating_sub(r));
    let (right, b) = ((x + r).min(w - 1), (y + r).min(h - 1));
    [
        [(l, y), (right, y)],
        [(x, t), (x, b)],
        [(l, t), (right, b)],
        [(l, b), (right, t)],
    ]
}
// Prefer a pair of agreeing samples across a scratch, preserving straight edges.
fn repair(source: &Frame, x: u32, y: u32, r: u32) -> [f64; 3] {
    let mut best = f64::INFINITY;
    let mut result = rgb(source, x, y);
    for [(ax, ay), (bx, by)] in adjacent(x, y, r, source.width(), source.height()) {
        if (ax, ay) == (x, y) || (bx, by) == (x, y) {
            continue;
        }
        let a = rgb(source, ax, ay);
        let b = rgb(source, bx, by);
        let diff = (0..3).map(|i| (a[i] - b[i]).abs()).sum::<f64>();
        if diff < best {
            best = diff;
            result = std::array::from_fn(|i| (a[i] + b[i]) * 0.5);
        }
    }
    result
}

pub fn dust(
    root: &Path,
    frame: &mut Frame,
    a: &Adjust,
    original: Option<(u32, u32)>,
) -> Result<()> {
    let Some(name) = a.extra.get("dustReference") else {
        return Ok(());
    };
    let file = relative(root, name.as_str().context("Invalid dust reference")?)?;
    let converted = if let Some(size) = original.filter(|s| *s != frame.dimensions()) {
        let converted = crate::develop::system_image(&file, frame.width().max(frame.height()))?;
        ensure!(
            converted.as_ref().and_then(|p| p.original) == Some(size),
            "Choose a same-size flat-field PNG, JPEG or TIFF"
        );
        converted
    } else {
        None
    };
    let file = converted
        .as_ref()
        .map(|v| -> &Path { &v.path })
        .unwrap_or(file.as_path());
    let reader = ImageReader::open(file)?.with_guessed_format()?;
    ensure!(
        matches!(
            reader.format(),
            Some(image::ImageFormat::Jpeg | image::ImageFormat::Tiff | image::ImageFormat::Png)
        ) && reader.into_dimensions()? == frame.dimensions(),
        "Choose a same-size flat-field PNG, JPEG or TIFF"
    );
    let reference = ImageReader::open(file)?
        .with_guessed_format()?
        .decode()?
        .into_luma16();
    let (w, h) = frame.dimensions();
    let r = (w.min(h) / 500).clamp(3, 24);
    strips(frame, r, |source, top, start, end, out| {
        for y in start..end {
            for x in 0..w {
                let center = u32::from(reference[(x, y)][0]);
                let mut ring = adjacent(x, y, r, w, h)
                    .map(|[p, q]| u32::from(reference[p][0]) + u32::from(reference[q][0]));
                ring.sort_unstable();
                let white = (ring[1] + ring[2]) / 4;
                if white > 16384 && center * 100 < white * 78 {
                    blend(&mut out[(x, y)].0, repair(source, x, y - top, r), 1.);
                }
            }
        }
    });
    Ok(())
}

struct Stroke {
    brush: Brush,
    r: u32,
    alpha: f64,
    heal: bool,
}
fn strokes(a: &Adjust, w: u32, h: u32) -> Result<Vec<Stroke>> {
    let mut strokes = Vec::new();
    let mut points = 0;
    ensure!(
        a.local.len() <= 64,
        "At most 64 local adjustments per photo"
    );
    for layer in &a.local {
        if !matches!(layer.kind.as_str(), "heal" | "soften") || layer.params["bypass"] == true {
            continue;
        }
        let path: Vec<[f64; 2]> = serde_json::from_value(layer.geometry["points"].clone())?;
        points += path.len();
        ensure!(
            !path.is_empty()
                && path.len() <= 128
                && points <= 2048
                && path.iter().flatten().all(|v| (0.0..=1.).contains(v)),
            "Invalid repair path"
        );
        let radius = layer.geometry["radius"]
            .as_f64()
            .unwrap_or(0.01)
            .clamp(0.001, 0.4);
        let heal = layer.kind == "heal";
        let short = w.min(h) as f64;
        let r = (radius * short).clamp(1., if heal { 64. } else { short.max(1.) });
        strokes.push(Stroke {
            brush: Brush::new(w as usize, h as usize, &path, r / short),
            r: r.ceil() as u32 + 1,
            alpha: layer.params["opacity"].as_f64().unwrap_or(1.).clamp(0., 1.),
            heal,
        });
    }
    Ok(strokes)
}

pub fn texture(frame: &mut Frame, a: &Adjust) -> Result<()> {
    let (w, h) = frame.dimensions();
    let strokes = strokes(a, w, h)?;
    let level = |key: &str| {
        a.extra
            .get(key)
            .and_then(Value::as_f64)
            .unwrap_or(0.)
            .clamp(0., 100.)
            / 100.
    };
    let (hot, edge, moire, skin) = (
        level("hotPixels"),
        level("edgeNoise"),
        level("moire"),
        level("skin"),
    );
    if strokes.is_empty() && hot + edge + moire + skin == 0. {
        return Ok(());
    }
    let halo = strokes
        .iter()
        .filter(|s| s.heal)
        .map(|s| s.r)
        .max()
        .unwrap_or(1);
    strips(frame, halo, |source, top, start, end, out| {
        for y in start..end {
            for x in 0..w {
                let row = y - top;
                let center = rgb(source, x, row);
                let lightness = light(center);
                let pixel = &mut out[(x, y)].0;
                let mut soften = 0f64;
                let mut spot = None;
                for stroke in &strokes {
                    let mask = stroke
                        .brush
                        .value((x as f64 + 0.5) / w as f64, (y as f64 + 0.5) / h as f64);
                    if mask <= 0. {
                        continue;
                    }
                    if stroke.heal {
                        spot = Some((stroke.r, (mask * 3.).min(1.) * stroke.alpha))
                    } else {
                        soften = soften.max(mask * stroke.alpha)
                    }
                }
                if let Some((r, alpha)) = spot {
                    blend(pixel, repair(source, x, row, r), alpha);
                    continue;
                }
                if skin > 0. {
                    let [r, g, b] = center;
                    if r > g && g > b && r - b > 2200. && g > b * 1.04 && r < g * 1.7 {
                        soften = soften.max(skin);
                    }
                }
                if hot + edge + moire + soften == 0. {
                    continue;
                }
                let neighbors = adjacent(x, row, 1, w, source.height())
                    .map(|[a, b]| [rgb(source, a.0, a.1), rgb(source, b.0, b.1)]);
                let mut sum = [0.; 3];
                let mut weight = 0.;
                let mut max = [0f64; 3];
                let mut low = [65535f64; 3];
                for p in neighbors.iter().flatten() {
                    let k = 1. / (1. + ((light(*p) - lightness) / 3800.).powi(2));
                    weight += k;
                    for i in 0..3 {
                        sum[i] += p[i] * k;
                        max[i] = max[i].max(p[i]);
                        low[i] = low[i].min(p[i]);
                    }
                }
                let smooth = sum.map(|v| v / weight);
                let chroma = lightness - light(smooth);
                let preserve_edges = weight / 8.;
                // A colored impulse stands out in one channel. Retain white stars
                // and highlights supported by neighboring pixels.
                let spikes = center
                    .iter()
                    .enumerate()
                    .filter(|&(i, v)| *v > max[i] + 10000.)
                    .count();
                for i in 0..3 {
                    let mut result = center[i];
                    if hot > 0.
                        && spikes == 1
                        && result > max[i] + 10000.
                        && max[i] - low[i] < 9000.
                    {
                        result += hot * (smooth[i] - result);
                    } else {
                        result += (smooth[i] + chroma - center[i]) * moire * preserve_edges;
                        result += (smooth[i] - result)
                            * (0.60 * soften + 0.72 * edge).min(0.82)
                            * preserve_edges;
                    }
                    pixel[i] = result.round() as u16;
                }
            }
        }
    });
    Ok(())
}

pub fn grain(frame: &mut Frame, a: &Adjust) {
    let amount = a
        .extra
        .get("grain")
        .and_then(Value::as_f64)
        .unwrap_or(0.)
        .clamp(0., 100.);
    if amount == 0. {
        return;
    }
    let size = match a.extra.get("grainSize").and_then(Value::as_str) {
        Some("Medium") => 2,
        Some("Large") => 4,
        _ => 1,
    };
    let random = |x: u32, y: u32| {
        let mut n = x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca77) ^ 0x19398;
        n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
        n = (n ^ (n >> 15)).wrapping_mul(0x846ca68b);
        f64::from(n ^ (n >> 16)) / 4294967295. - 0.5
    };
    for (x, y, p) in frame.enumerate_pixels_mut() {
        let (u, v) = (
            f64::from(x % size) / size as f64,
            f64::from(y % size) / size as f64,
        );
        let (i, j) = (x / size, y / size);
        let noise = |row| random(i, row) * (1. - u) + random(i + 1, row) * u;
        let l = light(p.0.map(f64::from)) / 65535.;
        let delta =
            (noise(j) * (1. - v) + noise(j + 1) * v) * amount * 85. * (4. * l * (1. - l)).sqrt();
        for c in &mut p.0 {
            *c = (*c as f64 + delta).round() as u16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blur_strip_boundary_matches_a_single_full_pass() {
        let mut image = Frame::from_fn(2048, 560, |x, y| {
            image::Rgb([
                x as u16,
                ((y * 913 + x * 51) % 65536) as u16,
                if y == 512 { 65535 } else { 0 },
            ])
        });
        let reference = imageops::blur(&image, 1.4);
        blur(&mut image, 1.4, |color, filtered| *color = *filtered);
        assert!(image
            .as_raw()
            .iter()
            .zip(reference.as_raw())
            .all(|(a, b)| a.abs_diff(*b) <= 1));
    }
}

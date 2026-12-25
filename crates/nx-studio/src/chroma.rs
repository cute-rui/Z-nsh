//! Portable white balance and channel mixing work on the same RGB16 values as export.
use crate::{
    calibration::Frame,
    imaging::{decode, Rendered},
};
use anyhow::{ensure, Context, Result};
use nx_contract::Adjust;
use serde_json::{json, Value};

impl Rendered {
    /// Sample the image after its input transform, profile and geometry.
    /// Reject clipped pixels and do not sample the monitor or proof transform.
    pub fn sample_white(&self, x: f64, y: f64) -> Result<Value> {
        ensure!(
            (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y),
            "Choose a point inside the photo"
        );
        let (w, h) = self.pixels.dimensions();
        let x = (x * w as f64).floor().min((w - 1) as f64) as u32;
        let y = (y * h as f64).floor().min((h - 1) as f64) as u32;
        let mut sum = [0.; 3];
        let mut n = 0;
        for row in y.saturating_sub(2)..=(y + 2).min(h - 1) {
            for col in x.saturating_sub(2)..=(x + 2).min(w - 1) {
                let px = self.pixels[(col, row)].0;
                if px.iter().any(|c| !(1024..=64511).contains(c)) {
                    continue;
                }
                for (s, c) in sum.iter_mut().zip(px) {
                    *s += decode(c as f64 / 65535.)
                }
                n += 1;
            }
        }
        ensure!(
            n > 0,
            "Choose a neutral area away from clipped highlights and shadows"
        );
        let mean = sum.iter().sum::<f64>() / 3.;
        let gains = sum.map(|s| mean / s);
        ensure!(
            gains.iter().all(|gain| (0.125..=8.).contains(gain)),
            "Choose a less saturated area"
        );
        Ok(
            json!({"adjust":{"wb":{"mode":"sample","temp":null,"tint":null,"gains":gains,"amber":null,"green":null}}}),
        )
    }
}

fn estimate(frame: &Frame, mode: &str) -> [f64; 3] {
    let mut total = [0.; 3];
    let stride = (frame.width() as usize * frame.height() as usize / 100_000).max(1);
    for px in frame.pixels().step_by(stride) {
        if px.0.iter().any(|&c| !(2048..=63487).contains(&c)) {
            continue;
        }
        let rgb = px.0.map(|c| decode(c as f64 / 65535.));
        let hi = rgb[0].max(rgb[1]).max(rgb[2]);
        let lo = rgb[0].min(rgb[1]).min(rgb[2]);
        let weight = (lo / hi).powi(2);
        for i in 0..3 {
            total[i] += rgb[i] * weight
        }
    }
    let mean = total.iter().sum::<f64>() / 3.;
    let strength = match mode {
        "Auto 0" => 1.,
        "Auto 1" => 0.85,
        "Auto 2" => 0.6,
        _ => 0.75,
    };
    let limit = if mode == "Natural light auto" {
        1.35
    } else {
        2.5
    };
    total.map(|c| {
        if c > 0.0 {
            (mean / c).clamp(1. / limit, limit).powf(strength)
        } else {
            1.
        }
    })
}

pub(crate) fn gains(pixels: &Frame, a: &Adjust) -> Result<[f64; 3]> {
    let Some(wb) = &a.wb else { return Ok([1.; 3]) };
    let mode = wb.mode.as_deref().unwrap_or_default();
    let mut gains = if let Some(g) = wb.gains {
        ensure!(
            g.iter().all(|v| *v > 0. && *v <= 64.),
            "Invalid white balance gain"
        );
        g
    } else if matches!(mode, "Auto 0" | "Auto 1" | "Auto 2" | "Natural light auto") {
        estimate(pixels, mode)
    } else {
        let t = (wb.temp.unwrap_or(6500.).clamp(1800., 15000.) / 6500.).sqrt();
        [
            t,
            2f64.powf(-wb.tint.unwrap_or(0.).clamp(-100., 100.) / 200.),
            1. / t,
        ]
    };
    let axis = |name: &str| {
        wb.extra
            .get(name)
            .and_then(Value::as_f64)
            .unwrap_or_default()
            .clamp(-6., 6.)
    };
    let amber = 2f64.powf(axis("amber") / 24.);
    gains[0] *= amber;
    gains[1] *= 2f64.powf(axis("green") / 24.);
    gains[2] /= amber;
    Ok(gains)
}

pub(crate) struct Mixer {
    balance: [f64; 3],
    mono: Option<[f64; 3]>,
    tone: f64,
}
impl Mixer {
    pub fn new(a: &Adjust) -> Result<Self> {
        let mut balance = [0.; 3];
        if let Some(v) = a.extra.get("balance") {
            let offsets: [f64; 3] =
                serde_json::from_value(v.clone()).context("Enter three RGB offsets")?;
            ensure!(
                offsets.iter().all(|v| v.abs() <= 100.),
                "RGB balance must be between -100 and 100"
            );
            balance = offsets.map(|n| n / 100.);
        }
        let mut mono = None;
        let mut tone = 0.;
        if let Some(v) = a.extra.get("monochrome") {
            let weights: [f64; 3] = serde_json::from_value(v["weights"].clone())
                .context("Enter the red, green and blue mix")?;
            let sum = weights.iter().sum::<f64>();
            ensure!(
                sum > 0.0 && weights.iter().all(|n| (0.0..=100.).contains(n)),
                "Choose at least one positive monochrome channel"
            );
            mono = Some(weights.map(|n| n / sum));
            tone = v["tone"].as_f64().unwrap_or_default().clamp(-100., 100.) / 100.;
        }
        Ok(Self {
            balance,
            mono,
            tone,
        })
    }
    pub fn is_identity(&self) -> bool {
        self.balance == [0.; 3] && self.mono.is_none()
    }

    pub fn apply(&self, mut rgb: [f64; 3]) -> [f64; 3] {
        for (i, c) in rgb.iter_mut().enumerate() {
            *c += self.balance[i] * 4.0 * *c * (1.0 - *c)
        }
        if let Some(weights) = self.mono {
            let y = rgb
                .iter()
                .zip(weights)
                .map(|(c, w)| c * w)
                .sum::<f64>()
                .clamp(0., 1.);
            let shift = self.tone * y * (1. - y) * 0.6;
            [y + shift, y + 0.12 * shift, y - shift]
        } else {
            rgb
        }
    }
}

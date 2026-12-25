//! Local tone and lens corrections in working RGB. These are general image
//! adjustments. They do not apply proprietary camera profiles.
use crate::calibration::Frame;
use image::{imageops, GrayImage, Luma};
use nx_contract::Adjust;
use serde_json::Value;

pub fn control(a: &Adjust, key: &str) -> f64 {
    a.extra
        .get(key)
        .and_then(Value::as_f64)
        .unwrap_or_default()
        .clamp(-100., 100.)
        / 100.
}

pub fn fisheye_model(name: &str) -> bool {
    name.to_ascii_lowercase()
        .replace([' ', '-'], "")
        .contains("fisheye")
}

fn luma(rgb: [u16; 3]) -> f64 {
    let [r, g, b] = rgb.map(|c| c as f64 / 65535.);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub struct Lighting {
    amount: f64,
    base: Option<GrayImage>,
}
impl Lighting {
    pub fn new(frame: &Frame, a: &Adjust) -> Self {
        let amount = control(a, "dynamicLight").max(0.);
        let base =
            if amount > 0. && a.extra.get("lightQuality").and_then(Value::as_str) == Some("HQ") {
                let (w, h) = frame.dimensions();
                let scale = (512. / w.max(h) as f64).min(1.);
                let w = (scale * w as f64).round().max(1.) as u32;
                let h = (scale * h as f64).round().max(1.) as u32;
                let small = imageops::thumbnail(frame, w, h);
                let gray = GrayImage::from_fn(w, h, |x, y| {
                    Luma([(luma(small[(x, y)].0) * 255.).round() as u8])
                });
                Some(imageops::blur(
                    &gray,
                    (w.max(h) as f32 / 60.).clamp(1., 10.),
                ))
            } else {
                None
            };
        Self { amount, base }
    }

    pub fn is_off(&self) -> bool {
        self.amount == 0.
    }

    pub fn gain(&self, rgb: [u16; 3], x: f64, y: f64) -> f64 {
        if self.is_off() {
            return 1.;
        }
        let light = luma(rgb);
        let surround = self.base.as_ref().map_or(light, |map| {
            let u = (x * map.width() as f64 - 0.5).max(0.);
            let v = (y * map.height() as f64 - 0.5).max(0.);
            let sample = |row: u32| {
                let row = row.min(map.height() - 1);
                let a = map[(u as u32, row)][0] as f64;
                let b = map[((u as u32 + 1).min(map.width() - 1), row)][0] as f64;
                a + (b - a) * u.fract()
            };
            (sample(v as u32) * (1. - v.fract()) + sample(v as u32 + 1) * v.fract()) / 255.
        });
        // Ease large gain changes near highlight edges. Keep black and white fixed.
        let lift = (1. - light).powi(2) * (1.25 + 1.25 * (1. - surround));
        1. + self.amount * lift
    }
}

pub fn correct(frame: &mut Frame, a: &Adjust) {
    let dehaze = control(a, "flare").max(0.);
    if dehaze > 0. {
        let mut histogram = [0u64; 256];
        for p in frame.pixels() {
            histogram[(p[0].min(p[1]).min(p[2]) >> 8) as usize] += 1;
        }
        let threshold = u64::from(frame.width()) * u64::from(frame.height()) / 100;
        let mut sum = 0;
        let floor = histogram
            .iter()
            .position(|n| {
                sum += n;
                sum > threshold
            })
            .unwrap_or(0);
        let veil = floor.min(36) as f64 * 256. * dehaze * 0.9;
        for value in frame.as_mut() {
            *value = ((f64::from(*value) - veil) * 65535. / (65535. - veil)).round() as u16;
        }
    }
    let fringe = control(a, "purpleFringe").max(0.);
    let recover = control(a, "diffraction").max(0.);
    if fringe == 0. && recover == 0. {
        return;
    }
    crate::detail::strips(frame, 1, |source, top, start, end, output| {
        let (w, h) = source.dimensions();
        for y in start..end {
            let row = y - top;
            for x in 0..w {
                let pixel = &mut output[(x, y)];
                let mut low = pixel.0;
                let mut high = pixel.0;
                let mut sum = [0u32; 3];
                let mut dark = luma(pixel.0);
                let mut bright = dark;
                for (u, v) in [
                    (x.saturating_sub(1), row),
                    ((x + 1).min(w - 1), row),
                    (x, row.saturating_sub(1)),
                    (x, (row + 1).min(h - 1)),
                ] {
                    let p = source[(u, v)].0;
                    for i in 0..3 {
                        low[i] = low[i].min(p[i]);
                        high[i] = high[i].max(p[i]);
                        sum[i] += u32::from(p[i]);
                    }
                    dark = dark.min(luma(p));
                    bright = bright.max(luma(p));
                }
                if recover > 0. {
                    for i in 0..3 {
                        let v = f64::from(pixel[i]);
                        let sharpened = v + (v - sum[i] as f64 * 0.25) * recover;
                        pixel[i] = sharpened.round().clamp(low[i] as f64, high[i] as f64) as u16;
                    }
                }
                if fringe > 0. {
                    let purple = pixel[0].min(pixel[2]).saturating_sub(pixel[1]) as f64;
                    let edge = ((bright - dark - 0.15) * 3.).clamp(0., 1.);
                    let coverage = ((purple - 1600.) / 6500.).clamp(0., 1.) * edge * fringe;
                    let neutral = luma(pixel.0) * 65535.;
                    for c in &mut pixel.0 {
                        *c = (*c as f64 * (1. - coverage) + neutral * coverage).round() as u16;
                    }
                }
            }
        }
    });
}

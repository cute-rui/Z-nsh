//! Propose red-eye masks from paired circular red highlights. Only reviewed
//! suggestions become sidecar layers. Detection never writes the source.
use crate::{
    calibration::Frame,
    catalog::Catalog,
    imaging::{render, Output},
    relative,
};
use anyhow::Result;
use serde_json::{json, Value};

struct Spot {
    x: f64,
    y: f64,
    radius: f64,
}
impl Spot {
    fn pair(&self, other: &Self) -> bool {
        let scale = self.radius.max(other.radius);
        let separation = (self.x - other.x).abs() / scale;
        (5.0..=36.0).contains(&separation)
            && (self.y - other.y).abs() < scale.max(separation * scale * 0.19)
            && self.radius.min(other.radius) > scale * 0.6
    }
}

fn detect(frame: &Frame) -> Vec<Value> {
    let (w, h) = frame.dimensions();
    let short = w.min(h);
    if short < 32 {
        return vec![];
    }
    let mut red = frame
        .pixels()
        .map(|p| {
            let [r, g, b] = p.0.map(u32::from);
            r > 11000 && r > 2 * g && 3 * r > 5 * b && g.max(b) < 29000
        })
        .collect::<Vec<_>>();
    let mut spots = vec![];
    let mut stack = Vec::new();
    for i in 0..red.len() {
        if !std::mem::take(&mut red[i]) {
            continue;
        }
        let (x, y) = (i as u32 % w, i as u32 / w);
        let (mut left, mut right, mut top, mut bottom) = (x, x, y, y);
        let mut count = 0;
        stack.push((x, y));
        while let Some((u, v)) = stack.pop() {
            count += 1;
            left = left.min(u);
            right = right.max(u);
            top = top.min(v);
            bottom = bottom.max(v);
            for b in v.saturating_sub(1)..=(v + 1).min(h - 1) {
                for a in u.saturating_sub(1)..=(u + 1).min(w - 1) {
                    if std::mem::take(&mut red[(b * w + a) as usize]) {
                        stack.push((a, b));
                    }
                }
            }
        }
        let (dx, dy) = (right - left + 1, bottom - top + 1);
        if count < 6
            || dx.max(dy) > short / 10
            || dx.min(dy) * 5 < dx.max(dy) * 3
            || count * 3 < dx * dy
        {
            continue;
        }
        let x = (right + left + 1) as f64 / 2.;
        let y = (bottom + top + 1) as f64 / 2.;
        let radius = dx.max(dy) as f64 / 2.;
        // Require surrounding dark iris pixels to suppress skin, lights and signs.
        let mut dark = 0;
        for a in 0..16 {
            let (s, c) = (a as f64 * std::f64::consts::TAU / 16.).sin_cos();
            let (u, v) = (x + radius * 1.45 * c, y + radius * 1.45 * s);
            if u >= 0. && v >= 0. && u < w as f64 && v < h as f64 {
                let p = frame[(u as u32, v as u32)];
                if p.0.iter().all(|&c| c < 29000) {
                    dark += 1
                }
            }
        }
        if dark >= 8 && spots.len() < 512 {
            spots.push(Spot { x, y, radius })
        }
    }
    spots
        .iter()
        .filter(|p| spots.iter().any(|s| p.pair(s)))
        .take(32)
        .map(|p| {
            json!({"type":"redEye","geometry":{"unit":"short","x":p.x/w as f64,"y":p.y/h as f64,
            "radius":p.radius*1.5/short as f64},"params":{"opacity":1.0}})
        })
        .collect()
}

impl Catalog {
    pub fn detect_eyes(&self, path: &str) -> Result<Vec<Value>> {
        let (_, doc) = self.asset(path)?;
        let output = Output {
            size: "long".into(),
            length: 2048,
            space: "sRGB".into(),
            ..Default::default()
        };
        let photo = render(&self.root, &relative(&self.root, path)?, &doc, &output)?;
        Ok(detect(&photo.pixels))
    }
}

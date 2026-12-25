//! Non-destructive, normalized image coordinates. Brush strokes are rasterized
//! once at bounded resolution, then sampled bilinearly during development.
use anyhow::{ensure, Result};
use nx_contract::Adjust;

pub(crate) struct Brush {
    w: usize,
    h: usize,
    map: Vec<f32>,
}
impl Brush {
    pub(crate) fn new(w: usize, h: usize, points: &[[f64; 2]], r: f64) -> Self {
        let scale = 768.0 / (w.max(h) as f64);
        let (w, h) = (
            ((w as f64 * scale).round() as usize).max(2),
            ((h as f64 * scale).round() as usize).max(2),
        );
        let mut map = vec![0f32; w * h];
        let radius = r * w.min(h) as f64;
        let pos = |p: [f64; 2]| (p[0] * (w - 1) as f64, p[1] * (h - 1) as f64);
        let mut start = pos(points[0]);
        for point in points {
            let end = pos(*point);
            let (vx, vy) = (end.0 - start.0, end.1 - start.1);
            let len = vx * vx + vy * vy;
            let left = (end.0.min(start.0) - radius).floor() as usize;
            let top = (end.1.min(start.1) - radius).floor() as usize;
            let right = ((end.0.max(start.0) + radius).ceil() as usize).min(w - 1);
            let bottom = ((end.1.max(start.1) + radius).ceil() as usize).min(h - 1);
            for y in top..=bottom {
                for x in left..=right {
                    let (dx, dy) = (x as f64 - start.0, y as f64 - start.1);
                    let u = ((dx * vx + dy * vy) / len.max(1e-10)).clamp(0., 1.);
                    let d = ((dx - u * vx).powi(2) + (dy - u * vy).powi(2)).sqrt();
                    map[y * w + x] = map[y * w + x].max((1.0 - d / radius) as f32)
                }
            }
            start = end;
        }
        Self { w, h, map }
    }
    pub(crate) fn value(&self, x: f64, y: f64) -> f64 {
        let (x, y) = (x * (self.w - 1) as f64, y * (self.h - 1) as f64);
        let (u, v) = (x.fract(), y.fract());
        let index = y as usize * self.w + x as usize;
        let line =
            |offset: usize| self.map[offset] as f64 * (1. - u) + self.map[offset + 1] as f64 * u;
        line(index) * (1. - v) + line(index + self.w) * v
    }
}
enum Shape {
    Feather,
    Linear(f64, f64),
    Stroke(Brush),
    RedEye,
}
struct Mask {
    x: f64,
    y: f64,
    rx: f64,
    ry: f64,
    opacity: f64,
    ev: f64,
    shape: Shape,
}
pub(crate) struct Masks(Vec<Mask>);
impl Masks {
    pub fn new(adjust: &Adjust, w: u32, h: u32) -> Result<Self> {
        ensure!(
            adjust.local.len() <= 64,
            "At most 64 local adjustments per photo"
        );
        let mut items = Vec::new();
        let mut point_count = 0;
        for local in &adjust.local {
            if local.params["bypass"] == true {
                continue;
            }
            let coord = |name: &str, default: f64| local.geometry[name].as_f64().unwrap_or(default);
            let x = coord("x", 0.5);
            let y = coord("y", 0.5);
            let radius = coord("radius", 0.2).clamp(0.001, 2.);
            let shape = match local.kind.as_str() {
                "brush" if local.geometry.get("points").is_some() => {
                    let points: Vec<[f64; 2]> =
                        serde_json::from_value(local.geometry["points"].clone())?;
                    point_count += points.len();
                    ensure!(
                        !points.is_empty()
                            && point_count <= 2048
                            && points.len() <= 128
                            && points.iter().flatten().all(|p| (0.0..=1.0).contains(p)),
                        "Invalid brush path"
                    );
                    Shape::Stroke(Brush::new(w as usize, h as usize, &points, radius))
                }
                "gradient" => Shape::Linear(coord("dx", 1.), coord("dy", 0.)),
                "point" | "radial" | "brush" => Shape::Feather,
                "redEye" => Shape::RedEye,
                _ => continue,
            };
            // Older masks use a radius relative to each axis independently.
            let round = local.geometry["unit"] == "short";
            let short = w.min(h) as f64;
            let rx = if round {
                radius * short / w as f64
            } else {
                radius
            };
            let ry = if round {
                radius * short / h as f64
            } else {
                radius
            };
            items.push(Mask {
                x,
                y,
                rx,
                ry,
                shape,
                opacity: local.params["opacity"].as_f64().unwrap_or(1.).clamp(0., 1.),
                ev: local.params["exposure"]
                    .as_f64()
                    .unwrap_or(0.)
                    .clamp(-5., 5.),
            });
        }
        Ok(Self(items))
    }
    pub fn apply(&self, x: f64, y: f64, rgb: &mut [u16; 3]) -> f64 {
        let mut ev = 0.;
        for mask in &self.0 {
            let (dx, dy) = ((x - mask.x) / mask.rx, (y - mask.y) / mask.ry);
            let coverage = match &mask.shape {
                Shape::Stroke(b) => b.value(x, y),
                Shape::Linear(a, b) => dx * a + dy * b + 0.5,
                Shape::Feather => 1. - (dx * dx + dy * dy).sqrt(),
                Shape::RedEye => {
                    let distance = (dx * dx + dy * dy).sqrt();
                    let neutral = (rgb[1] as f64 + rgb[2] as f64) / 2.;
                    let red = rgb[0] as f64;
                    if distance < 1. && red > 1.5 * neutral && red > 6000. {
                        let alpha = ((1. - distance) * 4.).min(1.) * mask.opacity;
                        rgb[0] = (red * (1. - alpha) + neutral * alpha).round() as u16;
                    }
                    continue;
                }
            };
            ev += coverage.clamp(0., 1.) * mask.opacity * mask.ev;
        }
        if ev == 0. {
            1.
        } else {
            2f64.powf(ev.clamp(-20., 20.))
        }
    }
}

//! Original display looks for normalized log-encoded RGB previews.
//! Camera encodings and reference documents are described in docs/imaging.md.
use nx_render::Cube;
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock};

#[derive(PartialEq, Clone, Copy)]
enum Source {
    Nikon,
    Red,
}
impl Source {
    fn linear(self, v: f64) -> f64 {
        match self {
            Self::Nikon => {
                let code = 1023. * v;
                if code < 452. {
                    (code / 650.).powi(3) - 0.0075
                } else {
                    ((code - 619.) / 150.).exp()
                }
            }
            Self::Red => (10f64.powf(v / 0.224282) - 1.) / 155.975327 - 0.01,
        }
    }
    fn working(self, input: [f64; 3]) -> [f64; 3] {
        fn matrix(m: [[f64; 3]; 3], [r, g, b]: [f64; 3]) -> [f64; 3] {
            m.map(|[x, y, z]| x * r + y * g + z * b)
        }
        let linear = input.map(|x| self.linear(x));
        if input[0] == input[1] && input[1] == input[2] {
            return linear;
        }
        match self {
            Self::Nikon => matrix(
                [
                    [1.660491, -0.587641, -0.072850],
                    [-0.124550, 1.132900, -0.008350],
                    [-0.018151, -0.100579, 1.118730],
                ],
                linear,
            ),
            Self::Red => {
                let xyz = matrix(
                    [
                        [0.735275, 0.068609, 0.146571],
                        [0.286694, 0.842979, -0.129673],
                        [-0.079681, -0.347343, 1.516081],
                    ],
                    linear,
                );
                matrix(
                    [
                        [3.240970, -1.537383, -0.498611],
                        [-0.969244, 1.875968, 0.041555],
                        [0.055630, -0.203977, 1.056972],
                    ],
                    xyz,
                )
            }
        }
    }
}

// The inverse transfer and primaries follow the input specifications. These
// contrast, saturation and shoulder choices are Z-nsh's own display rendering.
struct Preset(Source, &'static str, &'static str, f64, f64, f64);
use Source::*;
const PRESETS: [Preset; 13] = [
    Preset(Nikon, "n-natural", "Natural", 1., 1., 1.),
    Preset(Nikon, "n-soft", "Soft", 1., 0.82, 0.92),
    Preset(Nikon, "n-contrast", "Contrast", 1., 1.18, 1.08),
    Preset(Nikon, "n-down", "−1 EV", 0.5, 1., 1.),
    Preset(Nikon, "n-up", "+1 EV", 2., 1., 1.),
    Preset(Red, "r-natural", "Natural", 1., 1., 1.),
    Preset(Red, "r-soft", "Soft", 1., 0.82, 0.92),
    Preset(Red, "r-contrast", "Contrast", 1., 1.18, 1.08),
    Preset(Red, "r-down", "−1 EV", 0.5, 1., 1.),
    Preset(Red, "r-up", "+1 EV", 2., 1., 1.),
    Preset(Red, "r-vivid", "Vivid", 1., 1.05, 1.25),
    Preset(Red, "r-muted", "Muted", 1., 0.94, 0.65),
    Preset(Red, "r-mono", "Monochrome", 1., 1.1, 0.),
];
fn encode(l: f64) -> u16 {
    let v = if l <= 0.0031308 {
        12.92 * l
    } else {
        1.055 * l.powf(1. / 2.4) - 0.055
    };
    (v.clamp(0., 1.) * 65535.).round() as u16
}
impl Preset {
    fn render(&self, input: [f64; 3]) -> [u16; 3] {
        let rgb = self.0.working(input).map(|v| v * self.3);
        let y = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        if y <= 0. {
            return [0; 3];
        }
        let exposure = 0.18 * (y / 0.18).powf(self.4);
        let tone = exposure / (exposure + 0.82);
        let chroma = rgb.map(|v| (v - y) * tone / y * self.5);
        // Move towards the neutral axis just enough to stay in the display gamut.
        let mut mix = 1f64;
        for v in chroma {
            if v > 0. {
                mix = mix.min((1. - tone) / v);
            }
            if v < 0. {
                mix = mix.min(-tone / v);
            }
        }
        chroma.map(|v| encode(tone + v * mix))
    }
}
pub(crate) fn lookup(id: &str) -> Option<Arc<Cube>> {
    static CACHE: [OnceLock<Arc<Cube>>; PRESETS.len()] = [const { OnceLock::new() }; PRESETS.len()];
    let (i, look) = PRESETS.iter().enumerate().find(|(_, p)| p.1 == id)?;
    Some(
        CACHE[i]
            .get_or_init(|| Arc::new(Cube::monitor_33(|v| look.render(v))))
            .clone(),
    )
}
pub(crate) fn list() -> Value {
    Value::Array(
        PRESETS
            .iter()
            .map(|p| json!({"family":if p.0==Nikon{"N-Log"}else{"Log3G10"},"id":p.1,"label":p.2}))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_points_and_all_display_cubes() {
        assert!((Nikon.linear(372. / 1023.) - 0.18).abs() < 0.001);
        assert!((Nikon.linear(619. / 1023.) - 1.).abs() < 1e-8);
        assert!((Red.linear(1. / 3.) - 0.18).abs() < 0.00001);
        assert!(lookup("missing").is_none());
        assert_eq!(PRESETS.iter().filter(|p| p.0 == Nikon).count(), 5);
        let mut signatures = std::collections::BTreeSet::new();
        for p in &PRESETS {
            let cube = lookup(p.1).unwrap();
            assert!(Arc::ptr_eq(&cube, &lookup(p.1).unwrap()));
            // Lattice vertices have the correct channel order and keep gray neutral.
            let gray = cube.sample16([32768; 3]);
            assert!(gray[0].abs_diff(gray[1]) < 5 && gray[0].abs_diff(gray[2]) < 5);
            let probe = cube.sample16([32768, 24576, 16384]);
            let expected = p.render([0.5, 0.375, 0.25]);
            for c in 0..3 {
                assert!(probe[c].abs_diff(expected[c]) < 10, "{}", p.1);
            }
            assert!(signatures.insert((gray, probe)), "{}", p.1);
            if p.5 == 0. {
                assert_eq!(probe, [probe[0]; 3]);
            }
        }
    }
}

use std::f64::consts::FRAC_1_SQRT_2;

use nx_contract::{ColorProfile, Exposure, Nxa};

/// Row-major 2x2 mix of encoded chroma `(q1, q2)`.
///
/// `q1 = (R - G) / sqrt(2)` and `q2 = (R + G - 2B) / sqrt(6)`.
#[derive(Clone, Copy, Debug)]
pub struct ChromaMatrix {
    m11: f64,
    m12: f64,
    m21: f64,
    m22: f64,
}

impl ChromaMatrix {
    /// Returns `None` when a coefficient is not finite.
    pub fn new(m11: f64, m12: f64, m21: f64, m22: f64) -> Option<Self> {
        if ![m11, m12, m21, m22].into_iter().all(f64::is_finite) {
            return None;
        }
        Some(Self { m11, m12, m21, m22 })
    }

    fn mix(self, rgb: [u8; 3]) -> [u8; 3] {
        let r = f64::from(rgb[0]);
        let g = f64::from(rgb[1]);
        let b = f64::from(rgb[2]);
        let sqrt6 = 6.0_f64.sqrt();
        let p = (r + g + b) / 3.0;
        let q1 = (r - g) * FRAC_1_SQRT_2;
        let q2 = (r + g - 2.0 * b) / sqrt6;
        let mixed_q1 = self.m11 * q1 + self.m12 * q2;
        let mixed_q2 = self.m21 * q1 + self.m22 * q2;
        [
            round_code(p + mixed_q1 * FRAC_1_SQRT_2 + mixed_q2 / sqrt6),
            round_code(p - mixed_q1 * FRAC_1_SQRT_2 + mixed_q2 / sqrt6),
            round_code(p - 2.0 * mixed_q2 / sqrt6),
        ]
    }
}

#[derive(Debug)]
struct ChromaTable {
    matrices: Vec<ChromaMatrix>,
}

impl ChromaTable {
    fn new(matrices: Vec<ChromaMatrix>) -> Option<Self> {
        if matrices.is_empty() {
            return None;
        }
        Some(Self { matrices })
    }

    fn mix(&self, rgb: [u8; 3]) -> [u8; 3] {
        let p = (u16::from(rgb[0]) + u16::from(rgb[1]) + u16::from(rgb[2])) / 3;
        let bin = usize::from(p) * self.matrices.len() / 256;
        self.matrices[bin].mix(rgb)
    }
}

/// Monotonic output codes, one per brightness bin.
///
/// Encoded channel `c` reads bin `c * len / 256`.
#[derive(Debug)]
pub struct ToneTable {
    codes: Vec<u8>,
}

impl ToneTable {
    /// Returns `None` when `codes` is empty or decreases.
    pub fn new(codes: Vec<u8>) -> Option<Self> {
        if codes.is_empty() || !codes.is_sorted() {
            return None;
        }
        Some(Self { codes })
    }

    fn map_channel(&self, encoded: u8) -> u8 {
        let bin = usize::from(encoded) * self.codes.len() / 256;
        self.codes[bin]
    }
}

/// Row-major 8-bit sRGB image, 3 bytes per pixel.
pub struct Image {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
    chroma: Option<ChromaTable>,
    tone: Option<ToneTable>,
}

impl Image {
    /// Returns `None` when `rgb.len()` is not `width * height * 3`.
    pub fn new(width: u32, height: u32, rgb: Vec<u8>) -> Option<Self> {
        let pixels = (width as usize).checked_mul(height as usize)?;
        let bytes = pixels.checked_mul(3)?;
        if rgb.len() != bytes {
            return None;
        }
        Some(Self {
            width,
            height,
            rgb,
            chroma: None,
            tone: None,
        })
    }

    pub fn with_chroma(mut self, chroma: ChromaMatrix) -> Self {
        self.chroma = ChromaTable::new(vec![chroma]);
        self
    }

    pub fn with_tone(mut self, tone: ToneTable) -> Self {
        self.tone = Some(tone);
        self
    }

    /// Returns `None` when a sample rounds outside 0..=255, the codes are empty or decrease,
    /// the matrix is empty, or a coefficient is not finite.
    pub fn with_profile(self, profile: &ColorProfile) -> Option<Self> {
        let mut codes = Vec::with_capacity(profile.tone.len());
        for sample in &profile.tone {
            let rounded = sample.round();
            if !(0.0..=255.0).contains(&rounded) {
                return None;
            }
            codes.push(rounded as u8);
        }
        let mut matrices = Vec::with_capacity(profile.matrix.len());
        for row in &profile.matrix {
            matrices.push(ChromaMatrix::new(row[0], row[1], row[2], row[3])?);
        }
        let chroma = ChromaTable::new(matrices)?;
        let mut image = self.with_tone(ToneTable::new(codes)?);
        image.chroma = Some(chroma);
        Some(image)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputSize {
    pub width: u32,
    pub height: u32,
}

/// Nearest-neighbor resize, then exposure in linear light, then 8-bit sRGB.
/// A chroma matrix on the image mixes encoded chroma before that exposure.
/// A tone table on the image replaces each encoded channel.
pub fn render(source: &Image, exposure: Exposure, size: OutputSize) -> Vec<u8> {
    let dst_w = size.width as usize;
    let dst_h = size.height as usize;
    let src_w = source.width as usize;
    let src_h = source.height as usize;
    if dst_w == 0 || dst_h == 0 || src_w == 0 || src_h == 0 {
        return Vec::new();
    }

    let gain = 2f64.powf(exposure.value());
    let mut out = vec![0; dst_w * dst_h * 3];
    for y in 0..dst_h {
        let sy = y * src_h / dst_h;
        for x in 0..dst_w {
            let sx = x * src_w / dst_w;
            let src_i = (sy * src_w + sx) * 3;
            let dst_i = (y * dst_w + x) * 3;
            let sample = [
                source.rgb[src_i],
                source.rgb[src_i + 1],
                source.rgb[src_i + 2],
            ];
            let sample = match &source.chroma {
                Some(chroma) => chroma.mix(sample),
                None => sample,
            };
            for channel in 0..3 {
                let linear = srgb8_to_linear(sample[channel]) * gain;
                let encoded = linear_to_srgb8(linear);
                out[dst_i + channel] = match &source.tone {
                    Some(tone) => tone.map_channel(encoded),
                    None => encoded,
                };
            }
        }
    }
    out
}

pub fn render_nxa(source: &Image, nxa: &Nxa, size: OutputSize) -> Vec<u8> {
    let exposure = nxa
        .adjust
        .as_ref()
        .and_then(|adjust| adjust.exposure)
        .unwrap_or(Exposure::new(0.0).expect("zero stops is in range"));
    render(source, exposure, size)
}

pub fn preview(source: &Image, exposure: Exposure, size: OutputSize) -> Vec<u8> {
    render(source, exposure, size)
}

pub fn thumbnail(source: &Image, exposure: Exposure, size: OutputSize) -> Vec<u8> {
    render(source, exposure, size)
}

pub fn export(source: &Image, exposure: Exposure, size: OutputSize) -> Vec<u8> {
    render(source, exposure, size)
}

pub fn passes_precision_gate(rmse: f64, psnr_db: f64) -> bool {
    const MAX_RMSE_OF_FULL_SCALE: f64 = 0.015;
    const MIN_PSNR_DB: f64 = 37.0;
    rmse <= MAX_RMSE_OF_FULL_SCALE && psnr_db >= MIN_PSNR_DB
}

fn round_code(channel: f64) -> u8 {
    channel.round().clamp(0.0, 255.0) as u8
}

fn srgb8_to_linear(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb8(linear: f64) -> u8 {
    let x = linear.clamp(0.0, 1.0);
    let encoded = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

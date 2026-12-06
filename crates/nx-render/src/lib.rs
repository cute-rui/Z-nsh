use nx_contract::Exposure;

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
            tone: None,
        })
    }

    pub fn with_tone(mut self, tone: ToneTable) -> Self {
        self.tone = Some(tone);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputSize {
    pub width: u32,
    pub height: u32,
}

/// Nearest-neighbor resize, then exposure in linear light, then 8-bit sRGB.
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
            for channel in 0..3 {
                let linear = srgb8_to_linear(source.rgb[src_i + channel]) * gain;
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

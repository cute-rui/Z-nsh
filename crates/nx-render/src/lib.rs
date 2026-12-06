use std::f64::consts::FRAC_1_SQRT_2;

use nx_contract::{ColorProfile, Exposure, Nxa, LUT_SIZE};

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

/// 65x65x65 sRGB-16 lattice. Point `(r, g, b)` is index `(r * 65 + g) * 65 + b`.
#[derive(Debug)]
pub struct ProfileLut {
    samples: Vec<[u16; 3]>,
}

impl ProfileLut {
    /// Returns `None` when `size` is not 65 or `samples` is not `size` cubed.
    pub fn new(size: u32, samples: Vec<[u16; 3]>) -> Option<Self> {
        if size != LUT_SIZE {
            return None;
        }
        let points = (LUT_SIZE as usize).pow(3);
        if samples.len() != points {
            return None;
        }
        Some(Self { samples })
    }

    /// Comma-separated sRGB-16 codes, the `lut3d.data` text.
    pub fn data(samples: &[[u16; 3]]) -> String {
        let mut parts = Vec::with_capacity(samples.len() * 3);
        for sample in samples {
            parts.push(sample[0].to_string());
            parts.push(sample[1].to_string());
            parts.push(sample[2].to_string());
        }
        parts.join(",")
    }

    fn from_data(text: &str) -> Option<Self> {
        Self::new(LUT_SIZE, parse_triples(text)?)
    }

    fn sample(&self, rgb: [u8; 3]) -> [u8; 3] {
        let axis = |channel: u8| -> (usize, usize, f64) {
            let last = (LUT_SIZE - 1) as f64;
            let t = (f64::from(channel) * last / 255.0).clamp(0.0, last);
            let mut index = t.floor() as usize;
            let mut fraction = t - index as f64;
            if index >= LUT_SIZE as usize - 1 {
                index = LUT_SIZE as usize - 2;
                fraction = 1.0;
            }
            (index, index + 1, fraction)
        };
        let (r0, r1, rf) = axis(rgb[0]);
        let (g0, g1, gf) = axis(rgb[1]);
        let (b0, b1, bf) = axis(rgb[2]);
        let n = LUT_SIZE as usize;
        let mut out = [0u8; 3];
        for channel in 0..3 {
            let mut acc = 0.0;
            for (ri, rw) in [(r0, 1.0 - rf), (r1, rf)] {
                for (gi, gw) in [(g0, 1.0 - gf), (g1, gf)] {
                    for (bi, bw) in [(b0, 1.0 - bf), (b1, bf)] {
                        let code = self.samples[(ri * n + gi) * n + bi][channel];
                        acc += f64::from(code) * rw * gw * bw;
                    }
                }
            }
            out[channel] = round_code(acc / 65535.0 * 255.0);
        }
        out
    }
}

fn parse_triples(text: &str) -> Option<Vec<[u16; 3]>> {
    if text.is_empty() {
        return None;
    }
    let mut samples = Vec::new();
    let mut channel = 0;
    let mut pixel = [0u16; 3];
    for part in text.split(',') {
        pixel[channel] = part.parse().ok()?;
        channel += 1;
        if channel == 3 {
            samples.push(pixel);
            channel = 0;
        }
    }
    if channel != 0 {
        return None;
    }
    Some(samples)
}

/// Row-major 8-bit sRGB image, 3 bytes per pixel.
pub struct Image {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
    chroma: Option<ChromaTable>,
    tone: Option<ToneTable>,
    lut: Option<ProfileLut>,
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
            lut: None,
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
        image.lut = ProfileLut::from_data(&profile.lut3d.data);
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
/// A 65x65x65 profile LUT replaces both, and exposure still runs on its sample.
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
            let graded = if let Some(lut) = &source.lut {
                lut.sample(sample)
            } else {
                match &source.chroma {
                    Some(chroma) => chroma.mix(sample),
                    None => sample,
                }
            };
            for channel in 0..3 {
                let linear = srgb8_to_linear(graded[channel]) * gain;
                let encoded = linear_to_srgb8(linear);
                out[dst_i + channel] = if source.lut.is_some() {
                    encoded
                } else {
                    match &source.tone {
                        Some(tone) => tone.map_channel(encoded),
                        None => encoded,
                    }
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

pub fn grade_preview(
    source: &Image,
    exposure: Exposure,
    size: OutputSize,
    brightness: i32,
    contrast: i32,
    saturation: i32,
    highlights: i32,
    shadows: i32,
    black: u8,
    white: u8,
) -> Vec<u8> {
    let exposed = preview(source, exposure, size);
    let mut graded = Vec::with_capacity(exposed.len());
    for pixel in exposed.chunks_exact(3) {
        let Some(rgb) = apply_brightness_contrast_saturation_highlights_shadows_levels(
            [pixel[0], pixel[1], pixel[2]],
            brightness,
            contrast,
            saturation,
            highlights,
            shadows,
            black,
            white,
        ) else {
            return Vec::new();
        };
        graded.extend_from_slice(&rgb);
    }
    graded
}

pub fn grade_export(
    source: &Image,
    exposure: Exposure,
    size: OutputSize,
    brightness: i32,
    contrast: i32,
    saturation: i32,
    highlights: i32,
    shadows: i32,
    black: u8,
    white: u8,
) -> Vec<u8> {
    grade_preview(
        source, exposure, size, brightness, contrast, saturation, highlights, shadows, black, white,
    )
}

pub fn grade_thumbnail(
    source: &Image,
    exposure: Exposure,
    size: OutputSize,
    brightness: i32,
    contrast: i32,
    saturation: i32,
    highlights: i32,
    shadows: i32,
    black: u8,
    white: u8,
) -> Vec<u8> {
    grade_preview(
        source, exposure, size, brightness, contrast, saturation, highlights, shadows, black, white,
    )
}

pub fn grade_preview_histogram(
    source: &Image,
    exposure: Exposure,
    size: OutputSize,
    brightness: i32,
    contrast: i32,
    saturation: i32,
    highlights: i32,
    shadows: i32,
    black: u8,
    white: u8,
) -> [u32; 256] {
    luminance_histogram(&grade_preview(
        source, exposure, size, brightness, contrast, saturation, highlights, shadows, black, white,
    ))
}

pub fn grade_preview_rgb_histogram(
    source: &Image,
    exposure: Exposure,
    size: OutputSize,
    brightness: i32,
    contrast: i32,
    saturation: i32,
    highlights: i32,
    shadows: i32,
    black: u8,
    white: u8,
) -> ([u32; 256], [u32; 256], [u32; 256]) {
    rgb_histogram(&grade_preview(
        source, exposure, size, brightness, contrast, saturation, highlights, shadows, black, white,
    ))
}

pub fn grade_preview_log2_histogram(
    source: &Image,
    exposure: Exposure,
    size: OutputSize,
    brightness: i32,
    contrast: i32,
    saturation: i32,
    highlights: i32,
    shadows: i32,
    black: u8,
    white: u8,
) -> [u32; 256] {
    log2_histogram(grade_preview_histogram(
        source, exposure, size, brightness, contrast, saturation, highlights, shadows, black, white,
    ))
}

pub fn grade_preview_log2_rgb_histogram(
    source: &Image,
    exposure: Exposure,
    size: OutputSize,
    brightness: i32,
    contrast: i32,
    saturation: i32,
    highlights: i32,
    shadows: i32,
    black: u8,
    white: u8,
) -> ([u32; 256], [u32; 256], [u32; 256]) {
    let (red, green, blue) = grade_preview_rgb_histogram(
        source, exposure, size, brightness, contrast, saturation, highlights, shadows, black, white,
    );
    (
        log2_histogram(red),
        log2_histogram(green),
        log2_histogram(blue),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Red,
    Green,
    Blue,
}

/// Adds `offset` to one channel and clamps the sum to 0..=255.
pub fn shift_channel(mut rgb: [u8; 3], channel: Channel, offset: i32) -> [u8; 3] {
    let index = match channel {
        Channel::Red => 0,
        Channel::Green => 1,
        Channel::Blue => 2,
    };
    let sum = i64::from(rgb[index]) + i64::from(offset);
    rgb[index] = sum.clamp(0, 255) as u8;
    rgb
}

/// Adds `offset` to every channel and clamps each sum to 0..=255.
pub fn shift_brightness(rgb: [u8; 3], offset: i32) -> [u8; 3] {
    rgb.map(|channel| {
        let sum = i64::from(channel) + i64::from(offset);
        sum.clamp(0, 255) as u8
    })
}

/// Scales each channel's distance from 118 by `thousandths` / 1000, clamping to 0..=255.
///
/// Returns `None` when `thousandths` is negative.
pub fn scale_contrast(rgb: [u8; 3], thousandths: i32) -> Option<[u8; 3]> {
    const MID_GRAY: i64 = 118;
    if thousandths < 0 {
        return None;
    }
    Some(rgb.map(|channel| {
        let delta = i64::from(channel) - MID_GRAY;
        let scaled = MID_GRAY + delta * i64::from(thousandths) / 1000;
        scaled.clamp(0, 255) as u8
    }))
}

/// Scales each channel's distance from Rec. 709 luminance by `thousandths` / 1000, clamping to 0..=255.
///
/// Luminance is `(54 * r + 183 * g + 19 * b) / 256`, truncating.
/// Returns `None` when `thousandths` is negative.
pub fn scale_saturation(rgb: [u8; 3], thousandths: i32) -> Option<[u8; 3]> {
    if thousandths < 0 {
        return None;
    }
    let luma =
        i64::from(u16::from(rgb[0]) * 54 + u16::from(rgb[1]) * 183 + u16::from(rgb[2]) * 19) / 256;
    Some(rgb.map(|channel| {
        let delta = i64::from(channel) - luma;
        let scaled = luma + delta * i64::from(thousandths) / 1000;
        scaled.clamp(0, 255) as u8
    }))
}

/// Applies brightness, then contrast, then saturation.
///
/// `brightness` is an offset on every channel. `contrast` and `saturation`
/// are thousandths, where 1000 leaves that step unchanged.
/// Returns `None` when `contrast` or `saturation` is negative.
pub fn apply_brightness_contrast_saturation(
    rgb: [u8; 3],
    brightness: i32,
    contrast: i32,
    saturation: i32,
) -> Option<[u8; 3]> {
    let shifted = shift_brightness(rgb, brightness);
    let contrasted = scale_contrast(shifted, contrast)?;
    scale_saturation(contrasted, saturation)
}

/// Pulls each channel above 200 toward 200 by `thousandths` / 1000.
///
/// A channel at or below 200 stays. Above 200, the result is
/// `channel - (channel - 200) * thousandths / 1000`, truncating, then clamped to 0..=255.
/// Returns `None` when `thousandths` is negative.
pub fn pull_highlights(rgb: [u8; 3], thousandths: i32) -> Option<[u8; 3]> {
    const HIGHLIGHT: i64 = 200;
    if thousandths < 0 {
        return None;
    }
    Some(rgb.map(|channel| {
        let code = i64::from(channel);
        let excess = (code - HIGHLIGHT).max(0);
        let pulled = code - excess * i64::from(thousandths) / 1000;
        pulled.clamp(0, 255) as u8
    }))
}

/// Lifts each channel below 55 toward 55 by `thousandths` / 1000.
///
/// A channel at or above 55 stays. Below 55, the result is
/// `channel + (55 - channel) * thousandths / 1000`, truncating, then clamped to 0..=255.
/// Returns `None` when `thousandths` is negative.
pub fn lift_shadows(rgb: [u8; 3], thousandths: i32) -> Option<[u8; 3]> {
    const SHADOW: i64 = 55;
    if thousandths < 0 {
        return None;
    }
    Some(rgb.map(|channel| {
        let code = i64::from(channel);
        let deficit = (SHADOW - code).max(0);
        let lifted = code + deficit * i64::from(thousandths) / 1000;
        lifted.clamp(0, 255) as u8
    }))
}

/// Applies brightness, contrast, and saturation, then pulls highlights, then lifts shadows.
///
/// `brightness` is an offset on every channel. `contrast`, `saturation`,
/// `highlights`, and `shadows` are thousandths.
/// Returns `None` when `contrast`, `saturation`, `highlights`, or `shadows` is negative.
pub fn apply_brightness_contrast_saturation_highlights_shadows(
    rgb: [u8; 3],
    brightness: i32,
    contrast: i32,
    saturation: i32,
    highlights: i32,
    shadows: i32,
) -> Option<[u8; 3]> {
    let graded = apply_brightness_contrast_saturation(rgb, brightness, contrast, saturation)?;
    let pulled = pull_highlights(graded, highlights)?;
    lift_shadows(pulled, shadows)
}

/// Stretches each channel from `black` to `white` onto 0..=255.
///
/// A channel at or below `black` becomes 0. A channel at or above `white` becomes 255.
/// Between them the result is `(channel - black) * 255 / (white - black)`, truncating.
/// Returns `None` when `white` is less than or equal to `black`.
pub fn stretch_levels(rgb: [u8; 3], black: u8, white: u8) -> Option<[u8; 3]> {
    if white <= black {
        return None;
    }
    let span = i64::from(white) - i64::from(black);
    Some(rgb.map(|channel| {
        let stretched = (i64::from(channel) - i64::from(black)) * 255 / span;
        stretched.clamp(0, 255) as u8
    }))
}

/// Applies brightness, contrast, saturation, highlights, and shadows, then stretches levels.
///
/// `brightness` is an offset on every channel. `contrast`, `saturation`,
/// `highlights`, and `shadows` are thousandths. `black` and `white` are the
/// level endpoints.
/// Returns `None` when `contrast`, `saturation`, `highlights`, or `shadows` is negative,
/// or when `white` is less than or equal to `black`.
pub fn apply_brightness_contrast_saturation_highlights_shadows_levels(
    rgb: [u8; 3],
    brightness: i32,
    contrast: i32,
    saturation: i32,
    highlights: i32,
    shadows: i32,
    black: u8,
    white: u8,
) -> Option<[u8; 3]> {
    let graded = apply_brightness_contrast_saturation_highlights_shadows(
        rgb, brightness, contrast, saturation, highlights, shadows,
    )?;
    stretch_levels(graded, black, white)
}

/// 256-bin Rec. 709 luminance of row-major 8-bit sRGB.
///
/// Pixel `(r, g, b)` increments bin `(54 * r + 183 * g + 19 * b) / 256`.
/// An empty buffer is 256 zeros. Gray `(v, v, v)` lands in bin `v`.
pub fn luminance_histogram(rgb: &[u8]) -> [u32; 256] {
    let mut bins = [0u32; 256];
    for pixel in rgb.chunks_exact(3) {
        let y = u16::from(pixel[0]) * 54 + u16::from(pixel[1]) * 183 + u16::from(pixel[2]) * 19;
        bins[usize::from(y / 256)] += 1;
    }
    bins
}

/// 256-bin red, green, and blue counts of row-major 8-bit sRGB.
///
/// Returns `(red, green, blue)`. Pixel `(r, g, b)` increments red bin `r`,
/// green bin `g`, and blue bin `b`, including code 0.
/// An empty buffer is three arrays of 256 zeros.
pub fn rgb_histogram(rgb: &[u8]) -> ([u32; 256], [u32; 256], [u32; 256]) {
    let mut red = [0u32; 256];
    let mut green = [0u32; 256];
    let mut blue = [0u32; 256];
    for pixel in rgb.chunks_exact(3) {
        red[usize::from(pixel[0])] += 1;
        green[usize::from(pixel[1])] += 1;
        blue[usize::from(pixel[2])] += 1;
    }
    (red, green, blue)
}

/// `floor(log2(count + 1))` for each of 256 linear histogram counts.
///
/// Count 0 stays 0, count 1 stays 1, and count 3 becomes 2.
pub fn log2_histogram(counts: [u32; 256]) -> [u32; 256] {
    counts.map(|count| (u64::from(count) + 1).ilog2())
}

pub fn passes_precision_gate(rmse: f64, psnr_db: f64) -> bool {
    const MAX_RMSE_OF_FULL_SCALE: f64 = 0.015;
    const MIN_PSNR_DB: f64 = 37.0;
    rmse >= 0.0 && rmse <= MAX_RMSE_OF_FULL_SCALE && psnr_db >= MIN_PSNR_DB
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

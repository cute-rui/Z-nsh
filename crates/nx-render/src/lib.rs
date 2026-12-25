use std::f64::consts::FRAC_1_SQRT_2;

use nx_contract::{Adjust, ColorProfile, CurvePoint, Exposure, Nxa, Sharpen, LUT_SIZE};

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

#[derive(Clone, Debug)]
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
#[derive(Clone, Debug)]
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
#[derive(Clone, Debug)]
pub struct ProfileLut {
    size: usize,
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
        Some(Self {
            size: size as usize,
            samples,
        })
    }

    /// Comma-separated sRGB-16 codes, the `lut3d.data` text.
    pub fn data(samples: &[[u16; 3]]) -> String {
        use std::fmt::Write;
        let mut text = String::with_capacity(samples.len() * 18);
        for [r, g, b] in samples {
            if !text.is_empty() {
                text.push(',')
            }
            write!(text, "{r},{g},{b}").unwrap();
        }
        text
    }

    pub fn from_data(text: &str) -> Option<Self> {
        Self::new(LUT_SIZE, parse_triples(text)?)
    }

    /// Keep alternate nodes on each axis, including both endpoints. This
    /// changes only the sampling grid, never the versioned profile on disk.
    pub fn into_compact(self) -> Self {
        if self.size == 33 {
            return self;
        }
        let size = (self.size + 1) / 2;
        let mut samples = Vec::with_capacity(size.pow(3));
        for r in (0..self.size).step_by(2) {
            for g in (0..self.size).step_by(2) {
                let base = (r * self.size + g) * self.size;
                samples.extend(
                    self.samples[base..base + self.size]
                        .iter()
                        .step_by(2)
                        .copied(),
                );
            }
        }
        Self { size, samples }
    }

    pub fn allocated_bytes(&self) -> usize {
        self.samples.capacity() * std::mem::size_of::<[u16; 3]>()
    }

    fn sample(&self, rgb: [u8; 3]) -> [u8; 3] {
        // An 8-bit code is 257 units wide. Its rounding boundaries lie
        // exactly halfway between adjacent 16-bit codes.
        self.sample16(rgb.map(|v| v as u16 * 257))
            .map(|v| ((u32::from(v) + 128) / 257) as u8)
    }

    /// Exact trilinear interpolation. The eight corner weights sum to D³.
    /// Even a full-white cell plus the rounding bias fits in a u64.
    #[inline]
    pub fn sample16(&self, rgb: [u16; 3]) -> [u16; 3] {
        const D: u64 = u16::MAX as u64;
        const SCALE: u64 = D * D * D;
        const _: () = assert!(D * SCALE + SCALE / 2 < u64::MAX);
        let edge = self.size;
        let axis = |code: u16| {
            // All loaded grids have 2..=65 nodes per axis. Use the last
            // cell with weight D at the upper endpoint.
            let position = u32::from(code) * (edge as u32 - 1);
            let base = (position / D as u32).min(edge as u32 - 2);
            (base as usize, u64::from(position - base * D as u32))
        };
        let [(r, x), (g, y), (b, z)] = rgb.map(axis);
        let i = (r * edge + g) * edge + b;
        let j = i + edge * edge;
        let row = |k: usize| [self.samples[k], self.samples[k + 1]];
        let [a0, a1] = row(i);
        let [b0, b1] = row(i + edge);
        let [c0, c1] = row(j);
        let [d0, d1] = row(j + edge);
        // Share each corner's weight between all three output channels.
        let weights = |v: u64| [v * (D - z), v * z];
        let [wa, wb, wc, wd] = [(D - x) * (D - y), (D - x) * y, x * (D - y), x * y].map(weights);
        std::array::from_fn(|c| {
            let pair = |a: [u16; 3], b: [u16; 3], w: [u64; 2]| {
                u64::from(a[c]) * w[0] + u64::from(b[c]) * w[1]
            };
            let sum = pair(a0, a1, wa) + pair(b0, b1, wb) + pair(c0, c1, wc) + pair(d0, d1, wd);
            ((sum + SCALE / 2) / SCALE) as u16
        })
    }
}

fn parse_triples(text: &str) -> Option<Vec<[u16; 3]>> {
    if text.is_empty() {
        return None;
    }
    let count = (LUT_SIZE as usize).pow(3);
    let mut samples = Vec::with_capacity(count);
    let mut channel = 0;
    let mut pixel = [0u16; 3];
    for part in text.split(',') {
        if samples.len() == count {
            return None;
        }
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

/// Copies a source rectangle, then resizes and exposes that copy the same way as `render`.
/// `x`, `y`, `w`, and `h` are source pixels. The copy keeps the source chroma, tone, and profile LUT.
/// The result is empty when `w` is 0, `h` is 0, or the rectangle does not fit in the source.
pub fn render_crop(
    source: &Image,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    exposure: Exposure,
    size: OutputSize,
) -> Vec<u8> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let Some(right) = x.checked_add(w) else {
        return Vec::new();
    };
    let Some(bottom) = y.checked_add(h) else {
        return Vec::new();
    };
    if right > source.width || bottom > source.height {
        return Vec::new();
    }

    let origin_x = x as usize;
    let origin_y = y as usize;
    let rect_w = w as usize;
    let rect_h = h as usize;
    let src_w = source.width as usize;
    let mut rgb = Vec::with_capacity(rect_w * rect_h * 3);
    for row in 0..rect_h {
        let start = ((origin_y + row) * src_w + origin_x) * 3;
        rgb.extend_from_slice(&source.rgb[start..start + rect_w * 3]);
    }
    let cropped = Image {
        width: w,
        height: h,
        rgb,
        chroma: source.chroma.clone(),
        tone: source.tone.clone(),
        lut: source.lut.clone(),
    };
    render(&cropped, exposure, size)
}

pub fn render_nxa(source: &Image, nxa: &Nxa, size: OutputSize) -> Vec<u8> {
    let adjust = nxa.adjust.as_ref();
    let exposure = adjust
        .and_then(|adjust| adjust.exposure)
        .unwrap_or(Exposure::new(0.0).expect("zero stops is in range"));
    let exposed = render(source, exposure, size);
    let graded = match adjust {
        Some(adjust) => apply_adjust(exposed, adjust),
        None => exposed,
    };
    match adjust.and_then(|adjust| adjust.sharpen.as_ref()) {
        Some(sharpen) => apply_sharpen(graded, size.width, sharpen),
        None => graded,
    }
}

fn apply_sharpen(rgb: Vec<u8>, width: u32, sharpen: &Sharpen) -> Vec<u8> {
    let Some(amount) = sharpen.amount.filter(|amount| *amount != 0.0) else {
        return rgb;
    };
    let threshold = sharpen.threshold.unwrap_or(0.0);
    let width = width as usize;
    if width < 2 || rgb.is_empty() {
        return rgb;
    }
    let mut out = rgb.clone();
    let row_bytes = width * 3;
    let height = rgb.len() / row_bytes;
    for y in 0..height {
        let row = y * row_bytes;
        for x in 1..width - 1 {
            for channel in 0..3 {
                let index = row + x * 3 + channel;
                let center = f64::from(rgb[index]);
                let mean = (f64::from(rgb[index - 3]) + f64::from(rgb[index + 3])) / 2.0;
                let diff = center - mean;
                if diff.abs() < threshold {
                    continue;
                }
                out[index] = round_code(center + diff * amount / 100.0);
            }
        }
    }
    out
}

fn scale_thousandths(percent: f64) -> i32 {
    (1000.0 + percent * 10.0).round() as i32
}

fn strength_thousandths(percent: f64) -> i32 {
    (percent * 10.0).round() as i32
}

fn unit_to_code(unit: f64) -> u8 {
    (unit / 100.0 * 255.0).round() as u8
}

fn apply_adjust(exposed: Vec<u8>, adjust: &Adjust) -> Vec<u8> {
    let levels = adjust
        .black_point
        .zip(adjust.white_point)
        .map(|(black, white)| (unit_to_code(black.value()), unit_to_code(white.value())));
    if let Some((black, white)) = levels {
        if white <= black {
            return Vec::new();
        }
    }
    if !curve_rises(&adjust.curve) {
        return Vec::new();
    }
    let gains = adjust
        .wb
        .as_ref()
        .and_then(|wb| wb.gains)
        .filter(|gains| gains.iter().copied().all(f64::is_finite));
    let mut graded = Vec::with_capacity(exposed.len());
    for chunk in exposed.chunks_exact(3) {
        let Some(rgb) = adjust_pixel([chunk[0], chunk[1], chunk[2]], adjust, gains, levels) else {
            return Vec::new();
        };
        graded.extend_from_slice(&rgb);
    }
    graded
}

fn adjust_pixel(
    mut rgb: [u8; 3],
    adjust: &Adjust,
    gains: Option<[f64; 3]>,
    levels: Option<(u8, u8)>,
) -> Option<[u8; 3]> {
    if let Some(gains) = gains {
        rgb = [
            round_code(f64::from(rgb[0]) * gains[0]),
            round_code(f64::from(rgb[1]) * gains[1]),
            round_code(f64::from(rgb[2]) * gains[2]),
        ];
    }
    if !adjust.curve.is_empty() {
        rgb = rgb.map(|channel| map_curve(channel, &adjust.curve));
    }
    if let Some(contrast) = adjust.contrast {
        rgb = scale_contrast(rgb, scale_thousandths(contrast.value()))?;
    }
    if let Some(saturation) = adjust.saturation {
        rgb = scale_saturation(rgb, scale_thousandths(saturation.value()))?;
    }
    if let Some(highlights) = adjust.highlights.filter(|value| value.value() > 0.0) {
        rgb = pull_highlights(rgb, strength_thousandths(highlights.value()))?;
    }
    if let Some(shadows) = adjust.shadows.filter(|value| value.value() > 0.0) {
        rgb = lift_shadows(rgb, strength_thousandths(shadows.value()))?;
    }
    if let Some((black, white)) = levels {
        rgb = stretch_levels(rgb, black, white)?;
    }
    Some(rgb)
}

fn curve_rises(points: &[CurvePoint]) -> bool {
    points.windows(2).all(|pair| pair[1].x > pair[0].x)
}

fn map_curve(code: u8, points: &[CurvePoint]) -> u8 {
    let x = f64::from(code);
    if x <= points[0].x {
        return round_code(points[0].y);
    }
    let mut left = &points[0];
    for right in &points[1..] {
        if x <= right.x {
            let y = left.y + (right.y - left.y) * (x - left.x) / (right.x - left.x);
            return round_code(y);
        }
        left = right;
    }
    round_code(left.y)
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use nx_contract::{
        Adjust, CurvePoint, Exposure, Nxa, Percent100, SchemaVersion, Sharpen, Unit100,
        WhiteBalance,
    };

    use super::{render, render_crop, render_nxa, Image, OutputSize};

    #[test]
    fn exact_lattice_matches_the_floating_point_reference() {
        fn reference(lut: &super::ProfileLut, rgb: [u16; 3]) -> [f64; 3] {
            let edge = lut.size;
            let axis = |v: u16| {
                let t = f64::from(v) * (edge - 1) as f64 / 65535.0;
                let base = (t as usize).min(edge - 2);
                (base, t - base as f64)
            };
            let [(r, x), (g, y), (b, z)] = rgb.map(axis);
            let index = (r * edge + g) * edge + b;
            let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
            std::array::from_fn(|c| {
                let blue =
                    |i: usize| lerp(lut.samples[i][c] as f64, lut.samples[i + 1][c] as f64, z);
                let green = |i: usize| lerp(blue(i), blue(i + edge), y);
                lerp(green(index), green(index + edge * edge), x)
            })
        }
        // Include a non-power-of-two cell count used by imported cubes.
        for size in [2usize, 6, 33, 65] {
            let samples = (0..size.pow(3))
                .map(|i| {
                    let n = i as u32;
                    [
                        n.wrapping_mul(31_337) as u16,
                        (n ^ (n << 9)) as u16,
                        u16::MAX,
                    ]
                })
                .collect();
            let lut = super::ProfileLut { size, samples };
            for input in [
                [0; 3],
                [65535; 3],
                [0, 65535, 0],
                [1, 65534, 32768],
                [1023, 1024, 1025],
                [13107, 26214, 39321],
                [32768, 1409, 51817],
            ] {
                assert_eq!(
                    lut.sample16(input),
                    reference(&lut, input).map(|v| v.round() as u16)
                );
                let rgb = input.map(|v| (v >> 8) as u8);
                let source = rgb.map(|v| u16::from(v) * 257);
                assert_eq!(
                    lut.sample(rgb),
                    reference(&lut, source).map(|v| super::round_code(v / 257.))
                );
            }
        }
    }

    fn frame() -> OutputSize {
        OutputSize {
            width: 1,
            height: 1,
        }
    }

    fn image() -> Image {
        Image::new(1, 1, vec![255, 118, 0]).unwrap()
    }

    fn nxa(adjust: Adjust) -> Nxa {
        Nxa {
            schema: SchemaVersion::parse(1).unwrap(),
            name: "grade".to_string(),
            style_id: None,
            adjust: Some(adjust),
            created_at: None,
            extra: BTreeMap::new(),
        }
    }

    fn percent(value: f64) -> Option<Percent100> {
        Some(Percent100::new(value).unwrap())
    }

    fn unit(value: f64) -> Option<Unit100> {
        Some(Unit100::new(value).unwrap())
    }

    #[test]
    fn render_nxa_applies_the_adjust_set_on_one_pixel() {
        let image = image();
        let size = frame();
        let plain = render(&image, Exposure::new(0.0).unwrap(), size);
        assert_eq!(plain, [255, 118, 0]);

        let grade = |adjust: Adjust| render_nxa(&image, &nxa(adjust), size);

        assert_eq!(grade(Adjust::default()), plain);
        let mut bare = nxa(Adjust::default());
        bare.adjust = None;
        assert_eq!(render_nxa(&image, &bare, size), plain);

        let mut exposed = Adjust::default();
        exposed.exposure = Some(Exposure::new(1.0).unwrap());
        exposed.contrast = percent(0.0);
        assert_eq!(
            render_nxa(&image, &nxa(exposed), size),
            render(&image, Exposure::new(1.0).unwrap(), size)
        );

        let mut contrast = Adjust::default();
        contrast.contrast = percent(0.0);
        assert_eq!(grade(contrast), plain);
        let mut flat = Adjust::default();
        flat.contrast = percent(-100.0);
        assert_eq!(grade(flat), [118, 118, 118]);

        let mut saturation = Adjust::default();
        saturation.saturation = percent(0.0);
        assert_eq!(grade(saturation), plain);
        let mut gray = Adjust::default();
        gray.saturation = percent(-100.0);
        assert_eq!(grade(gray), [138, 138, 138]);

        let mut highlights_zero = Adjust::default();
        highlights_zero.highlights = percent(0.0);
        let held = grade(highlights_zero);
        assert_eq!(held[0], 255);
        assert_eq!(held, plain);
        let mut highlights = Adjust::default();
        highlights.highlights = percent(100.0);
        let pulled = grade(highlights);
        assert!(pulled[0] < 255);
        assert_eq!(pulled, [200, 118, 0]);
        let mut highlights_down = Adjust::default();
        highlights_down.highlights = percent(-100.0);
        assert_eq!(grade(highlights_down), plain);

        let mut shadows_zero = Adjust::default();
        shadows_zero.shadows = percent(0.0);
        assert_eq!(grade(shadows_zero), plain);
        let mut shadows = Adjust::default();
        shadows.shadows = percent(100.0);
        assert_eq!(grade(shadows), [255, 118, 55]);

        let mut collapsed = Adjust::default();
        collapsed.black_point = unit(0.0);
        collapsed.white_point = unit(0.0);
        assert!(grade(collapsed).is_empty());
        let mut black_only = Adjust::default();
        black_only.black_point = unit(0.0);
        assert_eq!(grade(black_only), plain);
        let mut stretched = Adjust::default();
        stretched.black_point = unit(0.0);
        stretched.white_point = unit(50.0);
        assert_eq!(grade(stretched), [255, 235, 0]);

        let mut gained = Adjust::default();
        gained.wb = Some(WhiteBalance {
            mode: None,
            temp: None,
            tint: None,
            gains: Some([0.5, 1.0, 1.0]),
            extra: Default::default(),
        });
        let scaled = grade(gained);
        assert_ne!(scaled[0], plain[0]);
        assert_eq!(scaled, [128, 118, 0]);
        let mut skipped = Adjust::default();
        skipped.wb = Some(WhiteBalance {
            mode: None,
            temp: None,
            tint: None,
            gains: Some([0.5, f64::NAN, 1.0]),
            extra: Default::default(),
        });
        assert_eq!(grade(skipped), plain);
    }

    #[test]
    fn render_nxa_maps_the_tone_curve_on_one_pixel() {
        let image = image();
        let size = frame();
        let plain = render(&image, Exposure::new(0.0).unwrap(), size);
        let grade = |points: Vec<CurvePoint>| {
            let mut adjust = Adjust::default();
            adjust.curve = points;
            render_nxa(&image, &nxa(adjust), size)
        };

        assert_eq!(grade(Vec::new()), plain);
        assert_eq!(
            grade(vec![
                CurvePoint { x: 0.0, y: 0.0 },
                CurvePoint { x: 255.0, y: 255.0 },
            ]),
            plain
        );
        assert_eq!(
            grade(vec![
                CurvePoint { x: 0.0, y: 0.0 },
                CurvePoint { x: 255.0, y: 128.0 },
            ]),
            [128, 59, 0]
        );
        let decreasing = grade(vec![
            CurvePoint { x: 255.0, y: 0.0 },
            CurvePoint { x: 0.0, y: 255.0 },
        ]);
        assert!(decreasing.is_empty());
    }

    #[test]
    fn render_nxa_sharpens_a_row_from_left_and_right() {
        let source = [0u8, 0, 0, 10, 10, 10, 0, 0, 0];
        let image = Image::new(3, 1, source.to_vec()).unwrap();
        let size = OutputSize {
            width: 3,
            height: 1,
        };
        let plain = render(&image, Exposure::new(0.0).unwrap(), size);
        assert_eq!(plain, source);

        let mut bare = nxa(Adjust::default());
        assert_eq!(render_nxa(&image, &bare, size), plain);
        bare.adjust = None;
        assert_eq!(render_nxa(&image, &bare, size), plain);

        let moved = [0u8, 0, 0, 20, 20, 20, 0, 0, 0];
        let cases = [
            (Some(0.0), Some(1.0), Some(0.0), &source[..]),
            (Some(100.0), Some(1.0), Some(0.0), &moved[..]),
            (Some(100.0), Some(2.0), Some(0.0), &moved[..]),
            (Some(100.0), Some(1.0), Some(10.0), &moved[..]),
            (Some(100.0), Some(1.0), Some(11.0), &source[..]),
            (None, Some(1.0), Some(0.0), &source[..]),
        ];
        for (amount, radius, threshold, want) in cases {
            let mut adjust = Adjust::default();
            adjust.sharpen = Some(Sharpen {
                amount,
                radius,
                threshold,
                extra: Default::default(),
            });
            assert_eq!(
                render_nxa(&image, &nxa(adjust), size),
                want,
                "amount={amount:?} radius={radius:?} threshold={threshold:?}"
            );
        }

        let dark = Image::new(3, 1, vec![255, 255, 255, 10, 10, 10, 255, 255, 255]).unwrap();
        let mut clamped = Adjust::default();
        clamped.sharpen = Some(Sharpen {
            amount: Some(100.0),
            radius: Some(1.0),
            threshold: Some(0.0),
            extra: Default::default(),
        });
        assert_eq!(
            render_nxa(&dark, &nxa(clamped), size),
            [255, 255, 255, 0, 0, 0, 255, 255, 255]
        );
    }

    #[test]
    fn render_crop_copies_the_rectangle_before_resize() {
        let source = Image::new(2, 2, vec![255, 118, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9]).unwrap();
        let exposure = Exposure::new(0.0).unwrap();
        let size = OutputSize {
            width: 2,
            height: 2,
        };
        let brighter = Exposure::new(1.0).unwrap();

        assert!(render_crop(&source, 0, 0, 0, 2, exposure, size).is_empty());
        assert!(render_crop(&source, 0, 0, 2, 0, exposure, size).is_empty());
        assert!(render_crop(&source, 1, 0, 2, 1, exposure, size).is_empty());
        assert!(render_crop(&source, 0, 1, 1, 2, exposure, size).is_empty());
        assert!(render_crop(&source, u32::MAX, 0, 1, 1, exposure, size).is_empty());

        assert_eq!(
            render_crop(&source, 0, 0, 2, 2, brighter, size),
            render(&source, brighter, size)
        );
        assert_eq!(
            render_crop(&source, 0, 0, 1, 1, exposure, frame()),
            [255, 118, 0]
        );
        assert_eq!(
            render_crop(
                &source,
                0,
                0,
                1,
                1,
                exposure,
                OutputSize {
                    width: 2,
                    height: 1,
                },
            ),
            [255, 118, 0, 255, 118, 0]
        );
    }
}

/// A user-supplied .cube file has red as its fastest moving axis.
/// Reorder once at load time so it uses the calibrated profile interpolator.
pub struct Cube {
    lattice: ProfileLut,
    minimum: [f64; 3],
    maximum: [f64; 3],
}
impl Cube {
    /// Build a full-domain display LUT, using the same interpolation as a
    /// library cube. A generated look is never a calibrated camera profile.
    pub fn monitor_33(sample: impl Fn([f64; 3]) -> [u16; 3]) -> Self {
        let mut rows = Vec::with_capacity(33usize.pow(3));
        for r in 0..33 {
            for g in 0..33 {
                for b in 0..33 {
                    rows.push(sample([r, g, b].map(|v| f64::from(v) / 32.0)));
                }
            }
        }
        Self {
            lattice: ProfileLut {
                size: 33,
                samples: rows,
            },
            minimum: [0.; 3],
            maximum: [1.; 3],
        }
    }

    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let mut size = 0usize;
        let (mut minimum, mut maximum) = (None, None);
        let mut rows = Vec::new();
        let mut count = 0usize;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.split('#').next().unwrap().trim();
            if line.is_empty() {
                continue;
            }
            let mut tokens = line.split_ascii_whitespace();
            let first = tokens.next().unwrap();
            let triple =
                |mut parts: std::str::SplitAsciiWhitespace| -> Result<[f64; 3], &'static str> {
                    let mut values = [0f64; 3];
                    for v in &mut values {
                        *v = parts
                            .next()
                            .ok_or("Missing LUT component")?
                            .parse()
                            .map_err(|_| "Invalid LUT component")?;
                        if !v.is_finite() {
                            return Err("Invalid LUT component");
                        }
                    }
                    if parts.next().is_some() {
                        return Err("Unexpected LUT component");
                    }
                    Ok(values)
                };
            match first {
                "TITLE" if count == 0 => (),
                "LUT_3D_SIZE" if size == 0 => {
                    size = tokens
                        .next()
                        .ok_or("Missing LUT size")?
                        .parse()
                        .map_err(|_| "Invalid LUT size")?;
                    if !(2..=65).contains(&size) || tokens.next().is_some() {
                        return Err("LUT size must be 2 through 65");
                    }
                    rows.resize(size.pow(3), [0u16; 3]);
                }
                "DOMAIN_MIN" if minimum.is_none() && count == 0 => minimum = Some(triple(tokens)?),
                "DOMAIN_MAX" if maximum.is_none() && count == 0 => maximum = Some(triple(tokens)?),
                _ if count < rows.len() => {
                    let samples = triple(line.split_ascii_whitespace())?;
                    let (r, g, b) = (count % size, count / size % size, count / size / size);
                    rows[(r * size + g) * size + b] =
                        samples.map(|v| (65535. * v.clamp(0., 1.)).round() as u16);
                    count += 1;
                }
                _ => return Err("Unsupported LUT header or extra rows"),
            }
        }
        if count != rows.len() {
            return Err("Missing LUT rows");
        }
        let minimum = minimum.unwrap_or([0.; 3]);
        let maximum = maximum.unwrap_or([1.; 3]);
        if size == 0
            || (0..3).any(|i| minimum[i] >= maximum[i] || !(maximum[i] - minimum[i]).is_finite())
        {
            return Err("Invalid LUT domain");
        }
        Ok(Self {
            lattice: ProfileLut {
                size,
                samples: rows,
            },
            minimum,
            maximum,
        })
    }
    pub fn sample16(&self, input: [u16; 3]) -> [u16; 3] {
        self.lattice.sample16(std::array::from_fn(|i| {
            let v =
                (input[i] as f64 / 65535. - self.minimum[i]) / (self.maximum[i] - self.minimum[i]);
            (v.clamp(0., 1.) * 65535.).round() as u16
        }))
    }
}

/// Trilinear sampling for the 8-bit monitor stream only. The high-precision
/// renderer, export and profile gates always use Cube::sample16.
pub struct DisplayCube {
    rows: Vec<u64>,
    // For each channel and byte, precompute the base offset and 9-bit fraction.
    axes: [[(usize, u64); 256]; 3],
    size: usize,
}
impl Cube {
    pub fn for_display(&self) -> DisplayCube {
        let size = self.lattice.size;
        let axes = std::array::from_fn(|c| {
            std::array::from_fn(|code| {
                let normalized =
                    (code as f64 / 255. - self.minimum[c]) / (self.maximum[c] - self.minimum[c]);
                let position =
                    (normalized.clamp(0., 1.) * 65535.).round() * (size - 1) as f64 / 65535.;
                let base = (position as usize).min(size - 2);
                let weight = ((position - base as f64) * 512.).round().clamp(0., 512.);
                (base * [size * size, size, 1][c], weight as u64)
            })
        });
        // Three 21-bit lanes. Each component ranges from 0 to 255 in Q4.
        // 4080 * 512 + 256 < 2^21, so even a rounded interpolation cannot
        // carry into its neighbour.
        let rows = self
            .lattice
            .samples
            .iter()
            .map(|p| {
                let [r, g, b] = p.map(|x| (u64::from(x) * 16 + 128) / 257);
                r | g << 21 | b << 42
            })
            .collect();
        DisplayCube { rows, axes, size }
    }
}
impl DisplayCube {
    #[inline]
    pub fn sample(&self, [r, g, b]: [u8; 3]) -> [u8; 3] {
        #[inline]
        fn mix(a: u64, b: u64, t: u64) -> u64 {
            const ONE: u64 = 1 | 1 << 21 | 1 << 42;
            ((a * (512 - t) + b * t + 256 * ONE) >> 9) & (4095 * ONE)
        }
        let (r, x) = self.axes[0][r as usize];
        let (g, y) = self.axes[1][g as usize];
        let (b, z) = self.axes[2][b as usize];
        let base = r + g + b;
        let blue = |i: usize| mix(self.rows[i], self.rows[i + 1], z);
        let green = |i: usize| mix(blue(i), blue(i + self.size), y);
        let pixel = mix(green(base), green(base + self.size * self.size), x);
        [0, 21, 42].map(|shift| ((((pixel >> shift) & 4095u64) + 8) >> 4) as u8)
    }
}

#[test]
fn display_interpolation_matches_the_rgb16_reference_within_one_code() {
    let cube = Cube::monitor_33(|[x, y, z]| {
        [x + y, y + z, z + x].map(|a| {
            if (a * 32.).round() as u32 % 2 == 0 {
                0
            } else {
                65535
            }
        })
    });
    let domain=Cube::parse("LUT_3D_SIZE 2\nDOMAIN_MIN 0.1 0.1 0\nDOMAIN_MAX 1 0.6 0.9\n0 0 1\n0.3 0.9 0.7\n1 0 1\n1 1 1\n0 1 0\n1 0 0\n0.5 0.2 0.9\n0.7 0.8 1\n").unwrap();
    for source in [&cube, &domain] {
        let fast = source.for_display();
        for r in 0..=255u8 {
            for g in 0..=255u8 {
                for b in [0, 255, g.wrapping_mul(19).wrapping_add(r)] {
                    let input = [r, g, b];
                    let target = source
                        .sample16(input.map(|v| u16::from(v) * 257))
                        .map(|n| ((u32::from(n) + 128) / 257) as u8);
                    let actual = fast.sample(input);
                    for c in 0..3 {
                        assert!(
                            actual[c].abs_diff(target[c]) <= 1,
                            "{input:?} {actual:?} {target:?}"
                        );
                    }
                }
            }
        }
    }
}

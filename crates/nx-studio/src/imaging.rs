//! All output sizes go through this 16-bit pipeline. Files are never edited in place.
use crate::{calibration::Frame, picture::Transform};
use anyhow::{ensure, Context, Result};
use image::{
    codecs::jpeg::JpegEncoder, imageops, DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Rgb,
};
use nx_contract::{Adjust, CurvePoint, Orientation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, io::Cursor, path::Path};
use tiff::{
    encoder::{colortype, Compression, TiffEncoder},
    tags::Tag,
};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Output {
    pub credit: Option<crate::credit::Credit>,
    pub format: String,
    pub quality: u8,
    pub size: String,
    pub length: u32,
    pub enlarge: bool,
    pub lzw: bool,
    pub keep_exif: bool,
    pub keep_icc: bool,
    pub keep_xmp: bool,
    pub space: String,
    pub proof: String,
    pub relative: bool,
}
impl Default for Output {
    fn default() -> Self {
        Self {
            credit: None,
            format: "jpeg".into(),
            quality: 4,
            size: "original".into(),
            length: 0,
            enlarge: false,
            lzw: false,
            keep_exif: false,
            keep_icc: true,
            keep_xmp: false,
            space: "Source".into(),
            proof: String::new(),
            relative: false,
        }
    }
}
impl Output {
    pub(crate) fn jpeg_quality(&self) -> Result<u8> {
        ensure!((1..=5).contains(&self.quality), "JPEG quality must be 1–5");
        Ok([45, 65, 80, 92, 99][self.quality as usize - 1])
    }

    pub fn dimensions(&self, (w, h): (u32, u32)) -> Result<(u32, u32)> {
        ensure!(w > 0 && h > 0, "Empty frame");
        let mut scale = match self.size.as_str() {
            "original" => 1.,
            "long" => self.length as f64 / w.max(h) as f64,
            "short" => self.length as f64 / w.min(h) as f64,
            "percent" => self.length as f64 / 100.,
            _ => anyhow::bail!("Unknown resize mode"),
        };
        if !self.enlarge {
            scale = scale.min(1.)
        }
        ensure!(
            scale > 0. && scale * scale * w as f64 * h as f64 <= 100_000_000.,
            "Invalid output dimensions"
        );
        Ok((
            (scale * w as f64).round().max(1.) as u32,
            (scale * h as f64).round().max(1.) as u32,
        ))
    }
    pub fn extension(&self) -> Result<&'static str> {
        match self.format.as_str() {
            "jpeg" => Ok("jpg"),
            "heif-hlg" | "heif-pq" => Ok("heic"),
            "tiff8" | "tiff16" => Ok("tif"),
            _ => anyhow::bail!("Unsupported output format"),
        }
    }
}

pub(crate) type Histograms = [[u32; 256]; 4];

pub(crate) fn histograms(bytes: &[u8]) -> Histograms {
    let (r, g, b) = nx_render::rgb_histogram(bytes);
    [nx_render::luminance_histogram(bytes), r, g, b]
}

pub(crate) fn histogram_value([l, r, g, b]: &Histograms) -> Value {
    serde_json::json!([l.as_slice(), r.as_slice(), g.as_slice(), b.as_slice()])
}

pub struct Rendered {
    pub pixels: Frame,
    exif: Option<Vec<u8>>,
    icc: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
}
impl Rendered {
    pub(crate) fn write_stack(&self, file: &mut fs::File) -> Result<()> {
        let mut encoder = TiffEncoder::new(file)?;
        let mut image =
            encoder.new_image::<colortype::RGB16>(self.pixels.width(), self.pixels.height())?;
        if let Some(icc) = &self.icc {
            image.encoder().write_tag(Tag::IccProfile, icc.as_slice())?;
        }
        image.write_data(self.pixels.as_raw())?;
        Ok(())
    }
    pub fn rgb8(&self) -> image::RgbImage {
        image::RgbImage::from_fn(self.pixels.width(), self.pixels.height(), |x, y| {
            Rgb(self.pixels[(x, y)]
                .0
                .map(|v| ((v as u32 + 128) / 257) as u8))
        })
    }
    pub fn histogram(&self) -> Value {
        histogram_value(&histograms(self.rgb8().as_raw()))
    }
    pub(crate) fn jpeg_encoder<W: std::io::Write>(
        &self,
        writer: W,
        quality: u8,
    ) -> Result<JpegEncoder<W>> {
        let mut encoder = JpegEncoder::new_with_quality(writer, quality);
        if let Some(profile) = &self.icc {
            encoder.set_icc_profile(profile.clone())?;
        }
        if let Some(exif) = &self.exif {
            encoder.set_exif_metadata(exif.clone())?;
        }
        Ok(encoder)
    }
    pub fn encode(&self, settings: &Output) -> Result<Vec<u8>> {
        let mut output = Cursor::new(Vec::new());
        let (w, h) = self.pixels.dimensions();
        match settings.format.as_str() {
            "heif-hlg" | "heif-pq" => {
                return crate::heif::encode(&self.pixels, &settings.format, settings.quality)
            }
            "jpeg" => {
                let quality = settings.jpeg_quality()?;
                if let Some(jpeg) = crate::jpeg::full(self, quality) {
                    output = Cursor::new(jpeg);
                } else {
                    self.jpeg_encoder(&mut output, quality)?
                        .encode_image(&self.rgb8())?;
                }
                if let Some(packet) = &self.xmp {
                    let marker = b"http://ns.adobe.com/xap/1.0/\0";
                    let n = u16::try_from(marker.len() + packet.len() + 2)
                        .context("XMP packet exceeds JPEG APP1 limit")?;
                    let segment = [&[0xff, 0xe1][..], &n.to_be_bytes(), marker, packet].concat();
                    output.get_mut().splice(2..2, segment);
                }
            }
            "tiff8" | "tiff16" => {
                ensure!(
                    self.exif.is_none(),
                    "Preserving EXIF in TIFF is unavailable"
                );
                let method = if settings.lzw {
                    Compression::Lzw
                } else {
                    Compression::Uncompressed
                };
                let mut encoder = TiffEncoder::new(&mut output)?.with_compression(method);
                macro_rules! save {
                    ($ty:ty,$data:expr) => {{
                        let mut image = encoder.new_image::<$ty>(w, h)?;
                        if let Some(profile) = &self.icc {
                            image
                                .encoder()
                                .write_tag(Tag::IccProfile, profile.as_slice())?;
                        }
                        if let Some(packet) = &self.xmp {
                            image
                                .encoder()
                                .write_tag(Tag::Unknown(700), packet.as_slice())?;
                        }
                        image.write_data($data)?;
                    }};
                }
                if settings.format == "tiff16" {
                    save!(colortype::RGB16, self.pixels.as_raw())
                } else {
                    save!(colortype::RGB8, self.rgb8().as_raw())
                }
            }
            _ => anyhow::bail!("Unsupported output format"),
        }
        Ok(output.into_inner())
    }
}

pub fn render(root: &Path, path: &Path, document: &Value, settings: &Output) -> Result<Rendered> {
    render_with_options(root, path, document, settings, Default::default(), None)
}

#[derive(Clone)]
struct Prepared {
    pixels: Frame,
    exif: Option<Vec<u8>>,
    icc: Option<Vec<u8>>,
}

#[derive(PartialEq)]
struct PreviewKey {
    path: std::path::PathBuf,
    modified: i64,
    bytes: u64,
    orientation: Orientation,
    crop: Option<nx_contract::Crop>,
}

// One working RGB16 frame per foreground catalog. Store it after the
// original geometry and resize, before lens, color or local adjustments.
// Exports, thumbnails and full-size inspections always use the original.
#[derive(Default)]
pub(crate) struct PreviewInput(std::cell::RefCell<Option<(PreviewKey, Prepared)>>);
impl PreviewInput {
    pub fn clear(&self) {
        self.0.take();
    }
}

fn prepare(
    root: &Path,
    path: &Path,
    document: &Value,
    settings: &Output,
    a: &Adjust,
    crop: Option<nx_contract::Crop>,
    orientation_override: Orientation,
) -> Result<Prepared> {
    let raw =
        if crate::catalog::format(path) == Some("RAW") && !crate::develop::has_system_decoder() {
            Some(crate::develop::decode(path)?)
        } else {
            None
        };
    let path = raw.as_ref().map(|r| r.image.as_path()).unwrap_or(path);
    // A platform preview reports its full, oriented dimensions. This lets
    // us keep crops in source pixels without decoding the entire original.
    let edge = if settings.size == "long"
        && (crate::develop::has_system_decoder()
            || (document["crop"].is_null() && document["adjust"]["dustReference"].is_null()))
    {
        settings.length
    } else {
        0
    };
    let converted = crate::develop::system_image(path, edge)?;
    let oriented = converted.as_ref().and_then(|image| image.original);
    let path = converted
        .as_ref()
        .map(|image| -> &Path { &image.path })
        .unwrap_or(path);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(1200 << 20);
    limits.max_image_width = Some(100_000);
    limits.max_image_height = Some(100_000);
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w as u64 * h as u64 <= 100_000_000,
        "Image exceeds 100 megapixels"
    );
    if cfg!(target_os = "android") {
        let budget = if settings.size == "original" {
            32_000_000
        } else {
            12_000_000
        };
        ensure!(u64::from(w)*u64::from(h)<=budget,"This device could not decode this image at the requested size. Try Fit or a JPEG copy.");
    }
    let orientation = decoder.orientation()?;
    let icc = decoder.icc_profile()?;
    // A raw APP1 copy would disclose hidden or superseded location data.
    let mut exif = if settings.keep_exif && !crate::locations::overrides_exif(document) {
        decoder.exif_metadata()?
    } else {
        None
    };
    if let Some(chunk) = exif.as_mut() {
        let _ = image::metadata::Orientation::remove_from_exif_chunk(chunk);
    }
    let mut original = DynamicImage::from_decoder(decoder)?;
    original.apply_orientation(orientation);
    let mut pixels = original.into_rgb16();
    crate::detail::dust(root, &mut pixels, a, oriented)?;
    if let Some(crop) = crop {
        let (source_w, source_h) = oriented.unwrap_or_else(|| pixels.dimensions());
        ensure!(
            crop.x >= 0.
                && crop.y >= 0.
                && crop.w >= 1.
                && crop.h >= 1.
                && crop.x + crop.w <= source_w as f64
                && crop.y + crop.h <= source_h as f64,
            "Crop lies outside image"
        );
        let scale = |start: f64, len: f64, source: u32, actual: u32| {
            if source == actual {
                return (start as u32, len as u32);
            }
            let ratio = actual as f64 / source as f64;
            let first = ((start * ratio).floor() as u32).min(actual - 1);
            let end = (((start + len) * ratio).ceil() as u32).clamp(first + 1, actual);
            (first, end - first)
        };
        let (x, w) = scale(crop.x, crop.w, source_w, pixels.width());
        let (y, h) = scale(crop.y, crop.h, source_h, pixels.height());
        pixels = imageops::crop_imm(&pixels, x, y, w, h).to_image();
        if crop.angle != 0. {
            pixels = transform(&pixels, crop.angle, 0., 0., [0.; 3]);
        }
    }
    pixels = match orientation_override {
        Orientation::Horizontal => pixels,
        Orientation::Rotate90 => imageops::rotate90(&pixels),
        Orientation::Rotate180 => imageops::rotate180(&pixels),
        Orientation::Rotate270 => imageops::rotate270(&pixels),
        Orientation::FlipHorizontal => imageops::flip_horizontal(&pixels),
        Orientation::FlipVertical => imageops::flip_vertical(&pixels),
    };
    let (width, height) = settings.dimensions(pixels.dimensions())?;
    if pixels.dimensions() != (width, height) {
        pixels = imageops::resize(&pixels, width, height, imageops::FilterType::Triangle);
    }
    Ok(Prepared { pixels, exif, icc })
}

pub(crate) fn render_with_options(
    root: &Path,
    path: &Path,
    document: &Value,
    settings: &Output,
    simulation: crate::presentation::PrintOptions,
    preview: Option<&PreviewInput>,
) -> Result<Rendered> {
    let sidecar = nx_core::decode_sidecar(document.clone())?;
    let xmp = if settings.keep_xmp {
        Some(nx_core::sidecar_bytes(document)?)
    } else {
        None
    };
    let a = sidecar.adjust.unwrap_or_default();
    let orientation = Orientation::from_json(&document.to_string())?;
    let decode = || {
        prepare(
            root,
            path,
            document,
            settings,
            &a,
            sidecar.crop,
            orientation,
        )
    };
    let cached = preview.filter(|_| {
        !cfg!(target_os = "android")
            && settings.size == "long"
            && settings.length == 2048
            && !settings.enlarge
            && !settings.keep_exif
            && !a.extra.contains_key("dustReference")
    });
    let Prepared {
        mut pixels,
        icc,
        exif,
    } = if let Some(cache) = cached {
        let key = PreviewKey {
            path: path.to_owned(),
            modified: crate::catalog::stamp(path)?,
            bytes: path.metadata()?.len(),
            orientation,
            crop: sidecar.crop,
        };
        let mut slot = cache.0.borrow_mut();
        if let Some((_, frame)) = slot.as_ref().filter(|(old, _)| old == &key) {
            frame.clone()
        } else {
            *slot = None;
            let frame = decode()?;
            ensure!(
                key.modified == crate::catalog::stamp(path)? && key.bytes == path.metadata()?.len(),
                "The original changed. Refresh the library."
            );
            if frame.icc.as_ref().map_or(0, Vec::len) <= 4 << 20 {
                *slot = Some((key, frame.clone()));
            }
            frame
        }
    } else {
        decode()?
    };
    let lens = a.lens.as_ref();
    let d = lens.and_then(|l| l.distortion).unwrap_or_default();
    let ca = lens.and_then(|l| l.ca).unwrap_or_default();
    let eye = lens
        .and_then(|l| l.fisheye)
        .unwrap_or_default()
        .clamp(0., 100.)
        / 100.;
    if eye > 0. {
        let data = crate::catalog::metadata(path)?;
        ensure!(
            data["lens"]
                .as_str()
                .is_some_and(crate::optics::fisheye_model),
            "Fisheye correction requires a fisheye lens in EXIF"
        );
    }
    let plane = [
        crate::optics::control(&a, "perspectiveX"),
        crate::optics::control(&a, "perspectiveY"),
        eye,
    ];
    if d != 0. || ca != 0. || plane != [0.; 3] {
        pixels = transform(&pixels, 0., d, ca, plane);
    }
    let assigned = a
        .extra
        .get("assignIcc")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let source = crate::color::input(root, &mut pixels, icc, assigned)?;
    let profile = sidecar
        .style_id
        .as_deref()
        .map(|style| crate::picture::load_grid(root, style, a.extra.get("profileGrid")))
        .transpose()?;
    crate::optics::correct(&mut pixels, &a);
    crate::detail::texture(&mut pixels, &a)?;
    grade(&mut pixels, &a, profile.as_deref())?;
    crate::color::layers(root, &mut pixels, &a)?;
    crate::detail::grain(&mut pixels, &a);
    if let Some(mark) = &settings.credit {
        mark.draw(root, &mut pixels)?;
    }
    // HEIF conversion starts at the working-space boundary. It embeds
    // explicit 10-bit NCLX primaries and transfer, without the source ICC.
    let icc = if matches!(settings.format.as_str(), "heif-hlg" | "heif-pq") {
        None
    } else {
        crate::color::output(
            root,
            &mut pixels,
            source,
            &settings.space,
            &settings.proof,
            settings.relative,
            simulation,
        )?
    };
    let icc = icc.filter(|_| settings.keep_icc);
    Ok(Rendered {
        pixels,
        icc,
        exif,
        xmp,
    })
}

fn transform(
    frame: &Frame,
    angle: f64,
    distortion: f64,
    ca: f64,
    [horizontal, vertical, eye]: [f64; 3],
) -> Frame {
    let (w, h) = frame.dimensions();
    let (cx, cy) = ((w - 1) as f64 / 2., (h - 1) as f64 / 2.);
    let (s, c) = angle.to_radians().sin_cos();
    let crop = 1. / (c.abs() + s.abs() * (w.max(h) as f64 / w.min(h) as f64));
    // Inverse projective map. The nearest corner determines the safe inset.
    let (hx, vy) = (horizontal * 0.32, vertical * 0.32);
    let inset = 1. - hx.abs() - vy.abs();
    let diagonal = (cx * cx + cy * cy).sqrt().max(1.);
    Frame::from_fn(w, h, |x, y| {
        let (dx, dy) = (x as f64 - cx, y as f64 - cy);
        let r = (dx * dx + dy * dy) / (cx * cx + cy * cy).max(1.);
        let depth = 1. + hx * dx / cx.max(1.) + vy * dy / cy.max(1.);
        let radius = (dx * dx + dy * dy).sqrt() / diagonal;
        let projection = if eye > 0. && radius > 0. {
            let tangent = radius * 2.;
            1. + eye * (tangent.atan() / tangent - 1.)
        } else {
            1.
        };
        let scale = crop * inset * projection / depth;
        Rgb(std::array::from_fn(|ch| {
            let k = scale
                * (1.
                    + r * (distortion.clamp(-100., 100.) / 400.
                        + (ch as f64 - 1.) * ca.clamp(-100., 100.) / 5000.));
            let sx = (cx + k * (dx * c + dy * s)).clamp(0., 2. * cx);
            let sy = (cy + k * (dy * c - dx * s)).clamp(0., 2. * cy);
            let (i, j) = (sx as u32, sy as u32);
            let row = |y: u32| {
                frame[(i, y)][ch] as f64 * (1. - sx.fract())
                    + frame[((i + 1).min(w - 1), y)][ch] as f64 * sx.fract()
            };
            (row(j) * (1. - sy.fract()) + row((j + 1).min(h - 1)) * sy.fract()).round() as u16
        }))
    })
}

fn curve(t: f64, points: &[CurvePoint]) -> f64 {
    if points.is_empty() {
        return t;
    }
    if t <= points[0].x {
        return points[0].y;
    }
    for pair in points.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        if t <= b.x && b.x > a.x {
            return a.y + (t - a.x) * (b.y - a.y) / (b.x - a.x);
        }
    }
    points.last().unwrap().y
}
pub(crate) fn decode(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
pub(crate) fn encode(v: f64) -> f64 {
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}
fn code(t: f64) -> u16 {
    (t.clamp(0., 1.) * 65535.).round() as u16
}

fn grade(pixels: &mut Frame, a: &Adjust, profile: Option<&Transform>) -> Result<()> {
    let value = |key: &str| a.extra.get(key).and_then(Value::as_f64).unwrap_or_default();
    let ev = a.exposure.map(|n| n.value()).unwrap_or(0.);
    let contrast = a.contrast.map_or(0., |n| n.value() / 100.);
    let saturation = 1. + a.saturation.map_or(0., |n| n.value() / 100.);
    let brightness = value("brightness").clamp(-100., 100.) / 100.;
    let (sin, cos) = (a.hue.map_or(0., |n| n.value()) * std::f64::consts::PI / 100.).sin_cos();
    let black = a.black_point.map_or(0., |n| n.value() / 100.);
    let white = a.white_point.map_or(1., |n| n.value() / 100.);
    ensure!(black < white, "Black point must be below white point");
    let shadows = a.shadows.map_or(0., |n| n.value() / 100.);
    let highlights = a.highlights.map_or(0., |n| n.value() / 100.);
    let vignette = a
        .lens
        .as_ref()
        .and_then(|v| v.vignette)
        .unwrap_or(0.)
        .clamp(-100., 100.)
        / 100.;
    let gains = crate::chroma::gains(pixels, a)?;
    let mixer = crate::chroma::Mixer::new(a)?;
    let (w, h) = pixels.dimensions();
    let multipliers = gains.map(|k| k * 2f64.powf(ev));
    let channels = ["redCurve", "greenCurve", "blueCurve"].map(|key| {
        a.extra
            .get(key)
            .map(|points| {
                Adjust::from_json(&serde_json::json!({"curve":points}).to_string()).map(|a| a.curve)
            })
            .transpose()
    });
    let [red, green, blue] = channels;
    let curves = [red?, green?, blue?];
    let lighting = crate::optics::Lighting::new(pixels, a);
    let masks = crate::local::Masks::new(a, w, h)?;
    let tone = |channel: usize, sample: u16, gain: f64| {
        let mut t = encode(decode(sample as f64 / 65535.) * multipliers[channel] * gain);
        t = ((t - black) / (white - black)).clamp(0., 1.);
        t += t * (1. - t) * (brightness + shadows * (1. - t) - highlights * t);
        t = ((t - 0.5) * (1. + contrast) + 0.5).clamp(0., 1.);
        curve(
            curve(t, &a.curve),
            curves[channel].as_deref().unwrap_or(&[]),
        )
    };
    // For uniform exposure each channel has only 65536 possible inputs.
    // Keep f64 precision through the mixer, just like the scalar path.
    let uniform = vignette == 0. && lighting.is_off() && a.local.is_empty();
    let independent = sin == 0. && cos == 1. && saturation == 1. && mixer.is_identity();
    let precompute = uniform && u64::from(w) * u64::from(h) >= 262_144;
    if precompute && independent {
        // Without a channel mix, final rounding belongs in the same table.
        // Common white balance and no channel curves need one table only.
        let shared = multipliers == [multipliers[0]; 3] && curves.iter().all(Option::is_none);
        let tables = (0..if shared { 1 } else { 3 })
            .map(|channel| {
                (0..=u16::MAX)
                    .map(|sample| code(tone(channel, sample, 1.)))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let [r, g, b] = [0, 1, 2].map(|i| &tables[if shared { 0 } else { i }]);
        for pixel in pixels.pixels_mut() {
            let [x, y, z] = profile.map_or(pixel.0, |p| p.sample16(pixel.0));
            pixel.0 = [r[x as usize], g[y as usize], b[z as usize]];
        }
    } else {
        let table = precompute.then(|| {
            [0, 1, 2].map(|channel| {
                (0..=u16::MAX)
                    .map(|sample| tone(channel, sample, 1.))
                    .collect::<Vec<_>>()
            })
        });
        for (x, y, pixel) in pixels.enumerate_pixels_mut() {
            let mut input = profile.map_or(pixel.0, |p| p.sample16(pixel.0));
            let rgb: [f64; 3] = if let Some(t) = &table {
                std::array::from_fn(|ch| t[ch][input[ch] as usize])
            } else {
                let nx = (x as f64 + 0.5) / w as f64;
                let ny = (y as f64 + 0.5) / h as f64;
                let radius = 2. * ((nx - 0.5).powi(2) + (ny - 0.5).powi(2));
                let gain = (1. + vignette * radius)
                    * lighting.gain(input, nx, ny)
                    * masks.apply(nx, ny, &mut input);
                std::array::from_fn(|ch| tone(ch, input[ch], gain))
            };
            if independent {
                *pixel = Rgb(rgb.map(code));
                continue;
            }
            let p = (rgb[0] + rgb[1] + rgb[2]) / 3.;
            let q = (rgb[0] - rgb[1]) / 2f64.sqrt();
            let r = (rgb[0] + rgb[1] - 2. * rgb[2]) / 6f64.sqrt();
            let u = (cos * q - sin * r) * saturation / 2f64.sqrt();
            let v = (sin * q + cos * r) * saturation / 6f64.sqrt();
            *pixel = Rgb(mixer.apply([p + u + v, p - u + v, p - 2. * v]).map(code));
        }
    }
    if let Some(nr) = &a.nr {
        let l = nr.luma.unwrap_or(0.).clamp(0., 100.) / 100.;
        let c = nr.chroma.unwrap_or(0.).clamp(0., 100.) / 100.;
        let sigma = match nr.method.as_deref() {
            Some("fast") => 0.7,
            Some("hq") => 1.4,
            Some("hq2013") => 2.,
            Some("camera") => 1.15,
            _ => 1.,
        };
        if l + c > 0. {
            crate::detail::blur(pixels, sigma, |pixel, soft| {
                let delta: [f64; 3] = std::array::from_fn(|j| soft[j] as f64 - pixel[j] as f64);
                let mean = delta.iter().sum::<f64>() / 3.;
                let threshold = if nr.mode.as_deref() == Some("B") {
                    2200.
                } else {
                    4096.
                };
                let edge = 1. / (1. + (mean / threshold).powi(2));
                for j in 0..3 {
                    pixel[j] = (pixel[j] as f64 + edge * (mean * l + (delta[j] - mean) * c)).round()
                        as u16;
                }
            });
        }
    }
    // Separate luminance detail bands. Changes in the broader band
    // concentrate on midtones to spare black and white clipping.
    for (key, sigma) in [("midSharp", 2.25), ("clarity", 8.)] {
        let amount = value(key).clamp(-100., 100.) / 100.;
        if amount != 0. {
            crate::detail::blur(pixels, sigma, |pixel, soft| {
                let luminance =
                    |v: [u16; 3]| (f64::from(v[0]) + 2. * f64::from(v[1]) + f64::from(v[2])) * 0.25;
                let l = luminance(pixel.0);
                let t = l / 65535.;
                let delta = amount
                    * (l - luminance(soft.0))
                    * if key == "clarity" {
                        4. * t * (1. - t)
                    } else {
                        1.
                    };
                pixel.0 = pixel.0.map(|v| (f64::from(v) + delta).round() as u16);
            });
        }
    }
    if let Some(sharp) = &a.sharpen {
        let amount = sharp.amount.unwrap_or(0.).clamp(0., 500.) / 100.;
        let radius = sharp.radius.unwrap_or(1.).clamp(0.2, 12.) as f32;
        let threshold = sharp.threshold.unwrap_or(0.).clamp(0., 255.) * 257.;
        if amount > 0. {
            crate::detail::blur(pixels, radius, |pixel, soft| {
                for j in 0..3 {
                    let v = pixel[j] as f64;
                    let detail = v - soft[j] as f64;
                    if detail.abs() >= threshold {
                        pixel[j] = (v + detail * amount).round() as u16;
                    }
                }
            });
        }
    }
    Ok(())
}

/// Avoid overwriting any user file, including a source selected as its own export.
pub fn export(
    root: &Path,
    path: &Path,
    document: &Value,
    settings: &Output,
    dest: &Path,
) -> Result<u64> {
    let data = render(root, path, document, settings)?.encode(settings)?;
    let dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    use std::io::Write;
    temp.write_all(&data)?;
    temp.as_file_mut().sync_all()?;
    temp.persist_noclobber(dest)?;
    Ok(data.len() as u64)
}

impl Rendered {
    /// Trim extreme tails for tonal range and estimate gray-world gains from
    /// midtones. Flat or fully saturated images keep neutral defaults.
    pub fn automatic(&self) -> Value {
        let mut levels = [0usize; 256];
        let mut sum = [0f64; 3];
        for pixel in self.pixels.pixels() {
            let [r, g, b] = pixel.0.map(|v| f64::from(v) / 65535.);
            let l = (0.2126 * r + 0.7152 * g + 0.0722 * b) * 255.;
            levels[l.round().clamp(0., 255.) as usize] += 1;
            if l > 12. && l < 243. && r.max(g).max(b) < 0.99 && r.min(g).min(b) > 0.01 {
                for (total, c) in sum.iter_mut().zip([r, g, b]) {
                    *total += decode(c);
                }
            }
        }
        let samples = levels.iter().sum::<usize>();
        let percentile = |target: usize| {
            let mut n = 0;
            for (i, count) in levels.iter().enumerate() {
                n += count;
                if n > target {
                    return i as f64 / 2.55;
                }
            }
            100.
        };
        let low = percentile(samples / 100);
        let high = percentile(samples.saturating_sub(1 + samples / 100));
        let (black, white) = if high - low >= 10. {
            (low.min(25.), high.max(65.))
        } else {
            (0., 100.)
        };
        let mean = sum.iter().sum::<f64>() / 3.;
        let gains = sum.map(|c| {
            if c > 0. {
                (mean / c).clamp(0.5, 2.)
            } else {
                1.
            }
        });
        serde_json::json!({"adjust":{"blackPoint":black.round(),"whitePoint":white.round(),"wb":{"mode":"automatic","gains":gains,"tint":null,"temp":null,"amber":null,"green":null}}})
    }

    /// Variance of the discrete Laplacian. Compare matching frames at the
    /// same preview size. Noise and different subjects can skew the order.
    pub fn sharpness(&self) -> f64 {
        let (w, h) = self.pixels.dimensions();
        if w < 3 || h < 3 {
            return 0.;
        }
        let gray = |x, y| {
            let [r, g, b] = self.pixels[(x, y)].0.map(f64::from);
            (0.2126 * r + 0.7152 * g + 0.0722 * b) / 257.
        };
        let (mut mean, mut sum, mut count) = (0., 0., 0.);
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let lap = gray(x - 1, y) + gray(x + 1, y) + gray(x, y - 1) + gray(x, y + 1)
                    - 4. * gray(x, y);
                count += 1.;
                let diff = lap - mean;
                mean += diff / count;
                sum += diff * (lap - mean);
            }
        }
        sum / count
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repeated_previews_match_direct_render_after_geometry_and_file_changes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let source = root.join("strip.png");
        let write = |w| {
            Frame::from_fn(w, 12, |x, y| {
                Rgb([(x * 23) as u16, (y * 4567) as u16, (x * y) as u16])
            })
            .save(&source)
        };
        write(2112)?;
        let cache = PreviewInput::default();
        let settings = Output {
            size: "long".into(),
            length: 2048,
            ..Default::default()
        };
        let compare = |doc: &Value| -> Result<()> {
            let shown = render_with_options(
                root,
                &source,
                doc,
                &settings,
                Default::default(),
                Some(&cache),
            )?;
            let exported = render(root, &source, doc, &settings)?;
            assert!(shown.pixels == exported.pixels);
            Ok(())
        };
        let mut doc = crate::catalog::empty_document();
        compare(&doc)?;
        doc["adjust"] = json!({"contrast":20,"exposure":0.4});
        compare(&doc)?;
        doc["crop"] = json!("1,2,120,8,0");
        compare(&doc)?;
        doc["orientation"] = json!("Rotate90");
        compare(&doc)?;
        doc["crop"] = json!("7,1,55,4,0");
        compare(&doc)?;
        doc.as_object_mut().unwrap().remove("crop");
        compare(&doc)?;
        write(311)?;
        compare(&doc)?;
        cache.clear();
        assert!(cache.0.borrow().is_none());
        Ok(())
    }

    #[test]
    fn uniform_grade_matches_scalar_channel_math() -> Result<()> {
        let row = Frame::from_fn(512, 1, |x, _| {
            Rgb([(x * 127) as u16, (65535 - x * 123) as u16, (x * 81) as u16])
        });
        for patch in [
            json!({"exposure":0.33,"contrast":-9,"highlights":11,"saturation":22,"hue":8}),
            json!({"exposure":0.33}),
            json!({"exposure":0.33,"wb":{"gains":[1.2,1.0,0.8]}}),
        ] {
            let a = Adjust::from_json(&patch.to_string())?;
            let mut expanded = Frame::from_fn(512, 512, |x, _| row[(x, 0)]);
            let mut small = row.clone();
            grade(&mut small, &a, None)?;
            grade(&mut expanded, &a, None)?;
            assert!(expanded.rows().all(|r| r.eq(small.pixels())));
        }
        Ok(())
    }
}

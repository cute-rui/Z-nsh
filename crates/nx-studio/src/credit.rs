//! Optional output mark. Keep per-delivery credits out of an original's XMP.
use crate::{bounded, calibration::Frame, relative};
use ab_glyph::{point, Font, FontVec, ScaleFont};
use anyhow::{ensure, Context, Result};
use image::{imageops, ImageReader, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::{io::Cursor, path::Path};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Credit {
    pub content: String,
    pub image: bool,
    pub width: u32,
    pub opacity: u32,
    pub position: String,
}

fn font(text: &str) -> Result<FontVec> {
    #[cfg(windows)]
    let fonts = &[
        r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\YuGothR.ttc",
    ];
    #[cfg(target_os = "macos")]
    let fonts = &[
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
    ];
    #[cfg(target_os = "android")]
    let fonts = &[
        "/system/fonts/Roboto-Regular.ttf",
        "/system/fonts/NotoSansCJK-Regular.ttc",
        "/system/fonts/NotoSans-Regular.ttf",
    ];
    #[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
    let fonts = &[
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ];
    for path in fonts {
        let Ok(bytes) = bounded(Path::new(path), 64 << 20) else {
            continue;
        };
        let Ok(face) = FontVec::try_from_vec(bytes) else {
            continue;
        };
        if text.chars().all(|ch| face.glyph_id(ch).0 != 0) {
            return Ok(face);
        }
    }
    anyhow::bail!("No installed font covers this text. Choose a PNG watermark.")
}

fn caption(text: &str) -> Result<RgbaImage> {
    let face = font(text)?;
    let scale = face.as_scaled(88.);
    let mut pen = 0.;
    let mut last = None;
    let mut shapes = vec![];
    for c in text.chars() {
        let id = scale.glyph_id(c);
        if let Some(previous) = last {
            pen += scale.kern(previous, id)
        }
        let mut glyph = scale.scaled_glyph(c);
        glyph.position = point(pen, 0.);
        if let Some(outline) = scale.outline_glyph(glyph) {
            shapes.push(outline)
        }
        pen += scale.h_advance(id);
        last = Some(id);
    }
    let mut bounds = shapes
        .first()
        .context("Enter a visible credit")?
        .px_bounds();
    for shape in &shapes {
        let b = shape.px_bounds();
        bounds.min.x = bounds.min.x.min(b.min.x);
        bounds.min.y = bounds.min.y.min(b.min.y);
        bounds.max.x = bounds.max.x.max(b.max.x);
        bounds.max.y = bounds.max.y.max(b.max.y);
    }
    let (w, h) = (bounds.width() as u32 + 32, bounds.height() as u32 + 24);
    ensure!(w <= 20000 && h <= 512, "Credit is too long");
    let mut stamp = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 156]));
    for shape in shapes {
        let b = shape.px_bounds();
        let x0 = (b.min.x - bounds.min.x) as u32 + 16;
        let y0 = (b.min.y - bounds.min.y) as u32 + 12;
        shape.draw(|x, y, coverage| {
            let v = (coverage.clamp(0., 1.) * 255.).round() as u8;
            let p = &mut stamp[(x0 + x, y0 + y)];
            if v > p[0] {
                *p = Rgba([v, v, v, 156 + ((v as u32 * 99) / 255) as u8]);
            }
        });
    }
    Ok(stamp)
}

impl Credit {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (5..=80).contains(&self.width) && self.opacity <= 100,
            "Check watermark size and opacity"
        );
        ensure!(
            !self.content.trim().is_empty()
                && self.content.chars().count() <= 128
                && !self.content.chars().any(char::is_control),
            "Enter a single line of up to 128 characters"
        );
        ensure!(
            matches!(
                self.position.as_str(),
                "Top left" | "Top right" | "Center" | "Bottom left" | "Bottom right"
            ),
            "Choose a watermark position"
        );
        Ok(())
    }
    pub(crate) fn draw(&self, root: &Path, pixels: &mut Frame) -> Result<()> {
        self.validate()?;
        if self.opacity == 0 {
            return Ok(());
        }
        let source = if self.image {
            let file = relative(root, &self.content)?;
            ensure!(
                file.extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("png")),
                "Choose a PNG within the library"
            );
            let data = bounded(&file, 12 << 20)?;
            let reader = || ImageReader::with_format(Cursor::new(&data), image::ImageFormat::Png);
            let (w, h) = reader().into_dimensions()?;
            ensure!(
                u64::from(w) * u64::from(h) <= 4_000_000,
                "Choose a smaller watermark"
            );
            reader().decode()?.into_rgba8()
        } else {
            caption(self.content.trim())?
        };
        let (width, height) = pixels.dimensions();
        let ratio = (width as f64 * self.width as f64 / 100. / source.width() as f64)
            .min(height as f64 * 0.32 / source.height() as f64);
        let w = (source.width() as f64 * ratio).round().max(1.) as u32;
        let h = (source.height() as f64 * ratio).round().max(1.) as u32;
        let overlay = imageops::resize(&source, w, h, imageops::FilterType::Triangle);
        let gutter = (width.min(height) / 40).min(width - w).min(height - h);
        let (x0, y0) = match self.position.as_str() {
            "Top left" => (gutter, gutter),
            "Top right" => (width - w - gutter, gutter),
            "Bottom left" => (gutter, height - h - gutter),
            "Bottom right" => (width - w - gutter, height - h - gutter),
            _ => ((width - w) / 2, (height - h) / 2),
        };
        for (x, y, pixel) in overlay.enumerate_pixels() {
            let a = self.opacity * u32::from(pixel[3]);
            let original = &mut pixels[(x0 + x, y0 + y)];
            for c in 0..3 {
                original[c] =
                    ((u32::from(original[c]) * (25500 - a) + u32::from(pixel[c]) * 257 * a + 12750)
                        / 25500) as u16;
            }
        }
        Ok(())
    }
}

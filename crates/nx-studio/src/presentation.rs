//! Contact sheets and single-image print layouts. One compositor feeds proof
//! and PDF output, using physical dimensions independent of preview resolution.
use crate::{
    catalog::Catalog,
    color,
    imaging::{self, Output},
    relative,
};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{codecs::jpeg::JpegEncoder, imageops, ImageBuffer, Rgb};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{io::Write, path::Path};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct PrintOptions {
    pub paper_white: bool,
    pub gamut_warning: bool,
    pub black_point: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Sheet {
    pub simulation: PrintOptions,
    pub credit: Option<crate::credit::Credit>,
    pub paper: String,
    pub landscape: bool,
    pub margin: u32,
    pub gutter: u32,
    pub rows: u32,
    pub columns: u32,
    pub dpi: u32,
    pub profile: String,
    pub relative: bool,
    pub sharpen: bool,
}
impl Default for Sheet {
    fn default() -> Self {
        Self {
            simulation: Default::default(),
            credit: None,
            paper: "A4".into(),
            landscape: false,
            margin: 10,
            gutter: 4,
            rows: 3,
            columns: 2,
            dpi: 300,
            profile: "sRGB".into(),
            relative: false,
            sharpen: false,
        }
    }
}

struct Layout {
    width: u32,
    height: u32,
    cell_w: u32,
    cell_h: u32,
    border: u32,
    gap: u32,
}
impl Sheet {
    fn geometry(&self) -> Result<Layout> {
        ensure!(
            (1..=10).contains(&self.rows) && (1..=10).contains(&self.columns),
            "Use 1 to 10 rows and columns"
        );
        ensure!(
            (72..=300).contains(&self.dpi) && self.margin <= 100 && self.gutter <= 100,
            "Invalid DPI, margin or gutter"
        );
        let (mut w, mut h) = match self.paper.as_str() {
            "A3" => (297., 420.),
            "A4" => (210., 297.),
            "A5" => (148., 210.),
            "Letter" => (215.9, 279.4),
            "4x6" => (101.6, 152.4),
            _ => anyhow::bail!("Unknown paper size"),
        };
        if self.landscape {
            std::mem::swap(&mut w, &mut h);
        }
        let px = |mm: f64| (mm * self.dpi as f64 / 25.4).round() as u32;
        let (width, height, border, gap) =
            (px(w), px(h), px(self.margin.into()), px(self.gutter.into()));
        let cell = |len: u32, n: u32| len.saturating_sub(2 * border + (n - 1) * gap) / n;
        let (cell_w, cell_h) = (cell(width, self.columns), cell(height, self.rows));
        ensure!(
            cell_w >= 8 && cell_h >= 8,
            "Margins or gutters leave no room for images"
        );
        Ok(Layout {
            width,
            height,
            border,
            gap,
            cell_w,
            cell_h,
        })
    }
    pub fn compose(
        &self,
        library: &Catalog,
        paths: &[String],
        target: Option<&Path>,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Value> {
        let layout = self.geometry()?;
        ensure!(
            !paths.is_empty() && paths.len() <= 1000,
            "Select 1 to 1000 photos"
        );
        let per_page = (self.rows * self.columns) as usize;
        let count = paths.len().div_ceil(per_page);
        let mut pdf = Pdf::new();
        let catalog = Ref::new(1);
        let tree = Ref::new(2);
        let profile = Ref::new(3);
        let page_id = |n: usize| Ref::new(4 + n as i32 * 3);
        pdf.catalog(catalog).pages(tree);
        pdf.pages(tree)
            .kids((0..count).map(page_id))
            .count(count as i32);
        let points = |px: u32| px as f32 * 72. / self.dpi as f32;
        let (w, h) = (points(layout.width), points(layout.height));
        let mut result = json!({"pages":count});
        let mut size = 0;
        for (i, batch) in paths.chunks(per_page).enumerate() {
            let mut canvas =
                ImageBuffer::from_pixel(layout.width, layout.height, Rgb([65535u16; 3]));
            for (j, path) in batch.iter().enumerate() {
                ensure!(
                    progress(per_page * i + j, paths.len()),
                    "Print preparation cancelled"
                );
                let (_, doc) = library.asset(path)?;
                let settings = Output {
                    size: "long".into(),
                    length: layout.cell_w.max(layout.cell_h),
                    space: "sRGB".into(),
                    keep_icc: false,
                    ..Default::default()
                };
                let image = imaging::render(
                    &library.root,
                    &relative(&library.root, path)?,
                    &doc,
                    &settings,
                )?
                .pixels;
                let scale = (layout.cell_w as f64 / image.width() as f64)
                    .min(layout.cell_h as f64 / image.height() as f64);
                let fit = |v: u32| (scale * v as f64).round().max(1.) as u32;
                let mut image = imageops::resize(
                    &image,
                    fit(image.width()),
                    fit(image.height()),
                    imageops::FilterType::Lanczos3,
                );
                if self.sharpen {
                    image = imageops::unsharpen(&image, 1., 257);
                }
                if let Some(mark) = &self.credit {
                    mark.draw(&library.root, &mut image)?;
                }
                let x = layout.border
                    + j as u32 % self.columns * (layout.cell_w + layout.gap)
                    + (layout.cell_w - image.width()) / 2;
                let y = layout.border
                    + j as u32 / self.columns * (layout.cell_h + layout.gap)
                    + (layout.cell_h - image.height()) / 2;
                imageops::replace(&mut canvas, &image, x.into(), y.into());
            }
            let icc = color::print(
                &library.root,
                &mut canvas,
                &self.profile,
                self.relative,
                target.is_none(),
                self.simulation,
            )?;
            let rgb = image::DynamicImage::ImageRgb16(canvas).into_rgb8();
            let mut data = vec![];
            if target.is_none() {
                let preview = image::DynamicImage::ImageRgb8(rgb)
                    .thumbnail(1400, 1400)
                    .into_rgb8();
                JpegEncoder::new_with_quality(&mut data, 95).encode_image(&preview)?;
                result["src"] = json!(format!("data:image/jpeg;base64,{}", STANDARD.encode(data)));
                return Ok(result);
            }
            JpegEncoder::new_with_quality(&mut data, 98).encode_image(&rgb)?;
            size += data.len();
            ensure!(size <= 256 << 20, "Split this PDF into smaller batches");
            if i == 0 {
                let mut icc = pdf.icc_profile(profile, &icc);
                icc.n(3);
                icc.alternate().device_rgb();
            }
            let page = page_id(i);
            let image_id = Ref::new(5 + i as i32 * 3);
            let content_id = Ref::new(6 + i as i32 * 3);
            let key = Name(b"Sheet");
            let mut page = pdf.page(page);
            page.media_box(Rect::new(0., 0., w, h))
                .parent(tree)
                .contents(content_id);
            page.resources().x_objects().pair(key, image_id);
            page.finish();
            let mut image = pdf.image_xobject(image_id, &data);
            image.filter(Filter::DctDecode);
            image
                .width(layout.width as i32)
                .height(layout.height as i32)
                .bits_per_component(8);
            image.color_space().icc_based(profile);
            image.finish();
            let mut content = Content::new();
            content.transform([w, 0., 0., h, 0., 0.]);
            content.x_object(key);
            pdf.stream(content_id, &content.finish());
        }
        let target = target.context("Choose a PDF destination")?;
        ensure!(
            target.is_absolute()
                && target
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")),
            "Choose a new .pdf file"
        );
        let mut tmp =
            tempfile::NamedTempFile::new_in(target.parent().context("Missing PDF folder")?)?;
        tmp.write_all(&pdf.finish())?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(target)?;
        result["url"] = json!(url::Url::from_file_path(target)
            .map_err(|_| anyhow::anyhow!("Invalid PDF path"))?
            .as_str());
        Ok(result)
    }
}

/// Playback opens only verified files already in the selected library.
pub fn playable(library: &Catalog, name: &str) -> Result<String> {
    let path = relative(&library.root, name)?;
    library.asset(name)?;
    ensure!(
        matches!(crate::catalog::format(&path), Some("Video" | "Audio")),
        "Select a video or voice recording"
    );
    Ok(url::Url::from_file_path(path)
        .map_err(|_| anyhow::anyhow!("Invalid media path"))?
        .into())
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct VideoExport {
    pub program: std::path::PathBuf,
    pub start: f64,
    pub end: f64,
    pub frame: bool,
}
impl VideoExport {
    pub fn run(
        &self,
        library: &Catalog,
        name: &str,
        dest: &Path,
        mut active: impl FnMut() -> bool,
    ) -> Result<()> {
        use std::process::{Command, Stdio};
        ensure!(
            self.program.is_absolute()
                && self.program.is_file()
                && self
                    .program
                    .file_stem()
                    .is_some_and(|stem| stem.eq_ignore_ascii_case("ffmpeg")),
            "Choose an installed FFmpeg executable"
        );
        let path = relative(&library.root, name)?;
        library.asset(name)?;
        ensure!(
            crate::catalog::format(&path) == Some("Video"),
            "Choose a video"
        );
        ensure!(
            self.start.is_finite()
                && self.start >= 0.
                && (self.frame || self.end.is_finite() && self.end > self.start),
            "Check in and out points"
        );
        let suffix = if self.frame { "png" } else { "mp4" };
        ensure!(
            dest.is_absolute()
                && dest
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(suffix))
                && !dest.try_exists()?,
            "Choose a new output file"
        );
        let output = tempfile::Builder::new()
            .suffix(&format!(".{suffix}"))
            .tempfile_in(dest.parent().context("Choose an output folder")?)?
            .into_temp_path();
        let trusted = crate::external::executable(&library.root, &self.program)?;
        let mut command = Command::new(&trusted);
        command.current_dir(trusted.parent().context("Invalid executable path")?);
        command
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-y",
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                "mov,avi,matroska,webm",
                "-ss",
            ])
            .arg(self.start.to_string())
            .arg("-i")
            .arg(path);
        if self.frame {
            command.args(["-map", "0:v:0", "-frames:v", "1", "-update", "1"]);
        } else {
            command
                .arg("-t")
                .arg((self.end - self.start).to_string())
                .args([
                    "-map",
                    "0:v:0",
                    "-map",
                    "0:a?",
                    "-c",
                    "copy",
                    "-avoid_negative_ts",
                    "make_zero",
                ]);
        }
        let mut child = command
            .arg(&output)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1800);
        loop {
            if let Some(status) = child.try_wait()? {
                ensure!(
                    status.success() && output.metadata()?.len() > 0,
                    "Unsupported stream or time range"
                );
                break;
            }
            if !active() || std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("Media export stopped");
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        output.persist_noclobber(dest)?;
        Ok(())
    }
}

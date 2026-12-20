//! Display-only monitoring. Drop a waiting frame in favor of the newest one
//! while the worker processes an overlay. Camera commands never wait for it.
use crate::live::Frame;
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use nx_render::Cube;
use serde::Deserialize;
use serde_json::json;
use std::{
    fs,
    io::Read,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Instant,
};

#[derive(Deserialize, Default, Clone, Copy, PartialEq)]
enum Mode {
    #[default]
    Original,
    Histogram,
    Peaking,
    Zebra,
    FalseColor,
    Look,
    Compare,
}
#[derive(Default)]
struct Look {
    mode: Mode,
    cube: Option<Arc<Cube>>,
}
impl Look {
    fn load(root: &Path, mode: Mode, name: &str) -> Result<Self> {
        if !matches!(mode, Mode::Look | Mode::Compare) {
            return Ok(Self { mode, cube: None });
        }
        if let Some(id) = name.strip_prefix("monitor:") {
            return Ok(Self {
                mode,
                cube: Some(crate::log_views::lookup(id).context("Unknown display look")?),
            });
        }
        ensure!(
            name.to_lowercase().ends_with(".cube"),
            "Choose a library-relative .cube path"
        );
        let mut p = root.to_owned();
        for item in name.split('/') {
            ensure!(
                !item.is_empty() && !item.starts_with('.') && !item.contains([':', '\\', '\0']),
                "Unsafe LUT path"
            );
            p.push(item);
            ensure!(!p.is_symlink(), "Unexpected LUT link");
        }
        let mut text = String::new();
        fs::File::open(p)?
            .take((24 << 20) + 1)
            .read_to_string(&mut text)?;
        ensure!(text.len() <= 24 << 20, "LUT is too large");
        Ok(Self {
            mode,
            cube: Some(Arc::new(Cube::parse(&text).map_err(anyhow::Error::msg)?)),
        })
    }
    fn paint(&self, image: &mut image::RgbImage) -> [u32; 32] {
        let (w, h) = image.dimensions();
        let mut bins = [0; 32];
        let light = |p: &image::Rgb<u8>| -> u8 {
            ((54 * u32::from(p[0]) + 183 * u32::from(p[1]) + 19 * u32::from(p[2]) + 128) >> 8) as u8
        };
        for y in 0..h {
            for x in 0..w {
                let pixel = image[(x, y)];
                let value = light(&pixel);
                bins[usize::from(value >> 3)] += 1;
                let color = match self.mode {
                    Mode::Zebra if value >= 242 => {
                        if (x + y) % 14 < 7 {
                            [255, 225, 0]
                        } else {
                            [20, 20, 20]
                        }
                    }
                    Mode::FalseColor => match value {
                        0..=8 => [84, 15, 190],
                        9..=38 => [23, 104, 226],
                        104..=125 => [35, 198, 95],
                        145..=165 => [252, 137, 190],
                        218..=241 => [255, 213, 0],
                        242.. => [255, 31, 22],
                        _ => [value; 3],
                    },
                    Mode::Peaking if x + 1 < w && y + 1 < h => {
                        let dx = value.abs_diff(light(&image[(x + 1, y)]));
                        let dy = value.abs_diff(light(&image[(x, y + 1)]));
                        if dx.max(dy) > 36 {
                            [255, 42, 55]
                        } else {
                            pixel.0
                        }
                    }
                    Mode::Look | Mode::Compare if self.mode == Mode::Look || x >= w / 2 => {
                        let rgb = self
                            .cube
                            .as_ref()
                            .unwrap()
                            .sample16(pixel.0.map(|v| u16::from(v) * 257));
                        rgb.map(|v| ((u32::from(v) + 128) / 257) as u8)
                    }
                    _ => pixel.0,
                };
                image[(x, y)] = image::Rgb(color);
            }
        }
        bins
    }
    fn preview(&self, frame: Frame, reduced: bool, fetch_ms: u64) -> Result<String> {
        let start = Instant::now();
        let mut bytes = frame.jpeg;
        let mut histogram = None;
        let (mut width, mut height) = (frame.width, frame.height);
        if self.mode != Mode::Original || reduced {
            let mut image =
                image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)?.into_rgb8();
            if reduced && width.max(height) > 720 {
                let scale = 720. / f64::from(width.max(height));
                width = (f64::from(width) * scale).round().max(1.) as u32;
                height = (f64::from(height) * scale).round().max(1.) as u32;
                image = image::imageops::thumbnail(&image, width, height);
            }
            if self.mode != Mode::Original {
                histogram = Some(self.paint(&mut image));
            }
            if reduced || self.mode != Mode::Histogram {
                bytes.clear();
                image::codecs::jpeg::JpegEncoder::new_with_quality(
                    &mut bytes,
                    if reduced { 68 } else { 90 },
                )
                .encode_image(&image)?;
            }
        }
        Ok(json!({"src":format!("data:image/jpeg;base64,{}",STANDARD.encode(bytes)),
            "width":width,"height":height,"position":frame.area.is_some(),
            "histogram":histogram,"processingMs":start.elapsed().as_millis(),"fetchMs":fetch_ms,"reduced":reduced})
            .to_string())
    }
}

pub(crate) fn thumbnail(bytes: &[u8]) -> Result<Vec<u8>> {
    let reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg);
    let (w, h) = reader.into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 4_000_000,
        "Invalid thumbnail size"
    );
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)?;
    let small = if w.max(h) > 160 {
        image.thumbnail(160, 160)
    } else {
        image
    };
    let mut data = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 65).encode_image(&small)?;
    Ok(data)
}

type Job = (u64, Arc<Look>, Frame, bool, u64);
pub(crate) struct Monitor {
    latest: Arc<Mutex<Option<Job>>>,
    wake: mpsc::SyncSender<()>,
    revision: Arc<AtomicU64>,
    output: Arc<Mutex<Option<String>>>,
    look: Arc<Look>,
}
impl Monitor {
    pub fn new(output: Arc<Mutex<Option<String>>>) -> Self {
        let (wake, receive) = mpsc::sync_channel(1);
        let latest = Arc::new(Mutex::new(None::<Job>));
        let revision = Arc::new(AtomicU64::new(0));
        let (slot, version, out) = (latest.clone(), revision.clone(), output.clone());
        std::thread::spawn(move || {
            while receive.recv().is_ok() {
                let job = slot.lock().unwrap().take();
                if let Some((id, settings, frame, reduced, fetch_ms)) = job {
                    if let Ok(data) = settings.preview(frame, reduced, fetch_ms) {
                        let mut guard = out.lock().unwrap();
                        if id == version.load(Ordering::Acquire) {
                            *guard = Some(data)
                        }
                    }
                }
            }
        });
        Self {
            wake,
            latest,
            revision,
            output,
            look: Arc::default(),
        }
    }
    pub fn set(&mut self, root: &Path, mode: &str, name: &str) -> Result<()> {
        let mode = serde_json::from_value(json!(mode)).context("Unknown monitor mode")?;
        let look = Look::load(root, mode, name)?;
        self.reset();
        self.look = Arc::new(look);
        Ok(())
    }
    pub fn reset(&mut self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        self.latest.lock().unwrap().take();
        self.output.lock().unwrap().take();
        self.look = Arc::default();
    }
    pub fn submit(&self, frame: Frame, reduced: bool, fetch_ms: u64) {
        *self.latest.lock().unwrap() = Some((
            self.revision.load(Ordering::Acquire),
            self.look.clone(),
            frame,
            reduced,
            fetch_ms,
        ));
        let _ = self.wake.try_send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};
    #[test]
    #[ignore = "CI release measurements"]
    fn monitor_latency_720p() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = RgbImage::from_fn(1280, 720, |x, y| {
            Rgb([(x / 5) as u8, (y / 3) as u8, ((x + y) / 8) as u8])
        });
        let mut jpeg = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&source)?;
        for name in [
            "Original",
            "Histogram",
            "Zebra",
            "FalseColor",
            "Peaking",
            "Look",
            "Compare",
        ] {
            let begin = Instant::now();
            let mode = serde_json::from_value(json!(name))?;
            let look = Look::load(root.path(), mode, "monitor:r-natural")?;
            let prepare = begin.elapsed();
            let mut paint = Vec::new();
            let mut total = Vec::new();
            for _ in 0..5 {
                let mut input = source.clone();
                let start = Instant::now();
                if mode != Mode::Original {
                    std::hint::black_box(look.paint(&mut input));
                }
                paint.push(start.elapsed());
                let frame = Frame {
                    jpeg: jpeg.clone(),
                    width: 1280,
                    height: 720,
                    area: None,
                };
                let start = Instant::now();
                std::hint::black_box(look.preview(frame, false, 10)?);
                total.push(start.elapsed());
            }
            paint.sort();
            total.sort();
            println!("720p monitor {name}, prepare {prepare:?}, median paint {:?}, median JPEG to UI packet {:?}",paint[2],total[2]);
        }
        Ok(())
    }

    #[test]
    fn adaptive_preview_limits_resolution_and_preserves_frame_ratio() -> Result<()> {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&RgbImage::new(960, 540))?;
        let thumb = image::load_from_memory(&thumbnail(&jpeg)?)?;
        assert_eq!((thumb.width(), thumb.height()), (160, 90));
        let raw = Frame {
            jpeg,
            width: 960,
            height: 540,
            area: None,
        };
        let packet: serde_json::Value =
            serde_json::from_str(&Look::default().preview(raw, true, 190)?)?;
        assert_eq!(packet["width"], 720);
        assert_eq!(packet["height"], 405);
        assert_eq!(packet["fetchMs"], 190);
        assert_eq!(packet["reduced"], true);
        Ok(())
    }
    #[test]
    fn monitoring_counts_original_luma_and_never_changes_camera_bytes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut image = RgbImage::from_fn(32, 24, |x, _| Rgb([if x < 16 { 0 } else { 250 }; 3]));
        let original = image.clone();
        let bins = Look::load(root.path(), Mode::Peaking, "")?.paint(&mut image);
        assert_eq!((bins[0], bins[31]), (384, 384));
        assert_eq!(image[(15, 2)].0, [255, 42, 55]);
        assert_eq!(image[(16, 2)].0, [250; 3]);
        for (mode, v, expected) in [
            (Mode::Zebra, 241, [241; 3]),
            (Mode::Zebra, 242, [255, 225, 0]),
            (Mode::FalseColor, 8, [84, 15, 190]),
        ] {
            let mut single = RgbImage::from_pixel(1, 1, Rgb([v; 3]));
            Look::load(root.path(), mode, "")?.paint(&mut single);
            assert_eq!(single[(0, 0)].0, expected);
        }
        fs::write(
            root.path().join("look.cube"),
            format!("LUT_3D_SIZE 33\n{}", "0 1 0\n".repeat(33usize.pow(3))),
        )?;
        assert!(Look::load(root.path(), Mode::Look, "../look.cube").is_err());
        let look = Look::load(root.path(), Mode::Compare, "look.cube")?;
        look.paint(&mut image);
        assert_eq!(image[(0, 0)], original[(0, 0)]);
        assert_eq!(image[(31, 0)].0, [0, 255, 0]);
        let mut jpeg = vec![];
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&original)?;
        let raw = Frame {
            jpeg: jpeg.clone(),
            width: 32,
            height: 24,
            area: None,
        };
        let packet = Look::load(root.path(), Mode::Histogram, "")?.preview(raw, false, 31)?;
        let value: serde_json::Value = serde_json::from_str(&packet)?;
        assert_eq!(
            value["src"],
            format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg))
        );
        Ok(())
    }
}

//! Encode a desktop preview or export in horizontal bands. Each encoder starts
//! with reset DC predictors. JPEG restart markers let ordinary decoders
//! reconstruct those independent scans as one image (ITU-T T.81, B.2.4.4).
use crate::imaging::{histogram_value, histograms, Histograms, Rendered};
use image::codecs::jpeg::JpegEncoder;
use serde_json::Value;

struct Band {
    jpeg: Vec<u8>,
    hist: Option<Histograms>,
}

fn band(
    samples: &[u16],
    width: u32,
    quality: u8,
    metadata: Option<&Rendered>,
    measure: bool,
) -> Option<Band> {
    let pixels: Vec<u8> = samples
        .iter()
        .map(|&n| ((n as u32 + 128) / 257) as u8)
        .collect();
    let height = pixels.len() as u32 / 3 / width;
    let mut jpeg = Vec::new();
    let mut encoder = match metadata {
        Some(source) => source.jpeg_encoder(&mut jpeg, quality).ok()?,
        None => JpegEncoder::new_with_quality(&mut jpeg, quality),
    };
    encoder
        .encode(&pixels, width, height, image::ExtendedColorType::Rgb8)
        .ok()?;
    drop(encoder);
    Some(Band {
        jpeg,
        hist: measure.then(|| histograms(&pixels)),
    })
}

// Only inspect bytes produced above. If a future encoder changes its
// sampling or table selection, use the regular whole-image encoder.
fn header(jpeg: &mut [u8], height: u16) -> Option<(usize, usize, usize)> {
    if !jpeg.starts_with(&[0xff, 0xd8]) || !jpeg.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let mut at = 2;
    let mut frame = false;
    let mut tables = at;
    loop {
        let segment = jpeg.get_mut(at..)?;
        let prefix: [u8; 4] = segment.get(..4)?.try_into().ok()?;
        let [0xff, marker, hi, lo] = prefix else {
            return None;
        };
        let length = usize::from(u16::from_be_bytes([hi, lo]));
        if length < 2 || length + 2 > segment.len() {
            return None;
        }
        let end = at + 2 + length;
        match marker {
            // SOF0, three components, all sampled at one block per MCU.
            0xc0 if !frame
                && length == 17
                && segment[4] == 8
                && segment[9] == 3
                && [11, 14, 17].into_iter().all(|i| segment[i] == 0x11) =>
            {
                segment[5..7].copy_from_slice(&height.to_be_bytes());
                frame = true;
            }
            // APP0, EXIF and ICC precede all coding parameters. Retain
            // the first band's metadata once and compare the codec headers.
            0xe0..=0xe2 if at == tables => tables = end,
            0xdb | 0xc4 => {}
            0xda if frame && length == 12 && segment[4] == 3 => return Some((tables, at, end)),
            _ => return None,
        }
        at = end;
    }
}

fn combine(
    mut bands: Vec<Band>,
    width: u32,
    height: u32,
    rows: u32,
) -> Option<(Vec<u8>, Option<Value>)> {
    let interval = u16::try_from(width.div_ceil(8) * (rows / 8)).ok()?;
    let mut out = Vec::with_capacity(bands.iter().map(|band| band.jpeg.len()).sum::<usize>() + 6);
    let measure = bands.first()?.hist.is_some();
    let mut total = [[0u32; 256]; 4];
    let mut prefix = Vec::new();
    for (index, band) in bands.iter_mut().enumerate() {
        let jpeg = &mut band.jpeg;
        let (tables, sos, start) = header(jpeg, height as u16)?;
        if index == 0 {
            prefix.extend_from_slice(&jpeg[tables..start]);
            out.extend_from_slice(&jpeg[..sos]);
            out.extend_from_slice(&[0xff, 0xdd, 0, 4]);
            out.extend_from_slice(&interval.to_be_bytes());
            out.extend_from_slice(&jpeg[sos..start]);
        } else {
            if prefix != jpeg[tables..start] {
                return None;
            }
            out.extend_from_slice(&[0xff, 0xd0 + ((index - 1) % 8) as u8]);
        }
        out.extend_from_slice(jpeg.get(start..jpeg.len() - 2)?);
        if let Some(hist) = &band.hist {
            for (dest, src) in total.iter_mut().zip(hist) {
                for (sum, n) in dest.iter_mut().zip(src) {
                    *sum += n;
                }
            }
        }
    }
    out.extend_from_slice(&[0xff, 0xd9]);
    Some((out, measure.then(|| histogram_value(&total))))
}

// The DRI field holds at most 65,535 MCUs. Split each worker's rows
// into equal restart intervals, including when one frame needs more
// intervals than the machine has workers. Only the last one can be short.
fn partition(w: u32, h: u32, workers: usize) -> Option<(usize, usize)> {
    if workers < 2 || w == 0 || h < 16 || w.max(h) > u16::MAX as u32 {
        return None;
    }
    let per_worker = h.div_ceil(8).div_ceil(workers as u32);
    let max_rows = u32::from(u16::MAX) / w.div_ceil(8);
    let intervals = per_worker.div_ceil(max_rows);
    let rows = per_worker.div_ceil(intervals) * 8;
    Some((rows as usize, intervals as usize))
}

fn parallel(
    frame: &Rendered,
    quality: u8,
    workers: usize,
    measure: bool,
) -> Option<(Vec<u8>, Option<Value>)> {
    let (w, h) = frame.pixels.dimensions();
    let (rows, intervals) = partition(w, h, workers)?;
    let stride = rows * w as usize * 3;
    let encode = |group: &[u16], first: bool| {
        group
            .chunks(stride)
            .enumerate()
            .map(|(i, samples)| {
                band(
                    samples,
                    w,
                    quality,
                    (first && i == 0).then_some(frame),
                    measure,
                )
            })
            .collect::<Option<Vec<_>>>()
    };
    let bands = std::thread::scope(|scope| {
        let mut groups = frame.pixels.as_raw().chunks(stride * intervals);
        let first = groups.next()?;
        let mut tasks = Vec::new();
        for group in groups {
            tasks.push(
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || encode(group, false))
                    .ok()?,
            );
        }
        let mut bands = encode(first, true)?;
        for task in tasks {
            bands.extend(task.join().ok()??);
        }
        Some(bands)
    })?;
    combine(bands, w, h, rows as u32)
}

pub(crate) fn fit(frame: &Rendered, quality: u8) -> Option<(Vec<u8>, Value)> {
    if cfg!(target_os = "android") || frame.pixels.len() < 3 * 512 * 512 {
        return None;
    }
    let workers = std::thread::available_parallelism().ok()?.get().min(4);
    let (jpeg, hist) = parallel(frame, quality, workers, true)?;
    Some((jpeg, hist?))
}

pub(crate) fn full(frame: &Rendered, quality: u8) -> Option<Vec<u8>> {
    if cfg!(target_os = "android") || frame.pixels.len() < 3 * 1024 * 1024 {
        return None;
    }
    let workers = std::thread::available_parallelism().ok()?.get().min(8);
    Some(parallel(frame, quality, workers, false)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::{render, Output};
    use anyhow::Result;
    #[test]
    fn restart_rows_match_regular_jpeg_and_histograms() -> Result<()> {
        use image::{ImageDecoder, ImageEncoder};
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("test.jpg");
        // Neither edge is a multiple of the JPEG block size. Use an uneven
        // final band to exercise padding as well as all internal boundaries.
        let input = image::RgbImage::from_fn(189, 115, |x, y| {
            image::Rgb([(x * 37) as u8, (x + y) as u8, (y * 29) as u8])
        });
        let exif = b"II*\0\x08\0\0\0\0\0\0\0\0\0";
        let mut writer = JpegEncoder::new(std::fs::File::create(&source)?);
        writer.set_exif_metadata(exif.to_vec())?;
        writer.encode_image(&input)?;
        drop(writer);
        let settings = Output {
            quality: 5,
            keep_exif: true,
            space: "sRGB".to_string(),
            ..Default::default()
        };
        let frame = render(
            tmp.path(),
            &source,
            &crate::catalog::empty_document(),
            &settings,
        )?;
        let baseline = frame.encode(&settings)?;
        let expected = image::load_from_memory(&baseline)?.into_rgb8();
        let metadata = |bytes: &[u8]| -> Result<_> {
            let mut jpeg = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(bytes))?;
            Ok((jpeg.exif_metadata()?.unwrap(), jpeg.icc_profile()?.unwrap()))
        };
        for (threads, measure) in [(4, true), (8, false)] {
            let (compressed, hist) =
                parallel(&frame, 99, threads, measure).expect("Expected a baseline JPEG");
            let got = image::load_from_memory(&compressed)?.into_rgb8();
            assert!(got == expected);
            assert_eq!(metadata(&compressed)?, metadata(&baseline)?);
            assert_eq!(hist, measure.then(|| frame.histogram()));
        }
        Ok(())
    }

    #[test]
    fn large_frames_fit_the_restart_interval_and_worker_limits() -> Result<()> {
        for (width, height, workers) in [
            (6000u32, 4000usize, 8usize),
            (10000, 10000, 2),
            (65535, 1525, 4),
        ] {
            let (rows, intervals) = partition(width, height as u32, workers).unwrap();
            assert_eq!(rows % 8, 0);
            assert!(rows / 8 * width.div_ceil(8) as usize <= usize::from(u16::MAX));
            assert!(height.div_ceil(rows * intervals) <= workers);
        }
        assert!(partition(65536, 100, 2).is_none());
        Ok(())
    }
}

//! Encode a desktop fit preview in horizontal bands. Each encoder starts
//! with reset DC predictors. JPEG restart markers let ordinary decoders
//! reconstruct those independent scans as one image (ITU-T T.81, B.2.4.4).
use crate::imaging::{histogram_value, histograms, Histograms, Rendered};
use image::codecs::jpeg::JpegEncoder;
use serde_json::Value;

struct Band {
    jpeg: Vec<u8>,
    hist: Histograms,
}

fn band(samples: &[u16], width: u32, quality: u8) -> Option<Band> {
    let pixels: Vec<u8> = samples
        .iter()
        .map(|&n| ((n as u32 + 128) / 257) as u8)
        .collect();
    let height = pixels.len() as u32 / 3 / width;
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality)
        .encode(&pixels, width, height, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(Band {
        jpeg,
        hist: histograms(&pixels),
    })
}

// Only inspect bytes produced above. If a future encoder changes its
// sampling or table selection, use the regular whole-image encoder.
fn header(jpeg: &mut [u8], height: u16) -> Option<(usize, usize)> {
    if !jpeg.starts_with(&[0xff, 0xd8]) || !jpeg.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let mut at = 2;
    let mut frame = false;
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
            0xe0 | 0xdb | 0xc4 => {}
            0xda if frame && length == 12 && segment[4] == 3 => return Some((at, end)),
            _ => return None,
        }
        at = end;
    }
}

fn combine(mut bands: Vec<Band>, width: u32, height: u32, rows: u32) -> Option<(Vec<u8>, Value)> {
    let interval = u16::try_from(width.div_ceil(8) * (rows / 8)).ok()?;
    let mut out = Vec::new();
    let mut total = [[0u32; 256]; 4];
    let mut prefix = Vec::new();
    for (index, band) in bands.iter_mut().enumerate() {
        let jpeg = &mut band.jpeg;
        let (sos, start) = header(jpeg, height as u16)?;
        if index == 0 {
            prefix.extend_from_slice(&jpeg[..start]);
            out.extend_from_slice(&jpeg[..sos]);
            out.extend_from_slice(&[0xff, 0xdd, 0, 4]);
            out.extend_from_slice(&interval.to_be_bytes());
            out.extend_from_slice(&jpeg[sos..start]);
        } else {
            if prefix != jpeg[..start] {
                return None;
            }
            out.extend_from_slice(&[0xff, 0xd0 + ((index - 1) % 8) as u8]);
        }
        out.extend_from_slice(jpeg.get(start..jpeg.len() - 2)?);
        for (dest, src) in total.iter_mut().zip(&band.hist) {
            for (sum, n) in dest.iter_mut().zip(src) {
                *sum += n;
            }
        }
    }
    out.extend_from_slice(&[0xff, 0xd9]);
    Some((out, histogram_value(&total)))
}

fn parallel(frame: &Rendered, quality: u8, workers: usize) -> Option<(Vec<u8>, Value)> {
    let (w, h) = frame.pixels.dimensions();
    if workers < 2 || w == 0 || h < 16 || w.max(h) > 2048 {
        return None;
    }
    let rows = h.div_ceil(workers as u32).next_multiple_of(8);
    let bands = std::thread::scope(|scope| {
        let mut chunks = frame.pixels.as_raw().chunks((rows * w * 3) as usize);
        let first = chunks.next()?;
        let mut tasks = Vec::new();
        for chunk in chunks {
            tasks.push(
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || band(chunk, w, quality))
                    .ok()?,
            );
        }
        let mut bands = vec![band(first, w, quality)?];
        for task in tasks {
            bands.push(task.join().ok()??);
        }
        Some(bands)
    })?;
    combine(bands, w, h, rows)
}

pub(crate) fn fit(frame: &Rendered, quality: u8) -> Option<(Vec<u8>, Value)> {
    if cfg!(target_os = "android") || frame.pixels.len() < 3 * 512 * 512 {
        return None;
    }
    let workers = std::thread::available_parallelism().ok()?.get().min(4);
    parallel(frame, quality, workers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::{render, Output};
    use anyhow::Result;
    #[test]
    fn restart_rows_match_regular_jpeg_and_histograms() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("test.png");
        // Neither edge is a multiple of the JPEG block size. Use an uneven
        // final band to exercise padding as well as all internal boundaries.
        image::RgbImage::from_fn(189, 115, |x, y| {
            image::Rgb([(x * 37) as u8, (x + y) as u8, (y * 29) as u8])
        })
        .save(&source)?;
        let settings = Output {
            quality: 5,
            keep_icc: false,
            ..Default::default()
        };
        let frame = render(
            tmp.path(),
            &source,
            &crate::catalog::empty_document(),
            &settings,
        )?;
        let expected = image::load_from_memory(&frame.encode(&settings)?)?.into_rgb8();
        let (compressed, hist) = parallel(&frame, 99, 4).expect("Expected a baseline JPEG");
        let got = image::load_from_memory(&compressed)?.into_rgb8();
        assert_eq!(got.dimensions(), expected.dimensions());
        assert!(got == expected);
        assert_eq!(hist, frame.histogram());
        Ok(())
    }
}

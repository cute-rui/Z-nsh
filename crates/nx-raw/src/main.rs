//! Standalone decoder. Files cross the process boundary as RGB16 TIFFs.
use anyhow::{ensure, Context, Result};
use rawler::{
    imgop::{
        develop::{ProcessingStep, RawDevelop},
        Dim2, Point, Rect,
    },
    rawimage::RawPhotometricInterpretation,
    RawImage, RawImageData,
};
use std::{
    fs,
    io::{BufWriter, Seek, Write},
    path::Path,
};
use tiff::{
    encoder::{colortype::RGB16, TiffEncoder},
    tags::Tag,
};

fn within(inner: Rect, outer: Rect) -> bool {
    !inner.d.is_empty()
        && inner.p.x >= outer.p.x
        && inner.p.y >= outer.p.y
        && inner.p.x.saturating_add(inner.d.w) <= outer.p.x + outer.d.w
        && inner.p.y.saturating_add(inner.d.h) <= outer.p.y + outer.d.h
}

fn emit(raw: RawImage, output: impl Write + Seek) -> Result<()> {
    let orientation = raw.orientation.to_u16().max(1);
    let mut tiff = TiffEncoder::new(output)?;
    // Diagonal Fuji layouts require a whole-frame rotation before cropping.
    // Keep that path, and unfamiliar sensor layouts, with the original developer.
    let mosaic = match &raw.photometric {
        RawPhotometricInterpretation::Cfa(config)
            if raw.cpp == 1
                && raw.fuji_rotation_width.is_none()
                && config.cfa.is_rgb()
                && matches!(config.cfa.height, 2 | 6) =>
        {
            true
        }
        RawPhotometricInterpretation::LinearRaw if matches!(raw.cpp, 3 | 4) => false,
        _ => {
            let data = RawDevelop::default().develop_intermediate(&raw)?;
            drop(raw);
            let pixels = data
                .to_dynamic_image()
                .context("Invalid RAW buffers")?
                .into_rgb16();
            let mut image = tiff.new_image::<RGB16>(pixels.width(), pixels.height())?;
            image.encoder().write_tag(Tag::Orientation, orientation)?;
            image.write_data(pixels.as_raw())?;
            return Ok(());
        }
    };
    let sensor = Rect::new(Point::zero(), Dim2::new(raw.width, raw.height));
    let active = raw.active_area.unwrap_or(sensor);
    let crop = raw.crop_area.unwrap_or(active);
    ensure!(
        within(active, sensor) && within(crop, active),
        "Invalid sensor crop"
    );
    ensure!(
        !mosaic || (active.d.w >= 8 && active.d.h >= 8),
        "Invalid mosaic size"
    );

    // Keep the single decoded sensor buffer, then run the same normalization,
    // interpolation, white balance, matrix and transfer curve on bounded bands.
    let mut band = raw;
    let samples = std::mem::replace(&mut band.data, RawImageData::Integer(Vec::new()));
    let stride = sensor.d.w * band.cpp;
    let mut developer = RawDevelop::default();
    developer
        .steps
        .retain(|s| *s != ProcessingStep::CropDefault);
    let rows = (1_048_576 / sensor.d.w).clamp(8, 256);
    let mut image = tiff.new_image::<RGB16>(crop.d.w as u32, crop.d.h as u32)?;
    image.rows_per_strip(rows as u32)?;
    image.encoder().write_tag(Tag::Orientation, orientation)?;
    let mut strip = Vec::with_capacity(rows * crop.d.w * 3);
    let bottom = crop.p.y + crop.d.h;
    for y in (crop.p.y..bottom).step_by(rows) {
        let end = bottom.min(y + rows);
        // Include the full interpolation neighborhood and retain the Bayer,
        // X-Trans and black-level row phases even for odd crop origins.
        let halo = if mosaic { 12 } else { 0 };
        let first = y.saturating_sub(halo) / 6 * 6;
        let last = sensor.d.h.min((end + halo).div_ceil(6) * 6);
        let span = first * stride..last * stride;
        band.height = last - first;
        band.data = match &samples {
            RawImageData::Integer(data) => {
                RawImageData::Integer(data.get(span).context("Short RAW sensor data")?.to_vec())
            }
            RawImageData::Float(data) => {
                RawImageData::Float(data.get(span).context("Short RAW sensor data")?.to_vec())
            }
        };
        let roi = if mosaic {
            let top = first.max(active.p.y);
            Rect::new(
                Point::new(active.p.x, top - first),
                Dim2::new(active.d.w, last.min(active.p.y + active.d.h) - top),
            )
        } else {
            Rect::new(Point::zero(), Dim2::new(sensor.d.w, band.height))
        };
        band.active_area = Some(roi);
        band.crop_area = None;
        let pixels = developer
            .develop_intermediate(&band)?
            .to_dynamic_image()
            .context("Invalid developed strip")?
            .into_rgb16();
        ensure!(
            pixels.dimensions() == (roi.d.w as u32, roi.d.h as u32),
            "Unexpected developed strip size"
        );
        // Discard overlapping rows. Crop in the original sensor coordinate
        // system, including the optical margin only once.
        strip.clear();
        for row in y..end {
            let offset = ((row - first - roi.p.y) * roi.d.w + crop.p.x - roi.p.x) * 3;
            strip.extend_from_slice(&pixels.as_raw()[offset..offset + crop.d.w * 3]);
        }
        image.write_strip(&strip)?;
    }
    image.finish()?;
    Ok(())
}

fn develop(input: &Path, output: &Path) -> Result<()> {
    let meta = fs::metadata(input)?;
    ensure!(
        meta.is_file() && meta.len() > 0 && meta.len() <= 1024 * 1024 * 1024,
        "Invalid RAW file size"
    );
    ensure!(!output.try_exists()?, "Choose a new output path");
    let raw = rawler::decode_file(input).context("RAW decoding failed")?;
    ensure!(
        raw.width <= 100_000
            && raw.height <= 100_000
            && raw
                .width
                .checked_mul(raw.height)
                .is_some_and(|n| n > 0 && n <= 100_000_000),
        "RAW dimensions exceed the development limit"
    );
    let dir = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut dest = BufWriter::new(staged.as_file_mut());
        emit(raw, &mut dest)?;
        dest.flush()?;
    }
    staged.as_file().sync_all()?;
    staged.persist_noclobber(output)?;
    Ok(())
}
fn main() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let [source, target] = args.as_slice() else {
        anyhow::bail!("Usage: nxraw INPUT OUTPUT.tif")
    };
    develop(Path::new(source), Path::new(target))
}

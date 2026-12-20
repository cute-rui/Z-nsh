//! Standalone decoder. Files cross the process boundary as RGB16 TIFFs.
use anyhow::{ensure, Context, Result};
use rawler::imgop::develop::RawDevelop;
use std::{fs, io::BufWriter, path::Path};
use tiff::{
    encoder::{colortype::RGB16, TiffEncoder},
    tags::Tag,
};

fn develop(input: &Path, output: &Path) -> Result<()> {
    let meta = fs::metadata(input)?;
    ensure!(
        meta.is_file() && meta.len() > 0 && meta.len() <= 1024 * 1024 * 1024,
        "Invalid RAW file size"
    );
    let raw = rawler::decode_file(input).context("RAW decoding failed")?;
    ensure!(
        raw.width
            .checked_mul(raw.height)
            .is_some_and(|n| n > 0 && n <= 100_000_000),
        "RAW dimensions exceed the development limit"
    );
    let orientation = raw.orientation.to_u16().max(1);
    let data = RawDevelop::default().develop_intermediate(&raw)?;
    drop(raw);
    let pixels = data
        .to_dynamic_image()
        .context("Invalid RAW buffers")?
        .into_rgb16();
    let mut dest = BufWriter::new(fs::File::create_new(output)?);
    let mut tiff = TiffEncoder::new(&mut dest)?;
    let mut image = tiff.new_image::<RGB16>(pixels.width(), pixels.height())?;
    image.encoder().write_tag(Tag::Orientation, orientation)?;
    image.write_data(pixels.as_raw())?;
    dest.into_inner()?.sync_all()?;
    Ok(())
}
fn main() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let [source, target] = args.as_slice() else {
        anyhow::bail!("Usage: nxraw INPUT OUTPUT.tif")
    };
    develop(Path::new(source), Path::new(target))
}

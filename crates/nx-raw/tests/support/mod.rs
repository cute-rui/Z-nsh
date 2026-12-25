//! Synthetic, uncompressed RGGB sensor. Write strips so the fixture itself
//! doesn't keep another large image resident while measuring development.
use anyhow::Result;
use std::{fs::File, path::Path};
use tiff::{
    encoder::{colortype::Gray16, Rational, SRational, TiffEncoder},
    tags::Tag,
};

pub fn bayer(path: &Path, w: u32, h: u32, margin: bool) -> Result<()> {
    let mut tiff = TiffEncoder::new(File::create_new(path)?)?;
    let mut image = tiff.new_image::<Gray16>(w, h)?;
    image.rows_per_strip(32)?;
    let tags = image.encoder();
    tags.write_tag(Tag::PhotometricInterpretation, 32803u16)?;
    tags.write_tag(Tag::Orientation, 6u16)?;
    tags.write_tag(Tag::Make, "Z-nsh")?;
    tags.write_tag(Tag::Model, "Strip CI")?;
    tags.write_tag(Tag::Unknown(33421), &[2u16, 2][..])?;
    tags.write_tag(Tag::Unknown(33422), &[0u8, 1, 1, 2][..])?;
    tags.write_tag(Tag::Unknown(50706), &[1u8, 4, 0, 0][..])?;
    tags.write_tag(Tag::Unknown(50708), "Z-nsh Strip CI")?;
    tags.write_tag(Tag::Unknown(50717), 65535u32)?;
    tags.write_tag(Tag::Unknown(50728), &vec![Rational { n: 1, d: 1 }; 3][..])?;
    tags.write_tag(Tag::Unknown(50778), 21u16)?;
    let matrix = [32405, -15371, -4985, -9693, 18760, 415, 557, -2040, 10570]
        .map(|n| SRational { n, d: 10000 });
    tags.write_tag(Tag::Unknown(50721), &matrix[..])?;
    if margin {
        tags.write_tag(Tag::Unknown(50829), &[1u32, 3, h - 1, w - 3][..])?;
        tags.write_tag(Tag::Unknown(50719), &[2u32, 4][..])?;
        tags.write_tag(Tag::Unknown(50720), &[w - 10, h - 10][..])?;
    }
    let mut strip = Vec::with_capacity((w * 32) as usize);
    for y in (0..h).step_by(32) {
        strip.clear();
        for r in y..(y + 32).min(h) {
            for x in 0..w {
                // Gradients and hard boundaries across and between strips.
                let channel = (r & 1) + (x & 1);
                let v = 3000
                    + channel * 1200
                    + (r * 39 + x * 17) % 31000
                    + if (x / 19 + r / 23) % 2 == 0 { 9000 } else { 0 };
                strip.push(v as u16);
            }
        }
        image.write_strip(&strip)?;
    }
    image.finish()?;
    Ok(())
}

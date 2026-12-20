mod support;
use anyhow::Result;
use rawler::imgop::develop::RawDevelop;
use std::{fs, process::Command};
use tiff::{
    decoder::{Decoder, DecodingResult},
    encoder::{colortype::RGB16, Rational, SRational, TiffEncoder},
    tags::Tag,
};

#[test]
fn decode_linear_dng_in_a_separate_process_without_touching_the_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("test.dng");
    let output = dir.path().join("frame.tif");
    let mut bytes = std::io::Cursor::new(Vec::new());
    {
        let mut tiff = TiffEncoder::new(&mut bytes)?;
        let mut image = tiff.new_image::<RGB16>(64, 514)?;
        let tags = image.encoder();
        tags.write_tag(Tag::PhotometricInterpretation, 34892u16)?;
        tags.write_tag(Tag::Orientation, 6u16)?;
        tags.write_tag(Tag::Make, "Z-nsh")?;
        tags.write_tag(Tag::Model, "CI")?;
        tags.write_tag(Tag::Unknown(50706), &[1u8, 4, 0, 0][..])?;
        tags.write_tag(Tag::Unknown(50708), "Z-nsh CI")?;
        tags.write_tag(Tag::Unknown(50728), &vec![Rational { n: 1, d: 1 }; 3][..])?;
        tags.write_tag(Tag::Unknown(50778), 21u16)?;
        let matrix = [32405, -15371, -4985, -9693, 18760, 415, 557, -2040, 10570]
            .map(|n| SRational { n, d: 10000 });
        tags.write_tag(Tag::Unknown(50721), &matrix[..])?;
        let data: Vec<_> = (0..64 * 514)
            .flat_map(|i| [(i as u16).wrapping_mul(12), 13600, 27000])
            .collect();
        image.write_data(&data)?;
    }
    fs::write(&source, bytes.get_ref())?;
    let invoke = || {
        Command::new(env!("CARGO_BIN_EXE_nxraw"))
            .arg(&source)
            .arg(&output)
            .status()
    };
    assert!(invoke()?.success());
    let mut tiff = Decoder::new(std::io::BufReader::new(fs::File::open(&output)?))?;
    assert_eq!(tiff.dimensions()?, (64, 514));
    assert_eq!(tiff.get_tag_unsigned::<u16>(Tag::Orientation)?, 6);
    let DecodingResult::U16(pixels) = tiff.read_image()? else {
        panic!("expected RGB16")
    };
    assert_eq!(pixels.len(), 64 * 514 * 3);
    check_reference(&source, &pixels)?;
    assert_ne!(pixels[0], pixels[pixels.len() - 3]);
    assert!(!invoke()?.success());
    assert_eq!(&fs::read(&source)?, bytes.get_ref());
    Ok(())
}

fn check_reference(source: &std::path::Path, pixels: &[u16]) -> Result<()> {
    let raw = rawler::decode_file(source)?;
    let expected = RawDevelop::default()
        .develop_intermediate(&raw)?
        .to_dynamic_image()
        .unwrap()
        .into_rgb16();
    assert_eq!(pixels.len(), expected.as_raw().len());
    let maximum = pixels
        .iter()
        .zip(expected.as_raw())
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap();
    assert_eq!(maximum, 0, "Strip processing changed a developed sample");
    Ok(())
}

#[test]
fn bayer_overlaps_match_whole_frame_at_odd_active_and_crop_origins() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("sensor.dng");
    support::bayer(&source, 160, 546, true)?;
    let output = dir.path().join("rgb.tif");
    assert!(Command::new(env!("CARGO_BIN_EXE_nxraw"))
        .arg(&source)
        .arg(&output)
        .status()?
        .success());
    let mut tiff = Decoder::new(std::io::BufReader::new(fs::File::open(output)?))?;
    assert_eq!(tiff.dimensions()?, (150, 536));
    assert_eq!(tiff.get_tag_unsigned::<u16>(Tag::Orientation)?, 6);
    let DecodingResult::U16(pixels) = tiff.read_image()? else {
        panic!("expected RGB16")
    };
    check_reference(&source, &pixels)
}

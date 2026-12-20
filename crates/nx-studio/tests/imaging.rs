use anyhow::Result;
use image::{ImageBuffer, Rgb};
use nx_studio::imaging::{export, render, Output};
use serde_json::json;

#[test]
fn preview_and_export_share_geometry_and_rgb16_grading() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("frame.tif");
    let source = ImageBuffer::from_fn(80, 40, |x, y| {
        Rgb([(x * 801) as u16, (y * 1003) as u16, 14321u16])
    });
    source.save(&file)?;
    let before = std::fs::read(&file)?;
    let base = json!({"schema":2,"editor":"Z/2"});
    let full = render(dir.path(), &file, &base, &Output::default())?;
    assert_eq!(full.pixels, source);
    let edit = json!({"schema":2,"editor":"Z/2","orientation":"Rotate90","crop":"10,4,60,32,0",
        "adjust":{"exposure":0.75,"contrast":5,"saturation":-15,"shadows":8,"wb":{"gains":[1,1.2,1]}}});
    let options = Output {
        format: "tiff16".into(),
        size: "long".into(),
        length: 30,
        lzw: true,
        ..Default::default()
    };
    let preview = render(dir.path(), &file, &edit, &options)?;
    assert_eq!(preview.pixels.dimensions(), (16, 30));
    let out = dir.path().join("out.tif");
    assert_eq!(
        export(dir.path(), &file, &edit, &options, &out)?,
        preview.encode(&options)?.len() as u64
    );
    assert_eq!(image::open(&out)?.into_rgb16(), preview.pixels);
    assert!(export(dir.path(), &file, &edit, &options, &file).is_err());
    assert_eq!(std::fs::read(file)?, before);
    Ok(())
}

#[test]
fn jpeg_quality_resize_and_tiff8_round_trip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("photo.jpg");
    image::RgbImage::from_pixel(48, 24, Rgb([84, 105, 126])).save(&file)?;
    for (mode, length, expected) in [
        ("long", 200, (48, 24)),
        ("short", 8, (16, 8)),
        ("percent", 50, (24, 12)),
    ] {
        let mut options = Output {
            size: mode.into(),
            length,
            ..Default::default()
        };
        let frame = render(
            dir.path(),
            &file,
            &json!({"schema":2,"editor":"Z/2"}),
            &options,
        )?;
        assert_eq!(frame.pixels.dimensions(), expected);
        for quality in [1, 5] {
            options.quality = quality;
            let bytes = frame.encode(&options)?;
            assert_eq!(
                image::load_from_memory(&bytes)?.into_rgb8().dimensions(),
                expected
            );
        }
        options.format = "tiff8".into();
        assert_eq!(
            image::load_from_memory(&frame.encode(&options)?)?.into_rgb8(),
            frame.rgb8()
        );
    }
    Ok(())
}

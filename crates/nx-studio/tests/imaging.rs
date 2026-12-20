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

#[test]
fn cube_axis_order_bypass_and_lab_and_icc_output() -> Result<()> {
    use image::ImageDecoder;
    let root = tempfile::tempdir()?;
    let file = root.path().join("chart.tif");
    let input = image::Rgb([7481u16, 15028, 31180]);
    image::ImageBuffer::from_pixel(4, 4, input).save(&file)?;
    let path = root.path().join("swap.cube");
    let mut cube = String::from(
        "TITLE \"Swap red and blue\"\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1 1 1\n",
    );
    for b in 0..=1 {
        for g in 0..=1 {
            for r in 0..=1 {
                cube.push_str(&format!("{b} {g} {r}\n"));
            }
        }
    }
    std::fs::write(&path, &cube)?;
    let mut doc = json!({"schema":2,"editor":"Z/2","adjust":{"luts":[{"path":"swap.cube","mode":"rgb","bypass":false}]}});
    let out = render(root.path(), &file, &doc, &Output::default())?;
    assert_eq!(out.pixels[(0, 0)].0, [31180, 15028, 7481]);
    doc["adjust"]["luts"][0]["mode"] = json!("lab");
    let lab = render(root.path(), &file, &doc, &Output::default())?;
    assert_ne!(lab.pixels, out.pixels);
    doc["adjust"]["luts"][0]["bypass"] = json!(true);
    std::fs::remove_file(&path)?;
    assert_eq!(
        render(root.path(), &file, &doc, &Output::default())?.pixels[(0, 0)],
        input
    );
    let mut options = Output {
        space: "Display P3".into(),
        ..Default::default()
    };
    let p3 = render(root.path(), &file, &doc, &options)?;
    assert_ne!(p3.pixels[(0, 0)], input);
    for keep in [true, false] {
        options.keep_icc = keep;
        let bytes = render(root.path(), &file, &doc, &options)?.encode(&options)?;
        let mut decoder = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(bytes))?;
        assert_eq!(decoder.icc_profile()?.is_some(), keep);
    }
    for invalid in [
        "LUT_3D_SIZE 66",
        "LUT_1D_SIZE 2",
        "LUT_3D_SIZE 2\n1 0 0",
        "LUT_3D_SIZE 2\nNaN 1 0",
    ] {
        assert!(nx_render::Cube::parse(invalid).is_err());
    }
    Ok(())
}

#[test]
fn automatic_edits_are_reversible_and_rank_edges_above_a_uniform_field() -> Result<()> {
    use nx_studio::catalog::{Catalog, Filter};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("cast.tif");
    let uniform: ImageBuffer<Rgb<u16>, Vec<u16>> =
        ImageBuffer::from_pixel(40, 40, Rgb([10000, 13000, 17000]));
    uniform.save(&path)?;
    let base = json!({"schema":2,"editor":"Z/2"});
    let flat = render(dir.path(), &path, &base, &Output::default())?;
    let mut catalog = Catalog::open(dir.path())?;
    catalog.scan(|_| true)?;
    let names = ["cast.tif".to_owned()];
    catalog.edit(&names, &flat.automatic(), "edit")?;
    let edits = catalog.page(&Filter::default())?["files"][0]["edits"].clone();
    let corrected = render(dir.path(), &path, &edits, &Output::default())?;
    let pixel = corrected.pixels[(0, 0)].0;
    assert!(pixel[0].abs_diff(pixel[2]) < 3);
    catalog.edit(&names, &serde_json::Value::Null, "undo")?;
    assert!(catalog.page(&Filter::default())?["files"][0]["edits"]["adjust"].is_null());
    let mut detailed = flat;
    let baseline = detailed.sharpness();
    detailed.pixels[(20, 20)] = Rgb([65535; 3]);
    assert!(detailed.sharpness() > baseline);
    assert_eq!(image::open(&path)?.into_rgb16(), uniform);
    Ok(())
}

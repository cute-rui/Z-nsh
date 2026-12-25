use anyhow::{Context, Result};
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
    options.space = "ProPhoto RGB".into();
    options.keep_icc = true;
    let wide = render(root.path(), &file, &doc, &options)?;
    assert_ne!(wide.pixels[(0, 0)], p3.pixels[(0, 0)]);
    let mut decoder =
        image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(wide.encode(&options)?))?;
    let encoded = decoder.icc_profile()?.unwrap();
    let profile = moxcms::ColorProfile::new_from_slice(&encoded)?;
    let expected = moxcms::ColorProfile::new_pro_photo_rgb();
    assert!((profile.red_colorant.x - expected.red_colorant.x).abs() < 0.0001);
    assert!((profile.green_colorant.y - expected.green_colorant.y).abs() < 0.0001);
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

#[test]
fn sampler_undo_and_channel_mixer_use_linear_working_values() -> Result<()> {
    use nx_studio::catalog::{Catalog, Filter};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("gray.tif");
    let source = ImageBuffer::from_fn(40, 36, |x, y| {
        if x < 6 || y < 6 {
            Rgb([65535u16, 0, 0])
        } else {
            Rgb([36000, 31000, 24000])
        }
    });
    source.save(&path)?;
    let base = json!({"schema":2,"editor":"Z/2"});
    let frame = render(dir.path(), &path, &base, &Output::default())?;
    assert!(frame.sample_white(-0.01, 0.2).is_err());
    assert!(frame.sample_white(0., 0.).is_err());
    let patch = frame.sample_white(0.5, 0.5)?;
    let mut session = Catalog::open(dir.path())?;
    session.scan(|_| true)?;
    let names = ["gray.tif".to_owned()];
    session
        .edit(&names, &patch, "edit")
        .context("save sampled gains")?;
    let doc = session.page(&Filter::default())?["files"][0]["edits"].clone();
    let image =
        render(dir.path(), &path, &doc, &Output::default()).context("render sampled gains")?;
    let pixel = image.pixels[(20, 18)].0;
    assert!(pixel.iter().all(|c| c.abs_diff(pixel[0]) <= 1));
    session
        .edit(&names, &serde_json::Value::Null, "undo")
        .context("restore neutral white balance")?;
    let original = session.page(&Filter::default())?["files"][0]["edits"].clone();
    assert_eq!(
        render(dir.path(), &path, &original, &Output::default())
            .context("render undo")?
            .pixels,
        source
    );
    let mut adjust =
        json!({"schema":2,"editor":"Z/2","adjust":{"monochrome":{"weights":[0,100,0],"tone":0}}});
    let mono = render(dir.path(), &path, &adjust, &Output::default())
        .context("render monochrome mixer")?;
    assert_eq!(mono.pixels[(20, 18)].0, [31000; 3]);
    adjust["adjust"]["monochrome"]["weights"] = json!([0, 0, 0]);
    assert!(render(dir.path(), &path, &adjust, &Output::default()).is_err());
    Ok(())
}

#[test]
fn masks_replay_on_export_and_respect_bypass_and_boundaries() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("original.tif");
    let source = ImageBuffer::from_pixel(80, 40, Rgb([32000u16, 8000, 8000]));
    source.save(&path)?;
    let mut doc = json!({"schema":2,"editor":"Z/2","adjust":{"local":[
        {"type":"brush","geometry":{"unit":"short","points":[[0.1,0.5],[0.9,0.5]],"radius":0.15},"params":{"exposure":1.0,"opacity":0.8}},
        {"type":"redEye","geometry":{"unit":"short","x":0.5,"y":0.5,"radius":0.10},"params":{"opacity":1.0}}
    ]}});
    let settings = Output {
        format: "tiff16".into(),
        ..Output::default()
    };
    let preview = render(dir.path(), &path, &doc, &settings)?;
    assert_eq!(preview.pixels[(0, 0)].0, source[(0, 0)].0);
    assert_eq!(preview.pixels[(40, 20)][0], preview.pixels[(40, 20)][1]);
    assert!(preview.pixels[(18, 20)][0] > 32000);
    let copy = dir.path().join("export.tif");
    export(dir.path(), &path, &doc, &settings, &copy)?;
    assert_eq!(image::open(copy)?.into_rgb16(), preview.pixels);
    for layer in doc["adjust"]["local"].as_array_mut().unwrap() {
        layer["params"]["bypass"] = json!(true)
    }
    assert_eq!(render(dir.path(), &path, &doc, &settings)?.pixels, source);
    doc["adjust"]["local"][0]["params"]["bypass"] = json!(false);
    doc["adjust"]["local"][0]["geometry"]["points"] = json!([[1.1, 0.2]]);
    assert!(render(dir.path(), &path, &doc, &settings).is_err());
    Ok(())
}

#[test]
fn text_and_logo_only_change_the_export_copy() -> Result<()> {
    use nx_studio::credit::Credit;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let file = root.join("blank.tif");
    let original = ImageBuffer::from_pixel(400, 200, Rgb([10000u16; 3]));
    original.save(&file)?;
    let before = std::fs::read(&file)?;
    image::RgbaImage::from_pixel(80, 40, image::Rgba([255, 0, 0, 255]))
        .save(root.join("stamp.png"))?;
    let base = json!({"schema":2,"editor":"Z/2"});
    let mark = Credit {
        content: "stamp.png".into(),
        image: true,
        width: 20,
        opacity: 50,
        position: "Bottom right".into(),
    };
    let mut settings = Output {
        format: "tiff16".into(),
        credit: Some(mark.clone()),
        ..Default::default()
    };
    let preview = render(root, &file, &base, &settings)?;
    assert_eq!(preview.pixels[(380, 180)], Rgb([37768, 5000, 5000]));
    for point in [(310, 180), (395, 180), (380, 154), (380, 195)] {
        assert_eq!(preview.pixels[point], original[point]);
    }
    let out = root.join("stamped.tif");
    export(root, &file, &base, &settings, &out)?;
    assert_eq!(image::open(out)?.into_rgb16(), preview.pixels);
    for name in ["../stamp.png", "/stamp.png", "blank.tif"] {
        settings.credit = Some(Credit {
            content: name.into(),
            ..mark.clone()
        });
        assert!(render(root, &file, &base, &settings).is_err());
    }
    settings.credit = Some(Credit {
        opacity: 0,
        ..mark.clone()
    });
    assert_eq!(render(root, &file, &base, &settings)?.pixels, original);
    settings.credit = Some(Credit {
        content: "© Studio".into(),
        image: false,
        position: "Center".into(),
        ..mark
    });
    let caption = render(root, &file, &base, &settings)?.pixels;
    assert!(caption.pixels().any(|p| p[0] > 10000));
    assert_eq!(caption[(380, 180)], original[(380, 180)]);
    assert_eq!(std::fs::read(file)?, before);
    Ok(())
}

#[test]
fn sensor_noise_dust_and_brush_repairs_are_independent_and_repeatable() -> Result<()> {
    let library = tempfile::tempdir()?;
    let root = library.path();
    let source = root.join("studio.tif");
    let baseline = Rgb([22000u16; 3]);
    let mut photo = ImageBuffer::from_pixel(41, 41, baseline);
    photo[(6, 6)] = Rgb([64000, 22000, 22000]);
    photo[(9, 9)] = Rgb([61000; 3]);
    photo[(20, 20)] = Rgb([600; 3]);
    photo.save(&source)?;
    let before = std::fs::read(&source)?;
    let apply = |knobs| {
        render(
            root,
            &source,
            &json!({"schema":2,"editor":"Z/2","adjust":knobs}),
            &Output::default(),
        )
    };
    let night = apply(json!({"hotPixels":100}))?;
    assert_eq!(night.pixels[(6, 6)], baseline);
    assert_eq!(night.pixels[(9, 9)], photo[(9, 9)]);
    assert_eq!(night.pixels[(20, 20)], photo[(20, 20)]);
    let mut flat = ImageBuffer::from_pixel(41, 41, Rgb([58000u16; 3]));
    flat[(20, 20)] = Rgb([29000; 3]);
    flat.save(root.join("flat.tif"))?;
    let fixed = apply(json!({"dustReference":"flat.tif"}))?;
    assert_eq!(fixed.pixels[(20, 20)], baseline);
    assert_eq!(fixed.pixels[(6, 6)], photo[(6, 6)]);
    assert!(apply(json!({"dustReference":"../flat.tif"})).is_err());
    let mut stroke = json!({"local":[{"type":"heal","geometry":{"points":[[0.38,0.5],[0.6,0.5]],"radius":0.075},"params":{"opacity":1}}]});
    let healed = apply(stroke.clone())?;
    assert_eq!(healed.pixels[(20, 20)], baseline);
    stroke["local"][0]["params"]["bypass"] = json!(true);
    assert_eq!(apply(stroke)?.pixels, photo);
    let film = json!({"grain":55,"grainSize":"Medium"});
    let a = apply(film.clone())?;
    assert_eq!(apply(film)?.pixels, a.pixels);
    assert_ne!(a.pixels, photo);
    assert_ne!(
        a.pixels,
        apply(json!({"grain":55,"grainSize":"Large"}))?.pixels
    );
    assert_eq!(std::fs::read(source)?, before);
    Ok(())
}

#[test]
fn texture_corrections_retain_luma_and_avoid_crossing_strong_edges() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("fabric.tif");
    let mut data = ImageBuffer::from_fn(40, 32, |x, y| {
        if x > 19 {
            Rgb([63000u16; 3])
        } else if (x + y) % 2 == 0 {
            Rgb([33000, 30000, 27000])
        } else {
            Rgb([27000, 30000, 33000])
        }
    });
    data.save(&path)?;
    let apply = |a| {
        render(
            root.path(),
            &path,
            &json!({"schema":2,"editor":"Z/2","adjust":a}),
            &Output::default(),
        )
    };
    let corrected = apply(json!({"moire":100}))?;
    assert_eq!(corrected.pixels[(10, 10)], Rgb([30000; 3]));
    let clean = apply(json!({"edgeNoise":100}))?;
    assert!(clean.pixels[(20, 10)][0] > 62500);
    data[(10, 10)] = Rgb([42000, 32000, 27000]);
    data.save(&path)?;
    let skin = apply(json!({"skin":100}))?;
    assert!(skin.pixels[(10, 10)][0] < 42000);
    assert_eq!(skin.pixels[(11, 10)], data[(11, 10)]);
    Ok(())
}

#[test]
fn projective_light_and_optical_controls_preserve_the_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let path = root.join("edge.tif");
    let mut frame = ImageBuffer::from_fn(65, 65, |x, y| {
        let c = if x == 0 && y == 0 {
            0
        } else if x < 32 {
            7000
        } else if x == 64 {
            65535
        } else {
            48000 + y as u16 * 110
        };
        Rgb([c; 3])
    });
    frame[(31, 31)] = Rgb([39000, 5500, 34000]);
    frame[(10, 10)] = Rgb([37000, 6100, 40000]);
    frame.save(&path)?;
    let bytes = std::fs::read(&path)?;
    let apply = |adjust| {
        render(
            root,
            &path,
            &json!({"schema":2,"editor":"CI","adjust":adjust}),
            &Output::default(),
        )
    };
    let original = apply(json!({}))?.pixels;
    let quick = apply(json!({"dynamicLight":75,"lightQuality":"HS"}))?.pixels;
    let local = apply(json!({"dynamicLight":75,"lightQuality":"HQ"}))?.pixels;
    assert!(quick[(20, 20)][0] > original[(20, 20)][0]);
    assert_ne!(quick[(31, 24)], local[(31, 24)]);
    assert_eq!(local[(0, 0)], original[(0, 0)]);
    assert_eq!(local[(64, 0)], original[(64, 0)]);
    let corrected = apply(json!({"purpleFringe":100}))?.pixels;
    assert!(corrected[(31, 31)][0] < original[(31, 31)][0]);
    assert_eq!(corrected[(21, 21)], original[(21, 21)]);
    let perspective = apply(json!({"perspectiveX":40,"perspectiveY":-60}))?.pixels;
    assert_eq!(perspective.dimensions(), original.dimensions());
    assert_ne!(perspective[(60, 10)], original[(60, 10)]);
    assert!(apply(json!({"lens":{"fisheye":50}})).is_err());
    let restored = apply(json!({"diffraction":50,"flare":50}))?.pixels;
    assert!(restored[(18, 18)][0] < original[(18, 18)][0]);
    assert_eq!(std::fs::read(&path)?, bytes);
    Ok(())
}

#[test]
fn paired_red_eye_proposals_are_non_destructive_and_keep_catchlights() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let path = root.join("portrait.tif");
    let mut frame = ImageBuffer::from_pixel(240, 160, Rgb([43000u16, 34000, 32000]));
    for (cx, cy) in [(81i32, 62i32), (147, 65), (41, 128)] {
        for y in cy - 10..=cy + 10 {
            for x in cx - 10..=cx + 10 {
                let distance = (x - cx).pow(2) + (y - cy).pow(2);
                if distance <= 100 {
                    frame[(x as u32, y as u32)] = Rgb(if distance <= 25 {
                        [54000, 4500, 6000]
                    } else {
                        [6000, 7000, 9000]
                    });
                }
            }
        }
    }
    frame[(81, 62)] = Rgb([65535; 3]);
    frame.save(&path)?;
    let mut catalog = nx_studio::catalog::Catalog::open(root)?;
    catalog.scan(|_| true)?;
    let proposed = catalog.detect_eyes("portrait.tif")?;
    assert_eq!(proposed.len(), 2);
    assert!(!root.join("portrait.nxs").exists());
    let edit = json!({"adjust":{"local":proposed}});
    catalog.edit(&["portrait.tif".to_string()], &edit, "edit")?;
    let doc = nx_core::sidecar_value(&std::fs::read(root.join("portrait.nxs"))?)?;
    let fixed = render(root, &path, &doc, &Output::default())?.pixels;
    assert_eq!(fixed[(81, 62)], frame[(81, 62)]);
    assert!(fixed[(82, 62)][0] < 12000);
    assert!(fixed[(147, 65)][0] < 12000);
    assert_eq!(fixed[(41, 128)], frame[(41, 128)]);
    assert!(catalog.detect_eyes("portrait.tif")?.is_empty());
    Ok(())
}

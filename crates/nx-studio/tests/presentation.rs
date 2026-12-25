use anyhow::Result;
use base64::{engine::general_purpose::STANDARD, Engine};
use nx_studio::{
    catalog::Catalog,
    presentation::{playable, Sheet, VideoExport},
};
use std::{fs, process::Command};

#[test]
fn contact_sheet_preview_and_pdf_use_the_same_layout() -> Result<()> {
    let root = tempfile::tempdir()?;
    let paths = [
        "red.jpg".to_owned(),
        "blue.jpg".to_owned(),
        "green.jpg".to_owned(),
    ];
    for (name, color) in paths.iter().zip([[220, 4, 4], [4, 4, 220], [4, 220, 4]]) {
        image::RgbImage::from_pixel(28, 40, image::Rgb(color)).save(root.path().join(name))?;
    }
    let mut library = Catalog::open(root.path())?;
    library.scan(|_| true)?;
    let mut layout = Sheet {
        rows: 1,
        columns: 2,
        dpi: 72,
        paper: "4x6".into(),
        landscape: true,
        margin: 4,
        ..Default::default()
    };
    let proof = layout.compose(&library, &paths, None, |_, _| true)?;
    assert_eq!(proof["pages"], 2);
    let data = STANDARD.decode(proof["src"].as_str().unwrap().split_once(',').unwrap().1)?;
    let image = image::load_from_memory(&data)?.into_rgb8();
    let (w, h) = image.dimensions();
    assert!(w > h);
    assert!(image[(w / 4, h / 2)][0] > 200 && image[(w * 3 / 4, h / 2)][2] > 200);
    assert!(image[(0, 0)].0.iter().all(|v| *v > 245));
    let target = root.path().join("sheet.pdf");
    assert!(layout
        .compose(&library, &paths, Some(&target), |_, _| false)
        .is_err());
    assert!(!target.exists());
    let result = layout.compose(&library, &paths, Some(&target), |_, _| true)?;
    assert_eq!(result["pages"], 2);
    let pdf = fs::read(&target)?;
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(pdf.windows(9).any(|s| s == b"/ICCBased"));
    assert!(layout
        .compose(&library, &paths, Some(&target), |_, _| true)
        .is_err());
    layout.margin = 90;
    assert!(layout.compose(&library, &paths, None, |_, _| true).is_err());
    Ok(())
}

#[test]
#[ignore = "requires FFmpeg on the PR runner"]
fn extract_frame_and_copy_clip_from_a_local_video() -> Result<()> {
    let root = tempfile::tempdir()?;
    let input = root.path().join("summer #1.mp4");
    let tool = std::env::var("NX_FFMPEG")?;
    assert!(Command::new(&tool)
        .args([
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=160x90:r=12",
            "-t",
            "2",
            "-vf",
            "select='not(eq(n,2)+eq(n,3))'",
            "-fps_mode",
            "vfr",
            "-c:v",
            "mpeg4"
        ])
        .arg(&input)
        .status()?
        .success());
    let before = fs::read(&input)?;
    let mut library = Catalog::open(root.path())?;
    library.scan(|_| true)?;
    let source = "summer #1.mp4";
    assert!(playable(&library, source)?.ends_with("summer%20%231.mp4"));
    let probe = std::path::Path::new(&tool).with_file_name("ffprobe");
    let times = nx_studio::frame_times::FrameTimes::build(&library, source, &probe, || true)?;
    assert_eq!(times.count(), 22);
    let second = times.position(&library, source, 0., 1)?;
    let third = times.position(&library, source, second.1, 1)?;
    assert_eq!(third.0, 2);
    assert!((third.1 - 4. / 12.).abs() < 0.000001);
    assert_eq!(times.position(&library, source, third.1, -1)?, second);
    assert_eq!(times.position(&library, source, 99., 1)?.0, 21);
    let reference = root.path().join("third.png");
    assert!(Command::new(&tool)
        .args(["-loglevel", "error", "-i"])
        .arg(&input)
        .args(["-vf", "select='eq(n,2)'", "-frames:v", "1", "-update", "1"])
        .arg(&reference)
        .status()?
        .success());
    let mut export = VideoExport {
        program: tool.into(),
        start: third.1 - 0.000001,
        end: 1.25,
        frame: true,
    };
    let png = root.path().join("still.png");
    export.run(&library, source, &png, || true)?;
    assert_eq!(image::image_dimensions(&png)?, (160, 90));
    assert_eq!(
        image::open(&png)?.into_rgb8(),
        image::open(reference)?.into_rgb8()
    );
    export.frame = false;
    let clip = root.path().join("clip.mp4");
    export.run(&library, source, &clip, || true)?;
    assert!(fs::metadata(clip)?.len() > 0);
    assert_eq!(fs::read(&input)?, before);
    fs::write(&input, b"replaced")?;
    assert!(times.position(&library, source, third.1, 0).is_err());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn external_tools_require_review_and_treat_names_as_single_arguments() -> Result<()> {
    use nx_studio::external::Tool;
    let root = tempfile::tempdir()?;
    let name = "image & one $x (1).png".to_owned();
    let paths = vec![name.clone()];
    image::RgbImage::new(8, 8).save(root.path().join(&name))?;
    let mut catalog = Catalog::open(root.path())?;
    catalog.scan(|_| true)?;
    let mut tool = Tool {
        program: "/usr/bin/true".into(),
        mode: "Original files".into(),
        ..Default::default()
    };
    let review = tool.inspect(&catalog, &paths)?;
    assert_eq!(
        review["arguments"],
        serde_json::json!([root.path().join(&name)])
    );
    assert!(tool.launch(&catalog, &paths, &review).is_err());
    tool.digest = review["digest"].as_str().unwrap().to_owned();
    tool.launch(&catalog, &paths, &review)?;
    tool.mode = "TIFF copy".into();
    tool.copy = root.path().join("converted.tif");
    assert!(tool.launch(&catalog, &paths, &review).is_err());
    assert!(!tool.copy.exists());
    tool.launch(&catalog, &paths, &tool.inspect(&catalog, &paths)?)?;
    assert_eq!(image::image_dimensions(&tool.copy)?, (8, 8));
    assert!(tool.inspect(&catalog, &paths).is_err());
    tool.mode = "Launch only".into();
    for invalid in ["relative".into(), root.path().join(&name)] {
        tool.program = invalid;
        assert!(tool.inspect(&catalog, &paths).is_err());
    }
    Ok(())
}

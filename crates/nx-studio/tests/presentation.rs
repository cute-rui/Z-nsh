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
    let mut export = VideoExport {
        program: tool.into(),
        start: 0.25,
        end: 1.25,
        frame: true,
    };
    let png = root.path().join("still.png");
    export.run(&library, source, &png, || true)?;
    assert_eq!(image::image_dimensions(png)?, (160, 90));
    export.frame = false;
    let clip = root.path().join("clip.mp4");
    export.run(&library, source, &clip, || true)?;
    assert!(fs::metadata(clip)?.len() > 0);
    assert_eq!(fs::read(input)?, before);
    Ok(())
}

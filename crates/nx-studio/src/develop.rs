//! Invoke only the companion helper installed beside our executable.
//! Never search the library or PATH for programs.
use anyhow::{ensure, Context, Result};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn binary() -> Result<PathBuf> {
    let host = std::env::current_exe()?;
    let program = host.with_file_name(format!("nxraw{}", std::env::consts::EXE_SUFFIX));
    ensure!(
        program.is_file() && !program.is_symlink(),
        "RAW development requires the nxraw desktop component"
    );
    Ok(program)
}
pub fn available() -> bool {
    has_system_decoder() || binary().is_ok()
}
pub struct Developed {
    _temp: tempfile::TempDir,
    pub image: PathBuf,
}

pub fn decode(path: &Path) -> Result<Developed> {
    let binary = binary()?;
    let temp = tempfile::tempdir()?;
    let image = temp.path().join("rgb16.tif");
    let mut cmd = Command::new(binary);
    cmd.arg(path.canonicalize()?)
        .arg(&image)
        .current_dir(temp.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut job = cmd.spawn().context("Cannot start the RAW decoder")?;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(status) = job.try_wait()? {
            ensure!(
                status.success() && image.is_file(),
                "RAW image is damaged or unsupported by the decoder"
            );
            break;
        }
        if Instant::now() >= deadline {
            let _ = job.kill();
            let _ = job.wait();
            anyhow::bail!("RAW development timed out");
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(Developed { _temp: temp, image })
}

type StillDecoder = fn(&Path, u32) -> Result<(PathBuf, (u32, u32))>;

pub(crate) struct Converted {
    pub path: tempfile::TempPath,
    pub original: Option<(u32, u32)>,
}

pub(crate) fn has_system_decoder() -> bool {
    STILL.get().is_some()
}
static STILL: std::sync::OnceLock<StillDecoder> = std::sync::OnceLock::new();

/// The application registers its own decoder at startup. Its return value is
/// a disposable, orientation-corrected sRGB PNG and the oriented source dimensions.
pub fn register_still_decoder(decode: StillDecoder) {
    let _ = STILL.set(decode);
}

pub(crate) fn system_image(path: &Path, edge: u32) -> Result<Option<Converted>> {
    let format = crate::catalog::format(path);
    let heif = format == Some("HEIF");
    let large = cfg!(target_os = "android")
        && edge > 0
        && matches!(format, Some("JPEG" | "PNG" | "WebP" | "BMP"))
        && image::image_dimensions(path)
            .is_ok_and(|(w, h)| u64::from(w) * u64::from(h) > 8_000_000);
    let system_raw = format == Some("RAW") && has_system_decoder();
    if !heif && !large && !system_raw {
        return Ok(None);
    }
    if heif && STILL.get().is_none() {
        return Ok(Some(Converted {
            path: crate::heif::decode(path, edge)?,
            original: None,
        }));
    }
    let decode = STILL
        .get()
        .context("System image decoder unavailable. Try a JPEG copy.")?;
    let (file, original) = decode(path, edge)?;
    ensure!(
        file != path
            && file.is_absolute()
            && !file.is_symlink()
            && file.is_file()
            && file
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("znsh-decoded-") && s.ends_with(".png")),
        "Unexpected image decoder output"
    );
    Ok(Some(Converted {
        path: tempfile::TempPath::try_from_path(file)?,
        original: Some(original),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_preview_preserves_the_source_and_cleans_up_the_intermediate() -> Result<()> {
        register_still_decoder(|path, edge| {
            ensure!(edge == 256, "Expected a bounded preview");
            let output = path.with_file_name("znsh-decoded-test.png");
            image::RgbImage::from_pixel(32, 12, image::Rgb([52, 77, 100])).save(&output)?;
            Ok((output, (16000, 6000)))
        });
        let root = tempfile::tempdir()?;
        let src = root.path().join("test.heic");
        std::fs::write(&src, b"opaque system image")?;
        let frame = crate::imaging::render(
            root.path(),
            &src,
            &serde_json::json!({"schema":2,"editor":"test","orientation":"Rotate90"}),
            &crate::imaging::Output {
                size: "long".into(),
                length: 256,
                ..Default::default()
            },
        )?;
        assert_eq!(frame.pixels.dimensions(), (12, 32));
        let cropped = crate::imaging::render(
            root.path(),
            &src,
            &serde_json::json!({"schema":2,"editor":"test","crop":"8000,1500,8000,3000,0"}),
            &crate::imaging::Output {
                size: "long".into(),
                length: 256,
                ..Default::default()
            },
        )?;
        assert_eq!(cropped.pixels.dimensions(), (16, 6));
        assert!(!src.with_file_name("znsh-decoded-test.png").exists());
        assert_eq!(std::fs::read(src)?, b"opaque system image");

        // The mobile upload path keeps the original. JPEG conversion uses
        // only the pixels from the registered platform decoder.
        let dng = root.path().join("chart.dng");
        std::fs::write(&dng, b"system raw")?;
        let settings = crate::imaging::Output {
            size: "long".into(),
            length: 256,
            quality: 3,
            ..Default::default()
        };
        let bytes = crate::imaging::render(
            root.path(),
            &dng,
            &crate::catalog::empty_document(),
            &settings,
        )?
        .encode(&settings)?;
        let jpeg = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)?;
        assert_eq!((jpeg.width(), jpeg.height()), (32, 12));
        assert_eq!(std::fs::read(dng)?, b"system raw");
        Ok(())
    }
}

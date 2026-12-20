//! A private one-shot plug-in protocol. The host passes rendered pixels on
//! stdin, consumes stdout only on success and never loads third-party code.
use crate::{bounded, catalog::Catalog, external::executable, hash, imaging, relative};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufReader, Read, Seek},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    name: String,
    version: String,
    executable: String,
    sha256: String,
    format: String,
}

struct Installed {
    program: PathBuf,
    manifest: Manifest,
    fingerprint: String,
}

fn inspect(root: &Path, path: &Path) -> Result<Installed> {
    ensure!(
        path.is_absolute() && path.is_file() && !path.is_symlink(),
        "Choose a local plug-in manifest"
    );
    let path = path.canonicalize()?;
    ensure!(
        !path.starts_with(root),
        "Install the plug-in outside the library"
    );
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    ensure!(
        matches!(ext, "nxsvc" | "nxout"),
        "Choose an .nxsvc or .nxout manifest"
    );
    let data = bounded(&path, 16384)?;
    let manifest: Manifest = serde_json::from_slice(&data).context("Invalid plug-in manifest")?;
    let text = |s: &str| !s.trim().is_empty() && s.len() <= 80 && !s.chars().any(char::is_control);
    ensure!(
        manifest.schema == 1
            && text(&manifest.name)
            && text(&manifest.version)
            && match ext {
                "nxsvc" => manifest.format == "receipt",
                _ => matches!(manifest.format.as_str(), "png" | "jpg" | "tif"),
            },
        "Unsupported plug-in version or format"
    );
    let binary = &manifest.executable;
    ensure!(
        text(binary)
            && !binary.starts_with('.')
            && binary
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v)),
        "Invalid plug-in filename"
    );
    let folder = path.parent().context("Missing plug-in directory")?;
    let local = folder.join(binary);
    ensure!(!local.is_symlink(), "Unexpected plug-in link");
    let program = executable(root, &local)?;
    ensure!(
        program.parent() == Some(folder) && hash(&program)? == manifest.sha256,
        "Plug-in fingerprint mismatch"
    );
    Ok(Installed {
        program,
        manifest,
        fingerprint: format!("{:x}", Sha256::digest(data)),
    })
}

fn destination(path: &Path, format: &str) -> Result<()> {
    if format == "receipt" {
        ensure!(path.as_os_str().is_empty(), "A service returns a receipt");
        return Ok(());
    }
    ensure!(
        path.is_absolute()
            && path.parent().is_some_and(Path::is_dir)
            && !path.try_exists()?
            && !path.is_symlink()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case(format)),
        "Choose a new file matching the plug-in format"
    );
    Ok(())
}

pub(crate) struct Review {
    input: File,
    manifest: PathBuf,
    root: PathBuf,
    output: PathBuf,
    pub summary: Value,
}

impl Review {
    pub fn render(
        library: &Catalog,
        paths: &[String],
        manifest: &Path,
        output: &Path,
    ) -> Result<Self> {
        ensure!(paths.len() == 1, "Choose one image to convert");
        let plugin = inspect(&library.root, manifest)?;
        let m = plugin.manifest;
        destination(output, &m.format)?;
        let source = &paths[0];
        let (_, doc) = library.asset(source)?;
        let mut input = tempfile::tempfile()?;
        let frame = imaging::render(
            &library.root,
            &relative(&library.root, source)?,
            &doc,
            &imaging::Output {
                format: "tiff16".into(),
                space: "sRGB".into(),
                keep_exif: false,
                keep_xmp: false,
                ..Default::default()
            },
        )?;
        let (width, height) = frame.pixels.dimensions();
        frame.write_stack(&mut input)?;
        drop(frame);
        input.rewind()?;
        let mut digest = Sha256::new();
        let size = std::io::copy(&mut input, &mut digest)?;
        input.rewind()?;
        let mut summary = json!({"source":source,"width":width,"height":height,"bytes":size,
            "name":m.name,"version":m.version,"format":m.format,"program":plugin.program,"manifest":manifest,
            "fingerprint":plugin.fingerprint,"digest":m.sha256,"image":format!("{:x}",digest.finalize()),"output":output});
        summary["token"] = json!(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&summary)?)
        ));
        Ok(Self {
            root: library.root.clone(),
            manifest: manifest.into(),
            output: output.into(),
            input,
            summary,
        })
    }

    pub fn run(
        self,
        library: &Catalog,
        token: &str,
        mut active: impl FnMut() -> bool,
    ) -> Result<Value> {
        ensure!(
            self.root == library.root && self.summary["token"] == token,
            "Review the plug-in again"
        );
        let plugin = inspect(&library.root, &self.manifest)?;
        let format = &plugin.manifest.format;
        ensure!(
            self.summary["fingerprint"] == plugin.fingerprint
                && self.summary["program"] == json!(plugin.program),
            "Review the plug-in again"
        );
        destination(&self.output, format)?;
        let service = format == "receipt";
        let cap = if service { 4096 } else { 768 << 20 };
        let mut result = tempfile::tempfile()?;
        let mut process = Command::new(&plugin.program);
        process
            .current_dir(
                plugin
                    .program
                    .parent()
                    .context("Missing program directory")?,
            )
            .env_clear()
            .arg(if service {
                "--znsh-service-v1"
            } else {
                "--znsh-output-v1"
            })
            .stdin(self.input)
            .stdout(result.try_clone()?)
            .stderr(Stdio::null());
        #[cfg(windows)]
        if let Some(system) = std::env::var_os("SystemRoot") {
            process.env("SystemRoot", system);
        }
        ensure!(active(), "Cancelled");
        let mut child = process.spawn().context("Could not launch plug-in")?;
        let deadline = Instant::now() + Duration::from_secs(600);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None)
                    if active()
                        && Instant::now() < deadline
                        && result.metadata().is_ok_and(|v| v.len() <= cap) =>
                {
                    std::thread::sleep(Duration::from_millis(40))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    anyhow::bail!("Plug-in stopped or exceeded its limits")
                }
            }
        };
        ensure!(status.success(), "Plug-in failed. No output was installed.");
        ensure!(
            active() && (1..=cap).contains(&result.metadata()?.len()),
            "Invalid plug-in response"
        );
        result.rewind()?;
        if service {
            let receipt: Receipt = serde_json::from_reader(result.take(cap))?;
            ensure!(
                receipt.schema == 1
                    && receipt.image == self.summary["image"]
                    && receipt.message.len() <= 512
                    && !receipt.message.chars().any(char::is_control),
                "Invalid service receipt"
            );
            return Ok(json!({"receipt":receipt.message}));
        }
        let parent = self.output.parent().context("Choose an output directory")?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        let size = std::io::copy(&mut result.take(cap + 1), &mut temp)?;
        ensure!(size <= cap, "Plug-in output too large");
        temp.as_file_mut().sync_all()?;
        temp.as_file_mut().rewind()?;
        let mut reader =
            image::ImageReader::new(BufReader::new(temp.as_file())).with_guessed_format()?;
        let expected = match format.as_str() {
            "jpg" => image::ImageFormat::Jpeg,
            "tif" => image::ImageFormat::Tiff,
            _ => image::ImageFormat::Png,
        };
        ensure!(
            reader.format() == Some(expected),
            "Unexpected plug-in image format"
        );
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(768 << 20);
        limits.max_image_width = Some(100000);
        limits.max_image_height = Some(100000);
        reader.limits(limits);
        let image = reader.decode().context("Damaged plug-in image")?;
        ensure!(
            active() && u64::from(image.width()) * u64::from(image.height()) <= 100_000_000,
            "Invalid plug-in image size"
        );
        drop(image);
        temp.persist_noclobber(&self.output)?;
        Ok(json!({"saved":self.output}))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: u32,
    image: String,
    message: String,
}

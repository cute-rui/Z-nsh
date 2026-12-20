//! Desktop program paths are explicitly entered by the user. They are never
//! sourced from library metadata, portable preferences or file associations.
use crate::{catalog::Catalog, hash, imaging, relative};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(crate) fn executable(root: &Path, input: &Path) -> Result<PathBuf> {
    ensure!(
        !cfg!(target_os = "android"),
        "External programs require a desktop"
    );
    ensure!(
        input.is_absolute() && input.is_file(),
        "Choose an installed program by absolute path"
    );
    let path = input.canonicalize()?;
    ensure!(
        !path.starts_with(root),
        "Do not run a program from the photo library"
    );
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        ensure!(
            matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
            "Choose a local Windows executable"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            path.metadata()?.permissions().mode() & 0o111 != 0,
            "Program is not executable"
        );
    }
    let mut header = [0u8; 4];
    fs::File::open(&path)?.read_exact(&mut header)?;
    let valid = if cfg!(windows) {
        header.starts_with(b"MZ")
    } else if cfg!(target_os = "macos") {
        matches!(
            u32::from_be_bytes(header),
            0xcafebabe | 0xcafebabf | 0xcffaedfe | 0xfeedfacf
        )
    } else {
        header == *b"\x7fELF"
    };
    ensure!(valid, "Select a native program. Scripts are unsupported.");
    Ok(path)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tool {
    pub program: PathBuf,
    pub mode: String,
    pub copy: PathBuf,
    pub digest: String,
}

impl Tool {
    fn arguments(&self, catalog: &Catalog, paths: &[String]) -> Result<Vec<PathBuf>> {
        match self.mode.as_str() {
            "Launch only" => Ok(vec![]),
            "Library folder" => Ok(vec![catalog.root.clone()]),
            "TIFF copy" => {
                ensure!(paths.len() == 1, "Choose one image to convert");
                catalog.asset(&paths[0])?;
                ensure!(
                    self.copy.is_absolute()
                        && !self.copy.try_exists()?
                        && !self.copy.is_symlink()
                        && self.copy.extension().is_some_and(
                            |s| s.eq_ignore_ascii_case("tif") || s.eq_ignore_ascii_case("tiff")
                        ),
                    "Choose a new TIFF path"
                );
                Ok(vec![self.copy.clone()])
            }
            "Original files" => {
                ensure!(
                    !paths.is_empty() && paths.len() <= 48,
                    "Select one to 48 files"
                );
                paths
                    .iter()
                    .map(|file| {
                        catalog.asset(file)?;
                        let path = relative(&catalog.root, file)?;
                        ensure!(path.is_file(), "An original is missing");
                        Ok(path)
                    })
                    .collect()
            }
            _ => anyhow::bail!("Choose an argument mode"),
        }
    }
    pub fn inspect(&self, catalog: &Catalog, paths: &[String]) -> Result<Value> {
        let program = executable(&catalog.root, &self.program)?;
        let args = self.arguments(catalog, paths)?;
        let digest = hash(&program)?;
        Ok(json!({"program":program,"arguments":args,"digest":digest}))
    }
    pub fn launch(&self, catalog: &Catalog, paths: &[String], reviewed: &Value) -> Result<()> {
        let current = self.inspect(catalog, paths)?;
        ensure!(
            current == *reviewed && current["digest"] == self.digest,
            "Program or selection changed. Review again."
        );
        let program = executable(&catalog.root, &self.program)?;
        let args = self.arguments(catalog, paths)?;
        if self.mode == "TIFF copy" {
            let (_, document) = catalog.asset(&paths[0])?;
            imaging::export(
                &catalog.root,
                &relative(&catalog.root, &paths[0])?,
                &document,
                &imaging::Output {
                    format: "tiff16".into(),
                    ..Default::default()
                },
                &self.copy,
            )?;
        }
        let mut child = Command::new(&program)
            .current_dir(program.parent().context("Invalid program folder")?)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Cannot start the chosen program")?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

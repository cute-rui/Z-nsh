//! Desktop program paths always require explicit selection and review. They are never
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

/// Search only known install roots. A name match is a suggestion for manual
/// review, never an authority to start the executable.
pub(crate) fn installed(root: &Path, role: &str) -> Result<Vec<PathBuf>> {
    let mut bases = vec![];
    if cfg!(windows) {
        for variable in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(variable) {
                let base = PathBuf::from(dir);
                if base.is_absolute() && !base.to_string_lossy().starts_with("\\\\") {
                    for name in [
                        "Nikon",
                        "Nikon Corporation",
                        "Epson Print Layout",
                        "Canon",
                        "darktable",
                        "GIMP 3",
                        "GIMP 2",
                        "RawTherapee",
                        "VideoLAN",
                    ] {
                        bases.push(base.join(name));
                    }
                }
            }
        }
    } else if cfg!(target_os = "macos") {
        for name in [
            "Nikon Software",
            "Nikon",
            "NX Tether.app",
            "NX Studio.app",
            "Nikon Transfer 2.app",
            "Wireless Transmitter Utility.app",
            "Picture Control Utility 2.app",
            "darktable.app",
            "GIMP.app",
            "RawTherapee.app",
            "VLC.app",
            "Epson Print Layout.app",
            "Professional Print Layout.app",
        ] {
            bases.push(Path::new("/Applications").join(name));
        }
    } else if cfg!(target_os = "linux") {
        for bin in ["/usr/bin", "/usr/local/bin"] {
            for name in [
                "darktable",
                "gimp",
                "gimp-3.0",
                "rawtherapee",
                "kdenlive",
                "shotcut",
                "vlc",
            ] {
                bases.push(Path::new(bin).join(name));
            }
        }
    }
    suggest(root, role, bases)
}
fn suggest(root: &Path, role: &str, bases: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    let accepted: &[&str] = match role {
        "Transfer" => &[
            "nikontransfer2",
            "nktransfer2",
            "nikonnktransfer2",
            "nkttransfer2",
        ],
        "Tethering" => &["nxtether", "cameracontrolpro2", "nikoncameracontrolpro2"],
        "Camera setup" => &[
            "wirelesstransmitterutility",
            "wt4setuputility",
            "nikonwirelesstransmitterutility",
        ],
        "Picture Control" => &["picturecontrolutility2", "nxstudio", "nikonnxstudio"],
        "Photo editor" => &[
            "nxstudio",
            "nikonnxstudio",
            "darktable",
            "gimp",
            "gimp30",
            "rawtherapee",
        ],
        "Video editor" => &["kdenlive", "shotcut", "vlc", "nxstudio", "nikonnxstudio"],
        "Print tool" => &[
            "nxstudio",
            "nikonnxstudio",
            "epsonprintlayout",
            "professionalprintlayout",
        ],
        _ => anyhow::bail!("Choose a program category"),
    };
    let mut remaining = 12_000_usize;
    let mut found = std::collections::BTreeSet::new();
    for base in bases.into_iter().collect::<std::collections::BTreeSet<_>>() {
        if base.is_symlink() {
            continue;
        }
        let Ok(canonical) = base.canonicalize() else {
            continue;
        };
        if canonical.starts_with(root) {
            continue;
        }
        let mut folders = vec![(canonical.clone(), 0)];
        while let Some((item, depth)) = folders.pop() {
            if item.is_symlink() || item.starts_with(root) {
                continue;
            }
            if item.is_dir() {
                if depth >= 6 || remaining == 0 {
                    continue;
                }
                if let Ok(children) = fs::read_dir(&item) {
                    for child in children.take(remaining).flatten() {
                        remaining -= 1;
                        folders.push((child.path(), depth + 1));
                    }
                }
                continue;
            }
            let Some(name) = item.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let name = name.to_ascii_lowercase();
            let short = name
                .strip_suffix(".exe")
                .unwrap_or(&name)
                .replace([' ', '.', '-', '_'], "");
            if accepted.contains(&short.as_str()) {
                if let Ok(program) = executable(root, &item) {
                    if program.starts_with(&canonical) {
                        found.insert(program);
                    }
                }
            }
            if found.len() >= 24 {
                break;
            }
        }
    }
    Ok(found.into_iter().collect())
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn search_is_role_specific_and_does_not_follow_program_links() -> Result<()> {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let temp = tempfile::tempdir()?;
    let library = temp.path().join("photos");
    let applications = temp.path().join("applications");
    fs::create_dir(&library)?;
    fs::create_dir(&applications)?;
    let native = applications.join("NX Tether");
    fs::write(&native, b"\x7fELF")?;
    fs::set_permissions(&native, fs::Permissions::from_mode(0o700))?;
    let script = applications.join("Nikon Transfer 2");
    fs::write(&script, b"#!/bin/sh")?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
    symlink(&native, applications.join("Wireless Transmitter Utility"))?;
    let bases = vec![library.clone(), applications.clone()];
    assert_eq!(suggest(&library, "Tethering", bases.clone())?, [native]);
    for role in ["Camera setup", "Transfer", "Print tool"] {
        assert!(suggest(&library, role, bases.clone())?.is_empty());
    }
    assert!(suggest(&applications, "Tethering", bases)?.is_empty());
    Ok(())
}

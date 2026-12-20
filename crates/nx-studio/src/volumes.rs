//! Discover only mounted sources. Browsing entries never reads their media.
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[cfg(any(not(windows), test))]
use std::fs;

fn source(path: &Path) -> Option<PathBuf> {
    if path.is_symlink() || !path.is_dir() {
        return None;
    }
    for name in ["DCIM", "dcim"] {
        let dir = path.join(name);
        if dir.is_dir() && !dir.is_symlink() {
            return Some(dir);
        }
    }
    Some(path.to_owned())
}

#[cfg(not(windows))]
fn candidates() -> Vec<PathBuf> {
    let mut bases = vec![PathBuf::from("/Volumes")];
    if cfg!(target_os = "linux") {
        bases = vec![PathBuf::from("/mnt")];
        for prefix in ["/media", "/run/media"] {
            if let Ok(user) = std::env::var("USER") {
                if !user.is_empty() && !user.contains('/') && !user.starts_with('.') {
                    bases.push(Path::new(prefix).join(user));
                }
            }
        }
    }
    bases
        .into_iter()
        .filter(|dir| !dir.is_symlink())
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .collect()
}
#[cfg(windows)]
fn candidates() -> Vec<PathBuf> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLogicalDrives() -> u32;
    }
    // No pointers or shared state. Only probe roots reported by the OS.
    let mask = unsafe { GetLogicalDrives() };
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    (b'A'..=b'Z')
        .filter(|letter| mask & (1u32 << (*letter - b'A')) != 0)
        .map(|letter| format!("{}:", letter as char))
        .filter(|drive| !drive.eq_ignore_ascii_case(&system))
        .map(|drive| PathBuf::from(format!("{drive}\\")))
        .collect()
}
pub(crate) fn mounted(library: &Path) -> BTreeSet<PathBuf> {
    candidates()
        .into_iter()
        .filter_map(|p| source(&p))
        .filter(|p| {
            p.canonicalize()
                .is_ok_and(|d| !d.starts_with(library) && !library.starts_with(d))
        })
        .collect()
}

#[cfg(test)]
#[test]
fn prefer_camera_media_and_notice_detach() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().to_owned();
    assert_eq!(source(&path).as_ref(), Some(&path));
    fs::create_dir(path.join("DCIM"))?;
    assert_eq!(source(&path), Some(path.join("DCIM")));
    drop(dir);
    assert_eq!(source(&path), None);
    Ok(())
}

use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

/// A system launch can address one existing local folder or a single
/// page of files within one folder. It cannot submit arbitrary commands.
pub(crate) fn locate(args: &[String]) -> Result<Value> {
    ensure!(
        (1..=48).contains(&args.len()),
        "Choose 1 to 48 items in one folder"
    );
    let mut root = None;
    let mut names = BTreeSet::new();
    for input in args {
        let path = Path::new(input);
        ensure!(
            path.is_absolute()
                && !input.starts_with("\\\\")
                && !input.starts_with("//")
                && !path
                    .components()
                    .any(|v| matches!(v, std::path::Component::ParentDir)),
            "Choose local absolute paths"
        );
        ensure!(!path.is_symlink(), "Links are not supported");
        let path = path.canonicalize()?;
        #[cfg(windows)]
        ensure!(
            matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::VerbatimDisk(_)|std::path::Prefix::Disk(_))),
            "Choose a local drive"
        );
        if path.is_dir() {
            ensure!(args.len() == 1, "Open one folder at a time");
            return Ok(json!({"folder":path,"names":[]}));
        }
        ensure!(
            path.is_file() && crate::catalog::format(&path).is_some(),
            "Unsupported media"
        );
        let parent = path.parent().context("Missing parent")?.to_owned();
        ensure!(
            root.as_ref().is_none_or(|p| p == &parent),
            "Select media in one folder"
        );
        root = Some(parent.clone());
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid filename")?;
        crate::relative(&parent, name)?;
        names.insert(name.to_string());
    }
    Ok(json!({"folder":root,"names":names}))
}

pub(crate) fn browse(path: &Path, offset: usize) -> Result<Value> {
    let dir = if path.as_os_str().is_empty() {
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)
            .context("Enter an absolute folder path")?
    } else {
        path.to_owned()
    };
    ensure!(
        dir.is_absolute() && dir.is_dir(),
        "Choose an existing folder"
    );
    let dir = dir.canonicalize()?;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        entries.push(name);
        ensure!(entries.len() <= 100_000, "Enter a more specific folder");
    }
    entries.sort_by_cached_key(|n| n.to_lowercase());
    let total = entries.len();
    let page = entries
        .into_iter()
        .skip(offset)
        .take(60)
        .map(|name| json!({"path":dir.join(&name),"name":name}))
        .collect::<Vec<_>>();
    Ok(json!({"path":dir,"parent":dir.parent(),"items":page,"total":total,"offset":offset}))
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    #[test]
    fn locating_is_read_only_and_scoped_to_a_single_parent() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path();
        let child = base.join("Child");
        fs::create_dir(&child)?;
        let mut files = vec![];
        for name in ["a 1.jpg", "b.NEF", "Child/c.tif", "bad.exe"] {
            let path = base.join(name);
            fs::write(&path, b"fixture")?;
            files.push(path.to_string_lossy().to_string());
        }
        assert_eq!(locate(&files[..2])?["names"], json!(["a 1.jpg", "b.NEF"]));
        assert!(locate(&files[..3]).is_err());
        assert!(locate(&files[3..]).is_err());
        assert!(locate(&["../escape.jpg".into()]).is_err());
        assert_eq!(browse(base, 0)?["items"][0]["name"], "Child");
        assert!(!base.join(".znsh").exists());
        Ok(())
    }
}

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

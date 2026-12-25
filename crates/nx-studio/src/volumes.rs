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

/// Only release the volume the user explicitly selected for this import.
/// Never escalate privileges, force a dismount or detach other partitions.
pub(crate) struct Card {
    root: PathBuf,
    medium: u64,
}

fn complete(report: &Value) -> bool {
    report["failed"] == 0
        && report["cancelled"] == false
        && report["total"]
            .as_u64()
            .is_some_and(|n| n > 0 && report["imported"] == n)
}

#[cfg(unix)]
fn device(dir: &Path) -> Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(std::fs::metadata(dir)?.dev())
}
#[cfg(windows)]
fn device(dir: &Path) -> Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetVolumeInformationW(
            path: *const u16,
            name: *mut u16,
            len: u32,
            serial: *mut u32,
            max_component: *mut u32,
            flags: *mut u32,
            fs: *mut u16,
            fs_len: u32,
        ) -> i32;
        fn GetDriveTypeW(path: *const u16) -> u32;
    }
    let name = dir.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let mut serial = 0;
    // SAFETY: names are NUL terminated, output is a live DWORD and all unused
    // optional buffers have zero lengths and null pointers.
    let ok = unsafe {
        use std::ptr::null_mut;
        GetDriveTypeW(name.as_ptr()) == 2
            && GetVolumeInformationW(
                name.as_ptr(),
                null_mut(),
                0,
                &mut serial,
                null_mut(),
                null_mut(),
                null_mut(),
                0,
            ) != 0
    };
    ensure!(ok, "Select a removable camera drive");
    Ok(u64::from(serial))
}
impl Card {
    pub fn for_import(
        catalog: &crate::catalog::Catalog,
        plan: &crate::jobs::Import,
    ) -> Result<Self> {
        ensure!(
            cfg!(any(target_os = "linux", target_os = "macos", windows)),
            "Unmount is unavailable on this device"
        );
        let root = candidates()
            .into_iter()
            .find(|p| source(p).as_deref() == Some(plan.source.as_path()))
            .context("Choose the mounted card from the volume list")?;
        let medium = device(&root)?;
        #[cfg(unix)]
        ensure!(
            root.parent().map(device).transpose()? != Some(medium),
            "Choose a mounted card, not an ordinary folder"
        );
        let canonical = root.canonicalize()?;
        for folder in [
            Some(&catalog.root),
            Some(&catalog.cache),
            plan.backup.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            let path = folder
                .canonicalize()
                .context("Choose an existing backup and preview folder before unmounting")?;
            ensure!(
                !path.starts_with(&canonical),
                "Cannot unmount the library, cache or backup"
            );
            #[cfg(unix)]
            ensure!(
                device(&path)? != medium,
                "The import destination must use another volume"
            );
        }
        Ok(Self { root, medium })
    }
    pub fn finish(&self, report: &Value) -> Result<()> {
        ensure!(
            complete(report),
            "Card kept mounted because some files were skipped, cancelled or failed"
        );
        ensure!(
            device(&self.root)? == self.medium && !self.root.is_symlink(),
            "Card disconnected or changed"
        );
        self.release()
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn release(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        let (program, args) = ("/usr/bin/gio", &["mount", "--unmount"][..]);
        #[cfg(target_os = "macos")]
        let (program, args) = ("/usr/sbin/diskutil", &["unmount"][..]);
        let status = std::process::Command::new(program)
            .args(args)
            .arg(&self.root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .context("System unmount tool unavailable")?;
        ensure!(
            status.success() && device(&self.root).ok() != Some(self.medium),
            "Card still mounted. Close open files and unmount in the system."
        );
        Ok(())
    }
    #[cfg(windows)]
    fn release(&self) -> Result<()> {
        let drive = self.root.to_str().context("Choose a drive letter")?;
        ensure!(
            drive.len() == 3 && drive.as_bytes()[0].is_ascii_alphabetic() && drive.ends_with(":\\"),
            "Expected a removable drive"
        );
        let windows = std::env::var_os("SystemRoot").context("Windows folder unavailable")?;
        let program =
            PathBuf::from(windows).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        ensure!(program.is_absolute(), "Windows PowerShell unavailable");
        let status=std::process::Command::new(program).args(["-NonInteractive","-NoProfile","-Command",
            "$ErrorActionPreference='Stop'; $item=(New-Object -ComObject Shell.Application).NameSpace(17).ParseName($env:ZNSH_CARD); $item.InvokeVerb('Eject')"])
            .env("ZNSH_CARD",&drive[..2]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status()?;
        ensure!(status.success(), "Use Windows to eject this card");
        for _ in 0..30 {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if !self.root.is_dir() {
                return Ok(());
            }
        }
        anyhow::bail!("Card still mounted. Use Windows to eject it.")
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    fn release(&self) -> Result<()> {
        anyhow::bail!("Use the system to unmount this volume")
    }
}

#[test]
fn partial_or_skipped_imports_never_release_media() {
    let mut report = json!({"total":2,"imported":2,"failed":0,"cancelled":false});
    assert!(complete(&report));
    report["cancelled"] = json!(true);
    assert!(!complete(&report));
    report["cancelled"] = json!(false);
    report["imported"] = json!(1);
    assert!(!complete(&report));
    report["failed"] = json!(1);
    assert!(!complete(&report));
    assert!(!complete(
        &json!({"total":0,"imported":0,"failed":0,"cancelled":false})
    ));
}

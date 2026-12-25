//! Device-local recovery shared by catalog operations and late cloud deletions.
//! The original stays outside the synced tree until the user restores it.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

#[derive(Serialize, Deserialize)]
pub struct Receipt {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    pub removed: u64,
    #[serde(default)]
    pub cloud_cleanup: bool,
}

pub struct Staged(tempfile::TempDir);

impl Receipt {
    /// Commit the receipt before the caller rechecks and moves the source.
    /// The caller is responsible for resolving safe paths within its library.
    pub fn stage(&self, bin: &Path) -> io::Result<Staged> {
        if bin.is_symlink() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        fs::create_dir_all(bin)?;
        let temp = tempfile::Builder::new().prefix("file-").tempdir_in(bin)?;
        let mut file = File::create_new(temp.path().join("receipt.json"))?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.sync_all()?;
        Ok(Staged(temp))
    }
}

impl Staged {
    pub fn park(self, source: &Path) -> io::Result<String> {
        if !fs::symlink_metadata(source)?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Disarm recursive temporary cleanup before it can own user bytes.
        let dir = self.0.keep();
        fs::rename(source, dir.join("original"))?;
        Ok(dir.file_name().unwrap().to_string_lossy().into_owned())
    }
}

/// The caller also checks each relative path component for traversal and links.
pub fn sync_document(path: &str) -> bool {
    let Some((_, extension)) = path.rsplit_once('.') else {
        return false;
    };
    match extension.to_ascii_lowercase().as_str() {
        "nxs" | "nxa" => true,
        "json" => ["albums/", "presets/", "settings/"]
            .iter()
            .any(|p| path.starts_with(p)),
        _ => false,
    }
}

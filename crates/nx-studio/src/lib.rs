//! Filesystem-backed imaging, calibration and catalog services.

mod background;
pub mod calibration;
pub use background::run_helper;
mod chroma;
mod color;
pub mod credit;
mod detail;
mod develop;
mod eyes;
mod fusion;
mod heif;
mod local;
mod locations;
mod memo;
mod optics;
mod picture;
mod plugin;
mod preview_jpeg;
pub use develop::register_still_decoder;

use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

fn hash(file: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    std::io::copy(&mut fs::File::open(file)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

fn bounded(file: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    fs::File::open(file)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "File exceeds size limit");
    Ok(bytes)
}

fn install(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

fn relative(root: &Path, name: &str) -> Result<PathBuf> {
    ensure!(!name.is_empty(), "Choose a file");
    let mut p = root.to_owned();
    for part in name.split('/') {
        ensure!(
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with([' ', '.'])
                && !part.contains([':', '\\', '\0'])
                && !part.chars().any(char::is_control),
            "Unsafe relative path"
        );
        p.push(part);
        ensure!(!p.is_symlink(), "Links outside the library are unsupported");
    }
    Ok(p)
}

mod cache;
pub mod catalog;
pub mod external;
pub mod imaging;
pub mod jobs;
mod presets;
mod previews;
mod recipe;
mod rename;
mod sequence;
mod trash;
mod versions;
mod volumes;
mod worker;
pub use rename::Placement;
mod soundtrack;
pub use worker::Studio;

pub mod frame_times;
pub mod preferences;
pub mod presentation;

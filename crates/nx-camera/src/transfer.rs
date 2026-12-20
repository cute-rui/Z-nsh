//! A completed chunk is synced to disk before its receipt is published.
use crate::ptp::{Camera, Photo, Transport};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
use tempfile::{NamedTempFile, TempPath};

#[derive(Serialize, Deserialize)]
struct Receipt {
    file: Photo,
    chunks: Vec<(u32, [u8; 32])>,
}
impl Receipt {
    fn write(&self, path: &Path) -> Result<()> {
        let mut tmp = NamedTempFile::new_in(path.parent().unwrap())?;
        serde_json::to_writer(&mut tmp, self)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    }
    fn resume(&mut self, file: &mut fs::File) -> Result<u32> {
        std::io::Seek::rewind(file)?;
        let mut offset = 0u32;
        let mut valid = 0;
        let mut buf = vec![0; 1024 * 1024];
        for (len, digest) in &self.chunks {
            ensure!(
                *len > 0 && *len <= self.file.bytes - offset && *len <= 16 << 20,
                "Invalid transfer record"
            );
            buf.resize(*len as usize, 0);
            if file.read_exact(&mut buf).is_err()
                || &<[u8; 32]>::from(Sha256::digest(&buf)) != digest
            {
                break;
            }
            offset += len;
            valid += 1;
        }
        self.chunks.truncate(valid);
        file.set_len(offset.into())?;
        Ok(offset)
    }
}

#[derive(Serialize)]
pub struct Download {
    pub name: String,
    pub sha256: String,
    pub bytes: u32,
}
pub fn receive<T: Transport>(
    camera: &mut Camera<T>,
    photo: &Photo,
    root: &Path,
    reserve: u64,
    progress: impl FnMut(u32, u32) -> bool,
) -> Result<Download> {
    receive_events(camera, photo, root, reserve, progress, |_| {})
}

pub(crate) fn receive_events<T: Transport>(
    camera: &mut Camera<T>,
    photo: &Photo,
    root: &Path,
    reserve: u64,
    mut progress: impl FnMut(u32, u32) -> bool,
    mut on_event: impl FnMut(crate::ptp::Event),
) -> Result<Download> {
    ensure!(
        root.is_absolute() && root.is_dir(),
        "Choose a download library"
    );
    ensure!(
        !photo.name.is_empty()
            && !photo.name.starts_with('.')
            && !photo.name.ends_with([' ', '.'])
            && !photo.name.contains(['/', '\\', ':'])
            && !photo.name.chars().any(char::is_control),
        "Unsupported filename"
    );
    ensure!(
        photo.bytes > 0 && photo.format != 0x3001,
        "Select an image or video"
    );
    ensure!(
        camera.photo(photo.handle)? == *photo,
        "Camera object changed. Refresh the list."
    );
    let dir = root.join(".znsh-downloads");
    ensure!(!dir.is_symlink(), "Unexpected transfer directory");
    fs::create_dir_all(&dir)?;
    let id = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            &camera.info.make,
            &camera.info.model,
            &camera.info.serial,
            photo
        ))?)
    );
    let part = dir.join(format!("{id}.part"));
    let record = dir.join(format!("{id}.json"));
    ensure!(
        !part.is_symlink() && !record.is_symlink(),
        "Unexpected transfer path"
    );
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(&part)?;
    fs2::FileExt::try_lock_exclusive(&file).context("Download already active")?;
    let mut receipt = if record.try_exists()? {
        ensure!(
            record.metadata()?.len() <= 8 << 20,
            "Invalid transfer journal"
        );
        serde_json::from_reader(fs::File::open(&record)?)?
    } else {
        Receipt {
            file: photo.clone(),
            chunks: vec![],
        }
    };
    ensure!(receipt.file == *photo, "Stale download record");
    let mut offset = receipt.resume(&mut file)?;
    while offset < photo.bytes {
        ensure!(progress(offset, photo.bytes), "Download paused");
        ensure!(
            fs2::available_space(root)? >= reserve.saturating_add((photo.bytes - offset) as u64),
            "Insufficient storage. Free space and retry."
        );
        ensure!(
            receipt.chunks.len() < 32768,
            "Camera returned too many fragments"
        );
        let data = camera.read(photo, offset)?;
        file.write_all(&data)?;
        file.sync_data()?;
        receipt
            .chunks
            .push((data.len() as u32, Sha256::digest(&data).into()));
        receipt.write(&record)?;
        offset += data.len() as u32;
        for event in camera.events()? {
            on_event(event);
        }
    }
    file.sync_all()?;
    let mut verify = fs::File::open(&part)?;
    let mut final_digest = Sha256::new();
    for (len, expected) in &receipt.chunks {
        let mut block = vec![0; *len as usize];
        verify.read_exact(&mut block)?;
        ensure!(
            <[u8; 32]>::from(Sha256::digest(&block)) == *expected,
            "Download integrity check failed"
        );
        final_digest.update(&block);
    }
    ensure!(
        verify.metadata()?.len() == photo.bytes as u64,
        "Size mismatch"
    );
    let sha256 = format!("{:x}", final_digest.finalize());
    let name = &photo.name;
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .context("Missing filename")?
        .to_string_lossy();
    let suffix = path
        .extension()
        .map(|x| format!(".{}", x.to_string_lossy()))
        .unwrap_or_default();
    drop(verify);
    let mut target = name.clone();
    for i in 2..=100_000 {
        let dest = root.join(&target);
        if dest.is_symlink() {
            anyhow::bail!("Unexpected destination link");
        }
        if !dest.try_exists()? {
            let mut staged = TempPath::try_from_path(&part)?;
            staged.disable_cleanup(true);
            staged
                .persist_noclobber(&dest)
                .context("Failed to publish verified download")?;
            break;
        }
        if dest.is_file() && dest.metadata()?.len() == photo.bytes as u64 {
            let mut existing = Sha256::new();
            std::io::copy(&mut fs::File::open(dest)?, &mut existing)?;
            if format!("{:x}", existing.finalize()) == sha256 {
                fs::remove_file(&part)?;
                break;
            }
        }
        ensure!(i < 100_000, "Too many name collisions");
        target = format!("{stem}_{i}{suffix}");
    }
    drop(file);
    fs::remove_file(record)?;
    progress(photo.bytes, photo.bytes);
    Ok(Download {
        name: target,
        bytes: photo.bytes,
        sha256,
    })
}

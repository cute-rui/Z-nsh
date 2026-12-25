//! Device-local recovery of an individual original. The shared sidecar stays
//! at its current name, including when the other member of a pair is offline.
use crate::{
    bounded,
    catalog::{format, stamp, subdir, Catalog},
    hash, relative,
};
use anyhow::{ensure, Context, Result};
use nx_library::recovery::{sync_document, Receipt};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

fn read_receipt(dir: &Path) -> Result<Receipt> {
    let info = dir.join("receipt.json");
    let source = dir.join("original");
    ensure!(
        !dir.is_symlink() && !info.is_symlink() && !source.is_symlink() && source.is_file(),
        "Invalid trash entry"
    );
    let item: Receipt = serde_json::from_slice(&bounded(&info, 64 << 10)?)?;
    ensure!(
        (format(Path::new(&item.path)).is_some()
            || (item.cloud_cleanup
                && (sync_document(&item.path)
                    || item.path.to_ascii_lowercase().ends_with(".avif"))))
            && source.metadata()?.len() == item.bytes,
        "Invalid stored original"
    );
    Ok(item)
}
impl Catalog {
    fn bin(&self) -> Result<PathBuf> {
        let state = subdir(&self.root, ".znsh")?;
        subdir(&state, "local-trash")
    }

    pub fn local_trash(&self) -> Result<Value> {
        let mut items = vec![];
        for entry in fs::read_dir(self.bin()?)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            if let Ok(item) = read_receipt(&entry.path()) {
                items.push(
                    json!({"id":id,"path":item.path,"bytes":item.bytes,"removed":item.removed,"cloudCleanup":item.cloud_cleanup}),
                );
            }
        }
        items.sort_by_key(|row| std::cmp::Reverse(row["removed"].as_u64()));
        Ok(json!(items))
    }

    pub fn move_to_trash(&self, name: &str) -> Result<String> {
        self.trash_original(name, None)
    }

    pub fn trash_uploaded(&self, name: &str, sha256: &str) -> Result<String> {
        self.trash_original(name, Some(sha256))
    }

    fn trash_original(&self, name: &str, uploaded: Option<&str>) -> Result<String> {
        let source = relative(&self.root, name)?;
        let (size, changed): (u64, i64) =
            self.db
                .query_row("SELECT size,mtime FROM file WHERE path=?", [name], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
        let check = || -> Result<()> {
            let (_, doc) = self.asset(name)?;
            ensure!(doc["protect"] != true, "Unprotect this file first");
            ensure!(
                format(&source).is_some()
                    && stamp(&source)? == changed
                    && source.metadata()?.len() == size,
                "The original changed. Refresh the library."
            );
            Ok(())
        };
        check()?;
        let item = Receipt {
            path: name.into(),
            cloud_cleanup: false,
            bytes: size,
            sha256: hash(&source)?,
            removed: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        };
        if let Some(expected) = uploaded {
            ensure!(
                item.sha256 == expected,
                "This file differs from the uploaded original"
            );
        }
        let staged = item.stage(&self.bin()?)?;
        check()?;
        staged
            .park(&source)
            .context("Could not move the original to this library's trash")
    }

    pub fn restore_local(&self, id: &str) -> Result<()> {
        ensure!(
            id.starts_with("file-")
                && id
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_')),
            "Invalid trash identifier"
        );
        let dir = self.bin()?.join(id);
        let item = read_receipt(&dir)?;
        let source = dir.join("original");
        let target = relative(&self.root, &item.path)?;
        ensure!(
            !target.try_exists()?,
            "An original already exists here. Both copies were kept."
        );
        let parent = target.parent().context("Missing original directory")?;
        fs::create_dir_all(parent)?;
        ensure!(hash(&source)? == item.sha256, "The stored original changed");
        // A hard link gives atomic no-replace publication without a second
        // large copy. Use verified staging on filesystems without hard links.
        if fs::hard_link(&source, &target).is_err() {
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            std::io::copy(&mut fs::File::open(&source)?, &mut tmp)?;
            tmp.as_file().sync_all()?;
            ensure!(
                hash(tmp.path())? == item.sha256,
                "The restored copy failed verification"
            );
            tmp.persist_noclobber(&target)?;
        }
        fs::remove_file(source)?;
        fs::remove_file(dir.join("receipt.json"))?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}

//! Cache roots come from the local device, never from a portable library or preset.
use crate::catalog::{subdir, Catalog};
use anyhow::{ensure, Result};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub(crate) fn directory(root: &Path, base: &Path) -> Result<PathBuf> {
    if base.as_os_str().is_empty() {
        return subdir(&root.join(".znsh"), "Cache");
    }
    ensure!(
        base.is_absolute() && base.is_dir() && !base.is_symlink(),
        "Choose an existing local cache directory"
    );
    let parent = subdir(&base.canonicalize()?, ".znsh-preview-cache")?;
    let id = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
    let path = subdir(&parent, &id)?;
    tempfile::NamedTempFile::new_in(&path)?;
    Ok(path)
}

fn location(cache: &Path) -> i64 {
    let digest = Sha256::digest(cache.as_os_str().as_encoded_bytes());
    i64::from_le_bytes(digest[..8].try_into().unwrap())
}

impl Catalog {
    fn cache_id(&self) -> Result<Option<i64>> {
        Ok(self
            .db
            .query_row(
                "SELECT value FROM option WHERE name='cache_instance'",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }
    pub(crate) fn ensure_cache(&self) -> Result<()> {
        ensure!(
            self.cache_id()? == Some(location(&self.cache))
                && !self.cache.is_symlink()
                && self.cache.canonicalize()? == self.cache,
            "Preview location changed. Reopen the library."
        );
        Ok(())
    }
    pub(crate) fn attach_cache(&self) -> Result<()> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let id = location(&self.cache);
        let previous = self.cache_id()?;
        if previous != Some(id) {
            // Never follow paths from a copied database to clean up old files.
            if previous.is_some() || self.cache != self.root.join(".znsh/Cache") {
                tx.execute("DELETE FROM cache", [])?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO option(name,value) VALUES('cache_instance',?)",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn change_cache(&mut self, base: &Path) -> Result<()> {
        let next = directory(&self.root, base)?;
        if let Some(input) = &self.preview_input {
            input.clear();
        }
        if next == self.cache {
            return Ok(());
        }
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        self.ensure_cache()?;
        let keys = self
            .db
            .prepare("SELECT key FROM cache")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for key in keys {
            self.remove_cache(&key)?;
        }
        tx.execute(
            "UPDATE option SET value=? WHERE name='cache_instance'",
            [location(&next)],
        )?;
        tx.commit()?;
        self.cache = next;
        Ok(())
    }

    pub fn cache_sizes(&self) -> Result<[u64; 2]> {
        Ok(self.db.query_row("SELECT coalesce(sum(bytes) FILTER (WHERE edge=256),0),coalesce(sum(bytes) FILTER (WHERE edge=2048),0) FROM cache",[],
            |r|Ok([r.get(0)?,r.get(1)?]))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Filter;
    use std::fs;
    #[test]
    fn cache_switch_rejects_old_workers_and_only_removes_owned_entries() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let base = tempfile::tempdir()?;
        let mut db = Catalog::open(root)?;
        image::RgbImage::new(6, 8).save(root.join("city.jpg"))?;
        db.scan(|_| true)?;
        let old = Catalog::for_previews(&db.root, db.cache.clone())?;
        let note = db.cache.join("keep.txt");
        fs::write(&note, b"local")?;
        db.preview("city.jpg", 256, false)?;
        assert!(db.change_cache(Path::new("relative")).is_err());
        db.change_cache(base.path())?;
        assert_eq!(db.usage()?, 0);
        assert_eq!(fs::read(&note)?, b"local");
        assert!(old.preview("city.jpg", 256, false).is_err());
        db.preview("city.jpg", 256, false)?;
        db.preview("city.jpg", 2048, false)?;
        let [small, big] = db.cache_sizes()?;
        assert!(small > 0 && big > 0);
        db.clear_level("", 2048)?;
        assert_eq!(db.usage()?, small);
        drop(db);
        let mut db = Catalog::open_with_cache(root, base.path())?;
        assert_eq!(db.page(&Filter::default())?["cache"], small);
        db.change_cache(Path::new(""))?;
        assert_eq!(db.usage()?, 0);
        Ok(())
    }
}

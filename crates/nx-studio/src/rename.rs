//! Review a whole stem group before changing any name. Create every new link
//! before removing old names, so a failed or interrupted operation never loses bytes.
use crate::{
    bounded,
    catalog::{format, stamp, Catalog},
    install, relative,
};
use anyhow::{ensure, Context, Result};
use rusqlite::params;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Default)]
struct Plan {
    names: BTreeMap<String, String>,
    sides: BTreeMap<String, String>,
    albums: BTreeMap<String, (Vec<u8>, Vec<u8>)>,
    digest: Sha256,
    destination: Option<i64>,
}

fn stem(path: &str) -> Result<&str> {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .context("Missing filename")
}
fn folder_name(path: &str, leaf: &str) -> String {
    path.rsplit_once('/')
        .map_or_else(|| leaf.to_owned(), |(folder, _)| format!("{folder}/{leaf}"))
}
pub(super) fn valid(name: &str) -> bool {
    let first = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    !name.is_empty()
        && name.len() <= 190
        && !name.starts_with('.')
        && !name.ends_with([' ', '.'])
        && !name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*'])
        && !name.chars().any(char::is_control)
        && !matches!(first.as_str(), "AUX" | "CON" | "PRN" | "NUL")
        && !["COM", "LPT"].iter().any(|s| {
            first
                .strip_prefix(s)
                .is_some_and(|v| v.len() == 1 && v.as_bytes()[0].is_ascii_digit())
        })
}
#[derive(Clone, Copy, serde::Serialize)]
pub enum Placement<'a> {
    Rename,
    Move(&'a str),
    Copy(&'a str),
}
impl<'a> Placement<'a> {
    pub(crate) fn parse(mode: &str, folder: &'a str) -> Result<Self> {
        match mode {
            "" | "Rename" => Ok(Self::Rename),
            "Copy" => Ok(Self::Copy(folder)),
            "Move" => Ok(Self::Move(folder)),
            _ => anyhow::bail!("Choose an organization action"),
        }
    }
    fn copy(self) -> bool {
        matches!(self, Self::Copy(_))
    }
    fn to(self, old: &str, leaf: &str) -> String {
        match self {
            Self::Rename => folder_name(old, leaf),
            Self::Move("") | Self::Copy("") => leaf.to_owned(),
            Self::Move(dir) | Self::Copy(dir) => format!("{dir}/{leaf}"),
        }
    }
}

impl Catalog {
    fn rename_plan(
        &self,
        paths: &[String],
        pattern: &str,
        placement: Placement<'_>,
    ) -> Result<Plan> {
        ensure!(
            (1..=1000).contains(&paths.len()) && pattern.len() <= 256,
            "Choose 1–1000 files and a name template"
        );
        let mut plan = Plan::default();
        let mut reserved = BTreeMap::<String, BTreeSet<String>>::new();
        let mut inventory = BTreeMap::<(String, String), Vec<String>>::new();
        let mut destination = BTreeSet::new();
        if let Placement::Move(folder) | Placement::Copy(folder) = placement {
            let dir = if folder.is_empty() {
                self.root.clone()
            } else {
                ensure!(
                    folder.split('/').all(valid)
                        && !matches!(
                            folder
                                .split('/')
                                .next()
                                .unwrap_or("")
                                .to_ascii_lowercase()
                                .as_str(),
                            "albums" | "presets" | "settings" | "color-profiles" | "signed-updates"
                        ),
                    "Choose a media folder inside this library"
                );
                relative(&self.root, folder)?
            };
            ensure!(dir.is_dir(), "Choose an existing folder");
            plan.destination = Some(
                self.db
                    .query_row("SELECT id FROM folder WHERE path=?", [folder], |r| r.get(0))
                    .context("Refresh the target folder first")?,
            );
            for item in fs::read_dir(dir)? {
                if let Some(stem) = item?.path().file_stem() {
                    destination.insert(stem.to_string_lossy().to_lowercase());
                }
            }
        }
        let mut seen = BTreeSet::new();
        for path in paths {
            let base = stem(path)?;
            let folder = path.rsplit_once('/').map_or("", |p| p.0);
            let key = base.to_ascii_lowercase();
            if !seen.insert((folder, key.clone())) {
                continue;
            }
            let (id, date, camera): (i64, String, String) = self.db.query_row(
                "SELECT folder_id,coalesce(shot_at,''),coalesce(camera,'') FROM file WHERE path=?",
                [path],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            ensure!(
                !matches!(placement, Placement::Move(_)) || Some(id) != plan.destination,
                "Choose a different folder for moving"
            );
            let src = relative(&self.root, path)?;
            let date = date.get(..10).unwrap_or("undated").replace(':', "-");
            let camera = if camera.trim().is_empty() {
                "unknown".to_owned()
            } else {
                camera.trim().replace(['/', '\\', ':', '{', '}'], "-")
            };
            let template = pattern.replace("{camera}", &camera);
            let proposed = nx_contract::render_name(&template, base, &date, seen.len() as u64)?;
            ensure!(
                valid(&proposed),
                "Choose a valid filename without folder separators"
            );
            if !reserved.contains_key(folder) {
                let mut set = BTreeSet::new();
                for entry in fs::read_dir(src.parent().unwrap())? {
                    let entry = entry?;
                    let file = entry.path();
                    if (format(&file).is_some()
                        || file
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("nxs")))
                        && entry.file_type()?.is_file()
                    {
                        if let Some(name) = file.file_name().and_then(|s| s.to_str()) {
                            inventory
                                .entry((folder.to_owned(), stem(name)?.to_ascii_lowercase()))
                                .or_default()
                                .push(folder_name(path, name));
                        }
                    }
                    if let Some(stem) = file.file_stem() {
                        set.insert(stem.to_string_lossy().to_lowercase());
                    }
                }
                reserved.insert(folder.to_owned(), set);
            }
            let used = if plan.destination.is_some() {
                &mut destination
            } else {
                reserved.get_mut(folder).unwrap()
            };
            let new = (1..=100_000)
                .map(|i| {
                    if i == 1 {
                        proposed.clone()
                    } else {
                        format!("{proposed}_{i}")
                    }
                })
                .find(|s| used.insert(s.to_lowercase()))
                .context("No free name")?;
            let mut query=self.db.prepare("SELECT path,sidecar,mtime,size FROM file WHERE folder_id=? AND stem=? ORDER BY path")?;
            let mut rows = query.query(params![id, key])?;
            let mut extensions = BTreeSet::new();
            while let Some(row) = rows.next()? {
                let old: String = row.get(0)?;
                let side: String = row.get(1)?;
                let file = relative(&self.root, &old)?;
                let (_, doc) = self.asset(&old)?;
                ensure!(
                    doc["protect"] != true,
                    "Unprotect every member of this group first"
                );
                let size = file.metadata()?.len();
                let changed = stamp(&file)?;
                ensure!(
                    format(&file).is_some()
                        && size == row.get::<_, u64>(3)?
                        && changed == row.get::<_, i64>(2)?,
                    "File changed. Refresh the library."
                );
                let ext = file
                    .extension()
                    .and_then(|s| s.to_str())
                    .context("Missing extension")?;
                ensure!(
                    extensions.insert(ext.to_ascii_lowercase()),
                    "Ambiguous group. Resolve duplicate extensions first."
                );
                let target = placement.to(&old, &format!("{new}.{ext}"));
                relative(&self.root, &target)?;
                plan.digest
                    .update(serde_json::to_vec(&(&old, changed, size, doc))?);
                plan.names.insert(old, target);
                let next = placement.to(&side, &format!("{new}.nxs"));
                if relative(&self.root, &side)?.try_exists()? {
                    plan.names.insert(side.clone(), next.clone());
                }
                plan.sides.insert(side, next);
            }
            let group = inventory
                .remove(&(folder.to_owned(), key))
                .context("Group unavailable. Refresh first.")?;
            ensure!(
                group.iter().all(|old| plan.names.contains_key(old)),
                "New files in this group. Refresh and review again."
            );
        }
        ensure!(!plan.names.is_empty(), "Refresh the library first");
        let albums = relative(&self.root, "albums")?;
        let mut bytes = 0;
        if !placement.copy() && albums.is_dir() {
            for file in fs::read_dir(albums)? {
                let file = file?;
                if !file.file_type()?.is_file()
                    || file.path().extension().is_none_or(|e| e != "json")
                {
                    continue;
                }
                let before = bounded(&file.path(), 8 << 20)?;
                let mut doc: Value =
                    serde_json::from_slice(&before).context("Repair the album before renaming")?;
                let Some(members) = doc["members"].as_array_mut() else {
                    continue;
                };
                let mut changed = false;
                for item in members {
                    if let Some(new) = item.as_str().and_then(|s| plan.names.get(s)) {
                        *item = json!(new);
                        changed = true;
                    }
                }
                if changed {
                    let name = file
                        .file_name()
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("Invalid album path"))?;
                    let after = serde_json::to_vec(&doc)?;
                    bytes += before.len() + after.len();
                    ensure!(
                        bytes <= 64 << 20 && after.len() <= 8 << 20,
                        "Album update too large"
                    );
                    plan.albums
                        .insert(format!("albums/{name}"), (before, after));
                }
            }
        }
        for (name, (data, _)) in &plan.albums {
            plan.digest.update(name.as_bytes());
            plan.digest.update(Sha256::digest(data));
        }
        plan.digest.update(serde_json::to_vec(&(
            &self.root,
            paths,
            pattern,
            &plan.names,
            placement,
        ))?);
        Ok(plan)
    }

    pub fn review_names(&self, paths: &[String], pattern: &str) -> Result<Value> {
        self.review_files(paths, pattern, Placement::Rename)
    }
    pub fn review_files(
        &self,
        paths: &[String],
        pattern: &str,
        placement: Placement<'_>,
    ) -> Result<Value> {
        let plan = self.rename_plan(paths, pattern, placement)?;
        let changes = plan.names.iter().collect::<Vec<_>>();
        Ok(
            json!({"changes":changes,"albums":plan.albums.len(),"digest":format!("{:x}",plan.digest.finalize())}),
        )
    }

    pub fn apply_names(&mut self, paths: &[String], pattern: &str, digest: &str) -> Result<usize> {
        self.apply_files(paths, pattern, Placement::Rename, digest, |_, _| true)
    }
    pub fn apply_files(
        &mut self,
        paths: &[String],
        pattern: &str,
        placement: Placement<'_>,
        digest: &str,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<usize> {
        let _export = crate::background::lease(&self.root)?;
        let sync = self.root.join(".znsh/sync.lock");
        ensure!(!sync.is_symlink(), "Invalid sync lock");
        let sync = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(sync)?;
        sync.try_lock()
            .context("Sync in progress. Try again shortly.")?;
        let plan = self.rename_plan(paths, pattern, placement)?;
        ensure!(
            format!("{:x}", plan.digest.finalize()) == digest,
            "The selection, an album or a filename changed. Review again."
        );
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM pending) OR EXISTS(SELECT 1 FROM task WHERE state IN ('queued','running'))",
            [],|r|r.get::<_,bool>(0))?,"Finish pending edits and exports before renaming");
        let total = plan.names.len();
        let mut copies = Vec::new();
        let mut links = vec![];
        let mut albums = vec![];
        let update = (|| -> Result<()> {
            for (side, next) in &plan.sides {
                ensure!(
                    !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM history WHERE sidecar=?1 COLLATE NOCASE)
                            OR EXISTS(SELECT 1 FROM saved_version WHERE sidecar=?1 COLLATE NOCASE)",
                        [next],
                        |r| r.get::<_, bool>(0)
                    )?,
                    "This name already has an edit history"
                );
                if placement.copy() {
                    continue;
                }
                tx.execute(
                    "UPDATE saved_version SET sidecar=? WHERE sidecar=?",
                    params![next, side],
                )?;
                tx.execute(
                    "UPDATE history SET sidecar=? WHERE sidecar=?",
                    params![next, side],
                )?;
                tx.execute(
                    "UPDATE file SET sidecar=? WHERE sidecar=?",
                    params![next, side],
                )?;
            }
            for (old, next) in &plan.names {
                ensure!(
                    progress(links.len() + copies.len(), total),
                    "Operation cancelled"
                );
                let source = relative(&self.root, old)?;
                let target = relative(&self.root, next)?;
                if placement.copy() {
                    let tmp = crate::jobs::verified_stage(&source, &target)?;
                    copies.push((tmp, target, source));
                    continue;
                }
                let leaf = target.file_name().unwrap().to_str().unwrap();
                tx.execute(
                    "UPDATE file SET path=?,name=?,stem=?,folder_id=coalesce(?,folder_id) WHERE path=?",
                    params![next, leaf, stem(next)?.to_ascii_lowercase(),plan.destination, old],
                )?;
                tx.execute("DELETE FROM cache WHERE path=?", [old])?;
                fs::hard_link(&source,&target).context("Cannot reserve these names without overwriting files. Use storage that supports hard links.")?;
                links.push((source, target));
            }
            ensure!(progress(total, total), "Operation cancelled");
            // Keep every verified temporary file alive until the whole group
            // is committed. Rollback may unlink only our own new names.
            for (tmp, target, original) in &copies {
                ensure!(
                    crate::hash(original)? == crate::hash(tmp.path())?,
                    "Source changed during copy"
                );
                fs::hard_link(tmp.path(), target)
                    .context("Cannot publish this group without replacing files")?;
                links.push((tmp.path().to_owned(), target.clone()));
            }
            for (name, (before, after)) in &plan.albums {
                let path = relative(&self.root, name)?;
                ensure!(
                    bounded(&path, 8 << 20)? == *before,
                    "Album changed. Review again."
                );
                install(&path, after)?;
                albums.push((path, before, after));
            }
            tx.commit()?;
            Ok(())
        })();
        if let Err(cause) = update {
            let mut restored = true;
            for (path, before, after) in albums.into_iter().rev() {
                restored &= bounded(&path, 8 << 20).is_ok_and(|bytes| bytes == *after)
                    && install(&path, before).is_ok();
            }
            for (source, target) in links.into_iter().rev() {
                restored &= same_link(&source, &target) && fs::remove_file(target).is_ok();
            }
            ensure!(
                restored,
                "Originals preserved. Check the album and duplicate names before trying again."
            );
            return Err(cause);
        }
        if placement.copy() {
            drop(copies);
            self.scan(|_| true)?;
            return Ok(total);
        }
        let mut clean = true;
        for (source, target) in &links {
            clean &= same_link(source, target) && fs::remove_file(source).is_ok();
        }
        self.scan(|_| true)?;
        ensure!(clean,"Names updated. Some old names could not be removed. Check the library for duplicate links.");
        Ok(links.len())
    }
}

fn same_link(a: &Path, b: &Path) -> bool {
    let (Ok(x), Ok(y)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) else {
        return false;
    };
    if !x.is_file() || !y.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        x.dev() == y.dev() && x.ino() == y.ino()
    }
    #[cfg(not(unix))]
    {
        x.len() == y.len()
            && x.modified().ok() == y.modified().ok()
            && crate::hash(a).is_ok_and(|digest| crate::hash(b).is_ok_and(|d| digest == d))
    }
}

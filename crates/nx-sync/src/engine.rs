use crate::{Error, Result};
#[path = "shares.rs"]
mod shares;
pub(crate) fn relative(path: &str) -> Result<()> {
    if path.split('/').any(|s| {
        s.is_empty()
            || s.starts_with('.')
            || s.ends_with([' ', '.'])
            || s.contains([':', '\\'])
            || s.chars().any(char::is_control)
            || matches!(
                s.split('.')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_uppercase()
                    .as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            )
    }) {
        return Err(Error::InvalidPath);
    }
    Ok(())
}
pub(crate) fn opaque(key: &str) -> bool {
    key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

use crate::git::Files;
use crate::{atomic, id, now, read_limited, ConfigStore, MediaStore, Recovery};
use fs2::FileExt;
use nx_library::recovery::{sync_document, Receipt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::{Path, PathBuf},
};

const MONTH: u64 = 30 * 24 * 3600;
const LIMIT: usize = 8 << 20;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Policy {
    #[default]
    Off,
    OnDemand,
    Offline,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
struct Asset {
    sha: String,
    size: u64,
    object: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
struct Record {
    id: String,
    path: String,
    document: Option<Value>,
    media: Option<Asset>,
    deleted: Option<u64>,
    conflict: Option<String>,
}

impl Record {
    fn new(path: &str) -> Self {
        Self {
            id: id(),
            path: path.to_owned(),
            document: None,
            media: None,
            deleted: None,
            conflict: None,
        }
    }
    fn purged(&self) -> bool {
        self.deleted.is_some() && self.document.is_none() && self.media.is_none()
    }
    fn validate(&self) -> Result<()> {
        relative(&self.path)?;
        if !opaque(&self.id) || self.document.is_some() && self.media.is_some() {
            return Err(Error::Integrity);
        }
        if let Some(ref source) = self.conflict {
            relative(source)?;
        }
        match kind(&self.path) {
            Some(Kind::Document) => {
                if !self.purged() {
                    validate(&self.path, self.document.as_ref().ok_or(Error::Integrity)?)?;
                }
            }
            Some(Kind::Media) => {
                if !self.purged() {
                    let asset = self.media.as_ref().ok_or(Error::Integrity)?;
                    if !opaque(&asset.object)
                        || asset.sha.len() != 64
                        || !asset.sha.bytes().all(|b| b.is_ascii_hexdigit())
                    {
                        return Err(Error::Integrity);
                    }
                }
            }
            None => return Err(Error::InvalidPath),
        }
        Ok(())
    }
    fn file(&self) -> String {
        format!("{}.age", self.id)
    }
}
type Records = BTreeMap<String, Record>;
#[derive(Serialize, Deserialize, Default)]
struct State {
    vault: Option<String>,
    base: Records,
    pending: Records,
    folders: BTreeMap<String, Policy>,
    uploads: BTreeMap<String, Asset>,
    // Local intent, bound to the exact object selected by the user.
    #[serde(default)]
    requested: BTreeMap<String, String>,
    cleanup: BTreeSet<String>,
    // The remote original was purged while this device excluded the folder.
    // Remember its last hash without reading or moving an excluded local file.
    #[serde(default)]
    excluded_purges: BTreeMap<String, String>,
    #[serde(default)]
    shares: BTreeMap<String, shares::Share>,
    #[serde(default)]
    cached: BTreeMap<String, (u64, u128, String)>,
    /// Hash of each verified age envelope, saved with its authenticated base.
    #[serde(default)]
    verified: BTreeMap<String, String>,
}

#[derive(Serialize, Default)]
pub struct Report {
    pub items: Vec<String>,
    pub conflicts: Vec<String>,
    pub trash: Vec<String>,
    pub online: Vec<String>,
    pub downloaded: usize,
    pub local_recoveries: usize,
    /// Documents, replacements and trash operations applied on this device.
    pub applied: usize,
    pub uploaded: usize,
    pub reused: usize,
    pub upload_checkpoints: usize,
    pub deferred: BTreeMap<String, String>,
    pub published: bool,
}

#[derive(PartialEq)]
enum Kind {
    Document,
    Media,
}
fn kind(path: &str) -> Option<Kind> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        _ if sync_document(path) => Some(Kind::Document),
        "jpg" | "jpeg" | "mpo" | "bmp" | "png" | "tif" | "tiff" | "heic" | "heif" | "avif"
        | "webp" | "nef" | "nrw" | "nefx" | "dng" | "arw" | "cr2" | "cr3" | "raf" | "orf"
        | "rw2" | "mov" | "mp4" | "m4v" | "avi" | "mkv" => Some(Kind::Media),
        _ => None,
    }
}
pub(crate) fn is_media(path: &str) -> bool {
    matches!(kind(path), Some(Kind::Media))
}
fn validate(path: &str, value: &Value) -> Result<()> {
    if !value.is_object() {
        return Err(Error::InvalidDocument);
    }
    nx_core::guard_document(value).map_err(|_| Error::InvalidDocument)?;
    let size = serde_json::to_vec(value)?.len();
    if size > LIMIT {
        return Err(Error::TooLarge);
    }
    if path.to_ascii_lowercase().ends_with(".nxs") {
        if size > 256 << 10 {
            return Err(Error::TooLarge);
        }
        nx_core::sidecar_bytes(value).map_err(|_| Error::InvalidDocument)?;
    } else if path.to_ascii_lowercase().ends_with(".nxa") {
        if nx_contract::Nxa::from_json(&value.to_string())
            .map_err(|_| Error::InvalidDocument)?
            .is_read_only()
        {
            return Err(Error::InvalidDocument);
        }
    }
    Ok(())
}

fn media_stamp(path: &Path) -> Result<(u64, u128)> {
    let metadata = path.metadata()?;
    let stamp = metadata
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::LocalIo)?
        .as_nanos();
    Ok((metadata.len(), stamp))
}
fn digest(path: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}
pub(crate) fn guard_link(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(Error::InvalidPath),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}
fn walk(root: &Path, dir: &Path, files: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ty = entry.file_type()?;
        if entry.file_name().to_string_lossy().starts_with('.') || ty.is_symlink() {
            continue;
        }
        if ty.is_dir() {
            walk(root, &path, files)?;
        } else if ty.is_file() {
            let name = path
                .strip_prefix(root)
                .map_err(|_| Error::InvalidPath)?
                .to_str()
                .ok_or(Error::InvalidPath)?
                .replace(std::path::MAIN_SEPARATOR, "/");
            if kind(&name).is_some() {
                relative(&name)?;
                files.push(name)
            }
        }
    }
    Ok(())
}
/// The catalog groups a JPEG and RAW by ASCII stem in the same directory.
/// A device that only had the other member may have picked a different
/// spelling. Use the authenticated Git spelling as the record key while
/// reading and updating the existing local file in place.
fn sidecar_key(name: &str) -> Option<(&str, String)> {
    let (dir, leaf) = name.rsplit_once('/').unwrap_or(("", name));
    let (stem, ext) = leaf.rsplit_once('.')?;
    ext.eq_ignore_ascii_case("nxs")
        .then(|| (dir, stem.to_ascii_lowercase()))
}
fn align_sidecars(files: &mut [String], remote: &Records) -> Result<BTreeMap<String, String>> {
    let mut known = BTreeMap::new();
    for path in remote.keys() {
        if let Some(key) = sidecar_key(path) {
            if known.insert(key, path).is_some() {
                return Err(Error::Conflict);
            }
        }
    }
    let mut aliases = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for disk in files {
        let Some(key) = sidecar_key(disk) else {
            continue;
        };
        let canonical = known.get(&key).copied();
        if !seen.insert((key.0.to_owned(), key.1)) {
            return Err(Error::Conflict);
        }
        if let Some(record) = canonical.filter(|name| name.as_str() != disk.as_str()) {
            aliases.insert(record.clone(), std::mem::replace(disk, record.clone()));
        }
    }
    Ok(aliases)
}

/// Object fields merge independently. Arrays and scalar edits are indivisible.
fn merge_value(
    base: Option<&Value>,
    left: Option<&Value>,
    right: Option<&Value>,
) -> Result<Option<Value>> {
    if left == base || left == right {
        return Ok(right.cloned());
    }
    if right == base {
        return Ok(left.cloned());
    }
    let (Some(Value::Object(l)), Some(Value::Object(r))) = (left, right) else {
        return Err(Error::Conflict);
    };
    let b = base.and_then(Value::as_object);
    let mut merged = serde_json::Map::new();
    for k in l.keys().chain(r.keys()).collect::<BTreeSet<_>>() {
        if let Some(value) = merge_value(b.and_then(|m| m.get(k)), l.get(k), r.get(k))? {
            merged.insert(k.clone(), value);
        }
    }
    Ok(Some(Value::Object(merged)))
}

fn reconcile(base: &Records, local: &Records, remote: &Records) -> Result<Records> {
    let mut out = remote.clone();
    for (path, l) in local {
        let b = base.get(path);
        if b == Some(l) {
            continue;
        }
        let Some(r) = remote.get(path) else {
            out.insert(path.clone(), l.clone());
            continue;
        };
        if b == Some(r) {
            out.insert(path.clone(), l.clone());
            continue;
        }
        if l.deleted.is_some() && r.deleted.is_some() {
            continue;
        }
        if l.deleted.is_none() && r.deleted.is_none() {
            if l.media.is_some()
                && l.media.as_ref().map(|m| &m.sha) == r.media.as_ref().map(|m| &m.sha)
            {
                continue;
            }
            if l.document.is_some() && r.document.is_some() {
                if let Ok(Some(doc)) = merge_value(
                    b.and_then(|v| v.document.as_ref()),
                    l.document.as_ref(),
                    r.document.as_ref(),
                ) {
                    let mut combined = r.clone();
                    combined.document = Some(doc);
                    combined.validate()?;
                    out.insert(path.clone(), combined);
                    continue;
                }
            }
        }
        // The non-deleted edit always survives under a second, explicit name.
        let mut other = if l.deleted.is_some() {
            out.insert(path.clone(), l.clone());
            r.clone()
        } else {
            l.clone()
        };
        let (stem, ext) = path.rsplit_once('.').ok_or(Error::InvalidPath)?;
        other.id = id();
        other.conflict = Some(path.clone());
        other.path = format!("{stem} (conflict {}).{ext}", &other.id[..8]);
        out.insert(other.path.clone(), other);
    }
    Ok(out)
}

pub struct LibrarySync {
    pub(super) control: crate::media::TransferControl,
    root: PathBuf,
    work: PathBuf,
    key: Recovery,
    state: State,
    _lock: File,
}

impl LibrarySync {
    pub fn open(root: &Path, key: Recovery) -> Result<Self> {
        let root = fs::canonicalize(root)?;
        let work = root.join(".znsh");
        guard_link(&work)?;
        fs::create_dir_all(&work)?;
        let lock = work.join("sync.lock");
        guard_link(&lock)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock)?;
        FileExt::try_lock_exclusive(&lock).map_err(|_| Error::Locked)?;
        let file = work.join("state.age");
        guard_link(&file)?;
        let state = if file.exists() {
            serde_json::from_slice(&key.open(&fs::read(file)?)?)?
        } else {
            State::default()
        };
        Ok(Self {
            control: Default::default(),
            root,
            work,
            key,
            state,
            _lock: lock,
        })
    }
    fn save(&self) -> Result<()> {
        atomic(
            &self.work.join("state.age"),
            &self.key.seal(&serde_json::to_vec(&self.state)?)?,
        )
    }
    fn path(&self, name: &str) -> Result<PathBuf> {
        relative(name)?;
        let mut p = self.root.clone();
        for part in name.split('/') {
            p.push(part);
            guard_link(&p)?;
        }
        Ok(p)
    }
    pub fn policy(&mut self, folder: &str, policy: Policy) -> Result<()> {
        if !folder.is_empty() {
            self.path(folder)?;
        }
        self.state.folders.insert(folder.to_owned(), policy);
        if policy == Policy::Off {
            for path in self.state.requested.keys().cloned().collect::<Vec<_>>() {
                if (folder.is_empty()
                    || path
                        .strip_prefix(folder)
                        .is_some_and(|rest| rest.starts_with('/')))
                    && self.mode(&path) == Policy::Off
                {
                    self.state.requested.remove(&path);
                }
            }
        }
        self.save()
    }
    fn mode(&self, path: &str) -> Policy {
        self.state
            .folders
            .iter()
            .filter(|(f, _)| {
                f.is_empty()
                    || path
                        .strip_prefix(f.as_str())
                        .is_some_and(|tail| tail.starts_with('/'))
            })
            .max_by_key(|(f, _)| f.len())
            .map(|(_, p)| *p)
            .unwrap_or_default()
    }
    pub fn trash(&mut self, path: &str) -> Result<()> {
        self.mark(path, Some(now()))
    }
    pub fn restore(&mut self, path: &str) -> Result<()> {
        self.mark(path, None)
    }
    pub(super) fn mark(&mut self, path: &str, deleted: Option<u64>) -> Result<()> {
        let mut item = self
            .state
            .pending
            .get(path)
            .or_else(|| self.state.base.get(path))
            .cloned()
            .ok_or(Error::NotFound)?;
        if item.purged() {
            return Err(Error::NotFound);
        }
        if deleted.is_none() || item.deleted.is_none() {
            item.deleted = deleted;
        }
        if self.state.base.get(path) == Some(&item) {
            self.state.pending.remove(path);
        } else {
            self.state.pending.insert(path.to_owned(), item);
        }
        self.save()
    }
    pub fn purge(&mut self, path: &str) -> Result<()> {
        let mut item = self.state.base.get(path).cloned().ok_or(Error::NotFound)?;
        if item.purged()
            || !item
                .deleted
                .is_some_and(|t| now().saturating_sub(t) >= MONTH)
            || self.state.pending.contains_key(path)
        {
            return Err(Error::Conflict);
        }
        item.document = None;
        item.media = None;
        self.state.pending.insert(path.to_owned(), item);
        self.save()
    }

    /// Check an entire candidate checkout before replacing the device's
    /// working keyring entry. The recovery key alone is not a library ID.
    pub(super) fn check_setup(&self, files: Option<&Files>, create: bool) -> Result<()> {
        match files {
            None if create && self.state.vault.is_none() => Ok(()),
            Some(data) if !create => self.unpack(data, &mut Report::default()).map(|_| ()),
            _ => Err(Error::VaultMismatch),
        }
    }

    fn unpack(&self, files: &Files, report: &mut Report) -> Result<(String, Records)> {
        let header = files.get("vault.age").ok_or(Error::VaultMismatch)?;
        let vault = String::from_utf8(self.key.open(header)?).map_err(|_| Error::VaultMismatch)?;
        if !opaque(&vault)
            || self
                .state
                .vault
                .as_ref()
                .is_some_and(|known| *known != vault)
        {
            return Err(Error::VaultMismatch);
        }
        let mut records = Records::new();
        report.reused = 0;
        let known: BTreeMap<_, _> = self
            .state
            .base
            .values()
            .map(|item| (item.file(), item))
            .collect();

        for (file, data) in files {
            if file == "vault.age" {
                continue;
            }
            // The vault header is always opened first. Only reuse a record
            // when its exact ciphertext and its outer identity still match
            // the last authenticated snapshot for this same library.
            let item = if let Some(previous) = known.get(file).copied().filter(|_| {
                self.state.vault.as_ref() == Some(&vault)
                    && self
                        .state
                        .verified
                        .get(file)
                        .is_some_and(|hash| *hash == format!("{:x}", Sha256::digest(data)))
            }) {
                report.reused += 1;
                previous.clone()
            } else {
                let (owner, item): (String, Record) =
                    serde_json::from_slice(&self.key.open(data)?)?;
                if owner != vault || item.file() != *file {
                    return Err(Error::VaultMismatch);
                }
                item
            };
            item.validate()?;
            self.path(&item.path)?;
            if records.insert(item.path.clone(), item).is_some() {
                return Err(Error::Integrity);
            }
        }
        if self
            .state
            .base
            .iter()
            .any(|(path, v)| records.get(path).is_none_or(|r| r.id != v.id))
        {
            return Err(Error::VaultMismatch);
        }
        Ok((vault, records))
    }

    // Keep hashing a large source or downloaded part interruptible.
    // Publication and local commit still complete as one operation.
    fn transfer_digest(&self, path: &Path) -> Result<String> {
        use std::io::Read;
        let mut file = File::open(path)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0u8; 256 << 10];
        loop {
            self.control.running()?;
            let n = file.read(&mut buffer)?;
            if n == 0 {
                return Ok(format!("{:x}", hash.finalize()));
            }
            hash.update(&buffer[..n]);
        }
    }
    // Persist every allocated object ID before the first network write.
    // Group small files but cap each batch's hashing work for large videos.
    fn stage(&mut self, paths: &[String], report: &mut Report) -> Result<usize> {
        let mut dirty = false;
        let mut bytes = 0u64;
        let mut count = 0;
        for path in paths.iter().take(128) {
            self.control.running()?;
            count += 1;
            if kind(path) != Some(Kind::Media) || self.mode(path) == Policy::Off {
                continue;
            }
            let source = self.path(path)?;
            let (len, stamp) = media_stamp(&source)?;
            let sha = match self.state.cached.get(path) {
                Some((size, time, sha)) if *size == len && *time == stamp => sha.clone(),
                _ => {
                    bytes = bytes.saturating_add(len);
                    let sha = self.transfer_digest(&source)?;
                    self.state
                        .cached
                        .insert(path.clone(), (len, stamp, sha.clone()));
                    sha
                }
            };
            if self.state.excluded_purges.get(path) == Some(&sha) {
                continue;
            }
            if !self
                .state
                .base
                .get(path)
                .and_then(|item| item.media.as_ref())
                .is_some_and(|a| a.sha == sha)
                && !self.state.uploads.get(path).is_some_and(|a| a.sha == sha)
            {
                self.state.uploads.insert(
                    path.clone(),
                    Asset {
                        sha,
                        size: len,
                        object: id(),
                    },
                );
                dirty = true;
            }
            if bytes >= 256 << 20 {
                break;
            }
        }
        if dirty {
            self.save()?;
            report.upload_checkpoints += 1;
        }
        Ok(count)
    }
    fn scan(
        &mut self,
        media: Option<&dyn MediaStore>,
        report: &mut Report,
        remote: &Records,
        aliases: &mut BTreeMap<String, String>,
    ) -> Result<Records> {
        let mut local = self.state.base.clone();
        let mut files = vec![];
        walk(&self.root, &self.root, &mut files)?;
        *aliases = align_sidecars(&mut files, remote)?;
        let mut remaining = files.as_slice();
        while !remaining.is_empty() {
            let batch = if media.is_some() {
                self.stage(remaining, report)?
            } else {
                remaining.len()
            };
            let (paths, rest) = remaining.split_at(batch);
            remaining = rest;
            for path in paths.iter().cloned() {
                self.control.running()?;
                let p = self.path(aliases.get(&path).unwrap_or(&path))?;
                let mut item = local
                    .get(&path)
                    .cloned()
                    .unwrap_or_else(|| Record::new(&path));
                match kind(&path) {
                    Some(Kind::Document) => {
                        let value = read_document(&p)?;
                        validate(&path, &value)?;
                        item.document = Some(value);
                    }
                    Some(Kind::Media) if self.mode(&path) != Policy::Off && media.is_some() => {
                        let (len, stamp, sha) =
                            self.state.cached.get(&path).ok_or(Error::LocalIo)?;
                        if media_stamp(&p)? != (*len, *stamp) {
                            return Err(Error::Conflict);
                        }
                        if self.state.excluded_purges.get(&path) == Some(sha) {
                            continue;
                        }
                        if item.media.as_ref().is_none_or(|a| &a.sha != sha) {
                            let asset = self
                                .state
                                .uploads
                                .get(&path)
                                .filter(|a| &a.sha == sha && a.size == *len)
                                .cloned()
                                .ok_or(Error::Integrity)?;
                            let checkpoint = self.work.join(format!("{}.upload", asset.object));
                            guard_link(&checkpoint)?;
                            let backend = media.ok_or(Error::NeedsMedia)?;
                            match backend.put(&asset.object, &p, &checkpoint) {
                                Err(Error::RemoteChanged) => {
                                    // A previous MOVE might have succeeded before a lost reply.
                                    let verify = self.work.join(format!("{}.verify", asset.object));
                                    guard_link(&verify)?;
                                    backend.get(&asset.object, &verify, asset.size)?;
                                    if self.transfer_digest(&verify)? != asset.sha {
                                        return Err(Error::Integrity);
                                    }
                                    fs::remove_file(verify)?;
                                }
                                Err(
                                    error @ (Error::Network
                                    | Error::NeedsMedia
                                    | Error::Auth
                                    | Error::Quota
                                    | Error::RateLimit
                                    | Error::Unsupported
                                    | Error::NotFound),
                                ) => {
                                    report.deferred.insert(path.clone(), error.to_string());
                                    continue;
                                }
                                result => result?,
                            }
                            if self.transfer_digest(&p)? != asset.sha {
                                return Err(Error::Conflict);
                            }
                            item.media = Some(asset);
                            report.uploaded += 1;
                        }
                    }
                    _ => continue,
                }
                if item.deleted.is_some() && self.state.base.get(&path) == Some(&item) {
                    // An offline or excluded folder can still have the original.
                    // Only an explicit restore revives an unchanged tombstone.
                    continue;
                }
                item.deleted = None;
                if self.state.pending.contains_key(&path)
                    && self.state.base.get(&path) != Some(&item)
                {
                    // The item changed after the user reviewed the action.
                    // Withdraw only that stale request so a retry can sync
                    // the new content instead of rejecting every future scan.
                    self.state.pending.remove(&path);
                    self.save()?;
                    return Err(Error::Conflict);
                }
                local.insert(path, item);
            }
        }
        local.extend(self.state.pending.clone());
        Ok(local)
    }
    /// A device can miss the entire trash window. Its known active file
    /// must not turn into a fresh upload at the next scan. Keep a recoverable
    /// local copy, independently of any edited version saved as a conflict.
    fn apply_late_purge(
        &mut self,
        path: &str,
        disk_name: &str,
        local: Option<&Record>,
        report: &mut Report,
    ) -> Result<()> {
        let file = &self.path(disk_name)?;
        let before = local
            .filter(|r| !r.purged())
            .or_else(|| self.state.base.get(path).filter(|r| !r.purged()));
        if is_media(path) && self.mode(path) == Policy::Off {
            if let Some(media) = before.and_then(|record| record.media.as_ref()) {
                self.state
                    .excluded_purges
                    .insert(path.to_owned(), media.sha.clone());
            }
            return Ok(());
        }
        let excluded = self.state.excluded_purges.get(path);
        if file.try_exists()? && (before.is_some() || excluded.is_some()) {
            let (bytes, stamp) = media_stamp(file)?;
            let sha256 = digest(file)?;
            let matches = if let Some(previous) = before {
                if let Some(asset) = previous.media.as_ref() {
                    asset.sha == sha256 && asset.size == bytes
                } else {
                    matches_disk(file, Some(previous))?
                }
            } else {
                excluded == Some(&sha256)
            };
            if !matches {
                // For instance, a changed video needs Wi-Fi to publish
                // a conflict copy before this path may be moved.
                return Err(Error::Conflict);
            }
            let receipt = Receipt {
                path: disk_name.to_owned(),
                bytes,
                sha256,
                removed: now(),
                cloud_cleanup: true,
            };
            let staged = receipt.stage(&self.work.join("local-trash"))?;
            if self.path(disk_name)? != *file || media_stamp(file)? != (bytes, stamp) {
                return Err(Error::Conflict);
            }
            staged.park(file)?;
            report.local_recoveries += 1;
            report.applied += 1;
        }
        self.state.excluded_purges.remove(path);
        Ok(())
    }

    pub fn sync(
        &mut self,
        git: &mut dyn ConfigStore,
        media: Option<&dyn MediaStore>,
        initialize: bool,
    ) -> Result<Report> {
        let mut report = Report::default();
        let mut local = None;
        let mut aliases = BTreeMap::new();
        for _ in 0..3 {
            self.control.running()?;
            let checkout = git.pull()?;
            let fresh = checkout.is_none();
            let mut files = checkout.unwrap_or_default();
            let (vault, remote) = if fresh {
                if !initialize || self.state.vault.is_some() {
                    return Err(Error::VaultMismatch);
                }
                let vault = id();
                files.insert("vault.age".into(), self.key.seal(vault.as_bytes())?);
                (vault, Records::new())
            } else {
                self.unpack(&files, &mut report)?
            };
            if local.is_none() {
                local = Some(self.scan(media, &mut report, &remote, &mut aliases)?);
            }
            let current = local.as_ref().ok_or(Error::LocalIo)?;
            let merged = reconcile(&self.state.base, current, &remote)?;
            if report
                .deferred
                .keys()
                .any(|path| merged.get(path) != self.state.base.get(path))
            {
                // Do not advance the common ancestor past a pending local edit.
                return Err(Error::Conflict);
            }
            let mut names = BTreeSet::new();
            for path in merged.keys() {
                if !names.insert(path.to_lowercase()) {
                    return Err(Error::Conflict);
                }
            }
            self.control.running()?;
            if merged != remote || fresh {
                for (name, item) in &merged {
                    item.validate()?;
                    if Some(item) != remote.get(name) {
                        let data = serde_json::to_vec(&(&vault, item))?;
                        files.insert(item.file(), self.key.seal(&data)?);
                    }
                }
                self.control.running()?;
                match git.publish(&files) {
                    Err(Error::RemoteChanged) => continue,
                    result => result?,
                }
                report.published = true;
            }
            for (path, item) in &merged {
                let disk_name = aliases.get(path).unwrap_or(path);
                let old = current.get(path);
                if item.purged() {
                    self.apply_late_purge(path, disk_name, old, &mut report)?;
                    if let Some(asset) = self.state.base.get(path).and_then(|r| r.media.as_ref()) {
                        if self.state.pending.get(path).is_some_and(Record::purged) {
                            self.state.cleanup.insert(asset.object.clone());
                        }
                    }
                    let parked = self.work.join(format!("{}.trash", item.id));
                    guard_link(&parked)?;
                    if parked.exists() {
                        fs::remove_file(parked)?;
                    }
                    continue;
                }
                let p = self.path(disk_name)?;
                self.state.excluded_purges.remove(path);
                if item.deleted.is_some() {
                    if p.exists() && (item.document.is_some() || self.mode(path) != Policy::Off) {
                        let prior = self
                            .state
                            .base
                            .get(path)
                            .filter(|_| self.state.pending.contains_key(path))
                            .or(old);
                        if !matches_disk(&p, prior)? {
                            return Err(Error::Conflict);
                        }
                        let parked = self.work.join(format!("{}.trash", item.id));
                        guard_link(&parked)?;
                        fs::rename(&p, parked)?;
                        report.applied += 1;
                    }
                } else if let Some(doc) = &item.document {
                    if p.exists() && matches_disk(&p, Some(item))? {
                        continue;
                    }
                    if p.exists() && !matches_disk(&p, old)? {
                        return Err(Error::Conflict);
                    }
                    fs::create_dir_all(p.parent().ok_or(Error::InvalidPath)?)?;
                    if path.to_ascii_lowercase().ends_with(".nxs") {
                        nx_core::write_sidecar(&p, &serde_json::to_vec(doc)?)
                            .map_err(|_| Error::InvalidDocument)?;
                    } else {
                        atomic(&p, &serde_json::to_vec(doc)?)?;
                    }
                    report.applied += 1;
                } else if let Some(ref asset) = item.media {
                    let parked = self.work.join(format!("{}.trash", item.id));
                    guard_link(&parked)?;
                    if !p.exists() && parked.exists() && digest(&parked)? == asset.sha {
                        fs::create_dir_all(p.parent().ok_or(Error::InvalidPath)?)?;
                        fs::rename(parked, &p)?;
                        report.applied += 1;
                    }
                    if p.exists()
                        && self.mode(path) != Policy::Off
                        && old.is_some_and(|r| r.media != item.media)
                    {
                        if !matches_disk(&p, old)? {
                            return Err(Error::Conflict);
                        }
                        let replaced = self.work.join(format!("{}.previous", id()));
                        fs::rename(&p, replaced)?;
                        report.applied += 1;
                    }
                }
            }
            self.state.vault = Some(vault);
            self.state.verified = files
                .iter()
                .filter(|(name, _)| name.as_str() != "vault.age")
                .map(|(name, data)| (name.clone(), format!("{:x}", Sha256::digest(data))))
                .collect();
            self.state.base = merged;
            self.state.pending.clear();
            self.state
                .uploads
                .retain(|path, _| report.deferred.contains_key(path) || media.is_none());
            self.save()?;
            let mut outstanding = BTreeMap::new();
            for (path, item) in &self.state.base {
                self.control.running()?;
                if item.deleted.is_some() {
                    if !item.purged() {
                        report.trash.push(path.clone());
                    }
                    continue;
                }
                report.items.push(path.clone());
                if item.conflict.is_some() {
                    report.conflicts.push(path.clone());
                }
                let Some(asset) = &item.media else { continue };
                let target = self.path(path)?;
                if target.try_exists()? {
                    continue;
                }
                fs::create_dir_all(target.parent().ok_or(Error::InvalidPath)?)?;
                let requested = self.state.requested.get(path) == Some(&asset.object);
                if let Some(store) =
                    media.filter(|_| requested || self.mode(path) == Policy::Offline)
                {
                    match self.download(path, store) {
                        Ok(()) => {
                            report.downloaded += 1;
                            continue;
                        }
                        Err(Error::Paused) => return Err(Error::Paused),
                        Err(error) => {
                            report.deferred.insert(path.clone(), error.to_string());
                        }
                    }
                }
                if requested {
                    outstanding.insert(path.clone(), asset.object.clone());
                }
                report.online.push(path.clone());
            }
            if outstanding != self.state.requested {
                self.state.requested = outstanding;
                self.save()?;
            }
            if let Some(backend) = media.filter(|_| !self.control.no_wifi()) {
                for object in self.state.cleanup.clone() {
                    if !self
                        .state
                        .base
                        .values()
                        .any(|r| r.media.as_ref().is_some_and(|a| a.object == object))
                    {
                        backend.remove(&object)?;
                    }
                    self.state.cleanup.remove(&object);
                    self.save()?;
                }
            }
            return Ok(report);
        }
        Err(Error::RemoteChanged)
    }
    fn asset(&self, path: &str) -> Result<&Asset> {
        self.state
            .base
            .get(path)
            .filter(|r| r.deleted.is_none())
            .and_then(|r| r.media.as_ref())
            .ok_or(Error::NotFound)
    }
    pub(super) fn request_download(&mut self, path: &str) -> Result<()> {
        let object = self.asset(path)?.object.clone();
        if self.path(path)?.try_exists()? {
            return Err(Error::Conflict);
        }
        self.state.requested.insert(path.into(), object);
        self.save()
    }
    pub fn download(&self, path: &str, media: &dyn MediaStore) -> Result<()> {
        let asset = self.asset(path)?;
        let p = self.path(path)?;
        if p.exists() {
            return if self.transfer_digest(&p)? == asset.sha {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        let part = self.work.join(format!("{}.part", asset.object));
        guard_link(&part)?;
        // A complete part can survive a lost response, a process exit or a
        // local naming conflict. Reuse it only against the authenticated record.
        let ready = if part.try_exists()? {
            let info = part.metadata()?;
            if !info.is_file() {
                return Err(Error::InvalidPath);
            }
            if info.len() >= asset.size {
                if info.len() == asset.size && self.transfer_digest(&part)? == asset.sha {
                    true
                } else {
                    fs::remove_file(&part)?;
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        if !ready {
            media.get(&asset.object, &part, asset.size)?;
            guard_link(&part)?;
            if part.metadata()?.len() != asset.size || self.transfer_digest(&part)? != asset.sha {
                fs::remove_file(part)?;
                return Err(Error::Integrity);
            }
        }
        // Check ancestors again after the network call. Use a no-replace
        // rename where supported, including volumes without hard links.
        let target = self.path(path)?;
        fs::create_dir_all(target.parent().ok_or(Error::InvalidPath)?)?;
        fs::OpenOptions::new().write(true).open(&part)?.sync_all()?;
        let mut staged = tempfile::TempPath::try_from_path(part)?;
        staged.disable_cleanup(true);
        staged.persist_noclobber(target).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                Error::Conflict
            } else {
                Error::LocalIo
            }
        })?;
        Ok(())
    }
    pub fn evict(&mut self, path: &str, media: &dyn MediaStore) -> Result<()> {
        let asset = self.asset(path)?;
        if self.mode(path) == Policy::Offline {
            return Err(Error::Conflict);
        }
        let p = self.path(path)?;
        let check = self.work.join(format!("{}.verify", asset.object));
        guard_link(&check)?;
        media.get(&asset.object, &check, asset.size)?;
        let valid = self.transfer_digest(&check)? == asset.sha;
        fs::remove_file(check)?;
        if !valid {
            return Err(Error::Integrity);
        }
        if self.transfer_digest(&p)? != asset.sha {
            return Err(Error::Conflict);
        }
        if self.state.requested.remove(path).is_some() {
            self.save()?;
        }
        self.control.allowed()?;
        fs::remove_file(p)?;
        Ok(())
    }
}

fn read_document(path: &Path) -> Result<Value> {
    let bytes = read_limited(File::open(path)?, LIMIT)?;
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("nxs"))
    {
        nx_core::sidecar_value(&bytes).map_err(|_| Error::InvalidDocument)
    } else {
        Ok(serde_json::from_slice(&bytes)?)
    }
}

fn matches_disk(path: &Path, item: Option<&Record>) -> Result<bool> {
    let Some(item) = item else { return Ok(false) };
    if let Some(ref doc) = item.document {
        let value = read_document(path)?;
        return Ok(&value == doc);
    }
    if let Some(ref media) = item.media {
        return Ok(digest(path)? == media.sha);
    }
    Ok(false)
}

impl LibrarySync {
    pub fn keep_conflict(&mut self, path: &str) -> Result<()> {
        let mut record = self.state.base.get(path).cloned().ok_or(Error::NotFound)?;
        if record.deleted.is_some() || record.conflict.take().is_none() {
            return Err(Error::Conflict);
        }
        self.state.pending.insert(path.to_owned(), record);
        self.save()
    }
    pub fn save_document(&self, path: &str, text: &str) -> Result<()> {
        if kind(path) != Some(Kind::Document) || path.to_ascii_lowercase().ends_with(".nxs") {
            return Err(Error::InvalidPath);
        }
        let value: Value = serde_json::from_str(text)?;
        validate(path, &value)?;
        let p = self.path(path)?;
        fs::create_dir_all(p.parent().ok_or(Error::InvalidPath)?)?;
        if p.exists() {
            validate(path, &read_document(&p)?)?;
        }
        atomic(&p, &serde_json::to_vec(&value)?)
    }
    pub fn policies(&self) -> &BTreeMap<String, Policy> {
        &self.state.folders
    }
    pub(crate) fn edit_target(&self, path: &str) -> Result<PathBuf> {
        if kind(path) != Some(Kind::Media) {
            return Err(Error::InvalidPath);
        }
        let file = self.path(path)?;
        if !file.is_file()
            && !self
                .state
                .base
                .get(path)
                .is_some_and(|r| r.media.is_some() && r.deleted.is_none())
        {
            return Err(Error::NotFound);
        }
        fs::create_dir_all(file.parent().ok_or(Error::InvalidPath)?)?;
        Ok(file)
    }
}

/// Check local changes without opening files or making a network request.
pub(crate) fn local_revision(root: &Path) -> Result<[u8; 32]> {
    let mut paths = vec![];
    walk(root, root, &mut paths)?;
    paths.sort_unstable();
    let mut hash = Sha256::new();
    for path in paths {
        let m = root.join(&path).metadata()?;
        hash.update(path.as_bytes());
        hash.update(m.len().to_le_bytes());
        let modified = m
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        hash.update(modified.as_nanos().to_le_bytes());
    }
    Ok(hash.finalize().into())
}

//! User-selected checkpoints for other devices. The local undo journal
//! stays on this device and may contain private captions or locations.
use crate::{
    bounded,
    catalog::{empty_document, stamp, Catalog},
    relative,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) const FIELDS: [&str; 4] = ["adjust", "crop", "orientation", "styleId"];
const PAGE: usize = 12;
const LIMIT: u64 = 512 << 10;

pub(super) fn appearance(document: &Value) -> Value {
    let mut out = json!({});
    for key in FIELDS {
        if let Some(v) = document.get(key) {
            out[key] = v.clone();
        }
    }
    out
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Version {
    schema: u8,
    group: String,
    name: String,
    created: u64,
    settings: Value,
}
impl Version {
    // The sync store writes a JSON value back with its own object key order.
    // Always derive the immutable name from recursively sorted, validated fields.
    fn file_name(&self) -> Result<String> {
        let mut value = serde_json::to_value(self)?;
        value.sort_all_objects();
        let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&value)?));
        Ok(format!("{:016}-{}.json", self.created, &hash[..32]))
    }

    fn validate(&self, group: &str) -> Result<()> {
        ensure!(
            self.schema == 1
                && (1..=253_402_300_799_999).contains(&self.created)
                && self.group == group
                && self.settings == appearance(&self.settings),
            "Invalid portable version"
        );
        ensure!(
            !self.name.trim().is_empty()
                && self.name.chars().count() <= 100
                && !self.name.chars().any(char::is_control),
            "Enter a version name of up to 100 characters"
        );
        let mut doc = empty_document();
        for key in FIELDS {
            if let Some(v) = self.settings.get(key) {
                doc[key] = v.clone();
            }
        }
        nx_core::guard_document(&serde_json::to_value(self)?)?;
        nx_core::decode_sidecar(doc.clone())?;
        nx_core::sidecar_bytes(&doc)?;
        Ok(())
    }
}

// Bind each Restore button to the library item, its current edits, and
// the exact checkpoint the user reviewed. A refresh invalidates stale actions.
fn review(path: &str, current: &Value, bytes: &[u8]) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&(path, current))?);
    hash.update(bytes);
    Ok(format!("{:x}", hash.finalize()))
}

fn version_file(name: &str) -> bool {
    let Some((time, hash)) = name.strip_suffix(".json").and_then(|n| n.split_once('-')) else {
        return false;
    };
    time.len() == 16
        && time.bytes().all(|b| b.is_ascii_digit())
        && hash.len() == 32
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Catalog {
    // Use the complete content of every original. Files may be renamed and
    // timestamps can change in transit. No local paths enter this document.
    fn version_group(&self, side: &str, running: &impl Fn() -> bool) -> Result<String> {
        let mut query=self.db.prepare("SELECT path,format,size,mtime FROM file WHERE sidecar=? AND format NOT IN ('Video','Audio')")?;
        let mut rows = query.query([side])?;
        let mut members = Vec::new();
        let mut buffer = vec![0u8; 256 << 10];
        while let Some(row) = rows.next()? {
            let original = relative(&self.root, &row.get::<_, String>(0)?)?;
            let kind: String = row.get(1)?;
            let size: u64 = row.get(2)?;
            let modified: i64 = row.get(3)?;
            let unchanged = || -> Result<bool> {
                Ok(original.is_file()
                    && stamp(&original)? == modified
                    && original.metadata()?.len() == size)
            };
            ensure!(unchanged()?, "An original changed. Refresh the library.");
            let mut hash = Sha256::new();
            let mut file = fs::File::open(&original)?;
            let mut bytes = 0;
            loop {
                ensure!(running(), "Cancelled");
                let n = file.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                bytes += n as u64;
                hash.update(&buffer[..n]);
            }
            ensure!(
                bytes == size && unchanged()?,
                "An original changed. Refresh the library."
            );
            members.push((kind, format!("{:x}", hash.finalize())));
        }
        ensure!(!members.is_empty(), "Select a photo");
        members.sort();
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&members)?)
        ))
    }

    pub(super) fn portable_versions(
        &self,
        path: &str,
        action: &str,
        name: &str,
        token: &str,
        offset: usize,
        running: impl Fn() -> bool,
    ) -> Result<Value> {
        let (side, doc) = self.asset(path)?;
        let group = self.version_group(&side, &running)?;
        let directory = format!("presets/versions/{group}");
        let folder = relative(&self.root, &directory)?;
        if action == "savePortable" {
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
            let version = Version {
                schema: 1,
                name: name.trim().into(),
                group: group.clone(),
                created: now,
                settings: appearance(&doc),
            };
            version.validate(&group)?;
            let bytes = serde_json::to_vec(&version)?;
            ensure!(bytes.len() as u64 <= LIMIT, "Version is too large");
            let item = format!("{directory}/{}", version.file_name()?);
            ensure!(
                self.asset(path)?.1 == doc,
                "The photo changed. Refresh versions."
            );
            fs::create_dir_all(&folder)?;
            let mut temp = tempfile::NamedTempFile::new_in(&folder)?;
            temp.write_all(&bytes)?;
            temp.as_file().sync_all()?;
            ensure!(running(), "Cancelled");
            temp.persist_noclobber(relative(&self.root, &item)?)?;
        }
        let read = |id: &str| -> Result<(Version, String)> {
            ensure!(version_file(id), "Invalid portable version");
            let target = relative(&self.root, &format!("{directory}/{id}"))?;
            ensure!(target.is_file(), "Missing portable version");
            let bytes = bounded(&target, LIMIT)?;
            let version: Version = serde_json::from_slice(&bytes)?;
            version.validate(&group)?;
            ensure!(
                id == version.file_name()?,
                "Portable version content changed"
            );
            Ok((version, review(path, &doc, &bytes)?))
        };
        if action == "restorePortable" {
            let (version, expected) =
                read(name).context("Refresh portable versions before restoring")?;
            ensure!(
                token == expected,
                "The photo or version changed. Refresh versions."
            );
            ensure!(running(), "Cancelled");
            self.edit(
                &[path.to_owned()],
                &json!({"expected":doc,"settings":version.settings}),
                "portable",
            )?;
            return Ok(Value::Null);
        }
        let mut files = vec![];
        if folder.try_exists()? {
            for entry in fs::read_dir(&folder)? {
                ensure!(running(), "Cancelled");
                let entry = entry?;
                if let Ok(id) = entry.file_name().into_string() {
                    if version_file(&id) && entry.file_type()?.is_file() {
                        files.push(id);
                    }
                }
            }
        }
        files.sort_unstable_by(|a, b| b.cmp(a));
        let mut items = vec![];
        let mut invalid = 0;
        for id in files.iter().skip(offset).take(PAGE) {
            match read(id) {
                Ok((v, token)) => {
                    items.push(json!({"id":id,"name":v.name,"created":v.created,"token":token}))
                }
                Err(_) => invalid += 1,
            }
        }
        Ok(
            json!({"root":self.root,"path":path,"items":items,"invalid":invalid,
            "offset":offset,"more":files.len()>offset.saturating_add(PAGE),"pageSize":PAGE}),
        )
    }
}

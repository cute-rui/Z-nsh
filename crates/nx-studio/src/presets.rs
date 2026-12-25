//! Adjustment sets are portable edits. Keep file names separate from the
//! embedded display name so both sides of a sync conflict can be reviewed.
use crate::{bounded, catalog::Catalog, relative};
use anyhow::{ensure, Context, Result};
use nx_contract::Nxa;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const PAGE: usize = 12;
const LIMIT: u64 = 8 << 20;

fn filename(root: &Path, file: &str) -> Result<PathBuf> {
    ensure!(
        !file.contains('/') && file.to_ascii_lowercase().ends_with(".nxa"),
        "Choose an adjustment set"
    );
    relative(root, &format!("presets/{file}"))
}

fn files(root: &Path) -> Result<Vec<String>> {
    let dir = relative(root, "presets")?;
    let mut files = vec![];
    if dir.try_exists()? {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if let Ok(name) = entry.file_name().into_string() {
                if entry.file_type()?.is_file() && filename(root, &name).is_ok() {
                    files.push(name);
                }
            }
        }
    }
    files.sort_by_cached_key(|f| (f.to_lowercase(), f.clone()));
    Ok(files)
}

pub(super) fn list(root: &Path, query: &str, offset: usize) -> Result<Value> {
    let needle = query.trim().to_lowercase();
    let mut items = files(root)?;
    items.retain(|f| f.to_lowercase().contains(&needle));
    let total = items.len();
    let start = offset.min(total.saturating_sub(1)) / PAGE * PAGE;
    Ok(
        json!({"root":root,"query":query,"offset":start,"total":total,
        "pageSize":PAGE,"items":&items[start..(start+PAGE).min(total)]}),
    )
}

pub(super) struct Preset {
    path: PathBuf,
    bytes: Vec<u8>,
    parsed: Nxa,
    pub patch: Value,
}
impl Preset {
    pub fn read(root: &Path, file: &str) -> Result<Self> {
        let path = filename(root, file)?;
        ensure!(path.is_file(), "Refresh adjustment sets");
        let bytes = bounded(&path, LIMIT)?;
        let parsed = Nxa::from_json(std::str::from_utf8(&bytes)?)?;
        ensure!(!parsed.is_read_only(), "Newer adjustment set");
        let mut patch: Value = serde_json::from_str(&parsed.to_json()?)?;
        nx_core::guard_document(&patch)?;
        patch
            .as_object_mut()
            .unwrap()
            .retain(|k, _| matches!(k.as_str(), "adjust" | "styleId"));
        if patch.get("adjust").is_none() {
            patch["adjust"] = json!({});
        }
        Ok(Self {
            path,
            bytes,
            parsed,
            patch,
        })
    }

    pub fn dependencies(&self, root: &Path) -> Result<()> {
        if let Some(style) = &self.parsed.style_id {
            crate::picture::load_grid(root, style, self.patch["adjust"].get("profileGrid"))
                .context("Install the required picture style first")?;
        }
        if let Some(adjust) = &self.parsed.adjust {
            if let Some(space) = adjust
                .extra
                .get("assignIcc")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                crate::color::check_monitor(root, space)
                    .context("Install the required ICC profile first")?;
            }
            if adjust.luts.iter().any(|layer| !layer.bypass) {
                crate::color::layers(root, &mut crate::calibration::Frame::new(1, 1), adjust)
                    .context("Install the required LUTs first")?;
            }
        }
        Ok(())
    }

    // Confirming a batch must fail if sync changed a preset, a target's
    // adjustments, or the members of a selected sequence in the meantime.
    pub fn review(
        &self,
        catalog: &Catalog,
        paths: &[String],
        running: impl Fn() -> bool,
    ) -> Result<Value> {
        ensure!(!paths.is_empty(), "Select a photo");
        let mut digest = Sha256::new();
        digest.update(serde_json::to_vec(&self.path)?);
        digest.update(Sha256::digest(&self.bytes));
        let mut groups = BTreeSet::new();
        for path in paths {
            ensure!(running(), "Cancelled");
            let (side, doc) = catalog.asset(path)?;
            digest.update(serde_json::to_vec(&(path, &side, &doc))?);
            groups.insert(side);
        }
        let mut fields = vec![];
        for (key, value) in self.patch["adjust"].as_object().unwrap() {
            let text = value.to_string();
            fields.push(if text.chars().count() <= 120 {
                format!("{key} = {text}")
            } else {
                key.clone()
            });
        }
        let mut required = vec![];
        if let Some(adjust) = &self.parsed.adjust {
            if let Some(profile) = adjust
                .extra
                .get("assignIcc")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                required.push(profile);
            }
            required.extend(
                adjust
                    .luts
                    .iter()
                    .filter(|layer| !layer.bypass)
                    .map(|layer| layer.path.as_str()),
            );
        }
        Ok(
            json!({"token":format!("{:x}",digest.finalize()),"groups":groups.len(),
            "name":self.parsed.name,"fields":fields,"style":self.parsed.style_id,"required":required,
            "problem":self.dependencies(&catalog.root).err().map(|e|e.to_string())}),
        )
    }
}

impl Catalog {
    pub(super) fn save_preset(
        &self,
        source: &str,
        name: &str,
        replace: Option<&Preset>,
    ) -> Result<()> {
        let (_, doc) = self.asset(source)?;
        let (path, mut value) = if let Some(old) = replace {
            (
                old.path.clone(),
                serde_json::from_slice::<Value>(&old.bytes)?,
            )
        } else {
            ensure!(
                crate::rename::valid(name) && name.trim() == name,
                "Choose a valid adjustment set name"
            );
            let file = format!("{name}.nxa");
            let key = file.to_lowercase();
            ensure!(
                !files(&self.root)?.iter().any(|n| n.to_lowercase() == key),
                "This set already exists. Review it before replacing."
            );
            (
                filename(&self.root, &file)?,
                json!({"schema":1,"name":name}),
            )
        };
        value["adjust"] = doc.get("adjust").cloned().unwrap_or(json!({}));
        if let Some(style) = doc.get("styleId") {
            value["styleId"] = style.clone();
        } else {
            value.as_object_mut().unwrap().remove("styleId");
        }
        nx_core::guard_document(&value)?;
        let bytes = Nxa::from_json(&value.to_string())?.to_json()?;
        ensure!(bytes.len() as u64 <= LIMIT, "Adjustment set is too large");
        let folder = path.parent().unwrap();
        fs::create_dir_all(folder)?;
        let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
        tmp.write_all(bytes.as_bytes())?;
        tmp.as_file().sync_all()?;
        if let Some(old) = replace {
            ensure!(
                !path.is_symlink() && bounded(&path, LIMIT)? == old.bytes,
                "Refresh adjustment sets"
            );
            tmp.persist(path)?;
        } else {
            tmp.persist_noclobber(path)?;
        }
        Ok(())
    }
}

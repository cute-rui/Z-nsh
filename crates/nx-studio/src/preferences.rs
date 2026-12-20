//! Portable settings contain no application launch paths, device records or accounts.
use crate::{bounded, catalog::Catalog, install, relative};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};

/// The complete allowlist for the Android SAF export. Do not put network,
/// account or camera identifiers in this type.
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct PhoneSettings {
    pub version: u32,
    pub language: String,
    pub quality: u8,
    pub reserve: u32,
    pub count: u32,
    pub interval: u32,
    pub grid: bool,
}
impl PhoneSettings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && matches!(self.language.as_str(), "English" | "中文" | "日本語")
                && (1..=5).contains(&self.quality)
                && self.reserve <= 1_048_576
                && (1..=10_000).contains(&self.count)
                && (1..=86_400).contains(&self.interval),
            "Invalid companion preferences"
        );
        Ok(())
    }
}
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub version: u32,
    pub language: String,
    pub thumbnails: u32,
    pub info: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub panel: Vec<String>,
    pub grid: String,
    pub gap: u32,
    pub color_space: String,
    pub monitor: String,
    pub relative: bool,
    pub color_thumbnails: bool,
    pub printer: String,
    pub shortcuts: BTreeMap<String, String>,
    pub seconds: u32,
    pub loop_show: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub companion: Option<PhoneSettings>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            version: 1,
            language: "English".into(),
            thumbnails: 148,
            info: false,
            panel: vec![],
            grid: "Grid".into(),
            gap: 9,
            color_space: "Source".into(),
            monitor: String::new(),
            relative: false,
            color_thumbnails: false,
            printer: String::new(),
            shortcuts: BTreeMap::new(),
            seconds: 4,
            loop_show: false,
            companion: None,
        }
    }
}
impl Preferences {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.version == 1, "Unknown settings version");
        let mut fields = BTreeSet::new();
        ensure!(
            self.panel.len() <= 64
                && self.panel.iter().all(|k| (1..=32).contains(&k.len())
                    && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && fields.insert(k)),
            "Invalid metadata panel"
        );
        if let Some(settings) = &self.companion {
            settings.validate()?;
        }
        ensure!(
            matches!(self.language.as_str(), "English" | "中文" | "日本語"),
            "Unsupported language"
        );
        ensure!(
            (80..=256).contains(&self.thumbnails)
                && self.gap <= 32
                && matches!(self.grid.as_str(), "Grid" | "List" | "Map")
                && (1..=3600).contains(&self.seconds),
            "Invalid display settings"
        );
        ensure!(
            matches!(
                self.color_space.as_str(),
                "Source" | "sRGB" | "Adobe RGB" | "ProPhoto RGB" | "Display P3" | "BT.2020"
            ),
            "Unsupported output space"
        );
        let mut used = BTreeSet::new();
        ensure!(self.shortcuts.len() <= 512, "Too many shortcuts");
        for (cmd, key) in &self.shortcuts {
            ensure!(
                !cmd.is_empty() && cmd.len() <= 80 && key.len() <= 60 && !key.trim().is_empty(),
                "Invalid binding"
            );
            ensure!(
                used.insert(key.trim().to_lowercase()),
                "Duplicate keyboard shortcut"
            );
        }
        nx_core::guard_document(&serde_json::to_value(self)?)?;
        Ok(())
    }
    pub fn from_path(path: &Path) -> Result<Self> {
        ensure!(!path.is_symlink(), "Settings links are unsupported");
        let data: Self = serde_json::from_slice(&bounded(path, 256 << 10)?)?;
        data.validate()?;
        Ok(data)
    }
}
fn new_file(path: &Path, bytes: &[u8]) -> Result<()> {
    ensure!(
        path.is_absolute() && !path.try_exists()?,
        "Choose a new output file"
    );
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Expected a directory")?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;
    Ok(())
}
fn template_name(name: &str) -> Result<String> {
    ensure!(
        !name.trim().is_empty() && !name.contains(['/', '\\']),
        "Enter a template name"
    );
    Ok(format!("presets/metadata-{name}.json"))
}
const FIELDS: &[&str] = &[
    "title",
    "sublocation",
    "city",
    "province",
    "country",
    "contactEmail",
    "event",
    "sceneCodes",
    "author",
    "rights",
    "subject",
    "caption",
    "headline",
    "gps",
    "captureTime",
    "rating",
    "label",
    "protect",
];
fn template(data: &Value) -> Result<()> {
    let patch = data.as_object().context("Expected metadata fields")?;
    ensure!(
        !patch.is_empty() && patch.keys().all(|k| FIELDS.contains(&k.as_str())),
        "Select supported metadata fields"
    );
    nx_core::guard_document(data)?;
    let mut test = crate::catalog::empty_document();
    for (key, v) in patch {
        if !v.is_null() {
            test[key] = v.clone();
        }
    }
    nx_core::sidecar_bytes(&test)?;
    Ok(())
}

impl Catalog {
    pub fn preferences(&self) -> Result<Preferences> {
        let path = relative(&self.root, "settings/workstation.json")?;
        if path.try_exists()? {
            Preferences::from_path(&path)
        } else {
            Ok(Preferences::default())
        }
    }
    pub fn save_preferences(&self, prefs: &Preferences, export: Option<&Path>) -> Result<()> {
        prefs.validate()?;
        let data = serde_json::to_vec_pretty(prefs)?;
        if let Some(path) = export {
            ensure!(
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json")),
                "Use a JSON destination"
            );
            return new_file(path, &data);
        }
        let path = relative(&self.root, "settings/workstation.json")?;
        if path.try_exists()? {
            Preferences::from_path(&path)?;
        }
        fs::create_dir_all(path.parent().unwrap())?;
        install(&path, &data)
    }
    pub fn save_metadata(&self, name: &str, patch: &Value) -> Result<()> {
        template(patch)?;
        let path = relative(&self.root, &template_name(name)?)?;
        fs::create_dir_all(path.parent().unwrap())?;
        install(
            &path,
            &serde_json::to_vec_pretty(&json!({"version":1,"fields":patch}))?,
        )
    }
    pub fn metadata_template(&self, name: &str) -> Result<Value> {
        let path = relative(&self.root, &template_name(name)?)?;
        let value: Value = serde_json::from_slice(&bounded(&path, 256 << 10)?)?;
        ensure!(value["version"] == 1, "Unknown metadata template");
        template(&value["fields"])?;
        Ok(value["fields"].clone())
    }
    pub fn export_table(&self, paths: &[String], dest: &Path, columns: &str) -> Result<usize> {
        self.export_table_reporting(paths, dest, columns, |_, _| true)
    }
    pub(crate) fn export_table_reporting(
        &self,
        paths: &[String],
        dest: &Path,
        columns: &str,
        progress: impl Fn(usize, usize) -> bool,
    ) -> Result<usize> {
        let mut fields = vec![];
        for key in columns.split(',').map(str::trim) {
            ensure!(
                FIELDS.contains(&key)
                    || [
                        "path", "format", "camera", "lens", "shot_at", "iso", "aperture",
                        "exposure", "focal", "width", "height"
                    ]
                    .contains(&key),
                "Unsupported export column"
            );
            if !fields.contains(&key) {
                fields.push(key);
            }
        }
        let delimiter = match dest.extension().and_then(|s| s.to_str()) {
            Some("csv") => ",",
            Some("txt") => "\t",
            _ => anyhow::bail!("Choose a .csv or .txt path"),
        };
        let mut text = fields.join(delimiter);
        text.push_str("\r\n");
        // A nullable OR predicate makes SQLite scan the entire catalog for
        // each selected row. Keep the full export and indexed lookup separate.
        let mut query = self.db.prepare(if paths.is_empty() {
            "SELECT path,format,exif,document FROM file WHERE ?1 IS NULL ORDER BY path"
        } else {
            "SELECT path,format,exif,document FROM file WHERE path=?1"
        })?;
        let mut count = 0;
        let selected: Vec<Option<&str>> = if paths.is_empty() {
            vec![None]
        } else {
            paths.iter().map(|p| Some(p.as_str())).collect()
        };
        for source in selected {
            let mut rows = query.query([source])?;
            while let Some(row) = rows.next()? {
                let exif: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
                let doc: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
                let mut values = Vec::new();
                for key in &fields {
                    let mut value = match *key {
                        "path" => row.get::<_, String>(0)?,
                        "format" => row.get::<_, String>(1)?,
                        k => match doc.get(k).or_else(|| exif.get(k)) {
                            None | Some(Value::Null) => String::new(),
                            Some(Value::String(s)) => s.to_owned(),
                            Some(v) => v.to_string(),
                        },
                    };
                    if value.trim_start().starts_with(['=', '+', '@', '-']) {
                        value.insert(0, '\'');
                    }
                    values.push(format!("\"{}\"", value.replace('"', "\"\"")));
                }
                text.push_str(&values.join(delimiter));
                text.push_str("\r\n");
                count += 1;
                if count % 32 == 0 {
                    ensure!(progress(count, paths.len()), "Cancelled");
                }
                ensure!(text.len() <= 64 << 20, "Select a smaller set of files");
            }
        }
        ensure!(progress(count, count), "Cancelled");
        new_file(dest, text.as_bytes())?;
        Ok(count)
    }
}

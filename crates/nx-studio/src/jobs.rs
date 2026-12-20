//! Durable per-file output jobs and verified imports.
use crate::{catalog::Catalog, hash, imaging::Output, install, relative};
use anyhow::{ensure, Context, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize)]
pub struct Export {
    pub source: String,
    pub destination: PathBuf,
    pub options: Output,
    pub document: Value,
}

fn component(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty() && !value.starts_with('.') && !value.contains(['\\', '/', ':', '\0']),
        "Invalid filename"
    );
    Ok(())
}

fn available(path: &Path) -> Result<PathBuf> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .context("Invalid name")?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .context("Missing file extension")?;
    let mut dest = path.to_owned();
    for i in 2..=100_002 {
        if !dest.try_exists()? && !dest.is_symlink() {
            return Ok(dest);
        }
        dest = path.with_file_name(format!("{stem}_{i}.{ext}"));
    }
    anyhow::bail!("Too many existing copies")
}

pub(crate) fn verified_stage(input: &Path, dest: &Path) -> Result<tempfile::NamedTempFile> {
    let mut tmp = tempfile::NamedTempFile::new_in(dest.parent().context("Missing folder")?)?;
    let mut source = fs::File::open(input)?;
    std::io::copy(&mut source, &mut tmp)?;
    tmp.as_file().sync_all()?;
    ensure!(
        hash(input)? == hash(tmp.path())?,
        "Copy verification failed"
    );
    Ok(tmp)
}
fn verified_copy(input: &Path, dest: &Path) -> Result<()> {
    verified_stage(input, dest)?.persist_noclobber(dest)?;
    Ok(())
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Collision {
    #[default]
    Rename,
    Skip,
    Replace,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Import {
    pub source: PathBuf,
    pub backup: Option<PathBuf>,
    pub folder: String,
    pub template: String,
    pub edits: Value,
    pub collision: Collision,
    pub card: String,
    pub preset: String,
    #[serde(skip_serializing)]
    pub confirmed: bool,
}
#[derive(Default)]
struct SourceGroup {
    files: Vec<PathBuf>,
    sidecars: Vec<PathBuf>,
}

impl SourceGroup {
    fn destinations(&self, root: &Path, plan: &Import, seq: usize) -> Result<Vec<PathBuf>> {
        ensure!(self.sidecars.len() <= 1, "Ambiguous sidecars on source");
        let input = &self.files[0];
        let metadata = super::catalog::metadata(input)?;
        let date = metadata["shot_at"]
            .as_str()
            .and_then(|s| s.get(..10))
            .unwrap_or("undated")
            .replace(':', "-");
        let camera = metadata["camera"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .replace(['/', '\\', ':'], "-");
        let stem = input
            .file_stem()
            .and_then(|v| v.to_str())
            .context("Invalid source filename")?;
        let filename = nx_contract::render_name(
            if plan.template.is_empty() {
                "{stem}"
            } else {
                &plan.template
            },
            stem,
            &date,
            seq as u64,
        )?;
        component(&filename)?;
        let folder =
            nx_contract::render_subdir(&plan.folder.replace("{card}", &plan.card), &date, &camera)?;
        let parent = if folder.is_empty() {
            root.to_path_buf()
        } else {
            relative(root, &folder)?
        };
        for i in 1..=100_000 {
            let base = if i == 1 {
                filename.clone()
            } else {
                format!("{filename}_{i}")
            };
            let mut dest = Vec::new();
            for file in &self.files {
                let ext = file
                    .extension()
                    .and_then(|s| s.to_str())
                    .context("Missing extension")?;
                let target = relative(&parent, &format!("{base}.{ext}"))?;
                if target.try_exists()? && !same_file(file, &target)? {
                    match plan.collision {
                        Collision::Skip => return Ok(vec![]),
                        Collision::Rename => break,
                        Collision::Replace => {
                            ensure!(plan.confirmed, "Review replacement before importing")
                        }
                    }
                }
                ensure!(!dest.contains(&target), "Duplicate source extension");
                dest.push(target);
            }
            if dest.len() == self.files.len() {
                return Ok(dest);
            }
        }
        anyhow::bail!("Too many existing copies")
    }
}
fn same_file(a: &Path, b: &Path) -> Result<bool> {
    Ok(b.is_file() && a.metadata()?.len() == b.metadata()?.len() && hash(a)? == hash(b)?)
}

impl Import {
    fn collect(&self) -> Result<Vec<SourceGroup>> {
        ensure!(
            self.source.is_absolute() && self.source.is_dir(),
            "Source volume is unavailable"
        );
        if self.folder.contains("{card}") {
            component(&self.card)?;
            ensure!(!self.card.contains(['{', '}']), "Invalid card label");
        }
        let mut pending = vec![self.source.canonicalize()?];
        let mut groups = BTreeMap::<PathBuf, SourceGroup>::new();
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let ty = entry.file_type()?;
                if ty.is_symlink() || entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                if ty.is_dir() {
                    pending.push(entry.path());
                } else if ty.is_file() {
                    let path = entry.path();
                    let sidecar = path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("nxs"));
                    if !sidecar && super::catalog::format(&path).is_none() {
                        continue;
                    }
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .context("Invalid filename")?;
                    let group = groups
                        .entry(dir.join(stem.to_ascii_lowercase()))
                        .or_default();
                    if sidecar {
                        group.sidecars.push(path);
                    } else {
                        group.files.push(path);
                    }
                }
            }
        }
        let mut result = Vec::new();
        for mut group in groups.into_values().filter(|g| !g.files.is_empty()) {
            group
                .files
                .sort_by_key(|p| (super::catalog::format(p) != Some("JPEG"), p.clone()));
            result.push(group);
        }
        Ok(result)
    }
    pub fn summary(&self) -> Result<Value> {
        let list = self.collect()?;
        let mut bytes = 0;
        let mut count = 0;
        for file in list.iter().flat_map(|g| &g.files) {
            bytes += file.metadata()?.len();
            count += 1;
        }
        Ok(json!({"files":count,"bytes":bytes}))
    }
}

impl Catalog {
    pub fn import(
        &mut self,
        plan: &Import,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Value> {
        self.import_plan(plan, None, progress)
    }

    // Android places each explicitly shared stream in its own temporary directory.
    // Pass individual copies to the verified importer, never scan the shared cache.
    pub fn import_shared(
        &mut self,
        paths: &[String],
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Value> {
        ensure!(
            (1..=64).contains(&paths.len()),
            "Choose up to 64 shared files"
        );
        let mut groups = Vec::new();
        let mut source = PathBuf::new();
        let mut seen = std::collections::BTreeSet::new();
        for path in paths {
            let file = Path::new(path);
            let dir = file.parent().context("Missing share cache")?;
            let cache = dir.parent().context("Missing share cache")?;
            let name = file
                .file_name()
                .and_then(|s| s.to_str())
                .context("Missing share name")?;
            component(name)?;
            ensure!(
                cache.ends_with("nsh-shared-files")
                    && file.is_absolute()
                    && file.is_file()
                    && !file.is_symlink()
                    && !dir.is_symlink()
                    && !cache.is_symlink()
                    && (source.as_os_str().is_empty() || source == cache)
                    && seen.insert(file.canonicalize()?)
                    && !name.chars().any(char::is_control)
                    && file.metadata()?.len() <= 256 << 20
                    && matches!(
                        super::catalog::format(file),
                        Some("JPEG" | "PNG" | "TIFF" | "WebP" | "BMP" | "RAW" | "HEIF" | "Video")
                    ),
                "Unavailable or unsupported shared file"
            );
            source = cache.to_owned();
            groups.push(SourceGroup {
                files: vec![file.to_owned()],
                sidecars: vec![],
            });
        }
        let plan = Import {
            source,
            folder: "Pictures/Shared/{date}".into(),
            template: "{stem}".into(),
            ..Default::default()
        };
        self.import_plan(&plan, Some(groups), progress)
    }

    fn import_plan(
        &mut self,
        plan: &Import,
        selected: Option<Vec<SourceGroup>>,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Value> {
        let src = plan.source.canonicalize()?;
        ensure!(
            !self.root.starts_with(&src) && !src.starts_with(&self.root),
            "Choose a source outside the library"
        );
        let backup = plan.backup.as_ref().map(fs::canonicalize).transpose()?;
        if let Some(ref backup) = backup {
            ensure!(
                backup.is_dir()
                    && !backup.starts_with(&self.root)
                    && !backup.starts_with(&src)
                    && !self.root.starts_with(backup)
                    && !src.starts_with(backup),
                "Choose an independent backup destination"
            );
        }
        let mut edits = plan.edits.clone();
        ensure!(
            edits.is_null() || edits.is_object(),
            "Enter an object of import edits"
        );
        if !plan.preset.is_empty() {
            ensure!(!plan.preset.contains('/'), "Choose an adjustment set name");
            let file = relative(&self.root, &format!("presets/{}.nxa", plan.preset))?;
            let data = String::from_utf8(crate::bounded(&file, 8 << 20)?)?;
            let preset = nx_contract::Nxa::from_json(&data)?;
            ensure!(!preset.is_read_only(), "Newer adjustment set");
            let preset: Value = serde_json::from_str(&preset.to_json()?)?;
            edits["adjust"] = preset["adjust"].clone();
            if let Some(style) = preset.get("styleId") {
                edits["styleId"] = style.clone();
            }
        }
        if edits.is_object() {
            let mut sample = crate::catalog::empty_document();
            crate::catalog::merge(&mut sample, &edits)?;
            nx_core::sidecar_bytes(&sample)?;
        }
        let groups = match selected {
            Some(groups) => groups,
            None => plan.collect()?,
        };
        let total = groups.iter().map(|g| g.files.len()).sum::<usize>();
        let mut entries = vec![];
        let mut imported = vec![];
        for (index, group) in groups.iter().enumerate() {
            if !progress(entries.len(), total) {
                break;
            }
            let destinations = match group.destinations(&self.root, plan, index + 1) {
                Ok(d) => d,
                Err(e) => {
                    for _ in &group.files {
                        entries.push(json!({"state":"failed","error":e.to_string()}));
                    }
                    continue;
                }
            };
            if destinations.is_empty() {
                for input in &group.files {
                    entries.push(json!({"index":index,"name":input.file_name().and_then(|s|s.to_str()),"state":"skipped"}));
                }
                continue;
            }
            for (input, dest) in group.files.iter().zip(destinations) {
                let result = (|| -> Result<Option<String>> {
                    let relative_path = dest
                        .strip_prefix(&self.root)?
                        .to_str()
                        .context("Invalid destination")?
                        .replace(std::path::MAIN_SEPARATOR, "/");
                    let exists = dest.try_exists()?;
                    let replace = exists && !same_file(input, &dest)?;
                    if replace {
                        ensure!(
                            plan.collision == Collision::Replace && plan.confirmed,
                            "Review replacement before importing"
                        );
                        // Do not silently attach the old photo's metadata to a new exposure.
                        let (side, _) = self.asset(&relative_path)?;
                        let side = relative(&self.root, &side)?;
                        if side.try_exists()? {
                            ensure!(
                                group
                                    .sidecars
                                    .first()
                                    .is_some_and(|s| same_file(s, &side).unwrap_or(false)),
                                "Existing edits differ. Use Rename to preserve both exposures."
                            );
                        } else {
                            ensure!(
                                group.sidecars.is_empty(),
                                "Use Rename to import this sidecar separately."
                            );
                        }
                    }
                    let mut targets = vec![];
                    if let Some(b) = &backup {
                        targets.push(relative(b, &relative_path)?);
                    }
                    if !exists {
                        targets.push(dest.clone());
                    }
                    for target in targets {
                        fs::create_dir_all(target.parent().unwrap())?;
                        let out = target.with_extension("nxs");
                        ensure!(!out.is_symlink(), "Unexpected sidecar link");
                        if let Some(side) = group.sidecars.first() {
                            if !out.try_exists()? {
                                let data = super::bounded(side, 256 << 10)?;
                                let doc = nx_core::sidecar_value(&data)?;
                                nx_core::guard_document(&doc)?;
                                nx_core::decode_sidecar(doc)?;
                                verified_copy(side, &out)?;
                            } else {
                                ensure!(same_file(side, &out)?, "Sidecar conflict");
                            }
                        }
                        if target.try_exists()? {
                            ensure!(
                                same_file(input, &target)?,
                                "Backup already contains a different file"
                            );
                        } else {
                            verified_copy(input, &target)?;
                        }
                    }
                    if replace {
                        let staged = verified_stage(input, &dest)?;
                        let id = self.move_to_trash(&relative_path)?;
                        if let Err(error) = staged.persist_noclobber(&dest) {
                            self.restore_local(&id).context(
                                "Original retained in local trash. Restore it before retrying.",
                            )?;
                            return Err(error.into());
                        }
                    }
                    Ok((!exists || replace).then_some(relative_path))
                })();
                entries.push(match result {
                    Ok(Some(path)) => {
                        imported.push(path.clone());
                        json!({"path":path,"state":"imported"})
                    }
                    Ok(None) => json!({"index":index,"state":"duplicate"}),
                    Err(e) => json!({"index":index,"state":"failed","error":e.to_string()}),
                });
            }
        }
        let failed = entries
            .iter()
            .filter(|row| row["state"] == "failed")
            .count();
        let report = json!({"files":entries,"imported":imported.len(),"total":total,"failed":failed,"cancelled":entries.len()<total});
        install(
            &self.root.join(".znsh/import-report.json"),
            &serde_json::to_vec_pretty(&report)?,
        )?;
        self.scan(|_| true)?;
        if !imported.is_empty() && edits.is_object() {
            self.edit_immediate(&imported, &edits)?;
        }
        Ok(report)
    }

    fn output_job(
        &self,
        source: &str,
        folder: &Path,
        pattern: &str,
        seq: u64,
        options: &Output,
    ) -> Result<Export> {
        ensure!(folder.is_absolute(), "Choose an absolute output directory");
        let (_, document) = self.asset(source)?;
        let shot: String = self.db.query_row(
            "SELECT coalesce(shot_at,'undated') FROM file WHERE path=?",
            [source],
            |r| r.get(0),
        )?;
        let date = shot.get(..10).unwrap_or(&shot).replace(':', "-");
        let stem = Path::new(source)
            .file_stem()
            .and_then(|s| s.to_str())
            .context("Invalid source filename")?;
        let name = nx_contract::render_name(
            if pattern.is_empty() {
                "{stem}"
            } else {
                pattern
            },
            stem,
            &date,
            seq,
        )?;
        component(&name)?;
        let destination = folder.join(format!("{name}.{}", options.extension()?));
        Ok(Export {
            source: source.into(),
            destination,
            options: options.clone(),
            document,
        })
    }

    pub fn enqueue(
        &self,
        paths: &[String],
        folder: &Path,
        pattern: &str,
        options: &Output,
    ) -> Result<()> {
        self.create_jobs(paths, folder, pattern, options)
            .map(|_| ())
    }
    pub(crate) fn create_jobs(
        &self,
        paths: &[String],
        folder: &Path,
        pattern: &str,
        options: &Output,
    ) -> Result<Vec<i64>> {
        self.queue_outputs(paths, folder, pattern, options, |_| Ok(()))
    }
    pub(crate) fn queue_outputs(
        &self,
        paths: &[String],
        folder: &Path,
        pattern: &str,
        options: &Output,
        compose: impl Fn(&mut Export) -> Result<()>,
    ) -> Result<Vec<i64>> {
        let mut ids = vec![];
        let tx = self.db.unchecked_transaction()?;
        for (i, path) in paths.iter().enumerate() {
            let mut job = self.output_job(path, folder, pattern, i as u64 + 1, options)?;
            compose(&mut job)?;
            tx.prepare_cached(
                "INSERT INTO task(kind,state,progress,request) VALUES('export','queued',0,?)",
            )?
            .execute([serde_json::to_string(&job)?])?;
            ids.push(tx.last_insert_rowid());
        }
        tx.commit()?;
        Ok(ids)
    }
    pub fn jobs(&self) -> Result<Value> {
        job_list(&self.db)
    }
    pub fn change_job(&self, id: i64, retry: bool) -> Result<()> {
        ensure!(self.db.execute("UPDATE task SET state=?,error_code=NULL WHERE id=? AND state IN ('failed','interrupted','cancelled')",
            params![if retry{"queued"}else{"skipped"},id])?==1,"Task cannot be changed");
        Ok(())
    }
    pub fn run_queue(&self, progress: impl FnMut(usize, usize) -> bool) -> Result<usize> {
        let _lease = crate::background::lease(&self.root)?;
        let ids = self
            .db
            .prepare("SELECT id FROM task WHERE state='queued' AND kind='export' ORDER BY id")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        execute(&self.db, &self.root, &ids, progress)
    }
}
pub(crate) fn job_list(db: &rusqlite::Connection) -> Result<Value> {
    let mut statement=db.prepare("SELECT id,kind,state,progress,error_code,json_extract(request,'$.source'),json_extract(request,'$.destination')
        FROM task WHERE kind='export' ORDER BY CASE state WHEN 'running' THEN 0 WHEN 'queued' THEN 1 ELSE 2 END,id DESC LIMIT 100")?;
    let rows=statement.query_map([],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,
        "progress":r.get::<_,i64>(3)?,"error":r.get::<_,Option<String>>(4)?,"source":r.get::<_,String>(5)?,"destination":r.get::<_,String>(6)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!(rows))
}
pub(crate) fn execute(
    db: &rusqlite::Connection,
    root: &Path,
    ids: &[i64],
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<usize> {
    let mut done = 0;
    for (i, id) in ids.iter().enumerate() {
        if !progress(i, ids.len()) {
            let tx = db.unchecked_transaction()?;
            for pending in &ids[i..] {
                tx.execute("UPDATE task SET state='cancelled',progress=0 WHERE id=? AND kind='export' AND state='queued'",[pending])?;
            }
            tx.commit()?;
            break;
        }
        if db.execute("UPDATE task SET state='running',progress=1 WHERE id=? AND kind='export' AND state='queued'",[id])?!=1{continue}
        let result = (|| {
            let text: String =
                db.query_row("SELECT request FROM task WHERE id=?", [id], |r| r.get(0))?;
            let job: Export = serde_json::from_str(&text)?;
            let dest = available(&job.destination)?;
            crate::background::render(root, &job, &dest, || progress(i, ids.len()))?;
            Ok::<PathBuf, anyhow::Error>(dest)
        })();
        match result {
            Err(e) => {
                db.execute(
                    "UPDATE task SET state=?,progress=0,error_code=? WHERE id=?",
                    params![
                        if e.to_string() == "Cancelled" {
                            "cancelled"
                        } else {
                            "failed"
                        },
                        e.to_string(),
                        id
                    ],
                )?;
            }
            Ok(path) => {
                done += 1;
                db.execute("UPDATE task SET state='completed',progress=100,error_code=NULL,request=json_set(request,'$.destination',?) WHERE id=?",
                    params![path.to_str().context("Invalid output path")?,id])?;
            }
        }
    }
    Ok(done)
}

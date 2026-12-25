//! Incremental SQLite index. Authoritative edits stay beside the original.
use crate::{
    bounded,
    imaging::{self, Output},
    install, relative,
};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Filter {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub addressed: Vec<String>,
    pub folder: String,
    pub children: bool,
    pub query: String,
    pub format: String,
    pub rating: Option<i64>,
    pub label: Option<i64>,
    pub protected: Option<bool>,
    pub iptc: Option<bool>,
    pub sort: String,
    pub descending: bool,
    pub camera: String,
    pub lens: String,
    pub since: String,
    pub until: String,
    pub offset: usize,
    pub album: String,
}

pub struct Catalog {
    pub(crate) root: PathBuf,
    pub(crate) db: Connection,
    pub(crate) cache: PathBuf,
    pub(crate) preview_input: Option<imaging::PreviewInput>,
}
pub(crate) fn stamp(path: &Path) -> Result<i64> {
    Ok(path
        .metadata()?
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(i64::MAX as u128) as i64)
}
pub(crate) fn format(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "mpo" => Some("JPEG"),
        "nef" | "nrw" | "nefx" | "dng" | "arw" | "cr2" | "cr3" | "raf" | "orf" | "rw2" => {
            Some("RAW")
        }
        "heif" | "heic" => Some("HEIF"),
        "png" => Some("PNG"),
        "webp" => Some("WebP"),
        "bmp" => Some("BMP"),
        "tif" | "tiff" => Some("TIFF"),
        "mov" | "mp4" | "m4v" | "avi" | "mkv" => Some("Video"),
        "wav" => Some("Audio"),
        _ => None,
    }
}
pub fn empty_document() -> Value {
    json!({"schema":2,"editor":"Z-nsh/2"})
}

fn read_doc(path: &Path) -> Result<Value> {
    if !path.try_exists()? {
        return Ok(empty_document());
    }
    let doc = nx_core::sidecar_value(&bounded(path, 256 << 10)?)?;
    nx_core::guard_document(&doc)?;
    nx_core::decode_sidecar(doc.clone())?;
    Ok(doc)
}

pub(crate) fn metadata(path: &Path) -> Result<Value> {
    let mut head = [0; 65536];
    let mut file = fs::File::open(path)?;
    let n = file.read(&mut head)?;
    let digest = format!("{:x}", Sha1::digest(&head[..n]));
    let (w, h) = image::image_dimensions(path).unwrap_or_default();
    let mut record = json!({"width":w,"height":h,"sha1_head":digest});
    if path.metadata()?.len() > 500_000_000 {
        return Ok(record);
    }
    let mut stream = BufReader::new(fs::File::open(path)?);
    if let Ok(exif) = exif::Reader::new().read_from_container(&mut stream) {
        use exif::{In, Tag};
        crate::locations::embedded(&exif, &mut record);
        for (key, tag) in [
            ("camera", Tag::Model),
            ("serial", Tag::BodySerialNumber),
            ("lens", Tag::LensModel),
            ("shot_at", Tag::DateTimeOriginal),
            ("make", Tag::Make),
            ("aperture", Tag::FNumber),
            ("whiteBalance", Tag::WhiteBalance),
            ("exposure", Tag::ExposureTime),
            ("scene", Tag::SceneCaptureType),
            ("program", Tag::ExposureProgram),
            ("mode", Tag::ExposureMode),
            ("compensation", Tag::ExposureBiasValue),
            ("metering", Tag::MeteringMode),
            ("distance", Tag::SubjectDistance),
            ("focusRange", Tag::SubjectDistanceRange),
            ("equivalent", Tag::FocalLengthIn35mmFilm),
            ("light", Tag::LightSource),
            ("colorSpace", Tag::ColorSpace),
            ("software", Tag::Software),
            ("lensMake", Tag::LensMake),
            ("orientation", Tag::Orientation),
            ("contrast", Tag::Contrast),
            ("saturation", Tag::Saturation),
            ("sharpness", Tag::Sharpness),
            ("flash", Tag::Flash),
            ("digitalZoom", Tag::DigitalZoomRatio),
            ("gpsLatitude", Tag::GPSLatitude),
            ("gpsLongitude", Tag::GPSLongitude),
            ("gpsLatitudeRef", Tag::GPSLatitudeRef),
            ("gpsLongitudeRef", Tag::GPSLongitudeRef),
        ] {
            if let Some(field) = exif.get_field(tag, In::PRIMARY) {
                let val = field.display_value().with_unit(&exif).to_string();
                let v = val.trim_matches('"');
                if key == "shot_at" && v.len() >= 10 && v.as_bytes().get(4) == Some(&b':') {
                    record[key] = json!(v.replacen(':', "-", 2));
                } else {
                    record[key] = json!(v);
                }
            }
        }
        if let Some(iso) = exif
            .get_field(Tag::PhotographicSensitivity, In::PRIMARY)
            .and_then(|f| f.value.get_uint(0))
        {
            record["iso"] = json!(iso)
        }
        for (key, tag) in [("shutter", Tag::ExposureTime), ("focal", Tag::FocalLength)] {
            if let Some(exif::Value::Rational(v)) =
                exif.get_field(tag, In::PRIMARY).map(|f| &f.value)
            {
                if let Some(r) = v.first() {
                    record[key] = json!(r.to_f64());
                }
            }
        }
    }
    Ok(record)
}

pub(crate) fn subdir(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = parent.join(name);
    ensure!(
        !path.is_symlink(),
        "Unexpected symbolic link in library data"
    );
    fs::create_dir_all(&path)?;
    Ok(path)
}

impl Catalog {
    pub fn open(root: &Path) -> Result<Self> {
        Self::open_with_cache(root, Path::new(""))
    }
    pub fn open_with_cache(root: &Path, base: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        ensure!(root.is_dir(), "Select a library directory");
        let state = subdir(&root, ".znsh")?;
        let path = state.join("library.db");
        ensure!(!path.is_symlink(), "Unexpected link for library.db");
        let db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!(
            version <= 5,
            "Newer library.db. Open this library with an updated workstation."
        );
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;",
        )?;
        if version < 5 {
            if db.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table'",
                [],
                |r| r.get::<_, i64>(0),
            )? > 0
            {
                let backup = state.join(format!("library-v{version}.db"));
                ensure!(
                    !backup.exists() && !backup.is_symlink(),
                    "Backup already exists"
                );
                db.backup("main", backup, None)?;
            }
            let tx = db.unchecked_transaction()?;
            if version == 0 {
                tx.execute_batch(include_str!("catalog.sql"))?;
            }
            if version < 2 {
                tx.execute_batch(include_str!("catalog-v2.sql"))?;
            }
            if version < 3 {
                tx.execute_batch(include_str!("catalog-v3.sql"))?;
            }
            // Refresh grouped camera, metering and lens fields on the next refresh.
            tx.execute_batch("UPDATE file SET mtime=-1; PRAGMA user_version=5;")?;
            tx.commit()?;
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS recovered(id INTEGER PRIMARY KEY, path TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS saved_version(
                sidecar TEXT PRIMARY KEY, originals TEXT NOT NULL, settings TEXT NOT NULL);
            UPDATE event_log SET path=NULL WHERE path IS NOT NULL;
            DELETE FROM event_log WHERE id <= (SELECT coalesce(max(id),0)-256 FROM event_log);
            CREATE TRIGGER IF NOT EXISTS trim_event_log AFTER INSERT ON event_log
            BEGIN DELETE FROM event_log WHERE id <= NEW.id-256; END;",
        )?;
        if let Ok(_lease) = crate::background::lease(&root) {
            db.execute(
                "UPDATE task SET state='interrupted' WHERE kind='export' AND state='running'",
                [],
            )?;
        }
        let cache = crate::cache::directory(&root, base)?;
        let library = Self {
            root,
            db,
            cache,
            preview_input: Some(Default::default()),
        };
        library.attach_cache()?;
        library.recover()?;
        Ok(library)
    }

    /// Only open an already initialized library. This connection never runs
    /// migrations, task recovery or sidecar recovery during a foreground edit.
    pub(crate) fn for_previews(root: &Path, cache: PathBuf) -> Result<Self> {
        let state = root.join(".znsh");
        let db_path = state.join("library.db");
        ensure!(
            !state.is_symlink() && !db_path.is_symlink() && !cache.is_symlink(),
            "Unsafe preview folder"
        );
        let db = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
        Ok(Self {
            root: root.into(),
            db,
            cache,
            preview_input: None,
        })
    }

    pub fn scan(&mut self, mut progress: impl FnMut(usize) -> bool) -> Result<usize> {
        self.scan_pages(false, false, |_, n, _| Ok(progress(n)))
    }

    /// Notify the interactive worker only at transaction boundaries. The
    /// last argument is false after pruning and rebuilding derived groups.
    pub(crate) fn scan_pages(
        &mut self,
        rebuild: bool,
        first_by_name: bool,
        progress: impl FnMut(&Self, usize, bool) -> Result<bool>,
    ) -> Result<usize> {
        self.recover()?;
        if let Some(input) = &self.preview_input {
            input.clear();
        }
        if rebuild {
            // Retire cached pixels even if a file was replaced with the same
            // length and timestamp. Old entries are reclaimed on reuse or LRU.
            self.db.execute(
                "INSERT INTO option(name,value) VALUES('image_epoch',1)
                ON CONFLICT(name) DO UPDATE SET value=value+1",
                [],
            )?;
        }
        self.index(None, rebuild, first_by_name, progress)
    }

    /// Check just the selected directory during tethering. Keep subfolders,
    /// sibling albums and their cache state untouched.
    pub fn watch_folder(
        &mut self,
        folder: &str,
        mut progress: impl FnMut(usize) -> bool,
    ) -> Result<Option<usize>> {
        self.recover()?;
        let dir = if folder.is_empty() {
            self.root.clone()
        } else {
            relative(&self.root, folder)?
        };
        let (id, parent, last): (i64, Option<i64>, i64) = self
            .db
            .query_row(
                "SELECT id,parent_id,mtime FROM folder WHERE path=?",
                [folder],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .context("Refresh the library before watching this folder")?;
        if last == stamp(&dir)? {
            return Ok(None);
        }
        self.index(Some((folder, id, parent)), false, false, |_, n, _| {
            Ok(progress(n))
        })
        .map(Some)
    }

    fn index(
        &mut self,
        scope: Option<(&str, i64, Option<i64>)>,
        rebuild: bool,
        first_by_name: bool,
        mut progress: impl FnMut(&Self, usize, bool) -> Result<bool>,
    ) -> Result<usize> {
        let generation: i64 = self.db.query_row(
            "SELECT coalesce(max(generation),0)+1 FROM folder",
            [],
            |r| r.get(0),
        )?;
        let mut pending = vec![scope
            .map(|(path, _, parent)| (path.to_owned(), parent))
            .unwrap_or_default()];
        let mut count = 0;
        while let Some((folder, parent)) = pending.pop() {
            let dir = if folder.is_empty() {
                self.root.clone()
            } else {
                relative(&self.root, &folder)?
            };
            let started = stamp(&dir)?;
            let entries = fs::read_dir(&dir)?;
            let mut sides = HashMap::<String, Vec<String>>::new();
            let mut jpeg = HashMap::<String, String>::new();
            let mut photos = Vec::new();
            let folder_id:i64=self.db.query_row("INSERT INTO folder(path,parent_id,mtime,generation) VALUES(?,?,?,?)
                ON CONFLICT(path) DO UPDATE SET parent_id=excluded.parent_id,mtime=excluded.mtime,generation=excluded.generation RETURNING id",
                params![folder,parent,-1i64,generation],|r|r.get(0))?;
            for (number, entry) in entries.enumerate() {
                // Bound pause latency even in a single large directory.
                if number % 4096 == 0 && !progress(self, count, true)? {
                    anyhow::bail!("Indexing paused")
                }
                let entry = entry?;
                let ty = entry.file_type()?;
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if ty.is_symlink() || name.starts_with('.') {
                    continue;
                }
                let name = if folder.is_empty() {
                    name
                } else {
                    format!("{folder}/{name}")
                };
                if ty.is_dir() {
                    if scope.is_none() {
                        pending.push((name, Some(folder_id)));
                    }
                    continue;
                }
                if !ty.is_file() {
                    continue;
                }
                let file = Path::new(&name);
                let stem = file
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                if file
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("nxs"))
                {
                    sides.entry(stem).or_default().push(name);
                } else if let Some(kind) = format(&file) {
                    if kind == "JPEG" {
                        jpeg.insert(stem.clone(), name.clone());
                    }
                    photos.push((name, stem, kind));
                }
            }
            // Select only the first batch in the same order as SQLite's
            // NOCASE name ordering. No full sort or metadata reads are
            // needed to find the first 48 items in a large, cold folder.
            if first_by_name && count == 0 && photos.len() > 100 {
                photos.select_nth_unstable_by(100, |a, b| {
                    a.0.bytes()
                        .map(|v| v.to_ascii_lowercase())
                        .cmp(b.0.bytes().map(|v| v.to_ascii_lowercase()))
                        .then_with(|| a.0.cmp(&b.0))
                });
            }
            for batch in photos.chunks(100) {
                if !progress(self, count, true)? {
                    anyhow::bail!("Indexing paused")
                }
                // Every batch writes the generation even when nothing changed.
                // Acquire the WAL writer before reading file rows. A preview
                // commit in between would make a deferred snapshot unwritable.
                let tx = self
                    .db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                for (path, stem, kind) in batch {
                    let choices = sides.get(stem);
                    let side = choices.and_then(|v| v.first()).cloned().unwrap_or_else(|| {
                        Path::new(jpeg.get(stem).unwrap_or(path))
                            .with_extension("nxs")
                            .to_string_lossy()
                            .into_owned()
                    });
                    let src = relative(&self.root, path)?;
                    let file = relative(&self.root, &side)?;
                    let mtime = stamp(&src)?;
                    let size = src.metadata()?.len();
                    let stime = if file.try_exists()? { stamp(&file)? } else { 0 };
                    let old=tx.prepare_cached("SELECT mtime,size,sidecar_mtime,exif,document,sidecar,problem FROM file WHERE path=?")?.query_row([path],
                        |r|Ok((r.get::<_,i64>(0)?,r.get::<_,u64>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,Option<String>>(6)?))).optional()?;
                    let ambiguous = choices.is_some_and(|v| v.len() > 1);
                    if !rebuild
                        && old.as_ref().is_some_and(|v| {
                            v.0 == mtime
                                && v.1 == size
                                && v.2 == stime
                                && v.5 == side
                                && v.6.is_none()
                        })
                        && !ambiguous
                    {
                        tx.prepare_cached("UPDATE file SET generation=? WHERE path=?")?
                            .execute(params![generation, path])?;
                        continue;
                    }
                    let exif = match &old {
                        Some(v) if !rebuild && v.0 == mtime && v.1 == size => {
                            serde_json::from_str::<Value>(&v.3)?
                        }
                        _ => metadata(&src)?,
                    };
                    let (doc, problem) = if ambiguous {
                        (empty_document(), Some("Ambiguous sidecars"))
                    } else {
                        match read_doc(&file) {
                            Ok(doc) if doc["schema"].as_u64().unwrap_or_default() > 2 => {
                                (doc, Some("Newer sidecar"))
                            }
                            Ok(doc) => (doc, None),
                            Err(_) => (empty_document(), Some("Invalid sidecar")),
                        }
                    };
                    if let Some(v) = &old {
                        if v.4 != doc.to_string() {
                            tx.execute(
                                "INSERT INTO event_log(kind) VALUES('sidecar-changed')",
                                [],
                            )?;
                        }
                    }
                    let name = src.file_name().unwrap_or_default().to_string_lossy();
                    tx.prepare_cached("INSERT INTO file(folder_id,path,name,stem,size,mtime,format,exif,shot_at,width,height,sha1_head,camera,lens,iso,shutter,focal,sidecar,sidecar_mtime,document,generation,problem,rating,label,protected,iptc)
                        VALUES(?,?,?,?,?,?,?,?,json_extract(?8,'$.shot_at'),json_extract(?8,'$.width'),json_extract(?8,'$.height'),json_extract(?8,'$.sha1_head'),json_extract(?8,'$.camera'),json_extract(?8,'$.lens'),json_extract(?8,'$.iso'),json_extract(?8,'$.shutter'),json_extract(?8,'$.focal'),?,?,?,?,?,json_extract(?11,'$.rating'),json_extract(?11,'$.label'),coalesce(json_extract(?11,'$.protect'),0),?)
                        ON CONFLICT(path) DO UPDATE SET size=excluded.size,mtime=excluded.mtime,exif=excluded.exif,shot_at=excluded.shot_at,width=excluded.width,height=excluded.height,
                        sha1_head=excluded.sha1_head,camera=excluded.camera,lens=excluded.lens,iso=excluded.iso,shutter=excluded.shutter,focal=excluded.focal,sidecar=excluded.sidecar,
                        sidecar_mtime=excluded.sidecar_mtime,document=excluded.document,generation=excluded.generation,problem=excluded.problem,
                        rating=excluded.rating,label=excluded.label,protected=excluded.protected,iptc=excluded.iptc")?.execute(
                        params![folder_id,path,name.as_ref(),stem,size,mtime,kind,exif.to_string(),side,stime,doc.to_string(),generation,problem,nx_core::iptc_keys().any(|key|doc.get(key).is_some())])?;
                }
                count += batch.len();
                tx.commit()?;
            }
            if scope.is_none() {
                self.db.execute(
                    "UPDATE folder SET mtime=? WHERE id=?",
                    params![started, folder_id],
                )?;
            } else {
                // Mark complete only after the derived rows have been updated.
                let tx = self.db.transaction()?;
                Self::finalize(&tx, generation, Some(folder_id))?;
                tx.execute(
                    "UPDATE folder SET mtime=? WHERE id=?",
                    params![started, folder_id],
                )?;
                tx.commit()?;
                progress(self, count, false)?;
                return Ok(count);
            }
        }
        let tx = self.db.transaction()?;
        Self::finalize(&tx, generation, None)?;
        tx.commit()?;
        self.load_albums()?;
        progress(self, count, false)?;
        Ok(count)
    }

    fn finalize(
        tx: &rusqlite::Transaction<'_>,
        generation: i64,
        folder: Option<i64>,
    ) -> Result<()> {
        if let Some(id) = folder {
            tx.execute("DELETE FROM relation WHERE kind='raw-jpeg' AND a_id IN (SELECT id FROM file WHERE folder_id=?)", [id])?;
            tx.execute(
                "DELETE FROM stack WHERE sidecar IN (SELECT sidecar FROM file WHERE folder_id=?)",
                [id],
            )?;
            tx.execute(
                "DELETE FROM file WHERE folder_id=? AND generation<>?",
                params![id, generation],
            )?;
        } else {
            tx.execute("DELETE FROM file WHERE generation<>?", [generation])?;
            tx.execute("DELETE FROM folder WHERE generation<>?", [generation])?;
            tx.execute_batch("DELETE FROM relation WHERE kind='raw-jpeg'; DELETE FROM stack;")?;
        }
        tx.execute("INSERT INTO relation(a_id,b_id,kind) SELECT a.id,b.id,'raw-jpeg' FROM file a JOIN file b ON a.folder_id=b.folder_id AND a.stem=b.stem WHERE a.format='RAW' AND b.format='JPEG' AND (?1 IS NULL OR a.folder_id=?1)",[folder])?;
        tx.execute("UPDATE file SET rating=json_extract(document,'$.rating'), label=json_extract(document,'$.label'), protected=coalesce(json_extract(document,'$.protect'),0),
            iptc=EXISTS(SELECT 1 FROM json_each(file.document) AS field WHERE field.key IN (SELECT value FROM json_each(?2)))
            WHERE ?1 IS NULL OR folder_id=?1", params![folder,serde_json::to_string(&nx_core::iptc_keys().collect::<Vec<_>>())?])?;
        tx.execute(include_str!("stack.sql"), [folder])?;
        Ok(())
    }

    pub fn favorite(&self, folder: &str) -> Result<()> {
        ensure!(
            self.db.execute(
                "UPDATE folder SET favorite=1-favorite WHERE path=?",
                [folder]
            )? == 1,
            "Missing folder"
        );
        Ok(())
    }

    fn load_albums(&self) -> Result<()> {
        let path = relative(&self.root, "albums")?;
        let tx = self.db.unchecked_transaction()?;
        tx.execute("DELETE FROM album", [])?;
        if path.is_dir() {
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                if !entry.file_type()?.is_file()
                    || !entry.file_name().to_string_lossy().ends_with(".json")
                {
                    continue;
                }
                let Ok(v) = serde_json::from_slice::<Value>(&bounded(&entry.path(), 8 << 20)?)
                else {
                    continue;
                };
                if let Some(name) = v["name"].as_str() {
                    tx.execute(
                        "INSERT OR REPLACE INTO album(name,rule_json) VALUES(?,?)",
                        params![name, v.to_string()],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
    pub fn album(&self, name: &str, members: &[String], filter: Option<Filter>) -> Result<()> {
        ensure!(
            !name.contains('/') && !name.trim().is_empty(),
            "Invalid album name"
        );
        let path = relative(&self.root, &format!("albums/{name}.json"))?;
        let data = if let Some(mut criteria) = filter {
            criteria.album.clear();
            criteria.offset = 0;
            json!({"name":name,"filter":criteria})
        } else {
            for item in members {
                self.asset(item)?;
            }
            json!({"name":name,"members":members})
        };
        nx_core::guard_document(&data)?;
        fs::create_dir_all(path.parent().unwrap())?;
        install(&path, &serde_json::to_vec(&data)?)?;
        self.load_albums()
    }

    pub(crate) fn with_selection<T>(
        &self,
        filter: &Filter,
        query: impl FnOnce(&str, &str, &[&dyn rusqlite::ToSql]) -> Result<T>,
    ) -> Result<T> {
        let mut f = filter.clone();
        ensure!(f.addressed.len() <= 48, "Choose up to 48 files");
        let mut members = (!f.addressed.is_empty()).then(|| json!(f.addressed).to_string());
        if !filter.album.is_empty() {
            let rule: String = self.db.query_row(
                "SELECT rule_json FROM album WHERE name=?",
                [&filter.album],
                |r| r.get(0),
            )?;
            let obj: Value = serde_json::from_str(&rule)?;
            if obj["filter"].is_object() {
                f = serde_json::from_value(obj["filter"].clone())?;
                f.offset = filter.offset;
            } else {
                members = Some(obj["members"].to_string())
            }
        }
        let order = match f.sort.as_str() {
            "Rating" => "f.rating",
            "Label" => "f.label",
            "Capture" => "f.shot_at",
            "Modified" => "f.mtime",
            "Size" => "f.size",
            "Type" => "f.format",
            "ISO" => "f.iso",
            "Shutter" => "f.shutter",
            "Focal" => "f.focal",
            _ => "f.name COLLATE NOCASE",
        };
        let direction = if f.descending { "DESC" } else { "ASC" };
        let conditions=" FROM file f JOIN folder d ON f.folder_id=d.id
            WHERE (d.path=?1 OR (?2 AND (?1='' OR substr(d.path,1,length(?1)+1)=?1||'/')))
            AND (?4='' OR f.format=?4)
            AND (?5 IS NULL OR f.rating>=?5) AND (?6 IS NULL OR f.label=?6)
            AND (?7 IS NULL OR f.protected=?7) AND (?8 IS NULL OR f.iptc=?8)
            AND (?9='' OR f.camera=?9) AND (?10='' OR f.lens=?10)
            AND (?11='' OR f.shot_at>=?11) AND (?12='' OR f.shot_at<=?12)
            AND (?3='' OR instr(lower(f.name),lower(?3))>0 OR instr(lower(f.document),lower(?3))>0 OR instr(lower(f.exif),lower(?3))>0)
            AND (?13 IS NULL OR f.path IN (SELECT value FROM json_each(?13)))";
        if members.is_some() {
            f.folder.clear();
            f.children = true;
        }
        if f.until.len() == 10 {
            f.until.push_str(" 23:59:59.999999");
        }
        let args = params![
            f.folder,
            f.children,
            f.query,
            f.format,
            f.rating,
            f.label,
            f.protected,
            f.iptc,
            f.camera,
            f.lens,
            f.since,
            f.until,
            members
        ];
        query(conditions, &format!("{order} {direction},f.path"), args)
    }

    pub(crate) fn matching_paths(&self, filter: &Filter) -> Result<Vec<String>> {
        self.with_selection(filter, |conditions, order, args| {
            let sql = format!("SELECT f.path{conditions} ORDER BY {order} LIMIT 10001");
            let mut statement = self.db.prepare(&sql)?;
            let paths = statement
                .query_map(args, |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            ensure!(
                paths.len() <= 10000,
                "Narrow the search to 10,000 files or fewer"
            );
            Ok(paths)
        })
    }

    pub fn page(&self, filter: &Filter) -> Result<Value> {
        self.with_selection(filter,|conditions,order,args|{
        let total = self
            .db
            .query_row(&format!("SELECT count(*){conditions}"), args, |r| {
                r.get::<_, usize>(0)
            })?;
        let offset = filter.offset.min(total.saturating_sub(1) / 48 * 48);
        let sql=format!("SELECT f.path,f.name,f.size,f.format,f.document,f.exif,f.problem,EXISTS(SELECT 1 FROM file sibling WHERE sibling.folder_id=f.folder_id AND sibling.stem=f.stem
            AND ((f.format='RAW' AND sibling.format='JPEG') OR (f.format='JPEG' AND sibling.format='RAW'))),
            (SELECT members FROM stack WHERE sidecar=f.sidecar),EXISTS(SELECT 1 FROM stack WHERE sidecar=f.sidecar AND cover=f.sidecar),
            (SELECT m.path FROM file m WHERE m.folder_id=f.folder_id AND m.stem=f.stem AND m.format='Audio' AND f.format NOT IN ('Video','Audio') ORDER BY m.path LIMIT 1),
            EXISTS(SELECT 1 FROM saved_version WHERE sidecar=f.sidecar)
            {conditions} ORDER BY {order} LIMIT 48 OFFSET {offset}");
        let mut statement = self.db.prepare(&sql)?;
        let mut cursor = statement.query(args)?;
        let mut files = Vec::new();
        while let Some(row) = cursor.next()? {
            let doc=serde_json::from_str::<Value>(&row.get::<_,String>(4)?)?;
            let exif=serde_json::from_str::<Value>(&row.get::<_,String>(5)?)?;
            let problem=row.get::<_,Option<String>>(6)?;
            let location=problem.is_none().then(||crate::locations::location(&doc,&exif));
            let voice=row.get::<_,Option<String>>(10)?.and_then(|path|{
                let file=relative(&self.root,&path).ok()?;
                if !file.is_file(){return None}
                let url=url::Url::from_file_path(file).ok()?;
                Some(json!({"path":path,"url":url.to_string()}))
            });
            files.push(json!({
                "path":row.get::<_,String>(0)?,"name":row.get::<_,String>(1)?,"bytes":row.get::<_,u64>(2)?,
                "format":row.get::<_,String>(3)?,"edits":doc,"location":location,
                "exif":exif,"problem":problem,"linked":row.get::<_,bool>(7)?,
                "sequence":row.get::<_,Option<usize>>(8)?, "cover":row.get::<_,bool>(9)?,"voice":voice,
                "savedVersion":row.get::<_,bool>(11)?
            }));
        }
        let folders = self
            .db
            .prepare("SELECT path,favorite FROM folder ORDER BY favorite DESC,path")?
            .query_map([], |r| {
                Ok(json!({"path":r.get::<_,String>(0)?,"favorite":r.get::<_,bool>(1)?}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let albums = self
            .db
            .prepare("SELECT name FROM album ORDER BY name")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(
            json!({"root":self.root,"deferred":self.deferred()?,"recovered":self.recovery_notice()?,"heif":crate::heif::available(),"raw":crate::develop::available(),"files":files,"total":total,"offset":offset,"folders":folders,"albums":albums,"cache":self.usage()?,"cacheLimit":self.cache_budget()? >> 20,"cacheDirectory":self.cache}),
        )
        })
    }

    pub(crate) fn asset(&self, path: &str) -> Result<(String, Value)> {
        let (side, doc, error,expected): (String, String, Option<String>,Option<String>) = self.db.query_row(
            "SELECT f.sidecar,f.document,f.problem,p.expected FROM file f LEFT JOIN pending p ON p.sidecar=f.sidecar AND p.action='batch' WHERE f.path=?",
            [path],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?,r.get(3)?)),
        )?;
        if let Some(problem) = error {
            anyhow::bail!(problem)
        }
        ensure!(
            relative(&self.root, path)?.is_file(),
            "Original unavailable"
        );
        let value: Value = serde_json::from_str(&doc)?;
        let disk = read_doc(&relative(&self.root, &side)?)?;
        ensure!(
            disk == value
                || expected
                    .as_deref()
                    .map(serde_json::from_str::<Value>)
                    .transpose()?
                    .as_ref()
                    == Some(&disk),
            "The sidecar changed. Refresh the library first."
        );
        Ok((side, value))
    }

    pub fn deferred(&self) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT coalesce((SELECT value FROM option WHERE name='batch_save'),0)",
            [],
            |r| r.get(0),
        )?)
    }
    pub fn save_mode(&self, batch: bool) -> Result<()> {
        self.recover()?;
        self.db.execute(
            "INSERT OR REPLACE INTO option(name,value) VALUES('batch_save',?)",
            [batch],
        )?;
        Ok(())
    }
    pub fn flush_edits(&self) -> Result<()> {
        self.recover()
    }
    pub(crate) fn recovery_notice(&self) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT path FROM recovered ORDER BY id LIMIT 1", [], |r| {
                r.get(0)
            })
            .optional()?)
    }
    pub(crate) fn acknowledge_recovery(&self, path: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM recovered WHERE path=?", [path])?;
        Ok(())
    }

    /// Each sidecar is staged once, even if both members of a RAW pair are selected.
    pub fn edit(&self, paths: &[String], patch: &Value, action: &str) -> Result<usize> {
        self.edit_reporting(paths, patch, action, |_, _| true)
    }

    pub(crate) fn edit_reporting(
        &self,
        paths: &[String],
        patch: &Value,
        action: &str,
        progress: impl Fn(usize, usize) -> bool,
    ) -> Result<usize> {
        self.apply_changes(
            paths,
            patch,
            action,
            action == "edit" && self.deferred()?,
            progress,
        )
    }

    pub(crate) fn edit_immediate(&self, paths: &[String], patch: &Value) -> Result<usize> {
        self.apply_changes(paths, patch, "edit", false, |_, _| true)
    }

    // A saved version belongs to the original group. Include every image so
    // a replaced RAW cannot silently inherit the companion JPEG's settings.
    fn version_sources(&self, side: &str) -> Result<String> {
        let mut statement = self.db.prepare_cached(
            "SELECT path,format,size,mtime,sha1_head FROM file
             WHERE sidecar=? AND format NOT IN ('Video','Audio')
             ORDER BY format,size,mtime,sha1_head",
        )?;
        let mut cursor = statement.query([side])?;
        let mut sources = Vec::new();
        while let Some(row) = cursor.next()? {
            let path = relative(&self.root, &row.get::<_, String>(0)?)?;
            let kind: String = row.get(1)?;
            let size: u64 = row.get(2)?;
            let modified: i64 = row.get(3)?;
            let head: String = row.get(4)?;
            ensure!(
                path.is_file() && stamp(&path)? == modified && path.metadata()?.len() == size,
                "An original changed. Refresh the library."
            );
            sources.push((kind, size, modified, head));
        }
        ensure!(!sources.is_empty(), "Select a photo");
        Ok(serde_json::to_string(&sources)?)
    }

    fn apply_changes(
        &self,
        paths: &[String],
        patch: &Value,
        action: &str,
        batch: bool,
        progress: impl Fn(usize, usize) -> bool,
    ) -> Result<usize> {
        ensure!(!paths.is_empty(), "Select a file");
        if !batch {
            self.recover()?;
        }
        use crate::versions::{appearance, FIELDS};
        let mut changes = BTreeMap::new();
        let mut versions = BTreeMap::new();
        for (i, path) in paths.iter().enumerate() {
            ensure!(progress(i, paths.len()), "Cancelled");
            let (side, before) = self.asset(path)?;
            if changes.contains_key(&side) || versions.contains_key(&side) {
                continue;
            }
            let mut after = before.clone();
            let mut history_id = None;
            match action {
                "saveVersion" => {
                    let settings = appearance(&before);
                    let sources = self.version_sources(&side)?;
                    versions.insert(side, (sources, settings.to_string()));
                    continue;
                }
                "reset" | "restoreVersion" | "portable" => {
                    let settings = if action == "portable" {
                        ensure!(
                            before == patch["expected"],
                            "The photo changed. Refresh versions."
                        );
                        patch["settings"].clone()
                    } else if action == "restoreVersion" {
                        let (sources, settings): (String, String) = self
                            .db
                            .query_row(
                                "SELECT originals,settings FROM saved_version WHERE sidecar=?",
                                [&side],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?
                            .context("Save a version for each selected photo first")?;
                        ensure!(
                            sources == self.version_sources(&side)?,
                            "The original photo group changed"
                        );
                        let saved: Value = serde_json::from_str(&settings)?;
                        ensure!(saved.is_object(), "Invalid saved version");
                        saved
                    } else {
                        json!({})
                    };
                    for field in FIELDS {
                        if let Some(value) = settings.get(field) {
                            after[field] = value.clone();
                        } else {
                            after.as_object_mut().unwrap().remove(field);
                        }
                    }
                }
                "edit" => {
                    merge(&mut after, patch)?;
                    if patch["hideGps"] == "1" {
                        after.as_object_mut().unwrap().remove("gps");
                    } else if patch["gps"].is_string() {
                        after.as_object_mut().unwrap().remove("hideGps");
                    }
                }
                "paste" => after["adjust"] = patch.clone(),
                "preset" => {
                    after["adjust"] = patch["adjust"].clone();
                    if let Some(style) = patch.get("styleId") {
                        after["styleId"] = style.clone();
                    }
                }
                "undo" | "redo" => {
                    let sql = if action == "undo" {
                        "SELECT id,after_doc,before_doc FROM history WHERE sidecar=? AND applied=1 ORDER BY id DESC LIMIT 1"
                    } else {
                        "SELECT id,before_doc,after_doc FROM history WHERE sidecar=? AND applied=0 ORDER BY id LIMIT 1"
                    };
                    let (id, expected, target): (i64, String, String) = self
                        .db
                        .query_row(sql, [&side], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                        .optional()?
                        .context("No history in this direction")?;
                    ensure!(
                        serde_json::from_str::<Value>(&expected)? == before,
                        "The file changed outside this history"
                    );
                    history_id = Some(id);
                    after = serde_json::from_str(&target)?;
                }
                _ => anyhow::bail!("Unknown editing operation"),
            }
            if history_id.is_none() {
                after["schema"] = json!(2);
                after["editor"] = json!("Z-nsh/2");
            }
            if before == after {
                continue;
            }
            nx_core::sidecar_bytes(&after)?;
            changes.insert(side, (before.to_string(), after.to_string(), history_id));
        }
        // Do not interrupt the journal between commit and recovery.
        ensure!(progress(paths.len(), paths.len()), "Cancelled");
        let tx = self.db.unchecked_transaction()?;
        if action == "saveVersion" {
            for (side, (sources, settings)) in &versions {
                tx.execute("INSERT OR REPLACE INTO saved_version(sidecar,originals,settings) VALUES(?,?,?)",
                    params![side,sources,settings])?;
            }
            tx.commit()?;
            return Ok(versions.len());
        }
        for (side, (before, after, id)) in &changes {
            if batch {
                // Keep the original on-disk precondition while the current
                // preview and the durable journal advance together.
                let updated=tx.execute("INSERT INTO pending(sidecar,expected,target,action) VALUES(?,?,?,'batch')
                    ON CONFLICT(sidecar) DO UPDATE SET target=excluded.target WHERE pending.action='batch' AND pending.target=excluded.expected",
                    params![side,before,after])?;
                ensure!(updated == 1, "Finish pending edits before continuing");
                Self::index_document(&tx, side, after, None)?;
            } else {
                tx.execute("INSERT INTO pending(sidecar,expected,target,history_id,action) VALUES(?,?,?,?,?)",
                    params![side,before,after,id,action])?;
            }
        }
        tx.commit()?;
        if !batch {
            self.recover()?;
        }
        Ok(changes.len())
    }

    fn index_document(
        tx: &rusqlite::Transaction<'_>,
        side: &str,
        doc: &str,
        modified: Option<i64>,
    ) -> Result<()> {
        let document: Value = serde_json::from_str(doc)?;
        let iptc = nx_core::iptc_keys().any(|key| document.get(key).is_some());
        tx.execute("UPDATE file SET document=?1,sidecar_mtime=coalesce(?2,sidecar_mtime),rating=json_extract(?1,'$.rating'),label=json_extract(?1,'$.label'),protected=coalesce(json_extract(?1,'$.protect'),0),iptc=?3 WHERE sidecar=?4",params![doc,modified,iptc,side])?;
        Ok(())
    }

    fn recover(&self) -> Result<()> {
        if !self
            .db
            .query_row("SELECT EXISTS(SELECT 1 FROM pending)", [], |row| {
                row.get::<_, bool>(0)
            })?
        {
            return Ok(());
        }
        // Re-read pending records while holding the same writer lease used
        // to consume them. Two clients must never replay the same history step.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let pending = tx
            .prepare("SELECT sidecar,expected,target,history_id,action FROM pending")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (side, expected, target, id, action) in pending {
            let path = relative(&self.root, &side)?;
            let current = read_doc(&path)?;
            let document: Value = serde_json::from_str(&target)?;
            let expected_value: Value = serde_json::from_str(&expected)?;
            if current != document && current != expected_value {
                use std::io::Write;
                // An external editor or another device won the race. Retain
                // a newly named copy without overwriting either document.
                let parent = path.parent().context("Missing recovery directory")?;
                let mut file = tempfile::Builder::new()
                    .prefix("Recovered-")
                    .suffix(".nxs")
                    .tempfile_in(parent)?;
                file.write_all(&nx_core::sidecar_bytes(&document)?)?;
                file.as_file().sync_all()?;
                let (_, saved) = file.keep()?;
                let label = saved
                    .strip_prefix(&self.root)?
                    .to_string_lossy()
                    .replace('\\', "/");
                tx.execute(
                    "INSERT INTO recovered(path) VALUES(?)",
                    [format!("{side} → {label}")],
                )?;
                Self::index_document(
                    &tx,
                    &side,
                    &current.to_string(),
                    Some(if path.is_file() { stamp(&path)? } else { 0 }),
                )?;
                tx.execute("DELETE FROM pending WHERE sidecar=?", [&side])?;
                continue;
            }
            if action == "batch" && document == expected_value {
                tx.execute("DELETE FROM pending WHERE sidecar=?", [&side])?;
                continue;
            }
            if current != document {
                nx_core::write_sidecar(&path, target.as_bytes())?;
            }
            if let Some(id) = id {
                tx.execute(
                    "UPDATE history SET applied=? WHERE id=?",
                    params![action == "redo", id],
                )?;
            } else {
                tx.execute("DELETE FROM history WHERE sidecar=? AND applied=0", [&side])?;
                tx.execute(
                    "INSERT INTO history(sidecar,before_doc,after_doc) VALUES(?,?,?)",
                    params![side, expected, target],
                )?;
            }
            Self::index_document(&tx, &side, &target, Some(stamp(&path)?))?;
            tx.execute("DELETE FROM pending WHERE sidecar=?", [&side])?;
            tx.execute("INSERT INTO event_log(kind) VALUES(?)", [action])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn usage(&self) -> Result<u64> {
        Ok(self.db.query_row(
            "SELECT value FROM option WHERE name='cache_bytes'",
            [],
            |r| r.get(0),
        )?)
    }
    pub fn clear(&self, folder: &str) -> Result<()> {
        if let Some(input) = &self.preview_input {
            input.clear();
        }
        self.clear_level(folder, 0)
    }
    pub fn clear_level(&self, folder: &str, edge: u32) -> Result<()> {
        ensure!([0, 256, 2048].contains(&edge), "Unknown cache level");
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        self.ensure_cache()?;
        let mut statement = self
            .db
            .prepare("SELECT key FROM cache WHERE (?2=0 OR edge=?2) AND (?1='' OR substr(path,1,length(?1)+1)=?1||'/')")?;
        let keys = statement
            .query_map(params![folder, edge], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for key in keys {
            self.remove_cache(&key)?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn remove_cache(&self, key: &str) -> Result<()> {
        ensure!(
            key.len() == 40 && key.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid cache key"
        );
        let file = self.cache.join(key);
        if file.try_exists()? {
            fs::remove_file(file)?;
        }
        self.db.execute("DELETE FROM cache WHERE key=?", [key])?;
        Ok(())
    }
    pub fn cache_limit(&self, mb: u64) -> Result<()> {
        ensure!(mb <= 1024 * 1024, "Cache limit is too large");
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        self.ensure_cache()?;
        self.db.execute(
            "INSERT OR REPLACE INTO option(name,value) VALUES('cache',?)",
            [mb << 20],
        )?;
        self.prune()?;
        tx.commit()?;
        Ok(())
    }
    fn cache_budget(&self) -> Result<u64> {
        Ok(self
            .db
            .query_row("SELECT value FROM option WHERE name='cache'", [], |r| {
                r.get::<_, u64>(0)
            })
            .optional()?
            .unwrap_or(2 << 30))
    }
    fn prune(&self) -> Result<()> {
        let limit = self.cache_budget()?;
        let mut usage = self.usage()?;
        while usage > limit {
            let mut statement = self
                .db
                .prepare("SELECT key,bytes FROM cache ORDER BY used,key LIMIT 128")?;
            let rows = statement
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if rows.is_empty() {
                break;
            }
            for (key, n) in rows {
                self.remove_cache(&key)?;
                usage = usage.saturating_sub(n);
                if usage <= limit {
                    break;
                }
            }
        }
        Ok(())
    }
    pub fn preview(&self, name: &str, edge: u32, before: bool) -> Result<Value> {
        self.display(name, edge, before, "sRGB", "", false)
    }
    pub fn display(
        &self,
        name: &str,
        edge: u32,
        before: bool,
        space: &str,
        proof: &str,
        relative_intent: bool,
    ) -> Result<Value> {
        self.display_with_options(
            name,
            edge,
            before,
            space,
            proof,
            relative_intent,
            Default::default(),
            true,
        )
    }
    pub(crate) fn display_with_options(
        &self,
        name: &str,
        edge: u32,
        before: bool,
        space: &str,
        proof: &str,
        relative_intent: bool,
        simulation: crate::presentation::PrintOptions,
        write_cache: bool,
    ) -> Result<Value> {
        ensure!([256, 2048, 0].contains(&edge), "Unknown preview size");
        let source = relative(&self.root, name)?;
        let (_, mut document) = self.asset(name)?;
        if before {
            document = empty_document();
        }
        let mut dependencies = Vec::new();
        if let Some(file) = document["adjust"]["dustReference"].as_str() {
            dependencies.push(file.to_owned());
        }
        if let Some(style) = document["styleId"]
            .as_str()
            .filter(|id| !crate::picture::built_in(id))
        {
            dependencies.push(format!("color-profiles/{style}.json"));
        }
        if let Some(list) = document["adjust"]["luts"].as_array() {
            for layer in list {
                if layer["bypass"] != true {
                    if let Some(p) = layer["path"].as_str() {
                        dependencies.push(p.to_owned());
                    }
                }
            }
        }
        for p in [
            space,
            proof,
            document["adjust"]["assignIcc"].as_str().unwrap_or(""),
        ] {
            if p.to_ascii_lowercase().ends_with(".icc") || p.to_ascii_lowercase().ends_with(".icm")
            {
                dependencies.push(p.to_owned());
            }
        }
        let mut digest = Sha1::new();
        if let Some(epoch) = self
            .db
            .query_row(
                "SELECT value FROM option WHERE name='image_epoch'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            digest.update(epoch.to_le_bytes());
        }
        digest.update(format!(
            "v4:{name}:{}:{}:{edge}:{space}:{proof}:{relative_intent}:{document}",
            stamp(&source)?,
            source.metadata()?.len()
        ));
        for p in dependencies {
            digest.update(stamp(&relative(&self.root, &p)?)?.to_le_bytes());
        }
        if !proof.is_empty() && proof != "Off" {
            digest.update(serde_json::to_vec(&simulation)?);
        }
        let key = format!("{:x}", digest.finalize());
        let file = self.cache.join(&key);
        ensure!(!file.is_symlink(), "Unexpected cache link");
        let cached = self
            .db
            .query_row(
                "SELECT key FROM cache WHERE path=? AND edge=?",
                params![name, edge],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if !before && cached.as_ref() == Some(&key) && file.is_file() {
            let data = bounded(&file, 32 << 20)?;
            if let Ok(value) = serde_json::from_slice::<Value>(&data) {
                if write_cache {
                    self.db.execute(
                        "UPDATE cache SET used=unixepoch() WHERE key=? AND used<unixepoch()-30",
                        [key],
                    )?;
                }
                return Ok(value);
            }
        }
        // Avoid materializing a 600 MB RGB16 frame on a phone. The detail
        // preview remains uncached and reports its real pixel dimensions.
        let display_edge = if cfg!(target_os = "android") && edge == 0 {
            3072
        } else {
            edge
        };
        let settings = Output {
            size: if display_edge == 0 {
                "original"
            } else {
                "long"
            }
            .into(),
            length: display_edge,
            quality: if edge == 256 { 3 } else { 5 },
            keep_icc: false,
            space: space.to_owned(),
            proof: proof.to_owned(),
            relative: relative_intent,
            ..Default::default()
        };
        let frame = imaging::render_with_options(
            &self.root,
            &source,
            &document,
            &settings,
            simulation,
            self.preview_input.as_ref(),
        )?;
        let bands = if edge == 2048 {
            crate::preview_jpeg::fit(&frame, settings.jpeg_quality()?)
        } else {
            None
        };
        let (data, histogram) = match bands {
            Some((bytes, hist)) => (bytes, Some(hist)),
            None => (
                frame.encode(&settings)?,
                (edge != 256).then(|| frame.histogram()),
            ),
        };
        let mut result = json!({"src":format!("data:image/jpeg;base64,{}",STANDARD.encode(data)),"width":frame.pixels.width(),"height":frame.pixels.height()});
        if let Some(histogram) = histogram {
            result["histogram"] = histogram;
        }
        if write_cache && !before && edge != 0 {
            let bytes = serde_json::to_vec(&result)?;
            let tx = rusqlite::Transaction::new_unchecked(
                &self.db,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            self.ensure_cache()?;
            let previous = tx
                .query_row(
                    "SELECT key FROM cache WHERE path=? AND edge=?",
                    params![name, edge],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if previous != cached {
                // Someone cleared or replaced this entry while we rendered.
                return Ok(result);
            }
            if let Some(old) = previous {
                if old != key {
                    self.remove_cache(&old)?;
                }
            }
            install(&file, &bytes)?;
            tx.execute("INSERT INTO cache(path,edge,key,bytes,used) VALUES(?,?,?,?,unixepoch())
                 ON CONFLICT(path,edge) DO UPDATE SET key=excluded.key,bytes=excluded.bytes,used=excluded.used",params![name,edge,key,bytes.len()])?;
            self.prune()?;
            tx.commit()?;
        }
        Ok(result)
    }
}

pub(crate) fn merge(document: &mut Value, patch: &Value) -> Result<()> {
    for (key, value) in patch.as_object().context("Expected a field patch")? {
        ensure!(
            !matches!(key.as_str(), "schema" | "editor"),
            "This field is managed by the editor"
        );
        if matches!(key.as_str(), "hideGps" | "hideHeading") {
            ensure!(
                value.is_null() || value == "1",
                "Invalid location visibility"
            );
        }
        if key == "gps" && !value.is_null() {
            nx_contract::Gps::parse(
                value
                    .as_str()
                    .context("Enter GPS coordinates in microdegrees")?,
            )
            .map_err(|_| anyhow::anyhow!("Invalid GPS coordinates"))?;
        }
        if value.is_null() {
            document
                .as_object_mut()
                .context("Expected object")?
                .remove(key);
        } else if value.is_object() {
            // Merge patches use null to remove a key even on first edit.
            if !document[key].is_object() {
                document[key] = json!({});
            }
            merge(&mut document[key], value)?
        } else {
            document[key] = value.clone()
        }
    }
    Ok(())
}

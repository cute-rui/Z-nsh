use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::UNIX_EPOCH;

use nx_contract::{Adjust, CaptureTime, Crop, Gps, Label, Rating};
use nx_core::{read_sidecar, write_sidecar, SidecarError};
use serde_json::Value;

pub mod recovery;
mod sha1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FolderId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AlbumId(u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlbumRule {
    RatingAtLeast(Rating),
    Label(Label),
    SubjectIncludes(String),
    Format(String),
    CaptureTimeAtLeast(CaptureTime),
    Author(String),
    Protected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlbumKind {
    Manual(Vec<FileId>),
    Rule(AlbumRule),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Relation {
    pub a_id: FileId,
    pub b_id: FileId,
    pub kind: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: FolderId,
    pub path: PathBuf,
    pub parent_id: Option<FolderId>,
    pub mtime: i64,
    pub favorite: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub id: FileId,
    pub folder_id: FolderId,
    pub name: String,
    pub size: u64,
    pub mtime: i64,
    pub format: String,
    pub shot_at: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub sha1_head: String,
    pub rating: Option<Rating>,
    pub label: Option<Label>,
    pub protect: Option<bool>,
    pub crop: Option<Crop>,
    pub style_id: Option<String>,
    pub adjust: Option<Adjust>,
    pub headline: Option<String>,
    pub caption: Option<String>,
    pub author: Option<String>,
    pub rights: Option<String>,
    pub subject: Vec<String>,
    pub gps: Option<Gps>,
    pub capture_time: Option<CaptureTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSort {
    Name,
    Mtime,
    Size,
    Format,
    Rating,
    Label,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Album {
    pub id: AlbumId,
    pub name: String,
    pub kind: AlbumKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TaskId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskProgress(u8);

impl TaskProgress {
    fn new(value: u8) -> Result<Self, LibraryError> {
        if value > 100 {
            Err(LibraryError::Progress)
        } else {
            Ok(Self(value))
        }
    }

    pub fn value(self) -> u8 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskState {
    Queued,
    Failed { error_code: String },
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: TaskId,
    pub kind: String,
    pub state: TaskState,
    pub progress: TaskProgress,
    pub bytes: u64,
    pub retries: u32,
    pub elapsed_ms: u64,
}

struct ObservedFolder {
    path: PathBuf,
    parent: Option<PathBuf>,
    mtime: i64,
}

struct ObservedFile {
    folder: PathBuf,
    name: String,
    size: u64,
    mtime: i64,
    format: String,
    sha1_head: String,
    rating: Option<Rating>,
    label: Option<Label>,
    protect: Option<bool>,
    crop: Option<Crop>,
    style_id: Option<String>,
    adjust: Option<Adjust>,
    headline: Option<String>,
    caption: Option<String>,
    author: Option<String>,
    rights: Option<String>,
    subject: Vec<String>,
    gps: Option<Gps>,
    capture_time: Option<CaptureTime>,
}

struct Snapshot {
    folders: Vec<ObservedFolder>,
    files: Vec<ObservedFile>,
}

#[derive(Default)]
struct StemGroup {
    jpegs: Vec<FileId>,
    nefs: Vec<FileId>,
}

enum PairSide {
    Jpeg,
    Nef,
}

#[derive(Debug)]
pub enum LibraryError {
    Rating,
    Gps,
    Label,
    Crop,
    Style,
    Adjust,
    Headline,
    Caption,
    Author,
    Rights,
    Subject,
    NotAJpeg,
    Document,
    NotInLibrary,
    MissingAlbum,
    NotManual,
    MissingTask,
    Progress,
    Failed,
    NotFailed,
    Skipped,
    Io(io::Error),
    Sidecar(SidecarError),
}

impl fmt::Display for LibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LibraryError::Rating => f.write_str("rating out of range"),
            LibraryError::Gps => f.write_str("gps out of range"),
            LibraryError::Label => f.write_str("unknown label"),
            LibraryError::Crop => f.write_str("crop is not x,y,w,h,angle"),
            LibraryError::Style => f.write_str("style id is empty or a path"),
            LibraryError::Adjust => f.write_str("adjust is not valid"),
            LibraryError::Headline => f.write_str("headline is empty"),
            LibraryError::Caption => f.write_str("caption is empty"),
            LibraryError::Author => f.write_str("author is empty"),
            LibraryError::Rights => f.write_str("rights is empty"),
            LibraryError::Subject => f.write_str("subject is empty"),
            LibraryError::NotAJpeg => f.write_str("select a JPEG or RAW image"),
            LibraryError::Document => f.write_str("sidecar document cannot be updated"),
            LibraryError::NotInLibrary => f.write_str("file is not in the library"),
            LibraryError::MissingAlbum => f.write_str("album is missing"),
            LibraryError::NotManual => f.write_str("album is not manual"),
            LibraryError::MissingTask => f.write_str("task is missing"),
            LibraryError::Progress => f.write_str("progress out of range"),
            LibraryError::Failed => f.write_str("task has failed"),
            LibraryError::NotFailed => f.write_str("task has not failed"),
            LibraryError::Skipped => f.write_str("task is skipped"),
            LibraryError::Io(err) => write!(f, "{err}"),
            LibraryError::Sidecar(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for LibraryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LibraryError::Io(err) => Some(err),
            LibraryError::Sidecar(err) => Some(err),
            LibraryError::Rating
            | LibraryError::Gps
            | LibraryError::Label
            | LibraryError::Crop
            | LibraryError::Style
            | LibraryError::Adjust
            | LibraryError::Headline
            | LibraryError::Caption
            | LibraryError::Author
            | LibraryError::Rights
            | LibraryError::Subject
            | LibraryError::NotAJpeg
            | LibraryError::Document
            | LibraryError::NotInLibrary
            | LibraryError::MissingAlbum
            | LibraryError::NotManual
            | LibraryError::MissingTask
            | LibraryError::Progress
            | LibraryError::Failed
            | LibraryError::NotFailed
            | LibraryError::Skipped => None,
        }
    }
}

pub struct Library {
    next_folder: u64,
    next_file: u64,
    next_album: u64,
    next_task: u64,
    folders: HashMap<PathBuf, Folder>,
    files: HashMap<(PathBuf, String), File>,
    relations: Vec<Relation>,
    albums: Vec<Album>,
    tasks: Vec<Task>,
}

impl Library {
    pub fn new() -> Self {
        Self {
            next_folder: 0,
            next_file: 0,
            next_album: 0,
            next_task: 0,
            folders: HashMap::new(),
            files: HashMap::new(),
            relations: Vec::new(),
            albums: Vec::new(),
            tasks: Vec::new(),
        }
    }

    pub fn scan(&mut self, root: &Path) -> io::Result<()> {
        let snapshot = walk(root)?;
        self.reconcile(snapshot);
        Ok(())
    }

    pub fn folders(&self) -> impl Iterator<Item = &Folder> {
        self.folders.values()
    }

    pub fn favorite(&mut self, path: &Path) -> Result<(), LibraryError> {
        self.set_favorite(path, true)
    }

    pub fn unfavorite(&mut self, path: &Path) -> Result<(), LibraryError> {
        self.set_favorite(path, false)
    }

    pub fn favorites(&self) -> impl Iterator<Item = &Folder> {
        self.folders.values().filter(|folder| folder.favorite)
    }

    fn set_favorite(&mut self, path: &Path, favorite: bool) -> Result<(), LibraryError> {
        let Some(folder) = self.folder_mut(path) else {
            return Err(LibraryError::NotInLibrary);
        };
        folder.favorite = favorite;
        Ok(())
    }

    fn folder_mut(&mut self, path: &Path) -> Option<&mut Folder> {
        if self.folders.contains_key(path) {
            return self.folders.get_mut(path);
        }
        let canonical = fs::canonicalize(path).ok()?;
        self.folders.get_mut(&canonical)
    }

    pub fn files(&self) -> impl Iterator<Item = &File> {
        self.files.values()
    }

    pub fn files_sorted(&self, sort: FileSort, descending: bool) -> Vec<&File> {
        let mut files: Vec<&File> = self.files.values().collect();
        files.sort_by(|left, right| {
            let by_field = match sort {
                FileSort::Name => left.name.cmp(&right.name),
                FileSort::Mtime => left.mtime.cmp(&right.mtime),
                FileSort::Size => left.size.cmp(&right.size),
                FileSort::Format => left.format.cmp(&right.format),
                FileSort::Rating => missing_below(left.rating.map(|rating| rating.value()))
                    .cmp(&missing_below(right.rating.map(|rating| rating.value()))),
                FileSort::Label => missing_below(left.label.map(Label::value))
                    .cmp(&missing_below(right.label.map(Label::value))),
            };
            let order = by_field.then(left.id.0.cmp(&right.id.0));
            if descending {
                order.reverse()
            } else {
                order
            }
        });
        files
    }

    pub fn relations(&self) -> impl Iterator<Item = &Relation> {
        self.relations.iter()
    }

    pub fn add_album(&mut self, name: &str, rule: AlbumRule) -> AlbumId {
        self.push_album(name, AlbumKind::Rule(rule))
    }

    pub fn add_manual_album(&mut self, name: &str) -> AlbumId {
        self.push_album(name, AlbumKind::Manual(Vec::new()))
    }

    fn push_album(&mut self, name: &str, kind: AlbumKind) -> AlbumId {
        self.next_album += 1;
        let id = AlbumId(self.next_album);
        self.albums.push(Album {
            id,
            name: name.to_owned(),
            kind,
        });
        id
    }

    pub fn add_album_file(&mut self, id: AlbumId, path: &Path) -> Result<(), LibraryError> {
        let file_id = self.file_id_at(path).ok_or(LibraryError::NotInLibrary)?;
        let Some(album) = self.albums.iter_mut().find(|album| album.id == id) else {
            return Err(LibraryError::MissingAlbum);
        };
        match &mut album.kind {
            AlbumKind::Manual(ids) => {
                if !ids.contains(&file_id) {
                    ids.push(file_id);
                }
                Ok(())
            }
            AlbumKind::Rule(_) => Err(LibraryError::NotManual),
        }
    }

    pub fn albums(&self) -> impl Iterator<Item = &Album> {
        self.albums.iter()
    }

    pub fn enqueue_task(&mut self, kind: &str) -> TaskId {
        self.next_task += 1;
        let id = TaskId(self.next_task);
        self.tasks.push(Task {
            id,
            kind: kind.to_owned(),
            state: TaskState::Queued,
            progress: TaskProgress(0),
            bytes: 0,
            retries: 0,
            elapsed_ms: 0,
        });
        id
    }

    pub fn set_task_progress(&mut self, id: TaskId, progress: u8) -> Result<(), LibraryError> {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return Err(LibraryError::MissingTask);
        };
        match task.state {
            TaskState::Failed { .. } => Err(LibraryError::Failed),
            TaskState::Skipped => Err(LibraryError::Skipped),
            TaskState::Queued => {
                task.progress = TaskProgress::new(progress)?;
                Ok(())
            }
        }
    }

    pub fn set_task_bytes(&mut self, id: TaskId, bytes: u64) -> Result<(), LibraryError> {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return Err(LibraryError::MissingTask);
        };
        match task.state {
            TaskState::Failed { .. } => Err(LibraryError::Failed),
            TaskState::Skipped => Err(LibraryError::Skipped),
            TaskState::Queued => {
                task.bytes = bytes;
                Ok(())
            }
        }
    }

    pub fn set_task_retries(&mut self, id: TaskId, retries: u32) -> Result<(), LibraryError> {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return Err(LibraryError::MissingTask);
        };
        match task.state {
            TaskState::Failed { .. } => Err(LibraryError::Failed),
            TaskState::Skipped => Err(LibraryError::Skipped),
            TaskState::Queued => {
                task.retries = retries;
                Ok(())
            }
        }
    }

    pub fn set_task_elapsed(&mut self, id: TaskId, elapsed_ms: u64) -> Result<(), LibraryError> {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return Err(LibraryError::MissingTask);
        };
        match task.state {
            TaskState::Failed { .. } => Err(LibraryError::Failed),
            TaskState::Skipped => Err(LibraryError::Skipped),
            TaskState::Queued => {
                task.elapsed_ms = elapsed_ms;
                Ok(())
            }
        }
    }

    pub fn fail_task(&mut self, id: TaskId, error_code: &str) -> Result<(), LibraryError> {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return Err(LibraryError::MissingTask);
        };
        task.state = TaskState::Failed {
            error_code: error_code.to_owned(),
        };
        Ok(())
    }

    pub fn retry_task(&mut self, id: TaskId) -> Result<(), LibraryError> {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return Err(LibraryError::MissingTask);
        };
        match &task.state {
            TaskState::Failed { .. } => {}
            TaskState::Queued | TaskState::Skipped => return Err(LibraryError::NotFailed),
        }
        task.state = TaskState::Queued;
        Ok(())
    }

    pub fn skip_task(&mut self, id: TaskId) -> Result<(), LibraryError> {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return Err(LibraryError::MissingTask);
        };
        task.state = TaskState::Skipped;
        Ok(())
    }

    pub fn failure_list(&self) -> Vec<(TaskId, &str)> {
        let mut rows = Vec::new();
        for task in &self.tasks {
            match &task.state {
                TaskState::Failed { error_code } => rows.push((task.id, error_code.as_str())),
                TaskState::Queued | TaskState::Skipped => {}
            }
        }
        rows.sort_by_key(|(id, _)| id.0);
        rows
    }

    pub fn task_line(&self, id: TaskId) -> Result<String, LibraryError> {
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return Err(LibraryError::MissingTask);
        };
        let error_code = match &task.state {
            TaskState::Queued | TaskState::Skipped => "",
            TaskState::Failed { error_code } => error_code.as_str(),
        };
        Ok(format!(
            "{},{},{},{}",
            task.bytes, task.retries, task.elapsed_ms, error_code
        ))
    }

    pub fn tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks.iter()
    }

    pub fn album_files(&self, id: AlbumId) -> impl Iterator<Item = &File> {
        let kind = self
            .albums
            .iter()
            .find(|album| album.id == id)
            .map(|album| album.kind.clone());
        self.files.values().filter(move |file| match &kind {
            Some(AlbumKind::Rule(rule)) => matches_rule(file, rule),
            Some(AlbumKind::Manual(ids)) => ids.contains(&file.id),
            None => false,
        })
    }

    fn file_id_at(&self, path: &Path) -> Option<FileId> {
        let canonical = fs::canonicalize(path).ok()?;
        let name = canonical.file_name()?.to_string_lossy().into_owned();
        let folder = canonical.parent()?.to_path_buf();
        self.files.get(&(folder, name)).map(|file| file.id)
    }

    pub fn set_rating(jpeg: &Path, stars: i64) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        let rating = Rating::new(stars).map_err(|_| LibraryError::Rating)?;
        let previous = stored_rating(jpeg);
        write_jpeg_field(jpeg, "rating", Value::from(u64::from(rating.value())))?;
        remember_rating(jpeg, previous);
        Ok(())
    }

    pub fn undo_rating(&mut self, id: FileId) -> Option<Rating> {
        self.move_rating(id, RatingStack::Undo)
    }

    pub fn redo_rating(&mut self, id: FileId) -> Option<Rating> {
        self.move_rating(id, RatingStack::Redo)
    }

    fn move_rating(&mut self, id: FileId, from: RatingStack) -> Option<Rating> {
        let path = self.jpeg_path(id)?;
        let key = fs::canonicalize(shared_sidecar(&path).ok()?).ok()?;
        let restored = pop_rating(&key, from)?;
        let current = stored_rating(&path);
        let value = restored
            .map(|v| Value::from(v.value()))
            .unwrap_or(Value::Null);
        if write_jpeg_field(&path, "rating", value).is_err() {
            push_rating(&key, from, restored);
            return None;
        }
        push_rating(&key, from.other(), current);
        for file in self.files.values_mut() {
            if file.id == id
                || self.relations.iter().any(|r| {
                    (r.a_id == id && r.b_id == file.id) || (r.b_id == id && r.a_id == file.id)
                })
            {
                file.rating = restored;
            }
        }
        restored
    }

    fn jpeg_path(&self, id: FileId) -> Option<PathBuf> {
        let file = self.files.values().find(|file| file.id == id)?;
        let folder = self
            .folders
            .values()
            .find(|folder| folder.id == file.folder_id)?;
        Some(folder.path.join(&file.name))
    }

    pub fn set_gps(jpeg: &Path, latitude: i64, longitude: i64) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        let gps = Gps::new(latitude, longitude).map_err(|_| LibraryError::Gps)?;
        write_jpeg_field(jpeg, Gps::KEY, Value::from(gps.to_string()))
    }

    pub fn set_capture_time(jpeg: &Path, seconds: u64) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        let capture_time = CaptureTime::new(seconds);
        write_jpeg_field(
            jpeg,
            CaptureTime::KEY,
            Value::from(capture_time.to_string()),
        )
    }

    pub fn set_label(jpeg: &Path, number: i64) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        let label = Label::new(number).map_err(|_| LibraryError::Label)?;
        write_jpeg_field(jpeg, "label", Value::from(label.value()))
    }

    pub fn set_protect(jpeg: &Path, protect: bool) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        write_jpeg_field(jpeg, "protect", Value::from(protect))
    }

    pub fn set_crop(jpeg: &Path, text: &str) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        let crop = Crop::parse(text).map_err(|_| LibraryError::Crop)?;
        write_jpeg_field(jpeg, "crop", Value::from(crop.to_string()))
    }

    pub fn set_style(jpeg: &Path, id: &str) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        if id.is_empty() || id.contains('/') || id.contains('\\') {
            return Err(LibraryError::Style);
        }
        write_jpeg_field(jpeg, "styleId", Value::from(id))
    }

    pub fn set_adjust(jpeg: &Path, text: &str) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        let adjust = Adjust::from_json(text).map_err(|_| LibraryError::Adjust)?;
        let json = adjust.to_json().map_err(|_| LibraryError::Adjust)?;
        let value = serde_json::from_str(&json).map_err(|_| LibraryError::Adjust)?;
        write_jpeg_field(jpeg, "adjust", value)
    }

    pub fn set_headline(jpeg: &Path, text: &str) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        if text.is_empty() {
            return Err(LibraryError::Headline);
        }
        write_jpeg_field(jpeg, "headline", Value::from(text))
    }

    pub fn set_caption(jpeg: &Path, text: &str) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        if text.is_empty() {
            return Err(LibraryError::Caption);
        }
        write_jpeg_field(jpeg, "caption", Value::from(text))
    }

    pub fn set_author(jpeg: &Path, text: &str) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        if text.is_empty() {
            return Err(LibraryError::Author);
        }
        write_jpeg_field(jpeg, "author", Value::from(text))
    }

    pub fn set_rights(jpeg: &Path, text: &str) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        if text.is_empty() {
            return Err(LibraryError::Rights);
        }
        write_jpeg_field(jpeg, "rights", Value::from(text))
    }

    pub fn set_subject(jpeg: &Path, keywords: &[&str]) -> Result<(), LibraryError> {
        if !editable(&format_of(jpeg)) {
            return Err(LibraryError::NotAJpeg);
        }
        if keywords.is_empty() || keywords.iter().any(|keyword| keyword.is_empty()) {
            return Err(LibraryError::Subject);
        }
        write_jpeg_field(jpeg, "subject", Value::from(keywords.to_vec()))
    }

    fn reconcile(&mut self, snapshot: Snapshot) {
        let mut seen_folders = HashSet::with_capacity(snapshot.folders.len());
        for observed in &snapshot.folders {
            seen_folders.insert(observed.path.clone());
            let parent_id = observed
                .parent
                .as_ref()
                .and_then(|parent| self.folders.get(parent).map(|folder| folder.id));
            if let Some(folder) = self.folders.get_mut(&observed.path) {
                folder.parent_id = parent_id;
                folder.mtime = observed.mtime;
            } else {
                self.next_folder += 1;
                self.folders.insert(
                    observed.path.clone(),
                    Folder {
                        id: FolderId(self.next_folder),
                        path: observed.path.clone(),
                        parent_id,
                        mtime: observed.mtime,
                        favorite: false,
                    },
                );
            }
        }
        self.folders.retain(|path, _| seen_folders.contains(path));

        let mut seen_files = HashSet::with_capacity(snapshot.files.len());
        for observed in snapshot.files {
            let key = (observed.folder.clone(), observed.name.clone());
            seen_files.insert(key.clone());
            let folder_id = self
                .folders
                .get(&observed.folder)
                .expect("file folder is in the snapshot")
                .id;
            if let Some(file) = self.files.get_mut(&key) {
                file.folder_id = folder_id;
                file.size = observed.size;
                file.mtime = observed.mtime;
                file.format = observed.format;
                file.sha1_head = observed.sha1_head;
                file.rating = observed.rating;
                file.label = observed.label;
                file.protect = observed.protect;
                file.crop = observed.crop;
                file.style_id = observed.style_id;
                file.adjust = observed.adjust;
                file.headline = observed.headline;
                file.caption = observed.caption;
                file.author = observed.author;
                file.rights = observed.rights;
                file.subject = observed.subject;
                file.gps = observed.gps;
                file.capture_time = observed.capture_time;
            } else {
                self.next_file += 1;
                self.files.insert(
                    key,
                    File {
                        id: FileId(self.next_file),
                        folder_id,
                        name: observed.name,
                        size: observed.size,
                        mtime: observed.mtime,
                        format: observed.format,
                        shot_at: None,
                        width: None,
                        height: None,
                        sha1_head: observed.sha1_head,
                        rating: observed.rating,
                        label: observed.label,
                        protect: observed.protect,
                        crop: observed.crop,
                        style_id: observed.style_id,
                        adjust: observed.adjust,
                        headline: observed.headline,
                        caption: observed.caption,
                        author: observed.author,
                        rights: observed.rights,
                        subject: observed.subject,
                        gps: observed.gps,
                        capture_time: observed.capture_time,
                    },
                );
            }
        }
        self.files.retain(|key, _| seen_files.contains(key));
        self.relations = pair_raw_jpeg(self.files.values());
        let live: HashSet<FileId> = self.files.values().map(|file| file.id).collect();
        for album in &mut self.albums {
            if let AlbumKind::Manual(ids) = &mut album.kind {
                ids.retain(|id| live.contains(id));
            }
        }
    }
}

fn missing_below(rank: Option<u8>) -> i16 {
    match rank {
        None => -1,
        Some(rank) => i16::from(rank),
    }
}

fn walk(root: &Path) -> io::Result<Snapshot> {
    let root = fs::canonicalize(root)?;
    let mut snapshot = Snapshot {
        folders: Vec::new(),
        files: Vec::new(),
    };
    visit(&root, None, &mut snapshot)?;
    Ok(snapshot)
}

fn visit(path: &Path, parent: Option<PathBuf>, snapshot: &mut Snapshot) -> io::Result<()> {
    let meta = fs::metadata(path)?;
    snapshot.folders.push(ObservedFolder {
        path: path.to_path_buf(),
        parent,
        mtime: unix_mtime(&meta)?,
    });
    let entries = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
    let mut sidecars = HashMap::new();
    for entry in &entries {
        let path = entry.path();
        if is_nxs(&path) && entry.file_type()?.is_file() {
            let key = file_stem_key(&entry.file_name().to_string_lossy())
                .ok_or(ErrorKind::InvalidData)?;
            // Orphan sidecars do not constitute files in the library. Only
            // flag ambiguity when a photo actually requests this stem.
            sidecars
                .entry(key)
                .and_modify(|v| *v = None)
                .or_insert(Some(path));
        }
    }
    for entry in entries {
        let file_type = entry.file_type()?;
        if file_type.is_symlink() || entry.file_name() == ".znsh" {
            continue;
        }
        let child = entry.path();
        if file_type.is_dir() {
            visit(&child, Some(path.to_path_buf()), snapshot)?;
        } else if file_type.is_file() && !is_nxs(&child) {
            let meta = entry.metadata()?;
            let format = format_of(&child);
            let fields = if editable(&format) {
                match file_stem_key(&entry.file_name().to_string_lossy())
                    .and_then(|k| sidecars.get(&k))
                {
                    Some(Some(sidecar)) => jpeg_fields(sidecar)?,
                    Some(None) => return Err(ErrorKind::InvalidData.into()),
                    None => JpegFields::default(),
                }
            } else {
                JpegFields::default()
            };
            snapshot.files.push(ObservedFile {
                folder: path.to_path_buf(),
                name: entry.file_name().to_string_lossy().into_owned(),
                size: meta.len(),
                mtime: unix_mtime(&meta)?,
                format,
                sha1_head: sha1_head(&child)?,
                rating: fields.rating,
                label: fields.label,
                protect: fields.protect,
                crop: fields.crop,
                style_id: fields.style_id,
                adjust: fields.adjust,
                headline: fields.headline,
                caption: fields.caption,
                author: fields.author,
                rights: fields.rights,
                subject: fields.subject,
                gps: fields.gps,
                capture_time: fields.capture_time,
            });
        }
    }
    Ok(())
}

fn unix_mtime(meta: &fs::Metadata) -> io::Result<i64> {
    let modified = meta.modified()?;
    let secs = modified
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    Ok(secs as i64)
}

const HEAD_BYTES: u64 = 64 * 1024;

fn sha1_head(path: &Path) -> io::Result<String> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::with_capacity(HEAD_BYTES as usize);
    file.take(HEAD_BYTES).read_to_end(&mut bytes)?;
    Ok(sha1::hex(&bytes))
}

fn matches_rule(file: &File, rule: &AlbumRule) -> bool {
    match rule {
        AlbumRule::RatingAtLeast(min) => file
            .rating
            .is_some_and(|rating| rating.value() >= min.value()),
        AlbumRule::Label(label) => file.label == Some(*label),
        AlbumRule::SubjectIncludes(word) => file
            .subject
            .iter()
            .any(|keyword| keyword.eq_ignore_ascii_case(word)),
        AlbumRule::Format(format) => file.format == *format,
        AlbumRule::CaptureTimeAtLeast(min) => file
            .capture_time
            .is_some_and(|time| time.seconds() >= min.seconds()),
        AlbumRule::Author(name) => file.author.as_ref() == Some(name),
        AlbumRule::Protected => file.protect == Some(true),
    }
}

const RAW_JPEG: &str = "raw-jpeg";

fn pair_raw_jpeg<'a>(files: impl Iterator<Item = &'a File>) -> Vec<Relation> {
    let mut groups: HashMap<(FolderId, String), StemGroup> = HashMap::new();
    for file in files {
        let side = match file.format.as_str() {
            "jpeg" => PairSide::Jpeg,
            kind if editable(kind) => PairSide::Nef,
            _ => continue,
        };
        let Some(stem) = file_stem_key(&file.name) else {
            continue;
        };
        let group = groups.entry((file.folder_id, stem)).or_default();
        match side {
            PairSide::Jpeg => group.jpegs.push(file.id),
            PairSide::Nef => group.nefs.push(file.id),
        }
    }

    let mut relations = Vec::new();
    for group in groups.into_values() {
        if group.jpegs.len() == 1 && group.nefs.len() == 1 {
            relations.push(Relation {
                a_id: group.nefs[0],
                b_id: group.jpegs[0],
                kind: RAW_JPEG,
            });
        }
    }
    relations.sort_by_key(|relation| (relation.a_id.0, relation.b_id.0));
    relations
}

fn file_stem_key(name: &str) -> Option<String> {
    let stem = Path::new(name).file_stem()?.to_str()?;
    Some(stem.to_ascii_lowercase())
}

fn format_of(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "mpo" => "jpeg",
        "nef" => "nef",
        "nrw" | "nefx" | "arw" | "cr2" | "cr3" | "raf" | "dng" | "orf" | "rw2" => "raw",
        "heif" | "heic" => "heif",
        "mov" => "mov",
        _ => "unknown",
    }
    .to_owned()
}

fn editable(format: &str) -> bool {
    matches!(format, "jpeg" | "nef" | "raw")
}

/// Resolve one sidecar for a same-directory RAW/JPEG pair, including mixed-case stems.
pub fn shared_sidecar(path: &Path) -> io::Result<PathBuf> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or(ErrorKind::InvalidInput)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut jpeg = None;
    let mut existing = None;
    for entry in fs::read_dir(parent)? {
        let e = entry?;
        let file = e.path();
        if !file
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(stem))
        {
            continue;
        }
        if is_nxs(&file) {
            if !e.file_type()?.is_file() || existing.is_some() {
                return Err(ErrorKind::InvalidData.into());
            }
            existing = Some(file);
        } else if format_of(&file) == "jpeg" && e.file_type()?.is_file() {
            jpeg = Some(file.with_extension("nxs"));
        }
    }
    Ok(existing
        .or(jpeg)
        .unwrap_or_else(|| path.with_extension("nxs")))
}

fn is_nxs(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("nxs"))
}

#[derive(Default)]
struct JpegFields {
    rating: Option<Rating>,
    label: Option<Label>,
    protect: Option<bool>,
    crop: Option<Crop>,
    style_id: Option<String>,
    adjust: Option<Adjust>,
    headline: Option<String>,
    caption: Option<String>,
    author: Option<String>,
    rights: Option<String>,
    subject: Vec<String>,
    gps: Option<Gps>,
    capture_time: Option<CaptureTime>,
}

fn jpeg_fields(path: &Path) -> io::Result<JpegFields> {
    match read_sidecar(path) {
        Ok(document) => {
            let gps = document
                .gps()
                .map_err(|err| io::Error::new(ErrorKind::InvalidData, err))?;
            let capture_time = document
                .capture_time()
                .map_err(|err| io::Error::new(ErrorKind::InvalidData, err))?;
            Ok(JpegFields {
                rating: document.rating,
                label: document.label,
                protect: document.protect,
                crop: document.crop,
                style_id: document.style_id,
                adjust: document.adjust,
                headline: document.headline,
                caption: document.caption,
                author: document.author,
                rights: document.rights,
                subject: document.subject,
                gps,
                capture_time,
            })
        }
        Err(SidecarError::Io(err)) if err.kind() == ErrorKind::NotFound => {
            Ok(JpegFields::default())
        }
        Err(SidecarError::Io(err)) => Err(err),
        Err(err) => Err(io::Error::new(ErrorKind::InvalidData, err)),
    }
}

const SIDECAR_EDITOR: &str = "Native Shell/1.0";

fn write_jpeg_field(jpeg: &Path, key: &str, value: Value) -> Result<(), LibraryError> {
    let sidecar = shared_sidecar(jpeg).map_err(LibraryError::Io)?;
    let mut document = match fs::read(&sidecar) {
        Ok(bytes) => nx_core::sidecar_value(&bytes).map_err(LibraryError::Sidecar)?,
        Err(err) if err.kind() == ErrorKind::NotFound => serde_json::json!({
            "schema": 2,
            "editor": SIDECAR_EDITOR,
        }),
        Err(err) => return Err(LibraryError::Io(err)),
    };
    let Some(map) = document.as_object_mut() else {
        return Err(LibraryError::Document);
    };
    if !matches!(map.get("schema").and_then(Value::as_u64), Some(1 | 2)) {
        return Err(LibraryError::Document);
    }
    map.insert("schema".into(), Value::from(2));
    if value.is_null() {
        map.remove(key);
    } else {
        map.insert(key.to_owned(), value);
    }
    let bytes = serde_json::to_vec(&document).map_err(|_| LibraryError::Document)?;
    write_sidecar(&sidecar, &bytes).map_err(LibraryError::Sidecar)
}

#[derive(Clone, Copy)]
enum RatingStack {
    Undo,
    Redo,
}

impl RatingStack {
    fn other(self) -> Self {
        match self {
            RatingStack::Undo => RatingStack::Redo,
            RatingStack::Redo => RatingStack::Undo,
        }
    }
}

#[derive(Default)]
struct RatingHistory {
    undo: Vec<Option<Rating>>,
    redo: Vec<Option<Rating>>,
}

impl RatingHistory {
    fn pop(&mut self, stack: RatingStack) -> Option<Option<Rating>> {
        match stack {
            RatingStack::Undo => self.undo.pop(),
            RatingStack::Redo => self.redo.pop(),
        }
    }

    fn push(&mut self, stack: RatingStack, rating: Option<Rating>) {
        match stack {
            RatingStack::Undo => self.undo.push(rating),
            RatingStack::Redo => self.redo.push(rating),
        }
    }
}

fn rating_histories() -> &'static Mutex<HashMap<PathBuf, RatingHistory>> {
    static HISTORIES: LazyLock<Mutex<HashMap<PathBuf, RatingHistory>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &HISTORIES
}

fn pop_rating(key: &Path, stack: RatingStack) -> Option<Option<Rating>> {
    let mut histories = rating_histories().lock().unwrap();
    let entry = histories.get_mut(key)?;
    entry.pop(stack)
}

fn push_rating(key: &Path, stack: RatingStack, rating: Option<Rating>) {
    rating_histories()
        .lock()
        .unwrap()
        .entry(key.to_path_buf())
        .or_default()
        .push(stack, rating);
}

fn stored_rating(jpeg: &Path) -> Option<Rating> {
    read_sidecar(&shared_sidecar(jpeg).ok()?)
        .ok()
        .and_then(|document| document.rating)
}

fn remember_rating(jpeg: &Path, previous: Option<Rating>) {
    let key = match shared_sidecar(jpeg).and_then(fs::canonicalize) {
        Ok(key) => key,
        Err(_) => return,
    };
    let mut histories = rating_histories().lock().unwrap();
    let entry = histories.entry(key).or_default();
    entry.push(RatingStack::Undo, previous);
    entry.redo.clear();
}

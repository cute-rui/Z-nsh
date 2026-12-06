use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

mod sha1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FolderId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: FolderId,
    pub path: PathBuf,
    pub parent_id: Option<FolderId>,
    pub mtime: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
}

struct Snapshot {
    folders: Vec<ObservedFolder>,
    files: Vec<ObservedFile>,
}

pub struct Library {
    next_folder: u64,
    next_file: u64,
    folders: HashMap<PathBuf, Folder>,
    files: HashMap<(PathBuf, String), File>,
}

impl Library {
    pub fn new() -> Self {
        Self {
            next_folder: 0,
            next_file: 0,
            folders: HashMap::new(),
            files: HashMap::new(),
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

    pub fn files(&self) -> impl Iterator<Item = &File> {
        self.files.values()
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
                    },
                );
            }
        }
        self.files.retain(|key, _| seen_files.contains(key));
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
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let child = entry.path();
        if file_type.is_dir() {
            visit(&child, Some(path.to_path_buf()), snapshot)?;
        } else if file_type.is_file() {
            let meta = entry.metadata()?;
            snapshot.files.push(ObservedFile {
                folder: path.to_path_buf(),
                name: entry.file_name().to_string_lossy().into_owned(),
                size: meta.len(),
                mtime: unix_mtime(&meta)?,
                format: format_of(&child),
                sha1_head: sha1_head(&child)?,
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

fn format_of(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "jpeg",
        "nef" => "nef",
        "heif" | "heic" => "heif",
        "mov" => "mov",
        _ => "unknown",
    }
    .to_owned()
}

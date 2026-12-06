use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use nx_library::{File, Library};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("nx-library-{}-{}", std::process::id(), n));
        fs::create_dir(&path).unwrap();
        Self { path }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn named<'a>(library: &'a Library, name: &str) -> &'a File {
    library
        .files()
        .find(|file| file.name == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

#[test]
fn two_files_stay_two_rows_on_rescan() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("one.txt"), b"1").unwrap();
    fs::write(scratch.path.join("two.txt"), b"22").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 2);
    let root = fs::canonicalize(&scratch.path).unwrap();
    let one_id = named(&library, "one.txt").id;
    let two_id = named(&library, "two.txt").id;
    let root_id = library
        .folders()
        .find(|folder| folder.path == root)
        .unwrap()
        .id;

    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 2);
    assert_eq!(library.folders().count(), 1);
    assert_eq!(named(&library, "one.txt").id, one_id);
    assert_eq!(named(&library, "one.txt").folder_id, root_id);
    assert_eq!(named(&library, "one.txt").size, 1);
    let modified = fs::metadata(root.join("one.txt"))
        .unwrap()
        .modified()
        .unwrap();
    let mtime = modified.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    assert_eq!(named(&library, "one.txt").mtime, mtime);
    assert_eq!(named(&library, "two.txt").id, two_id);
    assert_eq!(named(&library, "two.txt").folder_id, root_id);
    assert_eq!(named(&library, "two.txt").size, 2);
    let folder = library
        .folders()
        .find(|folder| folder.path == root)
        .unwrap();
    assert_eq!(folder.id, root_id);
    assert!(folder.parent_id.is_none());
}

#[test]
fn changed_bytes_update_only_that_file_size() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("a.bin"), b"aa").unwrap();
    fs::write(scratch.path.join("b.bin"), b"b").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let other_id = named(&library, "b.bin").id;

    fs::write(scratch.path.join("a.bin"), b"aaaa").unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(named(&library, "a.bin").size, 4);
    assert_eq!(named(&library, "b.bin").size, 1);
    assert_eq!(named(&library, "b.bin").id, other_id);
}

#[test]
fn removed_file_is_absent_after_rescan() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("keep.txt"), b"k").unwrap();
    fs::write(scratch.path.join("drop.txt"), b"d").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    fs::remove_file(scratch.path.join("drop.txt")).unwrap();
    library.scan(&scratch.path).unwrap();
    assert!(library.files().all(|file| file.name != "drop.txt"));
    assert_eq!(named(&library, "keep.txt").size, 1);
    assert_eq!(library.files().count(), 1);
}

#[test]
fn nested_folder_links_to_its_parent() {
    let scratch = Scratch::new();
    let child = scratch.path.join("roll");
    fs::create_dir(&child).unwrap();
    fs::write(child.join("frame.nef"), b"raw").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let file = named(&library, "frame.nef");
    assert_eq!(file.size, 3);
    assert_eq!(file.format, "nef");
    assert!(file.shot_at.is_none());
    assert!(file.width.is_none());
    assert!(file.height.is_none());
    assert!(file.sha1_head.is_none());
    let folder = library
        .folders()
        .find(|folder| folder.id == file.folder_id)
        .unwrap();
    let root = fs::canonicalize(&scratch.path).unwrap();
    assert_eq!(folder.path, root.join("roll"));
    let parent = library
        .folders()
        .find(|item| Some(item.id) == folder.parent_id)
        .unwrap();
    assert_eq!(parent.path, root);
    assert!(parent.parent_id.is_none());
}

#[test]
fn missing_root_keeps_existing_rows() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("a.txt"), b"a").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let missing = scratch.path.join("nope");
    assert!(library.scan(&missing).is_err());
    assert_eq!(named(&library, "a.txt").size, 1);
}

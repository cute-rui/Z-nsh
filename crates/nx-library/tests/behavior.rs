use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use nx_library::{File, Library, Relation};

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
    assert_eq!(file.sha1_head, "ce15802a8c5e8e9db0ffaf10130ef265296e9ea4");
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
fn short_file_keeps_sha1_of_its_bytes() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("note.txt"), b"abc").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let file = named(&library, "note.txt");
    assert_eq!(file.size, 3);
    assert!(file.shot_at.is_none());
    assert!(file.width.is_none());
    assert!(file.height.is_none());
    assert_eq!(file.sha1_head, "a9993e364706816aba3e25717850c26c9cd0d89d");

    library.scan(&scratch.path).unwrap();
    let again = named(&library, "note.txt");
    assert_eq!(again.sha1_head, "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert!(again.shot_at.is_none());
    assert!(again.width.is_none());
    assert!(again.height.is_none());
}

#[test]
fn sha1_head_ignores_bytes_past_64_kib() {
    let scratch = Scratch::new();
    let mut bytes = vec![b'a'; 64 * 1024];
    bytes.push(b'b');
    fs::write(scratch.path.join("long.bin"), &bytes).unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(
        named(&library, "long.bin").sha1_head,
        "79db5888b5d38e10afbdbd14a19cd1caa9044c65"
    );
    library.scan(&scratch.path).unwrap();
    assert_eq!(
        named(&library, "long.bin").sha1_head,
        "79db5888b5d38e10afbdbd14a19cd1caa9044c65"
    );
}

#[test]
fn scan_sets_format_from_the_file_name() {
    let scratch = Scratch::new();
    let files = [
        ("photo.JPG", "jpeg"),
        ("other.JPEG", "jpeg"),
        ("raw.NeF", "nef"),
        ("still.Heif", "heif"),
        ("still.HEIC", "heif"),
        ("clip.Mov", "mov"),
        ("notes.TXT", "unknown"),
    ];
    for (name, _) in files {
        fs::write(scratch.path.join(name), b"x").unwrap();
    }
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    for (name, format) in files {
        assert_eq!(named(&library, name).format, format);
    }
}

#[test]
fn same_stem_jpeg_and_nef_are_one_relation() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("photo.jpg"), b"jpeg").unwrap();
    fs::write(scratch.path.join("photo.nef"), b"nef").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let jpeg = named(&library, "photo.jpg").id;
    let nef = named(&library, "photo.nef").id;
    assert_eq!(
        only_relation(&library),
        Relation {
            a_id: nef,
            b_id: jpeg,
            kind: "raw-jpeg",
        }
    );

    library.scan(&scratch.path).unwrap();
    assert_eq!(
        only_relation(&library),
        Relation {
            a_id: nef,
            b_id: jpeg,
            kind: "raw-jpeg",
        }
    );
}

#[test]
fn stem_and_extension_case_still_pairs() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("Photo.JPG"), b"jpeg").unwrap();
    fs::write(scratch.path.join("photo.NEF"), b"nef").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(
        only_relation(&library),
        Relation {
            a_id: named(&library, "photo.NEF").id,
            b_id: named(&library, "Photo.JPG").id,
            kind: "raw-jpeg",
        }
    );
}

#[test]
fn different_stems_do_not_pair() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("photo.jpg"), b"jpeg").unwrap();
    fs::write(scratch.path.join("other.nef"), b"nef").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.relations().count(), 0);
}

#[test]
fn two_jpegs_with_the_same_stem_do_not_pair() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("photo.jpg"), b"a").unwrap();
    fs::write(scratch.path.join("photo.jpeg"), b"b").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.relations().count(), 0);
}

#[test]
fn jpeg_and_nef_in_different_folders_do_not_pair() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("photo.jpg"), b"jpeg").unwrap();
    let roll = scratch.path.join("roll");
    fs::create_dir(&roll).unwrap();
    fs::write(roll.join("photo.nef"), b"nef").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.relations().count(), 0);
}

#[test]
fn each_shared_stem_is_its_own_relation() {
    let scratch = Scratch::new();
    for name in ["photo.jpg", "photo.nef", "other.jpg", "other.nef"] {
        fs::write(scratch.path.join(name), b"x").unwrap();
    }
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let relations: Vec<Relation> = library.relations().copied().collect();
    assert_eq!(relations.len(), 2);
    assert!(relations.contains(&Relation {
        a_id: named(&library, "photo.nef").id,
        b_id: named(&library, "photo.jpg").id,
        kind: "raw-jpeg",
    }));
    assert!(relations.contains(&Relation {
        a_id: named(&library, "other.nef").id,
        b_id: named(&library, "other.jpg").id,
        kind: "raw-jpeg",
    }));
}

#[test]
fn deleted_nef_drops_the_relation() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("photo.jpg"), b"j").unwrap();
    fs::write(scratch.path.join("photo.nef"), b"n").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.relations().count(), 1);
    fs::remove_file(scratch.path.join("photo.nef")).unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.relations().count(), 0);
    assert_eq!(named(&library, "photo.jpg").size, 1);
}

fn only_relation(library: &Library) -> Relation {
    let mut relations = library.relations().copied();
    let relation = relations.next().expect("relation");
    assert!(relations.next().is_none());
    relation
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

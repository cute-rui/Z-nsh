use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use nx_contract::{Adjust, CaptureTime, Crop, Exposure, Gps, Label, Rating};
use nx_core::{read_sidecar, write_sidecar};
use nx_library::{AlbumRule, File, Library, LibraryError, Relation, Task, TaskId, TaskState};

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

#[test]
fn jpeg_rating_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = named(&library, "photo.jpg").id;
    let sha1_head = named(&library, "photo.jpg").sha1_head.clone();
    assert!(named(&library, "photo.jpg").rating.is_none());

    Library::set_rating(&jpeg, 4).unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    assert_eq!(named(&library, "photo.jpg").id, id);
    assert_eq!(named(&library, "photo.jpg").sha1_head, sha1_head);
    assert_eq!(named(&library, "photo.jpg").rating, Rating::new(4).ok());

    Library::set_rating(&jpeg, 0).unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(named(&library, "photo.jpg").rating, Rating::new(0).ok());
    assert_eq!(named(&library, "photo.jpg").id, id);
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    fs::remove_file(scratch.path.join("photo.nxs")).unwrap();
    library.scan(&scratch.path).unwrap();
    assert!(named(&library, "photo.jpg").rating.is_none());
    assert_eq!(named(&library, "photo.jpg").id, id);
    assert_eq!(library.files().count(), 1);
}

#[test]
fn jpeg_gps_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert!(named(&library, "photo.jpg").gps.is_none());

    Library::set_rating(&jpeg, 4).unwrap();
    let gps = Gps::new(31_230_416, 121_473_701).unwrap();
    Library::set_gps(&jpeg, 31_230_416, 121_473_701).unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(named(&library, "photo.jpg").gps, Some(gps));
    assert_eq!(named(&library, "photo.jpg").rating, Rating::new(4).ok());

    let sidecar = scratch.path.join("photo.nxs");
    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_gps(&jpeg, 90_000_001, 121_473_701).unwrap_err();
    assert!(matches!(error, LibraryError::Gps));
    assert_eq!(fs::read(&sidecar).unwrap(), before);
    library.scan(&scratch.path).unwrap();
    assert_eq!(named(&library, "photo.jpg").gps, Some(gps));
    assert_eq!(named(&library, "photo.jpg").rating, Rating::new(4).ok());
}

#[test]
fn jpeg_capture_time_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    let plain = scratch.path.join("plain.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    fs::write(&plain, b"jpeg").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert!(named(&library, "photo.jpg").capture_time.is_none());
    assert!(named(&library, "plain.jpg").capture_time.is_none());

    Library::set_rating(&jpeg, 4).unwrap();
    let gps = Gps::new(31_230_416, 121_473_701).unwrap();
    Library::set_gps(&jpeg, 31_230_416, 121_473_701).unwrap();
    Library::set_capture_time(&jpeg, 1_700_000_000).unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(
        named(&library, "photo.jpg").capture_time,
        Some(CaptureTime::new(1_700_000_000))
    );
    assert_eq!(named(&library, "photo.jpg").rating, Rating::new(4).ok());
    assert_eq!(named(&library, "photo.jpg").gps, Some(gps));
    assert!(named(&library, "plain.jpg").capture_time.is_none());
}

#[test]
fn rating_six_does_not_leave_a_sidecar() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let error = Library::set_rating(&jpeg, 6).unwrap_err();
    assert!(matches!(error, LibraryError::Rating));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg"]);

    let sidecar = scratch.path.join("photo.nxs");
    write_sidecar(
        &sidecar,
        br#"{"schema":1,"editor":"Native Shell/1.0","rating":2}"#,
    )
    .unwrap();
    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_rating(&jpeg, 6).unwrap_err();
    assert!(matches!(error, LibraryError::Rating));
    assert_eq!(fs::read(&sidecar).unwrap(), before);
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);
}

#[test]
fn set_rating_keeps_the_rest_of_the_sidecar() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let sidecar = scratch.path.join("photo.nxs");
    write_sidecar(
        &sidecar,
        br#"{"schema":1,"editor":"Native Shell/1.0","note":"keep","rating":1}"#,
    )
    .unwrap();
    Library::set_rating(&jpeg, 5).unwrap();
    let document = read_sidecar(&sidecar).unwrap();
    assert_eq!(document.rating.map(|rating| rating.value()), Some(5));
    assert_eq!(document.editor, "Native Shell/1.0");
    assert_eq!(document.extra.get("note").map(String::as_str), Some("keep"));

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(named(&library, "photo.jpg").rating, Rating::new(5).ok());
    assert_eq!(library.files().count(), 1);
}

#[test]
fn jpeg_label_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    Library::set_label(&jpeg, 5).unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let file = named(&library, "photo.jpg");
    let id = file.id;
    assert_eq!(file.label.map(Label::value), Some(5));
    assert!(file.rating.is_none());
    assert_eq!(library.files().count(), 1);

    Library::set_rating(&jpeg, 4).unwrap();
    for name in [0, 9] {
        Library::set_label(&jpeg, name).unwrap();
        library.scan(&scratch.path).unwrap();
        let file = named(&library, "photo.jpg");
        assert_eq!(file.id, id);
        assert_eq!(file.label.map(Label::value), Some(name as u8));
        assert_eq!(file.rating, Rating::new(4).ok());
        assert_eq!(library.files().count(), 1);
    }

    let document = read_sidecar(&scratch.path.join("photo.nxs")).unwrap();
    assert_eq!(document.rating.map(|rating| rating.value()), Some(4));
    assert_eq!(document.label.map(Label::value), Some(9));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);
}

#[test]
fn unknown_label_does_not_replace_the_sidecar() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let error = Library::set_label(&jpeg, 10).unwrap_err();
    assert!(matches!(error, LibraryError::Label));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg"]);

    let sidecar = scratch.path.join("photo.nxs");
    write_sidecar(
        &sidecar,
        br#"{"schema":1,"editor":"Native Shell/1.0","rating":2,"label":0}"#,
    )
    .unwrap();
    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_label(&jpeg, 10).unwrap_err();
    assert!(matches!(error, LibraryError::Label));
    assert_eq!(fs::read(&sidecar).unwrap(), before);
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    assert_eq!(named(&library, "photo.jpg").rating, Rating::new(2).ok());
    assert_eq!(
        named(&library, "photo.jpg").label.map(Label::value),
        Some(0)
    );
}

#[test]
fn a_sidecar_alone_is_not_a_file_row() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("photo.nxs"), b"{}").unwrap();
    fs::write(scratch.path.join("Photo.NXS"), b"{}").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 0);
}

#[test]
fn rating_a_raw_creates_its_sidecar() {
    let scratch = Scratch::new();
    let raw = scratch.path.join("photo.nef");
    fs::write(&raw, b"nef").unwrap();
    Library::set_rating(&raw,4).unwrap();
    assert_eq!(entry_names(&scratch.path),["photo.nef","photo.nxs"]);
}

#[test]
fn jpeg_and_raw_share_rating_and_edits() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("Photo.JPG");
    fs::write(&jpeg, b"jpeg").unwrap();
    fs::write(scratch.path.join("photo.NEF"), b"nef").unwrap();
    Library::set_rating(&jpeg, 3).unwrap();
    assert!(scratch.path.join("Photo.nxs").is_file());
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 2);
    assert_eq!(
        only_relation(&library),
        Relation {
            a_id: named(&library, "photo.NEF").id,
            b_id: named(&library, "Photo.JPG").id,
            kind: "raw-jpeg",
        }
    );
    assert_eq!(named(&library, "Photo.JPG").rating, Rating::new(3).ok());
    assert_eq!(named(&library, "photo.NEF").rating, Rating::new(3).ok());
    Library::set_adjust(&scratch.path.join("photo.NEF"),r#"{"exposure":1}"#).unwrap();
    library.scan(&scratch.path).unwrap();
    assert!(named(&library,"Photo.JPG").adjust.is_some());
    assert_eq!(named(&library,"Photo.JPG").adjust,named(&library,"photo.NEF").adjust);
    assert_eq!(entry_names(&scratch.path).iter().filter(|n|n.ends_with(".nxs")).count(),1);
}

#[test]
fn jpeg_protect_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = named(&library, "photo.jpg").id;
    assert!(named(&library, "photo.jpg").protect.is_none());

    Library::set_protect(&jpeg, true).unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    assert_eq!(named(&library, "photo.jpg").id, id);
    assert_eq!(named(&library, "photo.jpg").protect, Some(true));

    Library::set_protect(&jpeg, false).unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(named(&library, "photo.jpg").protect, Some(false));
    assert_eq!(named(&library, "photo.jpg").id, id);
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);
}

#[test]
fn set_protect_keeps_rating_and_label() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    Library::set_rating(&jpeg, 4).unwrap();
    Library::set_label(&jpeg, 5).unwrap();
    Library::set_protect(&jpeg, true).unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let file = named(&library, "photo.jpg");
    assert_eq!(file.rating, Rating::new(4).ok());
    assert_eq!(file.label.map(Label::value), Some(5));
    assert_eq!(file.protect, Some(true));
    assert_eq!(library.files().count(), 1);

    Library::set_protect(&jpeg, false).unwrap();
    library.scan(&scratch.path).unwrap();
    let file = named(&library, "photo.jpg");
    assert_eq!(file.rating, Rating::new(4).ok());
    assert_eq!(file.label.map(Label::value), Some(5));
    assert_eq!(file.protect, Some(false));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let document = read_sidecar(&scratch.path.join("photo.nxs")).unwrap();
    assert_eq!(document.rating.map(|rating| rating.value()), Some(4));
    assert_eq!(document.label.map(Label::value), Some(5));
    assert_eq!(document.protect, Some(false));
}

#[test]
fn jpeg_crop_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = named(&library, "photo.jpg").id;
    assert!(named(&library, "photo.jpg").crop.is_none());

    Library::set_crop(&jpeg, "1,2,3,4,0.5").unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    assert_eq!(named(&library, "photo.jpg").id, id);
    assert_eq!(
        crop_numbers(named(&library, "photo.jpg").crop),
        Some((1.0, 2.0, 3.0, 4.0, 0.5))
    );

    Library::set_crop(&jpeg, "10,20,30,40,90").unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(
        crop_numbers(named(&library, "photo.jpg").crop),
        Some((10.0, 20.0, 30.0, 40.0, 90.0))
    );
    assert_eq!(named(&library, "photo.jpg").id, id);
    assert_eq!(library.files().count(), 1);
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);
}

#[test]
fn bad_crop_does_not_replace_the_sidecar() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let error = Library::set_crop(&jpeg, "1,2,3,4").unwrap_err();
    assert!(matches!(error, LibraryError::Crop));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg"]);

    let sidecar = scratch.path.join("photo.nxs");
    write_sidecar(
        &sidecar,
        br#"{"schema":1,"editor":"Native Shell/1.0","rating":2,"label":0,"protect":true,"crop":"1,2,3,4,0"}"#,
    )
    .unwrap();
    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_crop(&jpeg, "1,2,3,4").unwrap_err();
    assert!(matches!(error, LibraryError::Crop));
    assert_eq!(fs::read(&sidecar).unwrap(), before);

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    let file = named(&library, "photo.jpg");
    assert_eq!(file.rating, Rating::new(2).ok());
    assert_eq!(file.label.map(Label::value), Some(0));
    assert_eq!(file.protect, Some(true));
    assert_eq!(crop_numbers(file.crop), Some((1.0, 2.0, 3.0, 4.0, 0.0)));
}

#[test]
fn set_crop_keeps_rating_label_and_protect() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    Library::set_rating(&jpeg, 4).unwrap();
    Library::set_label(&jpeg, 5).unwrap();
    Library::set_protect(&jpeg, true).unwrap();
    Library::set_crop(&jpeg, "8,9,100,200,1.5").unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let file = named(&library, "photo.jpg");
    assert_eq!(file.rating, Rating::new(4).ok());
    assert_eq!(file.label.map(Label::value), Some(5));
    assert_eq!(file.protect, Some(true));
    assert_eq!(crop_numbers(file.crop), Some((8.0, 9.0, 100.0, 200.0, 1.5)));
    assert_eq!(library.files().count(), 1);

    let document = read_sidecar(&scratch.path.join("photo.nxs")).unwrap();
    assert_eq!(document.rating.map(|rating| rating.value()), Some(4));
    assert_eq!(document.label.map(Label::value), Some(5));
    assert_eq!(document.protect, Some(true));
    assert_eq!(
        crop_numbers(document.crop),
        Some((8.0, 9.0, 100.0, 200.0, 1.5))
    );
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);
}

#[test]
fn jpeg_style_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = named(&library, "photo.jpg").id;
    assert!(named(&library, "photo.jpg").style_id.is_none());

    Library::set_style(&jpeg, "standard").unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    assert_eq!(named(&library, "photo.jpg").id, id);
    assert_eq!(
        named(&library, "photo.jpg").style_id.as_deref(),
        Some("standard")
    );
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);
}

#[test]
fn bad_style_does_not_replace_the_sidecar() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    for id in ["", "warm/standard", "warm\\standard"] {
        let error = Library::set_style(&jpeg, id).unwrap_err();
        assert!(matches!(error, LibraryError::Style));
        assert_eq!(entry_names(&scratch.path), ["photo.jpg"]);
    }

    let sidecar = scratch.path.join("photo.nxs");
    write_sidecar(
        &sidecar,
        br#"{"schema":1,"editor":"Native Shell/1.0","rating":2,"label":0,"protect":true,"crop":"1,2,3,4,0","styleId":"portrait"}"#,
    )
    .unwrap();
    let before = fs::read(&sidecar).unwrap();
    for id in ["", "warm/standard", "warm\\standard"] {
        let error = Library::set_style(&jpeg, id).unwrap_err();
        assert!(matches!(error, LibraryError::Style));
        assert_eq!(fs::read(&sidecar).unwrap(), before);
    }
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    let file = named(&library, "photo.jpg");
    assert_eq!(file.style_id.as_deref(), Some("portrait"));
    assert_eq!(file.rating, Rating::new(2).ok());
    assert_eq!(file.label.map(Label::value), Some(0));
    assert_eq!(file.protect, Some(true));
    assert_eq!(crop_numbers(file.crop), Some((1.0, 2.0, 3.0, 4.0, 0.0)));
}

#[test]
fn set_style_keeps_rating_label_protect_and_crop() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    Library::set_rating(&jpeg, 4).unwrap();
    Library::set_label(&jpeg, 5).unwrap();
    Library::set_protect(&jpeg, true).unwrap();
    Library::set_crop(&jpeg, "8,9,100,200,1.5").unwrap();
    Library::set_style(&jpeg, "standard").unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    let file = named(&library, "photo.jpg");
    assert_eq!(file.style_id.as_deref(), Some("standard"));
    assert_eq!(file.rating, Rating::new(4).ok());
    assert_eq!(file.label.map(Label::value), Some(5));
    assert_eq!(file.protect, Some(true));
    assert_eq!(crop_numbers(file.crop), Some((8.0, 9.0, 100.0, 200.0, 1.5)));

    let document = read_sidecar(&scratch.path.join("photo.nxs")).unwrap();
    assert_eq!(document.style_id.as_deref(), Some("standard"));
    assert_eq!(document.rating.map(|rating| rating.value()), Some(4));
    assert_eq!(document.label.map(Label::value), Some(5));
    assert_eq!(document.protect, Some(true));
    assert_eq!(
        crop_numbers(document.crop),
        Some((8.0, 9.0, 100.0, 200.0, 1.5))
    );
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);
}

#[test]
fn jpeg_adjust_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = named(&library, "photo.jpg").id;
    assert!(named(&library, "photo.jpg").adjust.is_none());

    Library::set_adjust(&jpeg, r#"{"exposure":1}"#).unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    assert_eq!(named(&library, "photo.jpg").id, id);
    assert_eq!(
        exposure_stops(&named(&library, "photo.jpg").adjust),
        Some(1.0)
    );
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);
}

#[test]
fn exposure_nine_does_not_replace_the_sidecar() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let error = Library::set_adjust(&jpeg, r#"{"exposure":9}"#).unwrap_err();
    assert!(matches!(error, LibraryError::Adjust));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg"]);

    let sidecar = scratch.path.join("photo.nxs");
    write_sidecar(
        &sidecar,
        br#"{"schema":1,"editor":"Native Shell/1.0","rating":2,"label":0,"protect":true,"crop":"1,2,3,4,0","styleId":"portrait","adjust":{"exposure":0.5}}"#,
    )
    .unwrap();
    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_adjust(&jpeg, r#"{"exposure":9}"#).unwrap_err();
    assert!(matches!(error, LibraryError::Adjust));
    assert_eq!(fs::read(&sidecar).unwrap(), before);
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    let file = named(&library, "photo.jpg");
    assert_eq!(exposure_stops(&file.adjust), Some(0.5));
    assert_eq!(file.style_id.as_deref(), Some("portrait"));
    assert_eq!(file.rating, Rating::new(2).ok());
    assert_eq!(file.label.map(Label::value), Some(0));
    assert_eq!(file.protect, Some(true));
    assert_eq!(crop_numbers(file.crop), Some((1.0, 2.0, 3.0, 4.0, 0.0)));
}

#[test]
fn set_adjust_keeps_style_crop_rating_label_and_protect() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    Library::set_rating(&jpeg, 4).unwrap();
    Library::set_label(&jpeg, 5).unwrap();
    Library::set_protect(&jpeg, true).unwrap();
    Library::set_crop(&jpeg, "8,9,100,200,1.5").unwrap();
    Library::set_style(&jpeg, "standard").unwrap();
    Library::set_adjust(&jpeg, r#"{"exposure":1}"#).unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    let file = named(&library, "photo.jpg");
    assert_eq!(exposure_stops(&file.adjust), Some(1.0));
    assert_eq!(file.style_id.as_deref(), Some("standard"));
    assert_eq!(file.rating, Rating::new(4).ok());
    assert_eq!(file.label.map(Label::value), Some(5));
    assert_eq!(file.protect, Some(true));
    assert_eq!(crop_numbers(file.crop), Some((8.0, 9.0, 100.0, 200.0, 1.5)));

    let document = read_sidecar(&scratch.path.join("photo.nxs")).unwrap();
    assert_eq!(exposure_stops(&document.adjust), Some(1.0));
    assert_eq!(document.style_id.as_deref(), Some("standard"));
    assert_eq!(document.rating.map(|rating| rating.value()), Some(4));
    assert_eq!(document.label.map(Label::value), Some(5));
    assert_eq!(document.protect, Some(true));
    assert_eq!(
        crop_numbers(document.crop),
        Some((8.0, 9.0, 100.0, 200.0, 1.5))
    );
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);
}

#[test]
fn jpeg_headline_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    Library::set_adjust(&jpeg, r#"{"exposure":1}"#).unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = named(&library, "photo.jpg").id;
    assert!(named(&library, "photo.jpg").headline.is_none());
    assert_eq!(
        exposure_stops(&named(&library, "photo.jpg").adjust),
        Some(1.0)
    );

    Library::set_headline(&jpeg, "vows at dusk").unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    assert_eq!(named(&library, "photo.jpg").id, id);
    let file = named(&library, "photo.jpg");
    assert_eq!(file.headline.as_deref(), Some("vows at dusk"));
    assert_eq!(exposure_stops(&file.adjust), Some(1.0));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let document = read_sidecar(&scratch.path.join("photo.nxs")).unwrap();
    assert_eq!(document.headline.as_deref(), Some("vows at dusk"));
    assert_eq!(exposure_stops(&document.adjust), Some(1.0));
}

#[test]
fn empty_headline_does_not_replace_the_sidecar() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let error = Library::set_headline(&jpeg, "").unwrap_err();
    assert!(matches!(error, LibraryError::Headline));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg"]);

    let sidecar = scratch.path.join("photo.nxs");
    write_sidecar(
        &sidecar,
        br#"{"schema":1,"editor":"Native Shell/1.0","adjust":{"exposure":1},"headline":"kept"}"#,
    )
    .unwrap();
    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_headline(&jpeg, "").unwrap_err();
    assert!(matches!(error, LibraryError::Headline));
    assert_eq!(fs::read(&sidecar).unwrap(), before);
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    let file = named(&library, "photo.jpg");
    assert_eq!(file.headline.as_deref(), Some("kept"));
    assert_eq!(exposure_stops(&file.adjust), Some(1.0));
}

#[test]
fn jpeg_caption_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    Library::set_rating(&jpeg, 4).unwrap();
    Library::set_capture_time(&jpeg, 1_700_000_000).unwrap();
    Library::set_caption(&jpeg, "Dawn").unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let file = named(&library, "photo.jpg");
    assert_eq!(file.caption.as_deref(), Some("Dawn"));
    assert_eq!(file.rating, Rating::new(4).ok());
    assert_eq!(file.capture_time, Some(CaptureTime::new(1_700_000_000)));

    let sidecar = scratch.path.join("photo.nxs");
    let document = read_sidecar(&sidecar).unwrap();
    assert_eq!(document.caption.as_deref(), Some("Dawn"));
    assert!(document.extra.get("caption").is_none());
    assert_eq!(document.rating.map(|rating| rating.value()), Some(4));
    assert_eq!(
        document.capture_time().unwrap(),
        Some(CaptureTime::new(1_700_000_000))
    );

    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_caption(&jpeg, "").unwrap_err();
    assert!(matches!(error, LibraryError::Caption));
    assert_eq!(fs::read(&sidecar).unwrap(), before);
}

#[test]
fn jpeg_author_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    Library::set_rating(&jpeg, 4).unwrap();
    Library::set_caption(&jpeg, "Dawn").unwrap();
    Library::set_author(&jpeg, "Ada").unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let file = named(&library, "photo.jpg");
    assert_eq!(file.author.as_deref(), Some("Ada"));
    assert_eq!(file.caption.as_deref(), Some("Dawn"));
    assert_eq!(file.rating, Rating::new(4).ok());

    let sidecar = scratch.path.join("photo.nxs");
    let document = read_sidecar(&sidecar).unwrap();
    assert_eq!(document.author.as_deref(), Some("Ada"));
    assert!(document.extra.get("author").is_none());
    assert_eq!(document.caption.as_deref(), Some("Dawn"));
    assert_eq!(document.rating.map(|rating| rating.value()), Some(4));

    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_author(&jpeg, "").unwrap_err();
    assert!(matches!(error, LibraryError::Author));
    assert_eq!(fs::read(&sidecar).unwrap(), before);
}

#[test]
fn jpeg_rights_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    Library::set_headline(&jpeg, "vows at dusk").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = named(&library, "photo.jpg").id;
    assert!(named(&library, "photo.jpg").rights.is_none());
    assert_eq!(
        named(&library, "photo.jpg").headline.as_deref(),
        Some("vows at dusk")
    );

    Library::set_rights(&jpeg, "studio 2026").unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    assert_eq!(named(&library, "photo.jpg").id, id);
    let file = named(&library, "photo.jpg");
    assert_eq!(file.rights.as_deref(), Some("studio 2026"));
    assert_eq!(file.headline.as_deref(), Some("vows at dusk"));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let document = read_sidecar(&scratch.path.join("photo.nxs")).unwrap();
    assert_eq!(document.rights.as_deref(), Some("studio 2026"));
    assert_eq!(document.headline.as_deref(), Some("vows at dusk"));
}

#[test]
fn empty_rights_does_not_replace_the_sidecar() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let error = Library::set_rights(&jpeg, "").unwrap_err();
    assert!(matches!(error, LibraryError::Rights));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg"]);

    let sidecar = scratch.path.join("photo.nxs");
    write_sidecar(
        &sidecar,
        br#"{"schema":1,"editor":"Native Shell/1.0","headline":"kept","rights":"studio"}"#,
    )
    .unwrap();
    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_rights(&jpeg, "").unwrap_err();
    assert!(matches!(error, LibraryError::Rights));
    assert_eq!(fs::read(&sidecar).unwrap(), before);
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    let file = named(&library, "photo.jpg");
    assert_eq!(file.rights.as_deref(), Some("studio"));
    assert_eq!(file.headline.as_deref(), Some("kept"));
}

#[test]
fn jpeg_subject_comes_back_on_the_next_scan() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    Library::set_rights(&jpeg, "studio 2026").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = named(&library, "photo.jpg").id;
    assert!(named(&library, "photo.jpg").subject.is_empty());
    assert_eq!(
        named(&library, "photo.jpg").rights.as_deref(),
        Some("studio 2026")
    );

    Library::set_subject(&jpeg, &["bride", "hall"]).unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    assert_eq!(named(&library, "photo.jpg").id, id);
    let file = named(&library, "photo.jpg");
    assert_eq!(file.subject, ["bride", "hall"]);
    assert_eq!(file.rights.as_deref(), Some("studio 2026"));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let document = read_sidecar(&scratch.path.join("photo.nxs")).unwrap();
    assert_eq!(document.subject, ["bride", "hall"]);
    assert_eq!(document.rights.as_deref(), Some("studio 2026"));
}

#[test]
fn empty_subject_does_not_replace_the_sidecar() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let error = Library::set_subject(&jpeg, &[]).unwrap_err();
    assert!(matches!(error, LibraryError::Subject));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg"]);

    let sidecar = scratch.path.join("photo.nxs");
    write_sidecar(
        &sidecar,
        br#"{"schema":1,"editor":"Native Shell/1.0","rights":"studio","subject":["kept"]}"#,
    )
    .unwrap();
    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_subject(&jpeg, &[]).unwrap_err();
    assert!(matches!(error, LibraryError::Subject));
    assert_eq!(fs::read(&sidecar).unwrap(), before);
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    let file = named(&library, "photo.jpg");
    assert_eq!(file.subject, ["kept"]);
    assert_eq!(file.rights.as_deref(), Some("studio"));
}

#[test]
fn blank_keyword_does_not_replace_the_sidecar() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let error = Library::set_subject(&jpeg, &["bride", ""]).unwrap_err();
    assert!(matches!(error, LibraryError::Subject));
    assert_eq!(entry_names(&scratch.path), ["photo.jpg"]);

    let sidecar = scratch.path.join("photo.nxs");
    write_sidecar(
        &sidecar,
        br#"{"schema":1,"editor":"Native Shell/1.0","rights":"studio","subject":["kept","hall"]}"#,
    )
    .unwrap();
    let before = fs::read(&sidecar).unwrap();
    let error = Library::set_subject(&jpeg, &["bride", ""]).unwrap_err();
    assert!(matches!(error, LibraryError::Subject));
    assert_eq!(fs::read(&sidecar).unwrap(), before);
    assert_eq!(entry_names(&scratch.path), ["photo.jpg", "photo.nxs"]);

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 1);
    let file = named(&library, "photo.jpg");
    assert_eq!(file.subject, ["kept", "hall"]);
    assert_eq!(file.rights.as_deref(), Some("studio"));
}

#[test]
fn subject_on_video_writes_nothing() {
    let scratch = Scratch::new();
    let raw = scratch.path.join("photo.mov");
    fs::write(&raw, b"nef").unwrap();
    let error = Library::set_subject(&raw, &["bride"]).unwrap_err();
    assert!(matches!(error, LibraryError::NotAJpeg));
    assert_eq!(entry_names(&scratch.path), ["photo.mov"]);
}

#[test]
fn rating_at_least_keeps_files_at_or_above_the_threshold() {
    let scratch = Scratch::new();
    let five = scratch.path.join("five.jpg");
    let two = scratch.path.join("two.jpg");
    let plain = scratch.path.join("plain.jpg");
    fs::write(&five, b"five").unwrap();
    fs::write(&two, b"two").unwrap();
    fs::write(&plain, b"plain").unwrap();
    Library::set_rating(&five, 5).unwrap();
    Library::set_rating(&two, 2).unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    library.add_album("picks", AlbumRule::RatingAtLeast(Rating::new(4).unwrap()));
    assert_eq!(album_file_names(&library, "picks"), ["five.jpg"]);

    library.add_album("more", AlbumRule::RatingAtLeast(Rating::new(2).unwrap()));
    assert_eq!(album_file_names(&library, "picks"), ["five.jpg"]);
    assert_eq!(album_file_names(&library, "more"), ["five.jpg", "two.jpg"]);
}

#[test]
fn label_album_keeps_only_files_with_that_label() {
    let scratch = Scratch::new();
    let red = scratch.path.join("red.jpg");
    let blue = scratch.path.join("blue.jpg");
    let plain = scratch.path.join("plain.jpg");
    fs::write(&red, b"red").unwrap();
    fs::write(&blue, b"blue").unwrap();
    fs::write(&plain, b"plain").unwrap();
    Library::set_label(&red, 0).unwrap();
    Library::set_label(&blue, 6).unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    library.add_album("reds", AlbumRule::Label(Label::new(0).unwrap()));
    assert_eq!(album_file_names(&library, "reds"), ["red.jpg"]);
}

#[test]
fn keyword_album_keeps_only_files_whose_subject_includes_that_word() {
    let scratch = Scratch::new();
    let wedding = scratch.path.join("wedding.jpg");
    let rain = scratch.path.join("rain.jpg");
    let plain = scratch.path.join("plain.jpg");
    fs::write(&wedding, b"wedding").unwrap();
    fs::write(&rain, b"rain").unwrap();
    fs::write(&plain, b"plain").unwrap();
    Library::set_subject(&wedding, &["Wedding", "rain"]).unwrap();
    Library::set_subject(&rain, &["rain"]).unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    library.add_album("weddings", AlbumRule::SubjectIncludes("wedding".to_owned()));
    assert_eq!(album_file_names(&library, "weddings"), ["wedding.jpg"]);
}

#[test]
fn format_album_keeps_only_files_of_that_format() {
    let scratch = Scratch::new();
    fs::write(scratch.path.join("photo.jpg"), b"jpeg").unwrap();
    fs::write(scratch.path.join("photo.nef"), b"nef").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    library.add_album("jpegs", AlbumRule::Format("jpeg".to_owned()));
    assert_eq!(album_file_names(&library, "jpegs"), ["photo.jpg"]);
}

#[test]
fn capture_time_album_keeps_files_at_or_after_the_second() {
    let scratch = Scratch::new();
    let later = scratch.path.join("later.jpg");
    let earlier = scratch.path.join("earlier.jpg");
    let plain = scratch.path.join("plain.jpg");
    fs::write(&later, b"later").unwrap();
    fs::write(&earlier, b"earlier").unwrap();
    fs::write(&plain, b"plain").unwrap();
    Library::set_capture_time(&later, 1_700_000_000).unwrap();
    Library::set_capture_time(&earlier, 1_699_999_999).unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 3);
    library.add_album(
        "recent",
        AlbumRule::CaptureTimeAtLeast(CaptureTime::new(1_700_000_000)),
    );
    assert_eq!(album_file_names(&library, "recent"), ["later.jpg"]);
}

#[test]
fn author_album_keeps_only_the_exact_name() {
    let scratch = Scratch::new();
    let ada = scratch.path.join("ada.jpg");
    let lower = scratch.path.join("lower.jpg");
    let plain = scratch.path.join("plain.jpg");
    fs::write(&ada, b"ada").unwrap();
    fs::write(&lower, b"lower").unwrap();
    fs::write(&plain, b"plain").unwrap();
    Library::set_author(&ada, "Ada").unwrap();
    Library::set_author(&lower, "ada").unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 3);
    library.add_album("adas", AlbumRule::Author("Ada".to_owned()));
    assert_eq!(album_file_names(&library, "adas"), ["ada.jpg"]);
}

#[test]
fn protected_album_keeps_only_the_protected_file() {
    let scratch = Scratch::new();
    let protected = scratch.path.join("protected.jpg");
    let cleared = scratch.path.join("cleared.jpg");
    let plain = scratch.path.join("plain.jpg");
    fs::write(&protected, b"protected").unwrap();
    fs::write(&cleared, b"cleared").unwrap();
    fs::write(&plain, b"plain").unwrap();
    Library::set_protect(&protected, true).unwrap();
    Library::set_protect(&cleared, false).unwrap();

    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    assert_eq!(library.files().count(), 3);
    library.add_album("locked", AlbumRule::Protected);
    assert_eq!(album_file_names(&library, "locked"), ["protected.jpg"]);
}

#[test]
fn manual_album_lists_both_added_jpegs() {
    let scratch = Scratch::new();
    let one = scratch.path.join("one.jpg");
    let two = scratch.path.join("two.jpg");
    fs::write(&one, b"one").unwrap();
    fs::write(&two, b"two").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = library.add_manual_album("roll");
    library.add_album_file(id, &one).unwrap();
    library.add_album_file(id, &two).unwrap();
    assert_eq!(album_file_names(&library, "roll"), ["one.jpg", "two.jpg"]);
    library.add_album_file(id, &one).unwrap();
    assert_eq!(album_file_names(&library, "roll"), ["one.jpg", "two.jpg"]);
}

#[test]
fn adding_an_unscanned_jpeg_leaves_the_manual_album_unchanged() {
    let scratch = Scratch::new();
    let one = scratch.path.join("one.jpg");
    fs::write(&one, b"one").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = library.add_manual_album("roll");
    library.add_album_file(id, &one).unwrap();
    let extra = scratch.path.join("extra.jpg");
    fs::write(&extra, b"extra").unwrap();
    let error = library.add_album_file(id, &extra).unwrap_err();
    assert!(matches!(error, LibraryError::NotInLibrary));
    assert_eq!(library.files().count(), 1);
    assert_eq!(album_file_names(&library, "roll"), ["one.jpg"]);
}

#[test]
fn rescan_drops_a_deleted_jpeg_from_the_manual_album() {
    let scratch = Scratch::new();
    let one = scratch.path.join("one.jpg");
    let two = scratch.path.join("two.jpg");
    fs::write(&one, b"one").unwrap();
    fs::write(&two, b"two").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = library.add_manual_album("roll");
    library.add_album_file(id, &one).unwrap();
    library.add_album_file(id, &two).unwrap();
    fs::remove_file(&two).unwrap();
    library.scan(&scratch.path).unwrap();
    assert_eq!(album_file_names(&library, "roll"), ["one.jpg"]);
}

#[test]
fn enqueue_returns_a_different_id_each_time() {
    let mut library = Library::new();
    let first = library.enqueue_task("export");
    let second = library.enqueue_task("copy");
    assert_ne!(first, second);
    let export = stored_task(&library, first);
    assert_eq!(export.kind, "export");
    assert_eq!(export.state, TaskState::Queued);
    assert_eq!(export.progress.value(), 0);
    assert_eq!(export.retries, 0);
    assert_eq!(export.elapsed_ms, 0);
    let copy = stored_task(&library, second);
    assert_eq!(copy.kind, "copy");
    assert_eq!(copy.state, TaskState::Queued);
    assert_eq!(copy.progress.value(), 0);
    assert_eq!(copy.retries, 0);
    assert_eq!(copy.elapsed_ms, 0);
    assert_eq!(library.tasks().count(), 2);
}

#[test]
fn task_progress_accepts_0_through_100_and_rejects_101() {
    let mut library = Library::new();
    let id = library.enqueue_task("export");
    library.set_task_progress(id, 0).unwrap();
    assert_eq!(stored_task(&library, id).progress.value(), 0);
    library.set_task_progress(id, 100).unwrap();
    assert_eq!(stored_task(&library, id).progress.value(), 100);
    library.set_task_progress(id, 40).unwrap();
    let error = library.set_task_progress(id, 101).unwrap_err();
    assert!(matches!(error, LibraryError::Progress));
    let task = stored_task(&library, id);
    assert_eq!(task.progress.value(), 40);
    assert_eq!(task.state, TaskState::Queued);
}

#[test]
fn failing_a_task_stores_the_error_code() {
    let mut library = Library::new();
    let id = library.enqueue_task("upload");
    library.set_task_progress(id, 25).unwrap();
    library.fail_task(id, "NETWORK").unwrap();
    let task = stored_task(&library, id);
    assert_eq!(
        task.state,
        TaskState::Failed {
            error_code: "NETWORK".to_owned(),
        }
    );
    assert_eq!(task.progress.value(), 25);
    assert_eq!(task.kind, "upload");
}

#[test]
fn a_failed_task_rejects_a_later_progress_update() {
    let mut library = Library::new();
    let failed = library.enqueue_task("export");
    library.set_task_progress(failed, 20).unwrap();
    library.fail_task(failed, "DISK").unwrap();

    let error = library.set_task_progress(failed, 80).unwrap_err();
    assert!(matches!(error, LibraryError::Failed));
    let task = stored_task(&library, failed);
    assert_eq!(task.progress.value(), 20);
    assert_eq!(
        task.state,
        TaskState::Failed {
            error_code: "DISK".to_owned(),
        }
    );

    let live = library.enqueue_task("copy");
    library.set_task_progress(live, 20).unwrap();
    library.set_task_progress(live, 80).unwrap();
    let task = stored_task(&library, live);
    assert_eq!(task.progress.value(), 80);
    assert_eq!(task.state, TaskState::Queued);
}

#[test]
fn a_failed_task_keeps_its_bytes_and_rejects_later_updates() {
    let mut library = Library::new();
    let id = library.enqueue_task("upload");
    assert_eq!(stored_task(&library, id).bytes, 0);
    library.set_task_bytes(id, 4096).unwrap();
    assert_eq!(stored_task(&library, id).bytes, 4096);
    library.set_task_bytes(id, 8192).unwrap();
    assert_eq!(stored_task(&library, id).bytes, 8192);
    library.set_task_bytes(id, 4096).unwrap();
    library.set_task_progress(id, 30).unwrap();
    library.fail_task(id, "NETWORK").unwrap();
    let failed = TaskState::Failed {
        error_code: "NETWORK".to_owned(),
    };
    let task = stored_task(&library, id);
    assert_eq!(task.bytes, 4096);
    assert_eq!(task.progress.value(), 30);
    assert_eq!(task.state, failed);

    let progress_error = library.set_task_progress(id, 90).unwrap_err();
    assert!(matches!(progress_error, LibraryError::Failed));
    assert_eq!(stored_task(&library, id).progress.value(), 30);
    let bytes_error = library.set_task_bytes(id, 8192).unwrap_err();
    assert!(matches!(bytes_error, LibraryError::Failed));
    let task = stored_task(&library, id);
    assert_eq!(task.bytes, 4096);
    assert_eq!(task.progress.value(), 30);
    assert_eq!(task.state, failed);
}

#[test]
fn a_failed_task_keeps_its_retries_and_rejects_a_later_write() {
    let mut library = Library::new();
    let id = library.enqueue_task("upload");
    assert_eq!(stored_task(&library, id).retries, 0);
    library.set_task_retries(id, 1).unwrap();
    assert_eq!(stored_task(&library, id).retries, 1);
    library.set_task_retries(id, 2).unwrap();
    assert_eq!(stored_task(&library, id).retries, 2);
    library.set_task_bytes(id, 4096).unwrap();
    library.set_task_progress(id, 30).unwrap();
    library.fail_task(id, "NETWORK").unwrap();
    let failed = TaskState::Failed {
        error_code: "NETWORK".to_owned(),
    };
    let task = stored_task(&library, id);
    assert_eq!(task.retries, 2);
    assert_eq!(task.bytes, 4096);
    assert_eq!(task.progress.value(), 30);
    assert_eq!(task.state, failed);

    let retries_error = library.set_task_retries(id, 3).unwrap_err();
    assert!(matches!(retries_error, LibraryError::Failed));
    let progress_error = library.set_task_progress(id, 90).unwrap_err();
    assert!(matches!(progress_error, LibraryError::Failed));
    let task = stored_task(&library, id);
    assert_eq!(task.retries, 2);
    assert_eq!(task.bytes, 4096);
    assert_eq!(task.progress.value(), 30);
    assert_eq!(task.state, failed);
}

#[test]
fn a_failed_task_keeps_its_elapsed_time_and_rejects_a_later_write() {
    let mut library = Library::new();
    let id = library.enqueue_task("upload");
    assert_eq!(stored_task(&library, id).elapsed_ms, 0);
    library.set_task_elapsed(id, 500).unwrap();
    assert_eq!(stored_task(&library, id).elapsed_ms, 500);
    library.set_task_elapsed(id, 1500).unwrap();
    assert_eq!(stored_task(&library, id).elapsed_ms, 1500);
    library.set_task_retries(id, 2).unwrap();
    library.set_task_bytes(id, 4096).unwrap();
    library.set_task_progress(id, 30).unwrap();
    library.fail_task(id, "NETWORK").unwrap();
    let failed = TaskState::Failed {
        error_code: "NETWORK".to_owned(),
    };
    let task = stored_task(&library, id);
    assert_eq!(task.elapsed_ms, 1500);
    assert_eq!(task.retries, 2);
    assert_eq!(task.bytes, 4096);
    assert_eq!(task.progress.value(), 30);
    assert_eq!(task.state, failed);

    let elapsed_error = library.set_task_elapsed(id, 9000).unwrap_err();
    assert!(matches!(elapsed_error, LibraryError::Failed));
    let progress_error = library.set_task_progress(id, 90).unwrap_err();
    assert!(matches!(progress_error, LibraryError::Failed));
    let task = stored_task(&library, id);
    assert_eq!(task.elapsed_ms, 1500);
    assert_eq!(task.retries, 2);
    assert_eq!(task.bytes, 4096);
    assert_eq!(task.progress.value(), 30);
    assert_eq!(task.state, failed);
}

#[test]
fn a_task_reads_back_as_one_csv_line() {
    let mut library = Library::new();
    let id = library.enqueue_task("upload");
    assert_eq!(library.task_line(id).unwrap(), "0,0,0,");

    library.set_task_bytes(id, 4096).unwrap();
    library.set_task_retries(id, 2).unwrap();
    library.set_task_elapsed(id, 1500).unwrap();
    library.fail_task(id, "NETWORK").unwrap();
    assert_eq!(library.task_line(id).unwrap(), "4096,2,1500,NETWORK");

    let mut other = Library::new();
    other.enqueue_task("other");
    let unknown = other.enqueue_task("later");
    let error = library.task_line(unknown).unwrap_err();
    assert!(matches!(error, LibraryError::MissingTask));
    assert_eq!(library.task_line(id).unwrap(), "4096,2,1500,NETWORK");
}

#[test]
fn updating_an_unknown_task_leaves_the_stored_row() {
    let mut library = Library::new();
    let id = library.enqueue_task("export");
    library.set_task_progress(id, 10).unwrap();
    library.set_task_bytes(id, 2048).unwrap();
    library.set_task_retries(id, 2).unwrap();
    library.set_task_elapsed(id, 1500).unwrap();
    let mut other = Library::new();
    other.enqueue_task("other");
    let unknown = other.enqueue_task("later");
    let progress_error = library.set_task_progress(unknown, 50).unwrap_err();
    assert!(matches!(progress_error, LibraryError::MissingTask));
    let bytes_error = library.set_task_bytes(unknown, 4096).unwrap_err();
    assert!(matches!(bytes_error, LibraryError::MissingTask));
    let retries_error = library.set_task_retries(unknown, 4).unwrap_err();
    assert!(matches!(retries_error, LibraryError::MissingTask));
    let elapsed_error = library.set_task_elapsed(unknown, 9000).unwrap_err();
    assert!(matches!(elapsed_error, LibraryError::MissingTask));
    let fail_error = library.fail_task(unknown, "NETWORK").unwrap_err();
    assert!(matches!(fail_error, LibraryError::MissingTask));
    let task = stored_task(&library, id);
    assert_eq!(task.bytes, 2048);
    assert_eq!(task.retries, 2);
    assert_eq!(task.elapsed_ms, 1500);
    assert_eq!(task.progress.value(), 10);
    assert_eq!(task.state, TaskState::Queued);
    assert_eq!(library.tasks().count(), 1);
}

fn stored_task(library: &Library, id: TaskId) -> &Task {
    library.tasks().find(|task| task.id == id).expect("task")
}

fn album_file_names(library: &Library, name: &str) -> Vec<String> {
    let album = library
        .albums()
        .find(|album| album.name == name)
        .unwrap_or_else(|| panic!("missing album {name}"));
    let mut names = library
        .album_files(album.id)
        .map(|file| file.name.clone())
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn exposure_stops(adjust: &Option<Adjust>) -> Option<f64> {
    adjust
        .as_ref()
        .and_then(|adjust| adjust.exposure)
        .map(Exposure::value)
}

fn crop_numbers(crop: Option<Crop>) -> Option<(f64, f64, f64, f64, f64)> {
    crop.map(|crop| (crop.x, crop.y, crop.w, crop.h, crop.angle))
}

fn entry_names(dir: &std::path::Path) -> Vec<String> {
    let mut names = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort();
    names
}

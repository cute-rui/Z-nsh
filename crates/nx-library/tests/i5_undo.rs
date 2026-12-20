use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use nx_library::Library;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("nx-library-i5-{}-{}", std::process::id(), n));
        fs::create_dir(&path).unwrap();
        Self { path }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn stars(library: &Library) -> Option<u8> {
    library
        .files()
        .find(|file| file.name == "photo.jpg")
        .and_then(|file| file.rating)
        .map(|rating| rating.value())
}

#[test]
fn undo_and_redo_one_rating() {
    let scratch = Scratch::new();
    let jpeg = scratch.path.join("photo.jpg");
    fs::write(&jpeg, b"jpeg").unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();
    let id = library
        .files()
        .find(|file| file.name == "photo.jpg")
        .unwrap()
        .id;

    Library::set_rating(&jpeg, 0).unwrap();
    Library::set_rating(&jpeg, 3).unwrap();

    assert_eq!(
        library.undo_rating(id).map(|rating| rating.value()),
        Some(0)
    );
    library.scan(&scratch.path).unwrap();
    assert_eq!(stars(&library), Some(0));

    assert!(library.undo_rating(id).is_none());
    library.scan(&scratch.path).unwrap();
    assert_eq!(stars(&library), None);
    assert_eq!(library.redo_rating(id).map(|rating|rating.value()),Some(0));

    assert_eq!(
        library.redo_rating(id).map(|rating| rating.value()),
        Some(3)
    );
    library.scan(&scratch.path).unwrap();
    assert_eq!(stars(&library), Some(3));

    assert!(library.redo_rating(id).is_none());
    library.scan(&scratch.path).unwrap();
    assert_eq!(stars(&library), Some(3));
}

use std::fs;
use std::path::PathBuf;

use nx_library::{Library, LibraryError};

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("nx-library-a3-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self { path }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn favorite_names(library: &Library) -> Vec<String> {
    let mut names = Vec::new();
    for folder in library.favorites() {
        let name = folder.path.file_name().unwrap().to_string_lossy().into_owned();
        names.push(name);
    }
    names.sort();
    names
}

#[test]
fn favorite_is_idempotent_and_unfavorite_leaves_the_other() {
    let scratch = Scratch::new();
    let kept = scratch.path.join("kept");
    let dropped = scratch.path.join("dropped");
    fs::create_dir(&kept).unwrap();
    fs::create_dir(&dropped).unwrap();

    let mut library = Library::new();
    assert_eq!(favorite_names(&library), Vec::<String>::new());

    library.scan(&scratch.path).unwrap();
    library.favorite(&dropped).unwrap();
    library.favorite(&dropped).unwrap();
    assert_eq!(favorite_names(&library), vec!["dropped".to_owned()]);

    library.favorite(&kept).unwrap();
    library.unfavorite(&dropped).unwrap();
    assert_eq!(favorite_names(&library), vec!["kept".to_owned()]);

    let unknown = scratch.path.join("unknown");
    fs::create_dir(&unknown).unwrap();
    let error = library.favorite(&unknown).unwrap_err();
    assert!(matches!(error, LibraryError::NotInLibrary));
}

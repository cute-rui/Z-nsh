use std::fs;
use std::path::PathBuf;

use nx_contract::Rating;
use nx_library::{FileSort, Library};

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("nx-library-a10-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self { path }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn sorted_files_follow_name_and_the_rating_boundary() {
    let scratch = Scratch::new();
    let rated = scratch.path.join("a.jpg");
    let bare = scratch.path.join("b.jpg");
    fs::write(&rated, b"a").unwrap();
    fs::write(&bare, b"bb").unwrap();
    Library::set_rating(&rated, 1).unwrap();
    let mut library = Library::new();
    library.scan(&scratch.path).unwrap();

    let by_name = library.files_sorted(FileSort::Name, false);
    assert_eq!(by_name.len(), 2);
    assert_eq!(by_name[0].name, "a.jpg");
    assert_eq!(by_name[1].name, "b.jpg");
    let by_name_desc = library.files_sorted(FileSort::Name, true);
    assert_eq!(by_name_desc.len(), 2);
    assert_eq!(by_name_desc[0].name, "b.jpg");
    assert_eq!(by_name_desc[1].name, "a.jpg");

    let by_rating = library.files_sorted(FileSort::Rating, false);
    assert_eq!(by_rating.len(), 2);
    assert_eq!(by_rating[0].name, "b.jpg");
    assert!(by_rating[0].rating.is_none());
    assert_eq!(by_rating[1].name, "a.jpg");
    assert_eq!(by_rating[1].rating, Rating::new(1).ok());
}

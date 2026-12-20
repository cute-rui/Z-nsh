use anyhow::Result;
use nx_studio::catalog::{Catalog, Filter};
use serde_json::{json, Value};
use std::fs;

#[test]
fn folders_filters_shared_edits_and_history_survive_reopen() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir(root.join("Trip"))?;
    let path = root.join("Trip/Port.jpg");
    image::RgbImage::from_pixel(30, 20, image::Rgb([12, 52, 117])).save(&path)?;
    fs::write(root.join("Trip/port.NEF"), b"raw")?;
    fs::write(root.join("misc.mp4"), b"video")?;
    let mut catalog = Catalog::open(root)?;
    assert_eq!(catalog.scan(|_| true)?, 3);
    let filter = Filter {
        children: true,
        ..Default::default()
    };
    let paths = ["Trip/Port.jpg".to_owned(), "Trip/port.NEF".to_owned()];
    assert_eq!(catalog.page(&filter)?["total"], 3);
    catalog.favorite("Trip")?;
    let old = catalog.preview(&paths[0], 256, false)?;
    assert!(catalog.usage()? > 0);
    assert_eq!(catalog.edit(&paths,&json!({"rating":4,"label":0,"protect":true,"headline":"Harbor","adjust":{"exposure":1}}),"edit")?,1);
    let edited = catalog.preview(&paths[0], 256, false)?;
    assert_ne!(old["src"], edited["src"]);
    assert_eq!(catalog.preview(&paths[0], 256, false)?, edited);
    assert!(root.join("Trip/Port.nxs").exists());
    assert!(!root.join("Trip/port.nxs").exists());
    let selection = Filter {
        query: "Harbor".into(),
        rating: Some(4),
        label: Some(0),
        protected: Some(true),
        iptc: Some(true),
        ..filter.clone()
    };
    catalog.album("Picks", &[], Some(selection.clone()))?;
    catalog.album("Print", &paths, None)?;
    drop(catalog);
    let mut catalog = Catalog::open(root)?;
    assert_eq!(catalog.scan(|_| true)?, 3);
    let page = catalog.page(&selection)?;
    assert_eq!(page["total"], 2);
    assert_eq!(page["files"][0]["linked"], true);
    assert_eq!(page["folders"][0]["favorite"], true);
    let smart = Filter {
        album: "Picks".into(),
        ..Default::default()
    };
    assert_eq!(catalog.page(&smart)?["total"], 2);
    catalog.edit(&paths, &Value::Null, "undo")?;
    assert_eq!(catalog.page(&smart)?["total"], 0);
    assert_eq!(
        catalog.page(&Filter {
            album: "Print".into(),
            ..Default::default()
        })?["total"],
        2
    );
    catalog.edit(&paths, &Value::Null, "redo")?;
    assert_eq!(catalog.page(&smart)?["total"], 2);
    assert!(catalog.edit(&paths, &json!({"label":10}), "edit").is_err());
    catalog.clear("Trip")?;
    assert_eq!(catalog.usage()?, 0);
    assert_eq!(fs::read(root.join("Trip/port.NEF"))?, b"raw");
    Ok(())
}

#[test]
fn stale_edit_and_newer_database_are_never_overwritten() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("one.jpeg"), b"img")?;
    let mut catalog = Catalog::open(dir.path())?;
    catalog.scan(|_| true)?;
    let side = dir.path().join("one.nxs");
    nx_core::write_sidecar(&side, br#"{"schema":2,"editor":"another","rating":3}"#)?;
    let bytes = fs::read(&side)?;
    assert!(catalog
        .edit(&["one.jpeg".into()], &json!({"rating":1}), "edit")
        .is_err());
    assert_eq!(fs::read(side)?, bytes);
    drop(catalog);
    let db = rusqlite::Connection::open(dir.path().join(".znsh/library.db"))?;
    db.execute_batch("PRAGMA user_version=200;")?;
    assert!(Catalog::open(dir.path()).is_err());
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))?,
        200
    );
    Ok(())
}

#[test]
fn portable_preferences_and_templates_reopen_and_table_export_quotes_metadata() -> Result<()> {
    use nx_studio::preferences::Preferences;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::write(root.join("sea.jpg"), b"metadata only")?;
    let mut library = Catalog::open(root)?;
    library.scan(|_| true)?;
    let mut prefs = Preferences {
        language: "日本語".into(),
        thumbnails: 188,
        ..Default::default()
    };
    prefs.shortcuts.insert("Next photo".into(), "ctrl+n".into());
    library.save_preferences(&prefs, None)?;
    prefs
        .shortcuts
        .insert("First photo".into(), "CTRL+N".into());
    assert!(library.save_preferences(&prefs, None).is_err());
    prefs.shortcuts.clear();
    prefs.monitor = "/private/monitor.icc".into();
    assert!(library.save_preferences(&prefs, None).is_err());
    let patch = json!({"author":"=disallowed","rights":"A, \"B\"","caption":null});
    assert!(library
        .save_metadata("Leak", &json!({"access_token":"fake"}))
        .is_err());
    library.save_metadata("Byline", &patch)?;
    drop(library);
    let library = Catalog::open(root)?;
    let loaded = library.preferences()?;
    assert_eq!(loaded.language, "日本語");
    assert_eq!(loaded.thumbnails, 188);
    assert_eq!(loaded.shortcuts.len(), 1);
    let backup = root.join("prefs.json");
    library.save_preferences(&loaded, Some(&backup))?;
    assert_eq!(Preferences::from_path(&backup)?.language, loaded.language);
    let applied = library.metadata_template("Byline")?;
    let paths = ["sea.jpg".to_string()];
    library.edit(&paths, &json!({"caption":"obsolete"}), "edit")?;
    library.edit(&paths, &applied, "edit")?;
    let csv = root.join("assets.csv");
    assert_eq!(
        library.export_table(&paths, &csv, "path,caption,author,rights")?,
        1
    );
    let text = fs::read_to_string(&csv)?;
    assert!(!text.contains("obsolete"));
    assert!(text.contains("'=disallowed") && text.contains("A, \"\"B\"\""));
    assert!(library.export_table(&[], &csv, "path").is_err());
    Ok(())
}

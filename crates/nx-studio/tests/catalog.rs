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
    let focused = Filter {
        addressed: vec![paths[0].clone()],
        ..filter.clone()
    };
    let located = catalog.page(&focused)?;
    assert_eq!(located["total"], 1);
    assert_eq!(located["files"][0]["path"], paths[0]);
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
        panel: vec!["iso".to_string(), "camera".to_string()],
        color_thumbnails: true,
        relative: true,
        ..Default::default()
    };
    prefs.shortcuts.insert("Next photo".into(), "ctrl+n".into());
    library.save_preferences(&prefs, None)?;
    prefs
        .shortcuts
        .insert("First photo".into(), "CTRL+N".into());
    assert!(library.save_preferences(&prefs, None).is_err());
    prefs.shortcuts.clear();
    prefs.panel.push("iso".into());
    assert!(library.save_preferences(&prefs, None).is_err());
    prefs.panel.pop();
    prefs.monitor = "/private/monitor.icc".into();
    assert!(library.save_preferences(&prefs, None).is_err());
    let contacts = json!({"contactCity":"Osaka","contactWeb":"https://example.org/","contactPhone":"+81 000 0000"});
    library.save_metadata("Contact", &contacts)?;
    let patch = json!({"author":"=disallowed","rights":"A, \"B\"","caption":null});
    assert!(library
        .save_metadata("Leak", &json!({"access_token":"fake"}))
        .is_err());
    library.save_metadata("Byline", &patch)?;
    drop(library);
    let mut library = Catalog::open(root)?;
    let loaded = library.preferences()?;
    assert_eq!(loaded.language, "日本語");
    assert!(loaded.color_thumbnails && loaded.relative);
    assert_eq!(loaded.thumbnails, 188);
    assert_eq!(loaded.panel, ["iso", "camera"]);
    assert_eq!(loaded.shortcuts.len(), 1);
    let backup = root.join("prefs.json");
    library.save_preferences(&loaded, Some(&backup))?;
    assert_eq!(Preferences::from_path(&backup)?.language, loaded.language);
    let applied = library.metadata_template("Byline")?;
    let paths = ["sea.jpg".to_string()];
    let contact = library.metadata_template("Contact")?;
    assert_eq!(contact, contacts);
    let with_iptc = Filter {
        iptc: Some(true),
        ..Default::default()
    };
    assert_eq!(library.page(&with_iptc)?["total"], 0);
    library.edit(&paths, &contact, "edit")?;
    assert_eq!(library.page(&with_iptc)?["total"], 1);
    library.scan(|_| true)?;
    assert_eq!(library.page(&with_iptc)?["total"], 1);
    library.edit(
        &paths,
        &json!({"contactCity":null,"contactPhone":null,"contactWeb":null}),
        "edit",
    )?;
    assert_eq!(library.page(&with_iptc)?["total"], 0);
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

#[test]
fn bursts_deduplicate_pairs_survive_reindex_and_watch_one_folder() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("card"))?;
    fs::write(root.join("untouched.jpg"), b"keep")?;
    for name in ["a.jpg", "a.NEF", "b.jpg", "c.jpg", "d.jpg"] {
        fs::write(root.join("card").join(name), b"placeholder")?;
    }
    let mut library = Catalog::open(root)?;
    library.scan(|_| true)?;
    // The fixture injects decoded capture times, including the one-second boundary.
    let db = rusqlite::Connection::open(root.join(".znsh/library.db"))?;
    db.execute_batch(
        "UPDATE file SET camera=CASE WHEN stem='d' THEN 'B' ELSE 'A' END,
        shot_at='2026-10-11 14:20:0'||CASE stem WHEN 'a' THEN 0 WHEN 'b' THEN 1 ELSE 3 END;",
    )?;
    let folder = Filter {
        folder: "card".into(),
        ..Default::default()
    };
    library.scan(|_| true)?;
    let page = library.page(&folder)?;
    assert_eq!(page["files"][0]["sequence"], 2);
    assert_eq!(page["files"][0]["cover"], true);
    assert!(page["files"][3]["sequence"].is_null());
    library.select_cover("card/b.jpg")?;
    drop(library);
    let mut library = Catalog::open(root)?;
    library.scan(|_| true)?;
    let selected = ["card/a.jpg".to_owned(), "card/a.NEF".to_owned()];
    let cover = library.sequence_paths(&selected, "Cover")?;
    assert_eq!(cover, ["card/b.jpg"]);
    let group = library.sequence_paths(&selected, "Sequence")?;
    assert_eq!(library.edit(&group, &json!({"rating":5}), "edit")?, 2);
    fs::remove_file(root.join("card/c.jpg"))?;
    fs::write(root.join("card/new.jpg"), b"arrived")?;
    // Independent of filesystem timestamp granularity.
    db.execute("UPDATE folder SET mtime=0 WHERE path='card'", [])?;
    assert_eq!(library.watch_folder("card", |_| true)?, Some(5));
    assert_eq!(library.watch_folder("card", |_| true)?, None);
    assert_eq!(library.page(&Filter::default())?["total"], 1);
    assert_eq!(
        library.page(&Filter {
            query: "new.jpg".into(),
            ..folder
        })?["total"],
        1
    );
    Ok(())
}

#[test]
fn phone_location_roundtrips_on_both_sides_of_a_pair_without_rewriting_originals() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let raw = dir.path().join("photo.NEF");
    let jpg = dir.path().join("photo.jpg");
    fs::write(&raw, b"source")?;
    image::RgbImage::new(16, 16).save(&jpg)?;
    let original = fs::read(&jpg)?;
    let mut catalog = Catalog::open(dir.path())?;
    catalog.scan(|_| true)?;
    let selected = ["photo.jpg".to_string()];
    for invalid in ["90.1,12", "90000001,0", "0,-180000001"] {
        assert!(catalog
            .edit(&selected, &json!({"gps":invalid}), "edit")
            .is_err())
    }
    assert_eq!(
        catalog.edit(&selected, &json!({"gps":"31230416,121473701"}), "edit")?,
        1
    );
    drop(catalog);
    let mut catalog = Catalog::open(dir.path())?;
    catalog.scan(|_| true)?;
    let page = catalog.page(&Filter::default())?;
    let files = page["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(files
        .iter()
        .all(|f| f["edits"]["gps"] == "31230416,121473701"));
    catalog.edit(&selected, &json!({"gps":null}), "edit")?;
    assert_eq!(fs::read(jpg)?, original);
    assert_eq!(fs::read(raw)?, b"source");
    Ok(())
}

#[test]
fn local_trash_preserves_shared_edits_and_never_overwrites_a_new_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let original = root.join("port.NEF");
    fs::write(&original, b"raw photo")?;
    fs::write(root.join("Port.jpg"), b"jpeg")?;
    let mut catalog = Catalog::open(root)?;
    catalog.scan(|_| true)?;
    let paths = ["Port.jpg".into()];
    catalog.edit(
        &paths,
        &json!({"protect":true,"rating":5,"label":0}),
        "edit",
    )?;
    assert!(catalog.move_to_trash("port.NEF").is_err());
    assert!(original.exists());
    catalog.edit(&paths, &json!({"protect":false}), "edit")?;
    let before = fs::read(root.join("Port.nxs"))?;
    use sha2::{Digest, Sha256};
    assert!(catalog
        .trash_uploaded("port.NEF", &format!("{:x}", Sha256::digest(b"other")))
        .is_err());
    assert!(original.exists());
    catalog.trash_uploaded("port.NEF", &format!("{:x}", Sha256::digest(b"raw photo")))?;
    assert!(!original.exists());
    drop(catalog);
    let mut catalog = Catalog::open(root)?;
    assert_eq!(catalog.scan(|_| true)?, 1);
    assert_eq!(
        catalog.page(&Filter::default())?["files"][0]["edits"]["rating"],
        5
    );
    let items = catalog.local_trash()?;
    let id = items[0]["id"].as_str().unwrap();
    assert!(catalog.restore_local("../other").is_err());
    fs::write(&original, b"new")?;
    assert!(catalog.restore_local(id).is_err());
    assert_eq!(fs::read(&original)?, b"new");
    fs::remove_file(&original)?;
    let parked = root.join(".znsh/local-trash").join(id).join("original");
    fs::write(&parked, b"bad photo")?;
    assert!(catalog.restore_local(id).is_err());
    assert!(!original.exists());
    fs::write(&parked, b"raw photo")?;
    catalog.restore_local(id)?;
    assert_eq!(fs::read(&original)?, b"raw photo");
    assert_eq!(catalog.local_trash()?, json!([]));
    assert_eq!(catalog.scan(|_| true)?, 2);
    assert_eq!(
        catalog.page(&Filter::default())?["files"][0]["linked"],
        true
    );
    assert_eq!(fs::read(root.join("Port.nxs"))?, before);
    Ok(())
}

#[test]
fn restore_late_cloud_cleanup_keeps_a_newer_sidecar_in_place() -> Result<()> {
    use nx_library::recovery::Receipt;
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir()?;
    let library = Catalog::open(dir.path())?;
    let name = "Port.nxs";
    let file = dir.path().join(name);
    let bin = dir.path().join(".znsh/local-trash");
    let data = nx_core::sidecar_bytes(&json!({"schema":2,"editor":"Z-nsh","rating":5}))?;
    fs::write(&file, &data)?;
    let receipt = Receipt {
        path: name.into(),
        bytes: data.len() as u64,
        sha256: format!("{:x}", Sha256::digest(&data)),
        removed: 1,
        cloud_cleanup: true,
    };
    let id = receipt.stage(&bin)?.park(&file)?;
    assert_eq!(library.local_trash()?[0]["cloudCleanup"], true);
    fs::write(&file, b"newer file")?;
    assert!(library.restore_local(&id).is_err());
    assert_eq!(fs::read(&file)?, b"newer file");
    fs::remove_file(&file)?;
    library.restore_local(&id)?;
    assert_eq!(fs::read(&file)?, data);
    assert_eq!(library.local_trash()?, json!([]));
    Ok(())
}

#[test]
fn linked_voice_notes_survive_restart_trash_and_restore() -> Result<()> {
    let library = tempfile::tempdir()?;
    let cache = tempfile::tempdir()?;
    let pcm = cache.path().join("znsh-voice-15.pcm");
    let root = library.path();
    fs::write(root.join("Beach.jpg"), b"image")?;
    fs::write(root.join("beach.NEF"), b"raw")?;
    let mut catalog = Catalog::open(root)?;
    catalog.scan(|_| true)?;
    let stills = Filter {
        format: "JPEG".into(),
        ..Default::default()
    };
    let photo = catalog.page(&stills)?["files"][0].clone();
    let digest = photo["exif"]["sha1_head"].as_str().unwrap();
    fs::write(&pcm, [0; 3201])?;
    assert!(catalog.save_voice("Beach.jpg", digest, &pcm).is_err());
    fs::write(&pcm, [0; 3200])?;
    assert!(catalog.save_voice("Beach.jpg", "old", &pcm).is_err());
    catalog.save_voice("Beach.jpg", digest, &pcm)?;
    assert!(catalog.save_voice("Beach.jpg", digest, &pcm).is_err());
    let wav = fs::read(root.join("Beach.wav"))?;
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[8..16], b"WAVEfmt ");
    assert_eq!(wav.len(), 3244);
    drop(catalog);
    let mut catalog = Catalog::open(root)?;
    catalog.scan(|_| true)?;
    for format in ["RAW", "JPEG"] {
        let page = catalog.page(&Filter {
            format: format.into(),
            ..Default::default()
        })?;
        assert_eq!(page["files"][0]["voice"]["path"], "Beach.wav");
        assert!(page["files"][0]["voice"]["url"]
            .as_str()
            .unwrap()
            .starts_with("file:"));
    }
    let receipt = catalog.move_to_trash("Beach.wav")?;
    catalog.scan(|_| true)?;
    assert!(catalog.page(&stills)?["files"][0]["voice"].is_null());
    catalog.restore_local(&receipt)?;
    catalog.scan(|_| true)?;
    assert_eq!(
        catalog.page(&stills)?["files"][0]["voice"]["path"],
        "Beach.wav"
    );
    assert_eq!(fs::read(root.join("Beach.jpg"))?, b"image");
    assert_eq!(fs::read(root.join("Beach.wav"))?, wav);
    Ok(())
}

#[test]
fn rename_moves_one_complete_group_and_preserves_manual_membership_and_undo() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir(root.join("Trip"))?;
    image::RgbImage::new(16, 12).save(root.join("Trip/Port.jpg"))?;
    fs::write(root.join("Trip/port.NEF"), b"raw")?;
    fs::write(root.join("Trip/PORT.wav"), b"audio")?;
    fs::write(root.join("Trip/CARD-1.txt"), b"keep")?;
    let mut catalog = Catalog::open(root)?;
    catalog.scan(|_| true)?;
    let selected = vec!["Trip/Port.jpg".to_owned()];
    let pair = vec!["Trip/port.NEF".to_owned(), "Trip/Port.jpg".to_owned()];
    catalog.edit(
        &selected,
        &json!({"rating":5,"label":9,"adjust":{"exposure":1}}),
        "edit",
    )?;
    assert_eq!(catalog.edit(&pair, &Value::Null, "saveVersion")?, 1);
    catalog.album("Favorites", &pair, None)?;
    let pattern = "Card-{seq}";
    let preview = catalog.review_names(&selected, pattern)?;
    assert_eq!(preview["changes"].as_array().unwrap().len(), 4);
    assert_eq!(preview["albums"], 1);
    let token = preview["digest"].as_str().unwrap();
    fs::write(root.join("Trip/Card-1_2.txt"), b"race")?;
    assert!(catalog.apply_names(&selected, pattern, token).is_err());
    assert!(root.join("Trip/Port.jpg").exists());
    fs::remove_file(root.join("Trip/Card-1_2.txt"))?;
    fs::write(root.join("Trip/Port.png"), b"new")?;
    assert!(catalog.apply_names(&selected, pattern, token).is_err());
    fs::remove_file(root.join("Trip/Port.png"))?;
    assert_eq!(catalog.apply_names(&selected, pattern, token)?, 4);
    assert_eq!(fs::read(root.join("Trip/Card-1_2.NEF"))?, b"raw");
    assert_eq!(fs::read(root.join("Trip/Card-1_2.wav"))?, b"audio");
    assert_eq!(fs::read(root.join("Trip/CARD-1.txt"))?, b"keep");
    assert!(!root.join("Trip/Port.nxs").exists());
    let side = root.join("Trip/Card-1_2.nxs");
    assert_eq!(nx_core::sidecar_value(&fs::read(&side)?)?["label"], 9);
    let filter = Filter {
        album: "Favorites".into(),
        children: true,
        ..Default::default()
    };
    assert_eq!(catalog.page(&filter)?["total"], 2);
    let changed = vec!["Trip/Card-1_2.NEF".to_owned()];
    catalog.edit(&changed, &Value::Null, "undo")?;
    assert_ne!(nx_core::sidecar_value(&fs::read(&side)?)?["label"], 9);
    catalog.edit(&changed, &Value::Null, "restoreVersion")?;
    let restored = nx_core::sidecar_value(&fs::read(&side)?)?;
    assert!(restored["label"].is_null());
    assert_eq!(restored["adjust"]["exposure"], 1);
    for invalid in ["../other", "{unexpected}", "CON", "a:b", "/volume"] {
        assert!(catalog.review_names(&changed, invalid).is_err());
    }
    catalog.edit(&changed, &json!({"protect":true}), "edit")?;
    assert!(catalog
        .review_names(&changed, "{camera}-{date}-{stem}")
        .is_err());
    Ok(())
}

#[test]
fn restore_version_preserves_later_metadata_and_requires_every_group() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let side = root.join("Port.nxs");
    let files = [
        "Port.jpg".to_string(),
        "port.NEF".to_string(),
        "Other.jpg".to_string(),
    ];
    for p in &files {
        fs::write(root.join(p), p.as_bytes())?;
    }
    let mut catalog = Catalog::open(root)?;
    catalog.scan(|_| true)?;
    catalog.save_mode(true)?;
    catalog.edit(&files[..1], &json!({"adjust":{"exposure":1}}), "edit")?;
    catalog.edit(&files[..1], &Value::Null, "saveVersion")?;
    catalog.edit(&files[..1], &json!({"adjust":{"exposure":2}}), "edit")?;
    assert_eq!(catalog.edit(&files[..2], &Value::Null, "saveVersion")?, 1);
    catalog.edit(
        &files[1..2],
        &json!({"adjust":{"exposure":0},"rating":3,"headline":"New"}),
        "edit",
    )?;
    drop(catalog);

    let mut catalog = Catalog::open(root)?;
    let before = fs::read(&side)?;
    assert!(catalog
        .edit(&files, &Value::Null, "restoreVersion")
        .is_err());
    assert_eq!(fs::read(&side)?, before);
    assert_eq!(
        catalog.edit(&files[1..2], &Value::Null, "restoreVersion")?,
        1
    );
    let current = || -> Result<Value> { Ok(nx_core::sidecar_value(&fs::read(&side)?)?) };
    let restored = current()?;
    assert_eq!(restored["adjust"]["exposure"], 2);
    assert_eq!(restored["rating"], 3);
    assert_eq!(restored["headline"], "New");
    catalog.edit(&files[..2], &Value::Null, "undo")?;
    assert_eq!(current()?, nx_core::sidecar_value(&before)?);
    catalog.edit(&files[..1], &Value::Null, "redo")?;
    assert_eq!(current()?, restored);
    catalog.edit(&files[..1], &Value::Null, "reset")?;
    assert!(current()?["adjust"].is_null());
    assert_eq!(current()?["headline"], "New");
    fs::write(root.join(&files[1]), b"another raw")?;
    assert!(catalog
        .edit(&files[..1], &Value::Null, "restoreVersion")
        .is_err());
    catalog.scan(|_| true)?;
    assert!(catalog
        .edit(&files[..1], &Value::Null, "restoreVersion")
        .is_err());
    assert!(current()?["adjust"].is_null());
    Ok(())
}

#[test]
fn batched_pair_survives_restart_undo_and_external_changes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let side = root.join("Port.nxs");
    let first = ["Port.jpg".to_owned()];
    let other = ["port.NEF".to_owned()];
    image::RgbImage::new(30, 20).save(root.join(&first[0]))?;
    fs::write(root.join(&other[0]), b"raw")?;
    let mut db = Catalog::open(root)?;
    db.scan(|_| true)?;
    assert!(!db.deferred()?);
    db.save_mode(true)?;
    db.edit(&first, &json!({"rating":3}), "edit")?;
    db.edit(&other, &json!({"label":0,"adjust":{"exposure":1}}), "edit")?;
    let page = db.page(&Filter::default())?;
    assert_eq!(page["total"], 2);
    for item in page["files"].as_array().unwrap() {
        assert_eq!(item["edits"]["rating"], 3);
        assert_eq!(item["edits"]["label"], 0);
    }
    assert!(!side.exists());
    drop(db);
    let db = Catalog::open(root)?;
    assert!(db.deferred()?);
    let disk = || -> Result<Value> { Ok(nx_core::sidecar_value(&fs::read(&side)?)?) };
    assert_eq!(disk()?["rating"], 3);
    assert_eq!(disk()?["label"], 0);
    db.edit(&other, &Value::Null, "undo")?;
    assert!(disk()?["rating"].is_null());
    assert!(disk()?["label"].is_null());
    db.edit(&first, &Value::Null, "redo")?;
    db.edit(&first, &json!({"rating":2}), "edit")?;
    db.flush_edits()?;
    assert_eq!(disk()?["rating"], 2);
    db.edit(&other, &json!({"rating":5}), "edit")?;
    nx_core::write_sidecar(&side, br#"{"schema":2,"editor":"Other","rating":4}"#)?;
    db.flush_edits()?;
    drop(db);
    let db = Catalog::open(root)?;
    let page = db.page(&Filter::default())?;
    let saved = page["recovered"]
        .as_str()
        .unwrap()
        .split_once(" → ")
        .unwrap()
        .1;
    assert!(saved.starts_with("Recovered-"));
    assert_eq!(
        nx_core::sidecar_value(&fs::read(root.join(saved))?)?["rating"],
        5
    );
    assert_eq!(disk()?["rating"], 4);
    assert_eq!(page["files"][0]["edits"]["rating"], 4);
    Ok(())
}

#[test]
fn copying_and_moving_preserve_the_group_and_do_not_retarget_bookmarks_on_copy() -> Result<()> {
    use nx_studio::Placement;
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    for folder in ["Roll", "Work", "Albums", "Archive"] {
        fs::create_dir(root.join(folder))?;
    }
    image::RgbImage::new(24, 16).save(root.join("Roll/Moon.jpg"))?;
    fs::write(root.join("Roll/moon.NEF"), b"sensor")?;
    fs::write(root.join("Roll/moon.wav"), b"memo")?;
    fs::write(root.join("Work/Moon.txt"), b"reserved")?;
    let mut library = Catalog::open(root)?;
    library.scan(|_| true)?;
    let choice = vec![String::from("Roll/Moon.jpg")];
    library.edit(&choice, &json!({"rating":4,"label":8}), "edit")?;
    library.album("Keep", &choice, None)?;
    let copy = Placement::Copy("Work");
    for folder in ["../Archive", "Albums", ".znsh", "/Work", "Missing"] {
        assert!(library
            .review_files(&choice, "{stem}", Placement::Copy(folder))
            .is_err());
    }
    let review = library.review_files(&choice, "{stem}", copy)?;
    assert_eq!(review["albums"], 0);
    let digest = review["digest"].as_str().unwrap();
    assert!(library
        .apply_files(
            &choice,
            "{stem}",
            Placement::Move("Work"),
            digest,
            |_, _| true
        )
        .is_err());
    assert!(library
        .apply_files(&choice, "{stem}", copy, digest, |n, _| n < 2)
        .is_err());
    assert_eq!(fs::read_dir(root.join("Work"))?.count(), 1);
    assert_eq!(
        library.apply_files(&choice, "{stem}", copy, digest, |_, _| true)?,
        4
    );
    fs::write(root.join("Work/Moon_2.NEF"), b"independent")?;
    assert_eq!(fs::read(root.join("Roll/moon.NEF"))?, b"sensor");
    assert_eq!(fs::read(root.join("Work/Moon_2.wav"))?, b"memo");
    let side = root.join("Work/Moon_2.nxs");
    assert_eq!(nx_core::sidecar_value(&fs::read(&side)?)?["label"], 8);
    let relocate = Placement::Move("Archive");
    let review = library.review_files(&choice, "{stem}", relocate)?;
    assert_eq!(review["albums"], 1);
    let digest = review["digest"].as_str().unwrap();
    assert!(library
        .apply_files(&choice, "{stem}", relocate, digest, |n, _| n < 2)
        .is_err());
    assert_eq!(fs::read_dir(root.join("Archive"))?.count(), 0);
    assert_eq!(
        library.apply_files(&choice, "{stem}", relocate, digest, |_, _| true)?,
        4
    );
    assert_eq!(fs::read_dir(root.join("Roll"))?.count(), 0);
    assert_eq!(fs::read(root.join("Archive/Moon.NEF"))?, b"sensor");
    let page = library.page(&Filter {
        album: "Keep".into(),
        children: true,
        ..Default::default()
    })?;
    assert_eq!(page["total"], 1);
    assert_eq!(page["files"][0]["path"], "Archive/Moon.jpg");
    library.edit(&["Archive/Moon.NEF".into()], &Value::Null, "undo")?;
    assert_ne!(
        nx_core::sidecar_value(&fs::read(root.join("Archive/Moon.nxs"))?)?["label"],
        8
    );
    assert_eq!(nx_core::sidecar_value(&fs::read(&side)?)?["rating"], 4);
    Ok(())
}

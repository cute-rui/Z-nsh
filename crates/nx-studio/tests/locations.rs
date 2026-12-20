use anyhow::Result;
use exif::{experimental::Writer, Field, In, Tag, Value};
use image::ImageEncoder;
use nx_studio::{
    catalog::{Catalog, Filter},
    imaging::{render, Output},
};
use serde_json::json;
use std::{fs, io::Cursor};

fn original() -> Result<Vec<u8>> {
    let fields = [
        (Tag::GPSLatitudeRef, Value::Ascii(vec![b"S".to_vec()])),
        (Tag::GPSLongitudeRef, Value::Ascii(vec![b"W".to_vec()])),
        (
            Tag::GPSLatitude,
            Value::Rational(vec![(31, 1).into(), (15, 1).into(), (0, 1).into()]),
        ),
        (
            Tag::GPSLongitude,
            Value::Rational(vec![(122, 1).into(), (0, 1).into(), (45, 1).into()]),
        ),
        (
            Tag::GPSImgDirection,
            Value::Rational(vec![(915, 10).into()]),
        ),
    ]
    .map(|(tag, value)| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    });
    let mut metadata = Cursor::new(vec![]);
    let mut writer = Writer::new();
    for field in &fields {
        writer.push_field(field)
    }
    writer.write(&mut metadata, true)?;
    let mut bytes = vec![];
    let mut enc = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
    enc.set_exif_metadata(metadata.into_inner())?;
    enc.write_image(&[23; 12], 2, 2, image::ExtendedColorType::Rgb8)?;
    Ok(bytes)
}

#[test]
fn location_overrides_survive_reopen_and_protect_exports() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let path = root.join("West.jpg");
    let before = original()?;
    fs::write(&path, &before)?;
    let mut catalog = Catalog::open(root)?;
    catalog.scan(|_| true)?;
    let filter = Filter::default();
    let files = ["West.jpg".to_owned()];
    let info =
        |c: &Catalog| -> Result<serde_json::Value> { Ok(c.page(&filter)?["files"][0].clone()) };
    let embedded = info(&catalog)?;
    assert_eq!(
        embedded["location"],
        json!({"gps":"-31250000,-122012500","heading":91.5})
    );
    let opts = Output {
        keep_exif: true,
        ..Default::default()
    };
    let carries_gps = |doc: &serde_json::Value| -> Result<bool> {
        let bytes = render(root, &path, doc, &opts)?.encode(&opts)?;
        Ok(exif::Reader::new()
            .read_from_container(&mut Cursor::new(bytes))
            .is_ok_and(|exif| exif.get_field(Tag::GPSLatitude, In::PRIMARY).is_some()))
    };
    assert!(carries_gps(&embedded["edits"])?);
    catalog.edit(&files, &json!({"hideHeading":"1"}), "edit")?;
    let hidden = info(&catalog)?;
    assert_eq!(hidden["location"]["gps"], embedded["location"]["gps"]);
    assert!(hidden["location"]["heading"].is_null());
    assert!(!carries_gps(&hidden["edits"])?);
    catalog.edit(&files, &json!({"hideGps":"1"}), "edit")?;
    drop(catalog);
    let mut catalog = Catalog::open(root)?;
    catalog.scan(|_| true)?;
    assert_eq!(catalog.locations(&filter, None, 0)?["placed"], 0);
    catalog.edit(&files, &json!({"gps":"90000000,180000000"}), "edit")?;
    let moved = info(&catalog)?;
    assert_eq!(moved["location"]["gps"], "90000000,180000000");
    assert_eq!(
        catalog.locations(&filter, Some(17), 0)?["entries"][0]["path"],
        files[0]
    );
    assert!(!carries_gps(&moved["edits"])?);
    catalog.edit(&files, &json!({}), "undo")?;
    assert!(info(&catalog)?["location"]["gps"].is_null());
    catalog.edit(
        &files,
        &json!({"gps":null,"hideGps":null,"hideHeading":null}),
        "edit",
    )?;
    assert_eq!(info(&catalog)?["location"], embedded["location"]);
    assert_eq!(fs::read(path)?, before);
    Ok(())
}

#[test]
fn regions_count_matches_outside_the_first_page() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let data = original()?;
    for i in 0..50 {
        fs::write(root.join(format!("west-{i:02}.jpg")), &data)?;
    }
    fs::write(root.join("blank.mp4"), [])?;
    let mut catalog = Catalog::open(root)?;
    catalog.scan(|_| true)?;
    let filter = Filter::default();
    let map = catalog.locations(&filter, None, 0)?;
    assert_eq!(map["total"], 51);
    assert_eq!(map["placed"], 50);
    assert_eq!(map["markers"][0]["count"], 50);
    let id = map["markers"][0]["id"].as_i64();
    let second = catalog.locations(&filter, id, 48)?;
    assert_eq!(second["entries"].as_array().unwrap().len(), 2);
    assert_eq!(
        second["entries"][0],
        json!({"path":"west-48.jpg","index":49,"gps":"-31250000,-122012500"})
    );
    let blank = Filter {
        query: "blank".into(),
        ..Default::default()
    };
    assert_eq!(catalog.locations(&blank, None, 0)?["markers"], json!([]));
    Ok(())
}

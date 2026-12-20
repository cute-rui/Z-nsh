//! Run on disposable CI storage. This measures indexing and cache overhead
//! separately from sensor resolution, UI latency and physical SSD performance.
use anyhow::Result;
use nx_studio::catalog::{Catalog, Filter};
use rusqlite::Connection;
use serde_json::json;
use std::{fs, time::Instant};

#[test]
#[ignore = "dedicated CI workload"]
fn catalog_scale() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let seed = dir.path().join(".seed.jpg");
    image::RgbImage::from_fn(32, 24, |x, y| {
        image::Rgb([(x * 7) as u8, (y * 9) as u8, 128])
    })
    .save(&seed)?;
    let data = fs::read(seed)?;
    for id in 0..10_000 {
        fs::write(root.join(format!("img-{id:05}.jpg")), &data)?;
    }
    let start = Instant::now();
    let mut library = Catalog::open(root)?;
    assert_eq!(library.scan(|_| true)?, 10_000);
    let index = start.elapsed().as_millis();
    for id in 0..10_000 {
        let name = format!("img-{id:05}.jpg");
        library.preview(&name, 256, false)?;
        library.preview(&name, 2048, false)?;
    }
    let ready = start.elapsed().as_millis();
    let bytes = library.usage()?;
    drop(library);
    let start = Instant::now();
    let library = Catalog::open(root)?;
    let page = library.page(&Filter::default())?;
    assert_eq!(page["files"].as_array().unwrap().len(), 48);
    for row in page["files"].as_array().unwrap() {
        library.preview(row["path"].as_str().unwrap(), 256, false)?;
    }
    let reopen = start.elapsed().as_millis();
    let db = Connection::open(root.join(".znsh/library.db"))?;
    let (count, used): (u64, u64) =
        db.query_row("SELECT count(*),sum(bytes) FROM cache", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    assert_eq!((count, used), (20_000, bytes));

    // Add metadata rows only. Searching does not open the underlying image.
    db.execute_batch("WITH RECURSIVE copies(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM copies WHERE n<9)
       INSERT INTO file(folder_id,path,name,stem,size,mtime,format,exif,sidecar,sidecar_mtime,document,generation,camera,rating)
       SELECT folder_id,n||path,n||name,n||stem,size,mtime,format,exif,n||sidecar,sidecar_mtime,document,generation,'Fixture',n%6
       FROM copies CROSS JOIN file;")?;
    let start = Instant::now();
    let page = library.page(&Filter::default())?;
    let first = start.elapsed().as_millis();
    assert_eq!(page["total"], 100_000);
    let start = Instant::now();
    let selected = library.page(&Filter {
        query: "img-001".into(),
        camera: "Fixture".into(),
        rating: Some(4),
        ..Default::default()
    })?;
    let search = start.elapsed().as_millis();
    assert_eq!(selected["total"], 200);
    let report = json!({
        "fixture":"10000 independent 32x24 JPEG files plus 90000 metadata-only rows for search",
        "build":if cfg!(debug_assertions){"debug"}else{"release"},
        "index_ms":index,"index_and_both_previews_ms":ready,"cache_bytes":bytes,
        "reopen_and_read_48_thumbnails_ms":reopen,"first_100k_page_ms":first,
        "filter_100k_ms":search,
        "within_reference_times_on_fixture":ready<=480_000 && reopen<=3000 && first<=1000 && search<=300
    });
    println!("{report}");
    if let Some(path) = std::env::var_os("NX_CATALOG_REPORT") {
        fs::write(path, serde_json::to_vec_pretty(&report)?)?;
    }
    Ok(())
}

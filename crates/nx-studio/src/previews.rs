//! Prioritize the visible page over optional whole-library cache preparation.
//! The page number makes late events harmless when names repeat across libraries.
use crate::catalog::Catalog;
use anyhow::{ensure, Result};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::{collections::VecDeque, path::PathBuf, sync::mpsc, time::Instant};

enum Request {
    Page(PathBuf, PathBuf, u64, VecDeque<String>, bool),
    Prepare(bool),
}
pub(crate) struct Previews {
    tx: mpsc::Sender<Request>,
    events: mpsc::SyncSender<String>,
    page: u64,
}
impl Previews {
    pub fn start(events: mpsc::SyncSender<String>) -> Self {
        let (tx, rx) = mpsc::channel();
        let sink = events.clone();
        std::thread::spawn(move || process(rx, sink));
        Self {
            tx,
            events,
            page: 0,
        }
    }
    pub fn show(&mut self, catalog: &Catalog, mut page: Value, message: &str) -> Result<()> {
        self.page += 1;
        page["revision"] = json!(self.page);
        let paths = page["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|file| file["path"].as_str().map(str::to_owned))
            .collect();
        let data = json!({"page":page,"jobs":catalog.jobs()?,"message":message});
        self.events.send(data.to_string())?;
        self.tx.send(Request::Page(
            catalog.root.clone(),
            catalog.cache.clone(),
            self.page,
            paths,
            page["partial"] != true,
        ))?;
        Ok(())
    }
    pub fn prepare(&self, active: bool) -> Result<()> {
        self.tx.send(Request::Prepare(active))?;
        Ok(())
    }
}

struct Preparation {
    last: String,
    done: usize,
    total: usize,
    skipped: usize,
    update: Instant,
}
impl Preparation {
    fn start(db: &Catalog) -> Result<Self> {
        let limit: Option<u64> = db
            .db
            .query_row("SELECT value FROM option WHERE name='cache'", [], |r| {
                r.get(0)
            })
            .optional()?;
        ensure!(
            limit != Some(0),
            "Set a positive cache limit before preparing previews"
        );
        let total = db.db.query_row(
            "SELECT count(*) FROM file WHERE format NOT IN ('Video','Audio')",
            [],
            |r| r.get(0),
        )?;
        Ok(Self {
            last: String::new(),
            done: 0,
            total,
            skipped: 0,
            update: Instant::now(),
        })
    }
    fn step(&mut self, db: &Catalog, monitor: &str, relative: bool) -> Result<bool> {
        let name=db.db.prepare_cached("SELECT path FROM file WHERE path>? AND format NOT IN ('Video','Audio') ORDER BY path LIMIT 1")?
            .query_row([&self.last],|r|r.get::<_,String>(0)).optional()?;
        let Some(name) = name else { return Ok(false) };
        if db
            .display(&name, 256, false, monitor, "", relative)
            .and_then(|_| db.display(&name, 2048, false, monitor, "", relative))
            .is_err()
        {
            self.skipped += 1;
        }
        self.last = name;
        self.done += 1;
        Ok(self.done < self.total)
    }
    fn report(&mut self, db: &Catalog, active: bool) -> String {
        self.update = Instant::now();
        json!({"cacheRoot":db.root,"cacheBytes":db.usage().ok(),"preparing":active,
            "done":self.done,"total":self.total,"skipped":self.skipped})
        .to_string()
    }
}

fn process(rx: mpsc::Receiver<Request>, events: mpsc::SyncSender<String>) {
    let mut db = None::<Catalog>;
    let mut page = 0;
    let mut write_cache = true;
    let mut monitor = String::from("sRGB");
    let mut relative = false;
    let mut paths = VecDeque::new();
    let mut build = None::<Preparation>;
    loop {
        let request = if paths.is_empty() && build.is_none() {
            match rx.recv() {
                Ok(r) => Some(r),
                Err(_) => return,
            }
        } else {
            match rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => None,
            }
        };
        if let Some(request) = request {
            match request {
                Request::Page(root, cache, id, names, persist) => {
                    write_cache = persist;
                    if db
                        .as_ref()
                        .is_none_or(|c| c.root != root || c.cache != cache)
                    {
                        build = None;
                        db = match Catalog::for_previews(&root, cache) {
                            Ok(c) => Some(c),
                            Err(e) => {
                                let _ = events.send(
                                    json!({"error":e.to_string(),"cacheRoot":root}).to_string(),
                                );
                                None
                            }
                        };
                    }
                    monitor = "sRGB".into();
                    relative = false;
                    if let Some(catalog) = db.as_ref() {
                        if let Ok(prefs) = catalog.preferences() {
                            if prefs.color_thumbnails && !prefs.monitor.is_empty() {
                                if crate::color::check_monitor(&catalog.root, &prefs.monitor)
                                    .is_ok()
                                {
                                    monitor = prefs.monitor;
                                    relative = prefs.relative;
                                } else {
                                    let _=events.try_send(json!({"message":"Monitor profile unavailable. Using sRGB for thumbnails.","cacheRoot":catalog.root}).to_string());
                                }
                            }
                        }
                    }
                    page = id;
                    paths = names;
                }
                Request::Prepare(active) => {
                    let Some(catalog) = &db else { continue };
                    if active {
                        match Preparation::start(catalog) {
                            Ok(mut b) => {
                                let _ = events.send(b.report(catalog, true));
                                build = Some(b);
                            }
                            Err(e) => {
                                let _ = events.send(
                                    json!({"error":e.to_string(),"cacheRoot":catalog.root})
                                        .to_string(),
                                );
                            }
                        }
                    } else if let Some(mut b) = build.take() {
                        let _ = events.send(b.report(catalog, false));
                    }
                }
            }
            continue;
        }
        let Some(catalog) = &db else {
            paths.clear();
            continue;
        };
        if let Some(name) = paths.pop_front() {
            // A partial page must not wait for the indexer's SQLite writer.
            // The settled page will populate the persistent cache.
            let thumb = catalog
                .display_with_options(
                    &name,
                    256,
                    false,
                    &monitor,
                    "",
                    relative,
                    Default::default(),
                    write_cache,
                )
                .ok();
            let mut value = json!({"revision":page,"path":name,"thumbnail":thumb.as_ref().and_then(|v|v["src"].as_str())});
            if paths.is_empty() {
                value["cacheBytes"] = json!(catalog.usage().ok())
            }
            if events.send(value.to_string()).is_err() {
                return;
            }
        } else if let Some(b) = &mut build {
            match b.step(catalog, &monitor, relative) {
                Ok(true) => {
                    if b.update.elapsed().as_millis() > 500 {
                        let _ = events.try_send(b.report(catalog, true));
                    }
                }
                Ok(false) => {
                    let _ = events.send(b.report(catalog, false));
                    build = None;
                }
                Err(e) => {
                    let _ = events.send(
                        json!({"preparing":false,"cacheRoot":catalog.root,"error":e.to_string()})
                            .to_string(),
                    );
                    build = None;
                }
            }
        }
    }
}

//! Service read-only commands between SQLite transactions. Keep the first
//! queued write in front of later requests, including while a scan is paused.
use super::{Catalog, Request};
use crate::previews::Previews;
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

const IDLE: u8 = 0;
const RUNNING: u8 = 1;
const PAUSED: u8 = 2;

#[derive(Clone, Default)]
pub(super) struct Control(Arc<AtomicU8>);
impl Control {
    pub fn pause(&self, pause: bool) {
        let (from, to) = if pause {
            (RUNNING, PAUSED)
        } else {
            (PAUSED, RUNNING)
        };
        let _ = self
            .0
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire);
    }
}

pub(super) struct Queue {
    pub rx: mpsc::Receiver<Request>,
    pub next: Option<Request>,
    pub control: Control,
}

impl Queue {
    pub fn scan(
        &mut self,
        session: &mut Catalog,
        request: &Request,
        first: bool,
        previews: &mut Previews,
        events: &mpsc::SyncSender<String>,
        cancel: &AtomicBool,
    ) -> Result<()> {
        let mut filter = request.filter.clone();
        let mut initial = first && filter.addressed.is_empty() && filter.album.is_empty();
        let by_name = initial && !filter.descending && matches!(filter.sort.as_str(), "" | "Name");
        let rebuild = request.action == "rebuild";
        let notify = |active, paused, done| {
            json!({"indexState":{"active":active,"paused":paused,"done":done,"rebuild":rebuild}})
                .to_string()
        };
        self.control.0.store(RUNNING, Ordering::Release);
        events.send(notify(true, false, 0usize))?;
        let mut reported = false;
        let mut last = Instant::now();
        let count = session.scan_pages(rebuild, by_name, |db, n, more| {
            if !more {
                return Ok(true);
            }
            if initial && n >= 48 {
                initial = false;
                let mut page = db.page(&filter)?;
                if !page["files"].as_array().unwrap().is_empty() {
                    page["partial"] = json!(true);
                    previews.show(db, page, "")?;
                }
            }
            loop {
                if cancel.load(Ordering::Acquire) {
                    return Ok(false);
                }
                let paused = self.control.0.load(Ordering::Acquire) == PAUSED;
                if paused != reported {
                    events.send(notify(true, paused, n))?;
                    reported = paused;
                    last = Instant::now();
                } else if !paused && last.elapsed() >= Duration::from_millis(150) {
                    let _ = events.try_send(notify(true, false, n));
                    last = Instant::now();
                }
                if self.next.is_none() {
                    self.next = match self.rx.try_recv() {
                        Ok(r) => Some(r),
                        Err(mpsc::TryRecvError::Disconnected) => return Ok(false),
                        Err(mpsc::TryRecvError::Empty) => None,
                    };
                }
                if self
                    .next
                    .as_ref()
                    .is_some_and(|r| matches!(r.action.as_str(), "list" | "view"))
                {
                    let selected = self.next.take().unwrap();
                    let result = (|| -> Result<()> {
                        ensure!(
                            selected.root.as_os_str().is_empty()
                                || selected.root == db.root
                                || selected.root == request.root,
                            "Choose the original library"
                        );
                        if selected.action == "list" {
                            let mut page = db.page(&selected.filter)?;
                            page["partial"] = json!(true);
                            previews.show(db, page, "")?;
                            filter = selected.filter;
                            initial = false;
                        } else {
                            events.send(view(db, &selected, cancel)?.to_string())?;
                        }
                        Ok(())
                    })();
                    if let Err(e) = result {
                        events.send(json!({"error":e.to_string()}).to_string())?;
                    }
                    events.send(json!({"idle":true}).to_string())?;
                } else if paused {
                    // The UI can always resume or stop, even behind a queued edit.
                    std::thread::sleep(Duration::from_millis(35));
                }
                if !paused {
                    break;
                }
            }
            Ok(true)
        });
        self.control.0.store(IDLE, Ordering::Release);
        events.send(notify(false, false, 0))?;
        ensure!(
            count.is_ok() || !cancel.load(Ordering::Acquire),
            "Indexing stopped. Refresh the library to continue."
        );
        let count = count?;
        let mut page = session.page(&filter)?;
        if request.action == "open" && !filter.addressed.is_empty() {
            page["addressed"] = json!(filter.addressed)
        }
        previews.show(session, page, &format!("Indexed {count} files"))
    }
}

pub(super) fn view(session: &Catalog, request: &Request, cancel: &AtomicBool) -> Result<Value> {
    let paths = &request.paths;
    ensure!(
        !paths.is_empty() && paths.len() <= 4,
        "Select one to four files"
    );
    ensure!(
        !request.compare || paths.len() <= 2,
        "Choose one or two files for before and after"
    );
    let mut images = vec![];
    let multiple = paths.len() > 1 || request.compare;
    let edge = if request.original && !(cfg!(target_os = "android") && multiple) {
        0
    } else {
        2048
    };
    let space = if request.output.space == "Source" {
        "sRGB"
    } else {
        &request.output.space
    };
    let modes: &[bool] = if request.compare {
        &[true, false]
    } else {
        std::slice::from_ref(&request.before)
    };
    for name in paths {
        for before in modes {
            ensure!(!cancel.load(Ordering::Acquire), "Cancelled");
            let image = session.display_with_options(
                name,
                edge,
                *before,
                space,
                &request.output.proof,
                request.output.relative,
                request.sheet.simulation,
                true,
            )?;
            images.push(json!({"name":name,"frame":image,"before":before}));
        }
    }
    Ok(json!({"viewer":images,"token":request.token}))
}

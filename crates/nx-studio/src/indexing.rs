//! Service read-only commands between SQLite transactions. Keep the first
//! queued write in front of later requests, including while a scan is paused.
use super::{Catalog, Request};
use crate::previews::Previews;
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Default, PartialEq)]
enum Mode {
    #[default]
    Idle,
    Running,
    Paused,
    Stopping,
}

// The UI may still be showing a button from an earlier event. Bind its
// action to that scan, and never send a generic cancellation to an edit.
#[derive(Clone, Default)]
pub(super) struct Control(Arc<Mutex<(u64, Mode)>>);
impl Control {
    fn begin(&self) -> u64 {
        let mut state = self.0.lock().unwrap();
        state.0 += 1;
        state.1 = Mode::Running;
        state.0
    }
    pub fn command(&self, text: &str) -> bool {
        let Some((action, id)) = text.split_once(':') else {
            return false;
        };
        if !matches!(action, "pauseIndex" | "resumeIndex" | "stopIndex") {
            return false;
        }
        let mut state = self.0.lock().unwrap();
        if id.parse::<u64>() == Ok(state.0) {
            state.1 = match (action, state.1) {
                ("pauseIndex", Mode::Running) => Mode::Paused,
                ("resumeIndex", Mode::Paused) => Mode::Running,
                ("stopIndex", Mode::Running | Mode::Paused) => Mode::Stopping,
                (_, mode) => mode,
            };
        }
        true
    }
    pub fn close(&self) {
        let mut state = self.0.lock().unwrap();
        if state.1 == Mode::Paused {
            state.1 = Mode::Running;
        }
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
        let id = self.control.begin();
        let notify = |active, paused, done| {
            json!({"indexState":{"id":id,"active":active,"paused":paused,"done":done,"rebuild":rebuild}})
                .to_string()
        };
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
                let mode = self.control.0.lock().unwrap().1;
                if mode == Mode::Stopping {
                    anyhow::bail!("Indexing stopped. Refresh the library to continue.")
                }
                if cancel.load(Ordering::Acquire) {
                    return Ok(false);
                }
                let paused = mode == Mode::Paused;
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
                        selected.check_library(db)?;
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
        self.control.0.lock().unwrap().1 = Mode::Idle;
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

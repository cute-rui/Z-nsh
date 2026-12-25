//! In-process view of the serialized catalog worker, next to the durable
//! export queue. Neither source paths nor edit payloads enter this list.
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Clone, Default)]
pub(super) struct Activity(Arc<Mutex<Board>>);
#[derive(Default)]
struct Board {
    next: u64,
    rows: VecDeque<Row>,
}
struct Row {
    id: u64,
    name: &'static str,
    total: usize,
    done: usize,
    state: &'static str,
    start: Option<Instant>,
    end: Option<Instant>,
}

impl Activity {
    fn with<R>(&self, f: impl FnOnce(&mut Board) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
    pub fn add(&self, action: &str, placement: &str, patch: &Value, n: usize) -> u64 {
        let name = match action {
            "applyNames" => match placement {
                "Move" => "Move",
                "Copy" => "Copy",
                _ => "Rename",
            },
            "edit" if patch.get("orientation").is_some() => "Rotate",
            "edit" if patch.get("adjust").is_some() => "Save adjustments",
            "edit" => "Update metadata",
            "examineProfile" => "Verify calibration set",
            "savePreset" | "replacePreset" => "Save set",
            "reviewPreset" => "Review adjustment set",
            "savePortable" => "Save portable version",
            "restorePortable" => "Restore portable version",
            "portableVersions" => "Portable versions",
            "saveVersion" => "Save version",
            "restoreVersion" => "Restore version",
            "reset" => "Reset adjustments",
            "paste" | "applyPreset" => "Apply adjustments",
            "table" => "Export metadata",
            "import" => "Import",
            "undo" => "Undo",
            "redo" => "Redo",
            "estimate" => "Estimate export",
            "inspectPlugin" => "Prepare plug-in copy",
            "runPlugin" => "Run plug-in",
            "frameIndex" => "Index video frames",
            _ => return 0,
        };
        self.with(|board| {
            // There is one running request and at most 32 queued requests.
            while board.rows.len() >= 48 {
                if let Some(pos) = board.rows.iter().position(|row| row.end.is_some()) {
                    board.rows.remove(pos);
                } else {
                    break;
                }
            }
            board.next += 1;
            let id = board.next;
            board.rows.push_back(Row {
                id,
                name,
                total: n,
                done: 0,
                state: "queued",
                start: None,
                end: None,
            });
            id
        })
    }
    pub fn remove(&self, id: u64) -> bool {
        self.with(|board| {
            let Some(pos) = board
                .rows
                .iter()
                .position(|row| row.id == id && row.start.is_none())
            else {
                return false;
            };
            board.rows.remove(pos);
            true
        })
    }
    pub fn start(&self, id: u64) -> bool {
        if id == 0 {
            return true;
        }
        self.with(|board| {
            let Some(row) = board.rows.iter_mut().find(|r| r.id == id) else {
                return false;
            };
            row.start = Some(Instant::now());
            row.state = "working";
            true
        })
    }
    pub fn progress(&self, id: u64, done: usize, total: usize) {
        if id == 0 {
            return;
        }
        self.with(|board| {
            if let Some(row) = board.rows.iter_mut().find(|r| r.id == id) {
                row.done = done;
                row.total = total;
            }
        });
    }
    pub fn finish(&self, id: u64, success: bool, cancelled: bool) {
        if id == 0 {
            return;
        }
        self.with(|board| {
            if let Some(row) = board.rows.iter_mut().find(|r| r.id == id) {
                row.end = Some(Instant::now());
                row.state = if success {
                    row.done = row.total;
                    "done"
                } else if cancelled {
                    "cancelled"
                } else {
                    "failed"
                };
            }
        });
    }
    pub fn clear(&self) {
        self.with(|board| board.rows.retain(|r| r.end.is_none()));
    }
    pub fn snapshot(&self) -> String {
        self.with(|board|{
            let live=board.rows.iter().filter(|row|row.end.is_none());
            let recent=board.rows.iter().rev().filter(|row|row.end.is_some()).take(12);
            let rows=live.chain(recent).map(|row|{
                let ms=row.start.map(|time|row.end.unwrap_or_else(Instant::now).duration_since(time).as_millis()).unwrap_or(0);
                json!({"id":row.id,"name":row.name,"total":row.total,"done":row.done,"state":row.state,"ms":ms})
            }).collect::<Vec<_>>();
            json!(rows).to_string()
        })
    }
}

#[test]
fn removing_waiting_work_does_not_cancel_the_active_write() {
    let list = Activity::default();
    let active = list.add("edit", "", &json!({"adjust":{"exposure":1}}), 20);
    let pending = list.add("applyNames", "Move", &Value::Null, 3);
    assert!(list.start(active));
    assert!(!list.remove(active));
    assert!(list.remove(pending));
    assert!(!list.start(pending));
    list.progress(active, 10, 20);
    list.clear();
    let rows: Value = serde_json::from_str(&list.snapshot()).unwrap();
    assert_eq!(rows[0]["done"], 10);
    assert_eq!(rows[0]["state"], "working");
    assert!(!list.snapshot().contains("exposure"));
    list.finish(active, true, false);
    list.clear();
    assert_eq!(list.snapshot(), "[]");
}

//! Opt-in, process-local diagnostic events. The API accepts no free-form
//! message, path, metadata, credential or response payload.
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const LIMIT: usize = 256;
#[derive(Clone, Copy, Debug)]
pub enum Area {
    Camera,
    Library,
    Transfer,
    Sync,
    Delivery,
    Update,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Level {
    Off,
    Errors,
    Activity,
}
struct Ring {
    level: Level,
    rows: VecDeque<Value>,
    marker: Option<PathBuf>,
}
static LOG: Mutex<Ring> = Mutex::new(Ring {
    level: Level::Off,
    rows: VecDeque::new(),
    marker: None,
});

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn remember(log: &Ring, at: u64) {
    if log.level == Level::Off {
        return;
    }
    if let Some(path) = &log.marker {
        if let Some(parent) = path.parent() {
            if let Ok(mut tmp) = tempfile::NamedTempFile::new_in(parent) {
                if tmp
                    .write_all(&at.to_le_bytes())
                    .and_then(|_| tmp.as_file().sync_all())
                    .is_ok()
                {
                    let _ = tmp.persist(path);
                }
            }
        }
    }
}

pub fn configure(level: Level, data: &Path) -> io::Result<()> {
    // A release build can abort before Operation::drop runs. Never record
    // panic payloads, backtraces, arguments or source paths in the marker.
    static INSTALL: std::sync::Once = std::sync::Once::new();
    if level != Level::Off {
        INSTALL.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                if let Ok(log) = LOG.try_lock() {
                    remember(&log, now());
                }
                previous(info);
            }));
        });
    }
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    log.level = level;
    let path = (data.is_absolute() && data.is_dir() && !data.is_symlink())
        .then(|| data.join("worker-interruption-v1"));
    if level == Level::Off {
        log.rows.clear();
        if let Some(path) = log.marker.take().or(path) {
            if path.try_exists()? {
                fs::remove_file(path)?;
            }
        }
    } else {
        log.marker = path;
    }
    Ok(())
}

pub fn clear() -> io::Result<()> {
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    log.rows.clear();
    if let Some(path) = &log.marker {
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

pub fn report() -> Value {
    let log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let interruption = log.marker.as_ref().and_then(|p| {
        if p.is_symlink() || !p.is_file() || p.metadata().ok()?.len() != 8 {
            return None;
        }
        let mut bytes = [0u8; 8];
        std::io::Read::read_exact(&mut fs::File::open(p).ok()?, &mut bytes).ok()?;
        Some(u64::from_le_bytes(bytes))
    });
    json!({"schema":1,"platform":std::env::consts::OS,"architecture":std::env::consts::ARCH,
        "level":format!("{:?}",log.level),"lastWorkerPanic":interruption,"events":log.rows})
}

pub fn export(path: &Path, snapshot: &Value) -> io::Result<()> {
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        || path.try_exists()?
        || path.is_symlink()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut tmp =
        tempfile::NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    serde_json::to_writer_pretty(&mut tmp, snapshot)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

pub struct Operation {
    area: Area,
    action: &'static str,
    begin: Instant,
    success: bool,
}
impl Operation {
    pub fn start(area: Area, action: &str) -> Self {
        const NAMES: &[&str] = &[
            "open",
            "scan",
            "edit",
            "export",
            "import",
            "preferences",
            "view",
            "rank",
            "auto",
            "capture",
            "controls",
            "browse",
            "connect",
            "disconnect",
            "download",
            "retry",
            "pause",
            "resume",
            "create",
            "sync",
            "trash",
            "restore",
            "purge",
            "policy",
            "evict",
            "save",
            "transfer",
            "upload",
            "bracket",
            "release.check",
            "release.download",
            "release.install",
            "radio",
        ];
        let action = NAMES
            .iter()
            .copied()
            .find(|name| *name == action)
            .unwrap_or("other");
        Self {
            area,
            action,
            begin: Instant::now(),
            success: false,
        }
    }
    pub fn finish(mut self, success: bool) {
        self.success = success;
    }
}
impl Drop for Operation {
    fn drop(&mut self) {
        let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
        if log.level == Level::Off || self.success && log.level == Level::Errors {
            return;
        }
        let panic = std::thread::panicking();
        let at = now();
        if log.rows.len() == LIMIT {
            log.rows.pop_front();
        }
        log.rows.push_back(
            json!({"at":at,"area":format!("{:?}",self.area),"operation":self.action,
            "ms":self.begin.elapsed().as_millis().min(u64::MAX as u128) as u64,
            "outcome":if panic{"interrupted"}else if self.success{"ok"}else{"error"}}),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_only_allowlisted_codes_and_clear_on_opt_out() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        configure(Level::Errors, dir.path())?;
        Operation::start(Area::Camera, "scan").finish(true);
        Operation::start(Area::Sync, "/private/path?secret=forbidden").finish(false);
        let errors = report();
        assert_eq!(errors["events"].as_array().unwrap().len(), 1);
        assert!(!errors.to_string().contains("private"));
        assert_eq!(errors["events"][0]["operation"], "other");
        configure(Level::Activity, dir.path())?;
        for _ in 0..LIMIT {
            Operation::start(Area::Library, "edit").finish(true);
        }
        let result = std::panic::catch_unwind(|| {
            let _event = Operation::start(Area::Transfer, "download");
            panic!("synthetic panic");
        });
        assert!(result.is_err());
        let snapshot = report();
        assert_eq!(snapshot["events"].as_array().unwrap().len(), LIMIT);
        assert!(snapshot["lastWorkerPanic"].is_number());
        let path = dir.path().join("report.json");
        export(&path, &snapshot)?;
        assert!(export(&path, &snapshot).is_err());
        assert!(path.metadata()?.len() < 5_000_000);
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&path)?)?,
            snapshot
        );
        configure(Level::Off, dir.path())?;
        assert_eq!(report()["events"], json!([]));
        assert!(report()["lastWorkerPanic"].is_null());
        Ok(())
    }
}

//! One export thread per shell, with a separate WAL connection. Interactive
//! library commands never wait for the development of an entire batch.
use crate::{catalog::Catalog, imaging, jobs::Export, relative};
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde_json::json;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Weak,
    },
    time::{Duration, Instant},
};

pub(crate) fn lease(root: &Path) -> Result<File> {
    let dir = root.join(".znsh");
    let path = dir.join("exports.lock");
    ensure!(
        !dir.is_symlink() && !path.is_symlink(),
        "Invalid export directory"
    );
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    lock.try_lock()
        .context("Another export is running in this library")?;
    Ok(lock)
}

struct Batch {
    root: PathBuf,
    ids: Vec<i64>,
    cancelled: Arc<AtomicBool>,
}
pub(crate) struct Exports {
    tx: mpsc::SyncSender<Batch>,
    controls: Vec<(PathBuf, Weak<AtomicBool>)>,
}
impl Exports {
    pub fn start(events: mpsc::SyncSender<String>) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Batch>(16);
        std::thread::spawn(move || {
            while let Ok(batch) = rx.recv() {
                let result = (|| {
                    let _lock = lease(&batch.root)?;
                    let path = batch.root.join(".znsh/library.db");
                    ensure!(!path.is_symlink(), "Unsafe job database");
                    let db = Connection::open_with_flags(
                        path,
                        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    )?;
                    db.busy_timeout(Duration::from_secs(5))?;
                    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
                    let start = Instant::now();
                    let mut previous = None;
                    let mut update = Instant::now();
                    let done = crate::jobs::execute(
                        &db,
                        &batch.root,
                        &batch.ids,
                        |index, total| {
                            if previous != Some(index)
                                || update.elapsed() >= Duration::from_millis(750)
                            {
                                let event = json!({"exportRoot":batch.root,"exporting":true,"done":index,"total":total,
                                "elapsed":start.elapsed().as_secs(),"jobs":crate::jobs::job_list(&db).ok()});
                                let _ = events.try_send(event.to_string());
                                update = Instant::now();
                                previous = Some(index)
                            }
                            !batch.cancelled.load(Ordering::Acquire)
                        },
                    )?;
                    Ok::<_, anyhow::Error>(json!({"exportRoot":batch.root,"exporting":false,
                        "jobs":crate::jobs::job_list(&db)?,"done":done,"total":batch.ids.len(),
                        "elapsed":start.elapsed().as_secs()}))
                })();
                let event = result.unwrap_or_else(
                    |e| json!({"exportRoot":batch.root,"exporting":false,"error":e.to_string()}),
                );
                if events.send(event.to_string()).is_err() {
                    break;
                }
            }
        });
        Self {
            tx,
            controls: Vec::new(),
        }
    }
    pub fn cancel(&mut self, root: &Path) {
        for (_, ctrl) in self.controls.iter().filter(|(dir, _)| dir == root) {
            if let Some(flag) = ctrl.upgrade() {
                flag.store(true, Ordering::Release)
            }
        }
    }
    pub fn submit(&mut self, library: &Catalog, ids: Vec<i64>) -> Result<()> {
        let cancelled = Arc::new(AtomicBool::new(false));
        self.controls.retain(|(_, flag)| flag.strong_count() > 0);
        self.controls
            .push((library.root.clone(), Arc::downgrade(&cancelled)));
        self.tx
            .try_send(Batch {
                root: library.root.clone(),
                ids,
                cancelled,
            })
            .map_err(|_| anyhow::anyhow!("Export worker busy. Resume the queued files from Tasks."))
    }
}

fn helper() -> Option<PathBuf> {
    if cfg!(target_os = "android") {
        return None;
    }
    let path = std::env::current_exe()
        .ok()?
        .with_file_name(format!("nxexport{}", std::env::consts::EXE_SUFFIX));
    (path.is_file() && !path.is_symlink()).then_some(path)
}
/// The packaged helper accepts a snapshot on stdin. Never resolve helpers
/// through PATH or the user's library.
pub fn run_helper(reader: impl Read, stage: &Path) -> Result<()> {
    let (root, job): (PathBuf, Export) = serde_json::from_reader(reader.take(1024 * 1024))?;
    ensure!(
        root.is_absolute() && stage.is_absolute(),
        "Absolute paths required"
    );
    let source = relative(&root, &job.source)?;
    imaging::export(&root, &source, &job.document, &job.options, stage)?;
    Ok(())
}
pub(crate) fn render(
    root: &Path,
    job: &Export,
    dest: &Path,
    mut continuing: impl FnMut() -> bool,
) -> Result<()> {
    let parent = dest.parent().context("Choose an output directory")?;
    ensure!(
        dest.is_absolute()
            && dest.extension().and_then(|s| s.to_str()) == Some(job.options.extension()?),
        "Invalid export destination"
    );
    let source = relative(root, &job.source)?;
    ensure!(source.is_file(), "The original is missing");
    fs::create_dir_all(parent)?;
    let temp = tempfile::Builder::new()
        .prefix(".znsh-export-")
        .tempdir_in(parent)?;
    let stage = temp.path().join("rendered");
    if let Some(binary) = helper() {
        isolated(&binary, root, job, &stage, &mut continuing)?;
    } else {
        ensure!(
            cfg!(any(target_os = "android", debug_assertions, test)),
            "Reinstall the nxexport desktop helper"
        );
        imaging::export(root, &source, &job.document, &job.options, &stage)?;
    }
    ensure!(continuing(), "Cancelled");
    ensure!(
        stage.is_file() && !stage.is_symlink() && stage.metadata()?.len() > 0,
        "Incomplete output"
    );
    tempfile::TempPath::try_from_path(stage)?.persist_noclobber(dest)?;
    Ok(())
}
fn isolated(
    binary: &Path,
    root: &Path,
    job: &Export,
    stage: &Path,
    mut continuing: impl FnMut() -> bool,
) -> Result<()> {
    let mut cmd = Command::new(binary);
    cmd.arg("--snapshot")
        .arg(stage)
        .current_dir(stage.parent().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let bytes = serde_json::to_vec(&(root, job))?;
    ensure!(bytes.len() < 1024 * 1024, "Export request too large");
    let mut child = cmd.spawn().context("Could not start nxexport")?;
    let outcome = (|| {
        child
            .stdin
            .take()
            .context("Missing helper pipe")?
            .write_all(&bytes)?;
        let started = Instant::now();
        loop {
            ensure!(continuing(), "Cancelled");
            if let Some(status) = child.try_wait()? {
                ensure!(
                    status.success(),
                    "Image export failed. Check the source image and profiles."
                );
                return Ok::<(), anyhow::Error>(());
            }
            ensure!(
                started.elapsed() < Duration::from_secs(600),
                "Export timed out"
            );
            // The wait also delays the start of the next queued original.
            // Progress events are throttled separately by the export worker.
            std::thread::sleep(Duration::from_millis(15));
        }
    })();
    if outcome.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn second_browser_does_not_interrupt_an_active_export() -> Result<()> {
        let root = tempfile::tempdir()?;
        let first = Catalog::open(root.path())?;
        first.db.execute(
            "INSERT INTO task(kind,state,progress,request) VALUES('export','running',1,'{}')",
            [],
        )?;
        let guard = lease(root.path())?;
        drop(Catalog::open(root.path())?);
        let state = || {
            first
                .db
                .query_row("SELECT state FROM task", [], |row| row.get::<_, String>(0))
        };
        assert_eq!(state()?, "running");
        drop(guard);
        drop(Catalog::open(root.path())?);
        assert_eq!(state()?, "interrupted");
        Ok(())
    }
}

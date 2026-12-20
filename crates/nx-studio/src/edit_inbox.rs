//! The desktop can stage edits even while the library worker is busy. A
//! separate writer never reads a source file, edits a sidecar or runs a command.
//! After a crash the operator must review the draft against the current catalog.
use super::Request;
use crate::catalog::{subdir, Catalog};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: u64 = 16 << 20;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    action: String,
    paths: Vec<String>,
    scope: String,
    patch: Value,
}

fn directory(root: &Path) -> Result<PathBuf> {
    subdir(&subdir(root, ".znsh")?, "edit-inbox")
}

fn valid(name: &str) -> bool {
    name.len() == 46
        && name.starts_with("edit-")
        && name.ends_with(".json")
        && name[5..].as_bytes()[..36]
            .iter()
            .all(u8::is_ascii_alphanumeric)
}

struct Draft {
    path: PathBuf,
    _guard: File,
}
impl Draft {
    fn create(root: &Path, edit: &Edit) -> Result<Self> {
        let folder = directory(root)?;
        let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let data = serde_json::to_vec(edit)?;
        ensure!(data.len() as u64 <= LIMIT, "Edit draft is too large");
        let mut temp = tempfile::Builder::new()
            .prefix(&format!("edit-{time:020}"))
            .rand_bytes(16)
            .suffix(".tmp")
            .tempfile_in(folder)?;
        temp.write_all(&data)?;
        temp.as_file().sync_all()?;
        temp.as_file().try_lock()?;
        let path = temp.path().with_extension("json");
        let file = temp.persist_noclobber(&path)?;
        Ok(Self { path, _guard: file })
    }
    fn open(root: &Path, name: &str) -> Result<Self> {
        ensure!(valid(name), "Invalid edit draft");
        let path = directory(root)?.join(name);
        ensure!(
            !path.is_symlink() && path.is_file(),
            "Edit draft is unavailable"
        );
        let file = File::options().read(true).write(true).open(&path)?;
        file.try_lock().context("This edit is still active")?;
        Ok(Self { path, _guard: file })
    }
    fn remove(self) -> Result<()> {
        fs::remove_file(self.path)?;
        Ok(())
    }
}

type Receipt = mpsc::Receiver<Result<()>>;
pub(super) struct Ticket(Receipt);
impl Ticket {
    pub fn wait(self) -> Result<()> {
        self.0.recv().context("Draft storage stopped")?
    }
}
enum Message {
    Library(PathBuf),
    Save(u64, PathBuf, Edit, mpsc::Sender<Result<()>>),
    Retire(u64),
}
#[derive(Clone)]
pub(super) struct Writer(mpsc::Sender<Message>);
impl Writer {
    pub fn start(events: mpsc::SyncSender<String>) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut current = PathBuf::new();
            let mut live = HashMap::new();
            for message in rx {
                match message {
                    Message::Library(path) => current = path,
                    Message::Save(id, root, edit, reply) => {
                        let result = (|| -> Result<()> {
                            ensure!(
                                root.is_absolute()
                                    && root == current
                                    && fs::canonicalize(&root)? == root,
                                "Choose the original library"
                            );
                            let draft = Draft::create(&root, &edit)?;
                            live.insert(id, draft);
                            Ok(())
                        })();
                        let _ = reply.send(result);
                    }
                    Message::Retire(id) => {
                        if let Some(draft) = live.remove(&id) {
                            if draft.remove().is_err() {
                                let _=events.try_send(json!({"error":"Could not remove an edit draft. Review it after reopening."}).to_string());
                            }
                        }
                    }
                }
            }
        });
        Self(tx)
    }
    pub fn opened(&self, root: &Path) {
        let _ = self.0.send(Message::Library(root.into()));
    }
    pub fn prepare(&self, request: &mut Request) -> Option<impl FnOnce() + use<>> {
        if !request.durable || !matches!(request.action.as_str(), "edit" | "paste" | "reset") {
            return None;
        }
        let (reply, rx) = mpsc::channel();
        request.ticket = Some(Ticket(rx));
        let edit = Edit {
            action: request.action.clone(),
            paths: request.paths.clone(),
            scope: request.scope.clone(),
            patch: request.patch.clone(),
        };
        let msg = Message::Save(request.task, request.root.clone(), edit, reply);
        let writer = self.0.clone();
        Some(move || {
            let _ = writer.send(msg);
        })
    }
    pub fn retire(&self, id: u64) {
        if id != 0 {
            let _ = self.0.send(Message::Retire(id));
        }
    }
}

// Show only the oldest available item. Apply and discard return the next
// item, keeping the recovery event bounded even after repeated crashes.
pub(super) fn oldest(root: &Path) -> Result<Value> {
    let mut oldest: Option<String> = None;
    for entry in fs::read_dir(directory(root)?)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if valid(&name)
            && oldest.as_ref().is_none_or(|n| &name < n)
            && Draft::open(root, &name).is_ok()
        {
            oldest = Some(name);
        }
    }
    Ok(json!({"pendingDraft":oldest.unwrap_or_default(),"draftRoot":root}))
}

pub(super) fn recover(library: &Catalog, request: &Request) -> Result<Value> {
    ensure!(library.root == request.root, "Choose the original library");
    let file = Draft::open(&library.root, &request.name)?;
    // Windows range locks also block reads through another handle.
    use std::io::Read;
    let mut bytes = vec![];
    (&file._guard).take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "Edit draft is too large");
    let id = format!("{:x}", Sha256::digest(&bytes));
    if request.action == "discardDraft" {
        ensure!(request.token == id, "Review this edit again");
        file.remove()?;
        return oldest(&library.root);
    }
    let review = || -> Result<(Edit, Vec<String>, String)> {
        let edit: Edit = serde_json::from_slice(&bytes)?;
        ensure!(
            matches!(edit.action.as_str(), "edit" | "paste" | "reset"),
            "Invalid edit draft"
        );
        let targets = library.sequence_paths(&edit.paths, &edit.scope)?;
        ensure!(!targets.is_empty(), "Select a file");
        let mut check = Sha256::new();
        check.update(id.as_bytes());
        for path in &targets {
            let (side, doc) = library.asset(path)?;
            let actual = crate::relative(&library.root, path)?;
            let stamp = crate::catalog::stamp(&actual)?;
            check.update(serde_json::to_vec(&(
                path,
                side,
                doc,
                stamp,
                actual.metadata()?.len(),
            ))?);
        }
        Ok((edit, targets, format!("{:x}", check.finalize())))
    };
    let (edit, targets, token) = match review() {
        Ok(info) => info,
        Err(_) if request.action == "reviewDraft" => {
            return Ok(
                json!({"draftRoot":library.root,"draftReview":{"name":request.name,"digest":id,"unavailable":true}}),
            )
        }
        Err(e) => return Err(e),
    };
    if request.action == "applyDraft" {
        ensure!(request.token == token, "Review this edit again");
        library.edit(&targets, &edit.patch, &edit.action)?;
        file.remove()?;
        return oldest(&library.root);
    }
    let details = json!({"action":edit.action,"files":targets,"patch":edit.patch});
    let from = usize::try_from(request.id)?;
    let description = serde_json::to_string_pretty(&details)?;
    let mut lines = description.chars().skip(from);
    let part = lines.by_ref().take(1400).collect::<String>();
    ensure!(!part.is_empty(), "Review this edit again");
    Ok(
        json!({"draftRoot":library.root,"draftReview":{"name":request.name,"token":token,"digest":id,
        "text":part,"from":from,"more":lines.next().is_some(),"count":targets.len()}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_edit_needs_review_and_detects_changed_sidecars_and_sources() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("one.jpg");
        image::RgbImage::new(8, 8).save(&path)?;
        let mut library = Catalog::open(tmp.path())?;
        library.scan(|_| true)?;
        let paths = vec!["one.jpg".into()];
        let edit = Edit {
            action: "edit".into(),
            paths: paths.clone(),
            scope: "Selection".into(),
            patch: json!({"label":8}),
        };
        let held = Draft::create(&library.root, &edit)?;
        let name = held.path.file_name().unwrap().to_str().unwrap().to_owned();
        assert_eq!(oldest(&library.root)?["pendingDraft"], "");
        drop(held);
        drop(library);

        let library = Catalog::open(tmp.path())?;
        assert_eq!(oldest(&library.root)?["pendingDraft"], name);
        assert_ne!(library.asset("one.jpg")?.1["label"], 8);
        let mut cmd = Request {
            action: "reviewDraft".into(),
            root: library.root.clone(),
            name,
            ..Default::default()
        };
        let mut review = recover(&library, &cmd)?;
        assert!(review["draftReview"]["text"]
            .as_str()
            .unwrap()
            .contains("one.jpg"));
        cmd.action = "applyDraft".into();
        cmd.token = review["draftReview"]["token"].as_str().unwrap().into();
        library.edit(&paths, &json!({"rating":4}), "edit")?;
        assert!(recover(&library, &cmd).is_err());
        cmd.action = "reviewDraft".into();
        review = recover(&library, &cmd)?;
        cmd.action = "applyDraft".into();
        cmd.token = review["draftReview"]["token"].as_str().unwrap().into();
        image::RgbImage::new(90, 90).save(&path)?;
        assert!(recover(&library, &cmd).is_err());
        cmd.action = "reviewDraft".into();
        review = recover(&library, &cmd)?;
        cmd.action = "applyDraft".into();
        cmd.token = review["draftReview"]["token"].as_str().unwrap().into();
        assert_eq!(recover(&library, &cmd)?["pendingDraft"], "");
        let doc = library.asset("one.jpg")?.1;
        assert_eq!(doc["rating"], 4);
        assert_eq!(doc["label"], 8);
        assert!(recover(&library, &cmd).is_err());
        cmd.name = "../one.jpg".into();
        assert!(recover(&library, &cmd).is_err());
        Ok(())
    }

    #[test]
    fn only_explicit_edit_payloads_are_staged_and_retirement_removes_them() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let library = Catalog::open(tmp.path())?;
        let writer = Writer::start(mpsc::sync_channel(1).0);
        writer.opened(&library.root);
        let mut request = Request {
            task: 1,
            durable: true,
            root: library.root.clone(),
            action: "applyNames".into(),
            ..Default::default()
        };
        assert!(writer.prepare(&mut request).is_none());
        for action in ["edit", "paste", "reset"] {
            request.action = action.into();
            writer.prepare(&mut request).unwrap()();
            request.ticket.take().unwrap().wait()?;
            assert_eq!(fs::read_dir(directory(&library.root)?)?.count(), 1);
            writer.retire(1);
            // A rejected request is a synchronization barrier for the writer.
            request.root.clear();
            writer.prepare(&mut request).unwrap()();
            assert!(request.ticket.take().unwrap().wait().is_err());
            request.root = library.root.clone();
            assert_eq!(fs::read_dir(directory(&library.root)?)?.count(), 0);
        }
        Ok(())
    }
}

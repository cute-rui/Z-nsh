use crate::{
    bounded,
    catalog::{Catalog, Filter},
    imaging::{self, Output},
    install,
    jobs::Import,
    relative,
};
use anyhow::{ensure, Context, Result};
use nx_core::diagnostics::{Area, Operation};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
};

#[path = "activity.rs"]
mod activity;
#[path = "edit_inbox.rs"]
mod edit_inbox;
use activity::Activity;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Request {
    #[serde(skip)]
    task: u64,
    #[serde(skip)]
    ticket: Option<edit_inbox::Ticket>,
    durable: bool,
    action: String,
    root: PathBuf,
    filter: Filter,
    paths: Vec<String>,
    scope: String,
    pattern: String,
    placement: String,
    token: String,
    name: String,
    patch: Value,
    output: Output,
    sheet: crate::presentation::Sheet,
    video: crate::presentation::VideoExport,
    tool: crate::external::Tool,
    target: PathBuf,
    import: Import,
    id: i64,
    before: bool,
    compare: bool,
    original: bool,
}
struct Worker {
    timeline: Option<crate::frame_times::FrameTimes>,
    activity: Activity,
    inbox: edit_inbox::Writer,
    previews: crate::previews::Previews,
    exports: crate::background::Exports,
    session: Option<Catalog>,
    due: Option<std::time::Instant>,
    reviewed_tool: Value,
    plugin: Option<crate::plugin::Review>,
    events: mpsc::SyncSender<String>,
    cancel: Arc<AtomicBool>,
}
impl Worker {
    fn send(&self, event: Value) {
        let _ = self.events.send(event.to_string());
    }
    fn flush(&mut self) -> Result<()> {
        self.due = None;
        if let Some(session) = &self.session {
            session.flush_edits()?;
            if session.recovery_notice()?.is_some() {
                self.send(json!({"recoveryChanged":true}));
            }
        }
        Ok(())
    }

    fn execute(&mut self, mut request: Request) -> Result<()> {
        if let Some(ticket) = request.ticket.take() {
            ticket.wait()?;
            ensure!(
                self.session
                    .as_ref()
                    .is_some_and(|s| s.root == request.root),
                "Choose the original library"
            );
        }
        if self.due.is_some_and(|deadline| {
            std::time::Instant::now() >= deadline
                || !matches!(request.action.as_str(), "edit" | "list" | "view")
        }) {
            self.flush()?;
        }
        if request.action == "directories" {
            let list = crate::volumes::browse(&request.target, request.id.try_into()?)?;
            self.send(json!({"directories":list}));
            return Ok(());
        }
        if request.action == "locate" {
            let location = crate::volumes::locate(&request.paths)?;
            self.send(json!({"location":location}));
            return Ok(());
        }
        if request.action == "open" {
            ensure!(
                request.root.is_absolute(),
                "Enter the absolute path to your library"
            );
            let catalog = Catalog::open_with_cache(&request.root, &request.target)?;
            self.send(json!({"openedLibrary":request.root}));
            let initial = catalog.page(&request.filter)?;
            if initial["total"] != 0 {
                self.previews.show(&catalog, initial, "")?;
            }
            match catalog.preferences(){
                Ok(settings)=>self.send(json!({"preferences":settings})),
                Err(_)=>self.send(json!({"error":"Unsupported library preferences. The settings file was preserved."})),
            }
            self.reviewed_tool = Value::Null;
            self.timeline = None;
            self.plugin = None;
            self.inbox.opened(&catalog.root);
            if request.durable {
                match edit_inbox::oldest(&catalog.root) {
                    Ok(event) => self.send(event),
                    Err(e) => self.send(json!({"error":e.to_string()})),
                }
            }
            self.session = Some(catalog);
        }
        let activity = self.activity.clone();
        let task = request.task;
        let cancel = self.cancel.clone();
        let events = self.events.clone();
        let check = |message: &str, done: usize, total: usize| {
            if cancel.load(Ordering::Acquire) {
                return false;
            }
            activity.progress(task, done, total);
            let _ =
                events.try_send(json!({"progress":message,"done":done,"total":total}).to_string());
            true
        };
        let session = self.session.as_mut().context("Open a library first")?;
        let paths = &request.paths;
        let targets = || session.sequence_paths(paths, &request.scope);
        let filter = &request.filter;
        let name = &request.name;
        let selected = || paths.first().context("Select an asset");
        let mut message = String::new();
        match request.action.as_str() {
            "open" | "scan" | "synced" => {
                if request.action == "synced"
                    && session.root.join("settings/workstation.json").is_file()
                {
                    if let Ok(settings) = session.preferences() {
                        let _ = events.send(json!({"preferences":settings}).to_string());
                    }
                }
                let count = session.scan(|n| check("Indexing", n, 0))?;
                message = format!("Indexed {count} files");
            }
            "saveMemo" => {
                ensure!(
                    session.root == request.root && paths.len() == 1,
                    "Reopen the original photo"
                );
                session.save_voice(selected()?, name, &request.target)?;
                let _ = events.send(json!({"memoSaved":request.token}).to_string());
                session.scan(|n| check("Indexing", n, 0))?;
                message = "Voice memo saved".into();
            }
            "reviewNames" | "applyNames" => {
                ensure!(session.root == request.root, "Choose the original library");
                let action = crate::Placement::parse(&request.placement, name)?;
                if request.action == "reviewNames" {
                    let review = session.review_files(paths, &request.pattern, action)?;
                    self.send(json!({"names":review,"token":request.token}));
                    return Ok(());
                }
                let started = std::time::Instant::now();
                let count = session.apply_files(
                    paths,
                    &request.pattern,
                    action,
                    &request.token,
                    |n, total| {
                        let elapsed = started.elapsed().as_secs_f64();
                        let speed = if elapsed >= 1. {
                            format!(" · {:.1}/min", 60. * n as f64 / elapsed)
                        } else {
                            String::new()
                        };
                        check(&format!("Organizing{speed}"), n, total)
                    },
                )?;
                message = format!("Organized {count} files");
            }
            "localTrash" | "restoreLocal" | "trashLocal" | "trashUploaded" => {
                ensure!(
                    session.root == request.root,
                    "Open the original library to manage its trash"
                );
                match request.action.as_str() {
                    "trashLocal" | "trashUploaded" => {
                        ensure!(
                            paths.len() == 1 && selected()? == name,
                            "Confirm one selected file"
                        );
                        if request.action == "trashUploaded" {
                            session.trash_uploaded(
                                name,
                                request.patch["digest"]
                                    .as_str()
                                    .context("No upload receipt")?,
                            )?;
                        } else {
                            session.move_to_trash(name)?;
                        }
                        message = "Moved to local trash".into();
                    }
                    "restoreLocal" => {
                        session.restore_local(name)?;
                        message = "Restored original".into();
                    }
                    _ => (),
                }
                let event = json!({"trashRoot":session.root,"localTrash":session.local_trash()?});
                let _ = events.send(event.to_string());
                if request.action == "localTrash" {
                    return Ok(());
                }
                session.scan(|n| check("Indexing", n, 0))?;
            }
            "watch" => {
                if session
                    .watch_folder(&filter.folder, |n| check("Indexing", n, 0))?
                    .is_none()
                {
                    return Ok(());
                }
                message = "Watched folder updated".into();
            }
            "cover" => session.select_cover(selected()?)?,
            "list" => (),
            "favorite" => session.favorite(name)?,
            "previews" | "stopPreviews" => {
                return self.previews.prepare(request.action == "previews")
            }
            "changeCache" => {
                self.previews.prepare(false)?;
                session.change_cache(&request.target)?;
                let _ = events
                    .send(json!({"cacheBase":request.target,"cacheRoot":session.root}).to_string());
                message = "Preview location updated".into();
            }
            "clear" | "cacheSizes" => {
                if request.action == "clear" {
                    self.previews.prepare(false)?;
                    session.clear_level(name, request.id.try_into()?)?;
                }
                let sizes = session.cache_sizes()?;
                let _ = events.send(
                    json!({"cacheRoot":session.root,"cacheSizes":sizes,
                    "cacheBytes":sizes[0]+sizes[1]})
                    .to_string(),
                );
                return Ok(());
            }
            "limit" => session.cache_limit(request.id.try_into()?)?,
            "album" | "smart" => session.album(
                name,
                paths,
                (request.action == "smart").then(|| filter.clone()),
            )?,
            "gray" => {
                ensure!(paths.len() == 1, "Select one photo to sample");
                let path = selected()?;
                let (_, mut doc) = session.asset(path)?;
                let mut adjust = json!({});
                for key in ["lens", "assignIcc"] {
                    if let Some(v) = doc["adjust"].get(key) {
                        adjust[key] = v.clone();
                    }
                }
                doc["adjust"] = adjust;
                let frame = imaging::render(
                    &session.root,
                    &relative(&session.root, path)?,
                    &doc,
                    &Output {
                        size: "long".into(),
                        length: 2048,
                        ..Default::default()
                    },
                )?;
                let point = |k: &str| request.patch[k].as_f64().context("Choose a neutral area");
                let patch = frame.sample_white(point("x")?, point("y")?)?;
                session.edit_immediate(paths, &patch)?;
                message = "White balance sampled".into();
            }
            "appendLut" => {
                ensure!(
                    name.to_lowercase().ends_with(".cube") && !paths.is_empty(),
                    "Select photos and a LUT"
                );
                let data = bounded(&relative(&session.root, name)?, 24 << 20)?;
                nx_render::Cube::parse(std::str::from_utf8(&data)?).map_err(anyhow::Error::msg)?;
                let mut seen = std::collections::HashSet::new();
                for path in paths {
                    let (side, doc) = session.asset(path)?;
                    if !seen.insert(side) {
                        continue;
                    }
                    let mut layers = doc["adjust"]["luts"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    ensure!(layers.len() < 16, "Too many LUT layers");
                    layers.push(json!({"path":name,"mode":"rgb","bypass":false}));
                    session.edit_immediate(
                        std::slice::from_ref(path),
                        &json!({"adjust":{"luts":layers}}),
                    )?;
                }
                message = "LUT added to edits".to_owned();
            }
            "auto" | "rank" => {
                ensure!(!paths.is_empty(), "Select photos first");
                let rank = request.action == "rank";
                let mut scores = vec![];
                let mut seen = std::collections::HashSet::new();
                let mut photos = if rank { paths.clone() } else { targets()? };
                // Prefer the JPEG member on Android where the desktop RAW helper is absent.
                if !rank {
                    photos.sort_by_key(|p| {
                        crate::catalog::format(std::path::Path::new(p)) == Some("RAW")
                    });
                }
                for (i, path) in photos.iter().enumerate() {
                    ensure!(check("Analyzing photos", i, photos.len()), "Cancelled");
                    let (side, mut doc) = session.asset(path)?;
                    if !rank && !seen.insert(side) {
                        continue;
                    }
                    doc.as_object_mut().unwrap().remove("adjust");
                    doc.as_object_mut().unwrap().remove("styleId");
                    let frame = imaging::render(
                        &session.root,
                        &relative(&session.root, path)?,
                        &doc,
                        &Output {
                            size: "long".into(),
                            length: 1024,
                            space: "sRGB".into(),
                            ..Default::default()
                        },
                    )?;
                    if rank {
                        scores.push((path, frame.sharpness()));
                    } else {
                        session.edit_immediate(std::slice::from_ref(path), &frame.automatic())?;
                    }
                }
                if rank {
                    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
                    self.send(json!({"scores":scores}));
                    return Ok(());
                }
                message = format!("Adjusted {} photos", seen.len());
            }
            "saveMode" => session.save_mode(
                request.patch["batch"]
                    .as_bool()
                    .context("Choose a save mode")?,
            )?,
            "flushEdits" => {
                session.flush_edits()?;
                message = "Sidecars saved".into();
            }
            "reviewDraft" | "applyDraft" | "discardDraft" => {
                let event = edit_inbox::recover_reporting(session, &request, |done, total| {
                    check("Recovering", done, total)
                })?;
                let form = event.get("importForm").is_some();
                let _ = events.send(event.to_string());
                if form || request.action != "applyDraft" {
                    return Ok(());
                }
                message = "Recovered library task".into();
            }
            "acknowledgeRecovery" => session.acknowledge_recovery(name)?,
            "savePortable" | "restorePortable" | "portableVersions" => {
                ensure!(
                    request.root == session.root && paths.len() == 1,
                    "Reopen the original photo"
                );
                let versions = session.portable_versions(
                    selected()?,
                    &request.action,
                    name,
                    &request.token,
                    request.id.try_into()?,
                    || !cancel.load(Ordering::Acquire),
                )?;
                let _ = events.send(json!({"portableVersions":versions}).to_string());
                match request.action.as_str() {
                    "restorePortable" => message = "Portable version restored".into(),
                    "savePortable" => message = "Portable version saved".into(),
                    _ => return Ok(()),
                }
            }
            "edit" | "reset" | "paste" | "undo" | "redo" | "saveVersion" | "restoreVersion" => {
                let n = session.edit_reporting(
                    &targets()?,
                    &request.patch,
                    &request.action,
                    |done, total| {
                        activity.progress(task, done, total);
                        !cancel.load(Ordering::Acquire)
                    },
                )?;
                if request.action == "saveVersion" {
                    message = format!("Saved {n} local versions");
                } else if request.action == "edit" && session.deferred()? {
                    self.due =
                        Some(std::time::Instant::now() + std::time::Duration::from_millis(900));
                    message = format!("Staged {n} sidecars");
                } else {
                    message = format!("Saved {n} sidecars");
                }
            }
            "examineProfile" => {
                let report = crate::calibration::examine(&request.target, |done, total| {
                    check("Verifying calibration set", done, total)
                })?;
                let _ = events.send(
                    json!({"profileReport":report,"token":request.token,
                    "source":request.target,"root":session.root})
                    .to_string(),
                );
                return Ok(());
            }
            "importProfile" => {
                let id = crate::picture::import(&session.root, &request.target, &request.token)?;
                let _ = events.send(json!({"importedProfile":id}).to_string());
                message = format!("Profile ready · {id}");
            }
            "exportProfile" => {
                let doc = session.asset(selected()?)?.1;
                let id = doc["styleId"]
                    .as_str()
                    .context("Select an active picture style")?;
                crate::picture::export(&session.root, id, &request.target)?;
                message = format!("Exported profile · {id}");
            }
            "setProfile" => {
                let set = targets()?;
                if request.patch["camera"] == true {
                    let model = crate::picture::camera(&session.root, name)?;
                    for path in &set {
                        let meta = crate::catalog::metadata(&relative(&session.root, path)?)?;
                        let actual = meta["camera"]
                            .as_str()
                            .context("No camera model in EXIF. Use custom profile mode.")?;
                        ensure!(
                            actual.trim_matches('"').trim().eq_ignore_ascii_case(&model),
                            "This profile requires {model}"
                        );
                    }
                    message = format!("Camera profile · {model} · {name}");
                } else {
                    crate::picture::load(&session.root, name)?;
                    message = format!("Profile · {name}");
                }
                session.edit_immediate(&set, &json!({"styleId":name}))?;
            }
            "presetList" | "savePreset" | "reviewPreset" | "applyPreset" | "replacePreset" => {
                ensure!(request.root == session.root, "Choose the original library");
                let action = request.action.as_str();
                if action == "savePreset" {
                    ensure!(paths.len() == 1, "Select one photo");
                    session.save_preset(selected()?, name, None)?;
                    message = "Adjustment set saved".into();
                } else if action != "presetList" {
                    let preset = crate::presets::Preset::read(&session.root, name)?;
                    let set = targets()?;
                    let mut review =
                        preset.review(session, &set, || !cancel.load(Ordering::Acquire))?;
                    if action == "reviewPreset" {
                        review["root"] = json!(session.root);
                        review["file"] = json!(name);
                        review["paths"] = json!(paths);
                        review["scope"] = json!(request.scope);
                        let _ = events.send(json!({"presetReview":review}).to_string());
                        return Ok(());
                    }
                    ensure!(
                        review["token"] == request.token,
                        "The selection or adjustment set changed. Review it again."
                    );
                    if action == "replacePreset" {
                        ensure!(paths.len() == 1 && set == *paths, "Select one photo");
                        session.save_preset(selected()?, name, Some(&preset))?;
                        message = "Adjustment set saved".into();
                    } else {
                        if let Some(problem) = review["problem"].as_str() {
                            anyhow::bail!("{problem}")
                        }
                        session.edit_reporting(&set, &preset.patch, "preset", |done, total| {
                            activity.progress(task, done, total);
                            !cancel.load(Ordering::Acquire)
                        })?;
                        message = "Adjustment set applied".into();
                    }
                    let _ = events.send(json!({"presetReview":null}).to_string());
                }
                if action != "applyPreset" {
                    let page = crate::presets::list(
                        &session.root,
                        &request.pattern,
                        request.id.try_into()?,
                    )?;
                    let _ = events.send(json!({"presetList":page}).to_string());
                    if action == "presetList" {
                        return Ok(());
                    }
                }
            }
            "phoneSettings" | "reviewPhoneSettings" | "exportPhoneSettings" => {
                let data: crate::preferences::PhoneSettings = serde_json::from_value(request.patch)
                    .context("Unsupported companion settings file")?;
                data.validate()?;
                if request.action == "phoneSettings" {
                    let mut prefs = session.preferences()?;
                    prefs.language.clone_from(&data.language);
                    prefs.companion = Some(data);
                    session.save_preferences(&prefs, None)?;
                    self.send(json!({"preferences":prefs,"message":"Settings saved"}));
                } else if request.action == "exportPhoneSettings" {
                    self.send(json!({"phoneExport":serde_json::to_string_pretty(&data)?}));
                } else {
                    self.send(json!({"phoneReview":data}));
                }
                return Ok(());
            }
            "language" => {
                let mut prefs = session.preferences()?;
                prefs.language.clone_from(name);
                session.save_preferences(&prefs, None)?;
                self.send(json!({"preferences":prefs,"message":"Settings saved"}));
                return Ok(());
            }
            "preferences" | "settingsExport" | "settingsImport" => {
                if request.action == "settingsImport" {
                    ensure!(request.target.is_absolute(), "Choose a settings file");
                    let prefs = crate::preferences::Preferences::from_path(&request.target)?;
                    self.send(json!({"preferences":prefs,"message":"Imported for review. Save to apply on other devices."}));
                } else {
                    let mut prefs: crate::preferences::Preferences =
                        serde_json::from_value(request.patch)?;
                    // Desktop forms do not edit phone-specific fields.
                    if prefs.companion.is_none() {
                        prefs.companion = session.preferences()?.companion;
                    }
                    if let Some(phone) = &mut prefs.companion {
                        phone.language.clone_from(&prefs.language);
                    }
                    session.save_preferences(
                        &prefs,
                        (request.action == "settingsExport").then_some(request.target.as_path()),
                    )?;
                    if request.action == "preferences" {
                        let page = session.page(filter)?;
                        return self.previews.show(session, page, "Settings saved");
                    }
                    self.send(json!({"message":"Settings saved"}));
                }
                return Ok(());
            }
            "saveMetadata" => {
                session.save_metadata(name, &request.patch)?;
                self.send(json!({"message":"Metadata template saved"}));
                return Ok(());
            }
            "previewMetadata" => {
                let metadata = session.metadata_template(name)?;
                self.send(json!({"metadata":metadata}));
                return Ok(());
            }
            "locations" => {
                let map =
                    session.locations(filter, name.parse().ok(), request.id.max(0) as usize)?;
                self.send(json!({"locations":map,"token":request.token}));
                return Ok(());
            }
            "table" => {
                let n = session.export_table_reporting(
                    paths,
                    &request.target,
                    name,
                    |done, total| {
                        activity.progress(task, done, total);
                        !cancel.load(Ordering::Acquire)
                    },
                )?;
                activity.progress(task, n, n);
                self.send(json!({"message":format!("Exported {n} rows")}));
                return Ok(());
            }
            "sheet" | "print" => {
                let target = (request.action == "print").then_some(request.target.as_path());
                let result = request.sheet.compose(session, paths, target, |i, n| {
                    check("Preparing pages", i, n)
                })?;
                self.send(json!({"sheet":result}));
                return Ok(());
            }
            "inspectPlugin" => {
                self.plugin = None;
                let review = crate::plugin::Review::render(
                    session,
                    paths,
                    &request.tool.program,
                    &request.tool.copy,
                )?;
                ensure!(!cancel.load(Ordering::Acquire), "Cancelled");
                let event =
                    json!({"plugin":review.summary,"library":session.root,"token":request.token});
                self.plugin = Some(review);
                self.send(event);
                return Ok(());
            }
            "releasePlugin" => {
                self.plugin = None;
                return Ok(());
            }
            "runPlugin" => {
                let review = self.plugin.take().context("Review the plug-in again")?;
                ensure!(
                    session.root == request.root
                        && paths.len() == 1
                        && review.summary["source"] == paths[0],
                    "Review the plug-in again"
                );
                let report =
                    review.run(session, &request.token, || !cancel.load(Ordering::Acquire))?;
                self.send(json!({"pluginReport":report}));
                return Ok(());
            }
            "findTools" => {
                self.reviewed_tool = Value::Null;
                let programs = crate::external::installed(&session.root, name)?;
                let event = json!({"programs":programs,"role":name,"library":session.root});
                self.send(event);
                return Ok(());
            }
            "inspectTool" => {
                self.reviewed_tool = Value::Null;
                let preview = request.tool.inspect(session, paths)?;
                self.reviewed_tool = preview.clone();
                self.send(json!({"tool":preview}));
                return Ok(());
            }
            "launchTool" => {
                request
                    .tool
                    .launch(session, paths, &self.reviewed_tool.take())?;
                self.send(json!({"message":"Program launched"}));
                return Ok(());
            }
            "combine" => {
                ensure!(session.root == request.root, "Choose the original library");
                let mut last = None;
                let rejected = session.combine(
                    paths,
                    name,
                    request.patch["doubled"] == true,
                    request.patch["ordered"] == true,
                    |i, n| {
                        if last == Some(i) {
                            return !cancel.load(Ordering::Acquire);
                        }
                        last = Some(i);
                        check("Aligning exposures", i, n)
                    },
                )?;
                message = format!("Saved {name} · {rejected} motion samples excluded");
                session.scan(|n| check("Indexing", n, 0))?;
            }
            "detectEyes" => {
                ensure!(paths.len() == 1, "Choose one portrait");
                let eyes = session.detect_eyes(selected()?)?;
                self.send(json!({"eyes":eyes,"token":request.token}));
                return Ok(());
            }
            "soundtrack" => {
                let result = crate::soundtrack::track(session, name, &request.pattern);
                self.send(json!({"soundtrack":result.unwrap_or_default(),"token":request.token}));
                return Ok(());
            }
            "play" => {
                let url = crate::presentation::playable(session, selected()?)?;
                self.timeline = None;
                self.send(json!({"video":url,"source":selected()?,"token":request.token}));
                return Ok(());
            }
            "frameIndex" | "frameStep" => {
                let source = selected()?;
                if request.action == "frameIndex" {
                    self.timeline = None;
                    self.timeline = Some(crate::frame_times::FrameTimes::build(
                        session,
                        source,
                        &request.video.program,
                        || !cancel.load(Ordering::Acquire),
                    )?);
                }
                let times = self.timeline.as_ref().context("Index video frames first")?;
                let (index, time) =
                    times.position(session, source, request.video.start, request.id)?;
                self.send(json!({"videoPosition":{"index":index,"time":time,"count":times.count()},"token":request.token}));
                return Ok(());
            }
            "clip" => {
                let mut video = request.video;
                if video.frame && request.scope == "indexed" {
                    let times = self.timeline.as_ref().context("Index video frames first")?;
                    let (_, pts) = times.position(session, selected()?, video.start, 0)?;
                    // FFprobe prints six decimals. Seek just before the sample
                    // to avoid dropping it if its timestamp rounded upward.
                    video.start = (pts - 0.000001).max(0.);
                }
                video.run(session, selected()?, &request.target, || {
                    !cancel.load(Ordering::Acquire)
                })?;
                message = "Video export saved".into();
            }
            "creditPreview" => {
                let name = selected()?;
                let (_, doc) = session.asset(name)?;
                let output = Output {
                    space: "sRGB".into(),
                    keep_icc: false,
                    size: "long".into(),
                    length: 1024,
                    credit: request.output.credit,
                    ..Default::default()
                };
                let frame = imaging::render(
                    &session.root,
                    &relative(&session.root, name)?,
                    &doc,
                    &output,
                )?;
                use base64::{engine::general_purpose::STANDARD, Engine};
                let src = format!(
                    "data:image/jpeg;base64,{}",
                    STANDARD.encode(frame.encode(&output)?)
                );
                self.send(json!({"creditPreview":src,"token":request.token}));
                return Ok(());
            }
            "estimate" => {
                ensure!(!paths.is_empty(), "Select files to estimate");
                let mut sum = 0;
                let mut first = 0;
                for (i, path) in paths.iter().enumerate() {
                    ensure!(check("Estimating", i, paths.len()), "Cancelled");
                    let (_, doc) = session.asset(path)?;
                    let rendered = imaging::render(
                        &session.root,
                        &relative(&session.root, path)?,
                        &doc,
                        &request.output,
                    )?;
                    let len = rendered.encode(&request.output)?.len();
                    if i == 0 {
                        first = len;
                    }
                    sum += len;
                }
                message = format!("First image {first} bytes · Total {sum} bytes");
            }
            "cancelExports" => {
                self.exports.cancel(&session.root);
                return Ok(());
            }
            "recipes" | "saveRecipe" => {
                if request.action == "saveRecipe" {
                    ensure!(
                        paths.len() == 1,
                        "Select one photo as the adjustment source"
                    );
                    session.save_recipe(name, selected()?, request.pattern, request.output)?;
                    message = "Saved export recipe".into();
                }
                let list = session.recipes()?;
                self.send(json!({"recipes":list,"message":message}));
                return Ok(());
            }
            "reviewRecipe" => {
                let matching = (request.scope == "Matching").then_some(filter);
                let batch = session.review_recipe(name, &request.target, paths, matching)?;
                self.send(json!({"recipe":batch.summary}));
                return Ok(());
            }
            "retry" | "skip" | "export" | "resumeExport" | "runRecipe" => {
                let ids = match request.action.as_str() {
                    "export" => {
                        ensure!(!paths.is_empty(), "Select files to export");
                        session.create_jobs(paths, &request.target, name, &request.output)?
                    }
                    "runRecipe" => {
                        let matching = (request.scope == "Matching").then_some(filter);
                        let batch =
                            session.review_recipe(name, &request.target, paths, matching)?;
                        session.queue_recipe(batch, &request.target, &request.token)?
                    }
                    "resumeExport" => vec![request.id],
                    "retry" => {
                        session.change_job(request.id, true)?;
                        vec![request.id]
                    }
                    _ => {
                        session.change_job(request.id, false)?;
                        vec![]
                    }
                };
                let n = ids.len();
                let message = if n > 0 {
                    format!("{n} exports queued")
                } else {
                    "Export skipped".to_string()
                };
                let queued = json!({"jobs":session.jobs()?,"message":message});
                let _ = events.send(queued.to_string());
                if n > 0 {
                    self.exports.submit(session, ids)?
                }
                return Ok(());
            }
            "failures" => {
                let path = session.root.join(".znsh/failures.json");
                let jobs = session.jobs()?;
                let failures: Vec<_> = jobs
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|j| j["state"] == "failed")
                    .collect();
                install(&path, &serde_json::to_vec_pretty(&failures)?)?;
                message = "Saved .znsh/failures.json".into();
            }
            "volumes" => {
                let sources = crate::volumes::mounted(&session.root);
                self.send(json!({"volumes":sources}));
                return Ok(());
            }
            "saveReport" => {
                let path = &request.target;
                ensure!(
                    path.is_absolute()
                        && path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("json")),
                    "Choose a new absolute .json path"
                );
                let report = bounded(&session.root.join(".znsh/import-report.json"), 32 << 20)?;
                let mut copy = tempfile::NamedTempFile::new_in(
                    path.parent().context("Missing report folder")?,
                )?;
                std::io::Write::write_all(&mut copy, &report)?;
                copy.as_file().sync_all()?;
                copy.persist_noclobber(path)?;
                self.send(json!({"message":"Saved import report"}));
                return Ok(());
            }
            "inspectSource" => {
                let stats = request.import.summary()?;
                message = format!("{} files · {} bytes", stats["files"], stats["bytes"]);
            }
            "import" => {
                if matches!(request.scope.as_str(), "picker" | "shared") {
                    ensure!(
                        session.root == request.root,
                        "Reopen the selected import destination"
                    );
                }
                let card = (request.scope == "Unmount card")
                    .then(|| crate::volumes::Card::for_import(session, &request.import))
                    .transpose()?;
                let progress = |i, n| check("Importing", i, n);
                let report = if request.scope == "shared" {
                    session.import_shared(paths, progress)?
                } else {
                    session.import(&request.import, progress)?
                };
                message = format!(
                    "Imported {} of {} · {} failed · .znsh/import-report.json",
                    report["imported"], report["total"], report["failed"]
                );
                if let Some(card) = card {
                    match card.finish(&report) {
                        Ok(()) => {
                            message.push_str(" · Card unmounted");
                            let _ = events.send(
                                json!({"volumes":crate::volumes::mounted(&session.root)})
                                    .to_string(),
                            );
                        }
                        Err(e) => message.push_str(&format!(" · {e}")),
                    }
                }
                let files = report["files"].as_array().unwrap();
                let added = files
                    .iter()
                    .filter_map(|f| f["path"].as_str())
                    .collect::<Vec<_>>();
                let errors = files
                    .iter()
                    .filter_map(|f| f["error"].as_str())
                    .take(5)
                    .collect::<Vec<_>>();
                let _=events.send(json!({"ingest":{"paths":added,"errors":errors,"cancelled":report["cancelled"],"post":request.scope,"token":request.token}}).to_string());
            }
            "view" => {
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
                        )?;
                        images.push(json!({"name":name,"frame":image,"before":before}));
                    }
                }
                self.send(json!({"viewer":images,"token":request.token}));
                return Ok(());
            }
            _ => anyhow::bail!("Unknown command"),
        }
        let session = self.session.as_ref().unwrap();
        let mut page = session.page(filter)?;
        if request.action == "open" && !filter.addressed.is_empty() {
            page["addressed"] = json!(filter.addressed);
        }
        self.previews.show(session, page, &message)
    }
}

/// Bounded queues provide backpressure when a large catalog is open in a hidden tab.
pub struct Studio {
    activity: Activity,
    inbox: edit_inbox::Writer,
    requests: mpsc::SyncSender<Request>,
    events: mpsc::Receiver<String>,
    cancel: Arc<AtomicBool>,
}
impl Studio {
    pub fn start() -> Self {
        let (requests, rx) = mpsc::sync_channel::<Request>(32);
        let (tx, events) = mpsc::sync_channel(16);
        let cancel = Arc::new(AtomicBool::new(false));
        let previews = crate::previews::Previews::start(tx.clone());
        let exports = crate::background::Exports::start(tx.clone());
        let activity = Activity::default();
        let inbox = edit_inbox::Writer::start(tx.clone());
        let mut worker = Worker {
            inbox: inbox.clone(),
            timeline: None,
            activity: activity.clone(),
            exports,
            session: None,
            due: None,
            reviewed_tool: Value::Null,
            plugin: None,
            events: tx,
            cancel: cancel.clone(),
            previews,
        };
        std::thread::spawn(move || loop {
            let request = if let Some(deadline) = worker.due {
                match rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                {
                    Ok(request) => request,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        match worker.flush() {
                            Ok(()) => worker.send(json!({"message":"Sidecars saved"})),
                            Err(e) => worker.send(json!({"error":e.to_string()})),
                        }
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        let _ = worker.flush();
                        break;
                    }
                }
            } else if let Ok(request) = rx.recv() {
                request
            } else {
                break;
            };
            let task = request.task;
            if !worker.activity.start(task) {
                worker.send(json!({"idle":true}));
                continue;
            }
            worker.cancel.store(false, Ordering::Release);
            let op = Operation::start(Area::Library, &request.action);
            let staged = request.ticket.is_some();
            let result = worker.execute(request);
            if staged {
                worker.inbox.retire(task);
            }
            op.finish(result.is_ok());
            worker
                .activity
                .finish(task, result.is_ok(), worker.cancel.load(Ordering::Acquire));
            if let Err(error) = result {
                worker.send(json!({"error":error.to_string()}));
            }
            worker.send(json!({"idle":true}));
        });
        Self {
            inbox,
            activity,
            requests,
            events,
            cancel,
        }
    }
    pub fn command(&self, text: &str) -> String {
        if let Some(id) = text
            .strip_prefix("removeQueued:")
            .and_then(|n| n.parse::<u64>().ok())
        {
            return if self.activity.remove(id) {
                self.inbox.retire(id);
                String::new()
            } else {
                "This task has already started".into()
            };
        }
        match text {
            "libraryTasks" => return self.activity.snapshot(),
            "clearLibraryTasks" => {
                self.activity.clear();
                return String::new();
            }
            "launch" => {
                let mut args = std::env::args_os().skip(1);
                if args.next().as_deref() != Some(std::ffi::OsStr::new("--znsh-open")) {
                    return String::new();
                }
                let Some(paths) = args
                    .take(49)
                    .map(|p| p.into_string().ok())
                    .collect::<Option<Vec<_>>>()
                else {
                    return String::new();
                };
                return json!(paths).to_string();
            }
            "poll" => return self.events.try_recv().unwrap_or_default(),
            "cancel" => {
                self.cancel.store(true, Ordering::Release);
                return String::new();
            }
            _ => (),
        }
        let Ok(mut request) = serde_json::from_str::<Request>(text) else {
            return "Invalid command or numeric value".into();
        };
        let task = self.activity.add(
            &request.action,
            &request.placement,
            &request.patch,
            request.paths.len(),
        );
        request.task = task;
        let stage = self.inbox.prepare(&mut request);
        if self.requests.try_send(request).is_err() {
            self.activity.remove(task);
            return "Task queue is busy".into();
        }
        if let Some(stage) = stage {
            stage();
        }
        String::new()
    }
}

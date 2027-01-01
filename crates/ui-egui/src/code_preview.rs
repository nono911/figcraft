//! Interactive document previews use an isolated child process, never a browser in the editor.
//! Files store an opaque source id. A file alone cannot nominate a path for executing scripts.
mod covers;
mod duplicate;
mod handoff;
pub(crate) mod integration;
mod workspace;
pub(crate) use handoff::{handoff_files, set_handoff};
mod designer;
pub(crate) mod overview;
pub(crate) mod react;
pub(crate) mod sharp;
pub(crate) mod studio;
mod surface;
mod toolbar;
mod worker;

use crate::{FigApp, i18n::tr};
use egui::{Context, TextureHandle};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use worker::Worker;

#[derive(Default)]
pub(crate) struct State {
    integration: integration::State,
    checked_document: Option<(u64, Option<String>)>,
    sources: Sources,
    overviews: HashMap<u64, overview::Overview>,
    active: Option<Active>,
    editor: Option<studio::Session>,
    // One project worker can keep undo history when focus returns to the native frames.
    parked: Option<(u64, PathBuf, Worker, bool)>,
    trust_repository: Option<PathBuf>,
    sequence: u64,
    covers: Option<covers::Job>,
    cover_status: Value,
}

// The same source ID can occur in independent team copies. Only a
// document's own link may authorize its previews and edits.
#[derive(Default)]
struct Sources {
    designs: Option<PathBuf>,
    roots: HashMap<(u64, String), PathBuf>,
}

impl Sources {
    fn managed<'a>(&self, ds: &'a figcraft_engine::DocState) -> Option<&'a Path> {
        let path = Path::new(ds.path.as_deref()?);
        let folder = path.parent()?;
        (path.file_name()? == "Project.figcraft" && folder.parent()? == self.designs.as_deref()?).then_some(folder)
    }

    fn accepts(&self, ds: &figcraft_engine::DocState, root: &Path) -> bool {
        self.managed(ds).is_none_or(|folder| folder == root && !folder.is_symlink() && !folder.join("Project.figcraft").is_symlink())
    }

    fn get(&self, ds: &figcraft_engine::DocState, source: &str) -> Option<&PathBuf> {
        self.roots.get(&(ds.uid, source.to_owned())).filter(|root| self.accepts(ds, root))
    }
}

impl FigApp {
    fn preview_root(&self, source: &str) -> Option<&PathBuf> {
        self.ui.code_preview.sources.get(self.session.ds().ok()?, source)
    }
}

impl State {
    pub(crate) fn editing_team_source(&self) -> bool {
        self.editor.is_some() || self.integration.editing_draft()
    }
    pub fn leave(&mut self) {
        self.active = None;
        self.covers = None;
        self.cover_status = Value::Null;
    }
}

struct Active {
    owner: Option<u64>,
    binding: String,
    file: String,
    origin: String,
    full_size: [u32; 2],
    full: bool,
    can_back: bool,
    batching: bool,
    source: String,
    viewport: [u32; 2],
    worker: Option<Worker>,
    pending: usize,
    refreshing: bool,
    refresh_until: Option<Instant>,
    wheel: Option<(egui::Vec2, egui::Vec2)>,
    waiting: Instant,
    texture: Option<TextureHandle>,
    error: Option<String>,
    result: Value,
    focus: bool,
    location: Option<String>,
    composing: String,
    last_pointer: Option<egui::Pos2>,
    surface: Option<egui::Rect>,
}

pub fn import_dialog(app: &mut FigApp) {
    app.pick_file(tr("Import code preview"), &["zip"], false, |app, picked| {
        let Some(path) = picked["path"].as_str().map(Path::new) else {
            app.show_error(tr("Choose a local ZIP file.").to_owned());
            return;
        };
        let Some(stem) = path.file_stem() else { return };
        let base = match workspace::base(app) {
            Ok(dir) => dir,
            Err(e) => {
                app.show_error(e);
                return;
            }
        };
        let mut dir = base.join(stem);
        let mut name = stem.to_owned();
        name.push("-preview");
        dir.set_file_name(&name);
        for index in 2..=1000 {
            if !dir.exists() {
                break;
            }
            let mut numbered = name.clone();
            numbered.push(format!("-{index}"));
            dir.set_file_name(numbered);
        }
        if let Some(result) = app.run_user("file.importCodePreview", json!({"path":path,"directory":dir})) {
            register(app, &result);
            let count = result["frames"].as_array().map_or(0, Vec::len);
            app.toast(format!("{} {count}. {}", tr("Imported code frames:"), tr("Select a frame and press Present to run it.")));
        }
    });
}

pub fn register(app: &mut FigApp, result: &Value) {
    if let (Some(id), Some(folder)) = (result["sourceId"].as_str(), result["directory"].as_str()) {
        link(app, id.to_string(), PathBuf::from(folder));
        app.ui.home = false;
    }
}

// A recent file can resume only inside the app-owned design folder. Never
// resolve a local path from untrusted document data or auto-open a live repo.
fn resume_design(app: &mut FigApp) {
    let Ok(ds) = app.session.ds() else { return };
    let state = &mut app.ui.code_preview;
    if app.ui.home || state.checked_document.as_ref().is_some_and(|(uid, path)| *uid == ds.uid && path == &ds.path) {
        return;
    }
    state.checked_document = Some((ds.uid, ds.path.clone()));
    state.sources.roots.retain(|(uid, _), _| app.session.docs.iter().any(|d| d.uid == *uid));
    let Some(folder) = state.sources.managed(ds) else { return };
    if !state.sources.accepts(ds, folder) || !studio::react_project(folder) {
        return;
    }
    let Ok(bytes) = figcraft_engine::file_access::read_capped(folder.join(".figcraft-code-preview-id"), 64) else { return };
    let Ok(source) = String::from_utf8(bytes) else { return };
    if state.sources.get(ds, &source).is_some() && state.overviews.contains_key(&ds.uid) {
        return;
    }
    if !verified(folder, &source)
        || !ds.doc.nodes().any(|n| n.plugin_data.get("figcraft.codePreview").is_some_and(|b| Active::new(b).source == source))
    {
        return;
    }
    let folder = folder.to_path_buf();
    link(app, source, folder);
}

fn link(app: &mut FigApp, source: String, folder: PathBuf) {
    let folder = match workspace::design(app, &folder, &source) {
        Ok(copy) => copy,
        Err(e) => {
            app.show_error(e);
            return;
        }
    };
    let Ok(ds) = app.session.ds() else { return };
    let state = &mut app.ui.code_preview;
    let key = (ds.uid, source.clone());
    if !state.sources.accepts(ds, &folder) || state.sources.get(ds, &source).is_some_and(|old| old != &folder && old.is_dir()) {
        app.show_error(tr("Choose the original source folder for this document.").to_owned());
        return;
    }
    if state.sources.roots.get(&key) != Some(&folder) {
        state.leave();
        state.parked = None;
    }
    if studio::react_project(&folder) {
        state.overviews.insert(ds.uid, overview::Overview::new(source, folder.clone()));
    }
    state.sources.roots.insert(key, folder);
}

fn verified(folder: &Path, source: &str) -> bool {
    let marker = folder.join(".figcraft-code-preview-id");
    !folder.is_symlink()
        && !marker.is_symlink()
        && source.len() == 32
        && source.bytes().all(|b| b.is_ascii_hexdigit())
        && figcraft_engine::file_access::read_capped(marker, 64).is_ok_and(|bytes| bytes == source.as_bytes())
}

fn device([width, height]: [u32; 2]) -> [u32; 2] {
    [width, height.min(if width <= 600 { 844 } else { 900 })]
}

fn dimensions(data: &Value, fallback: [u32; 2]) -> [u32; 2] {
    let dim = |name: &str, default| data[name].as_f64().filter(|v| (1.0..=8192.0).contains(v)).map_or(default, |v| v.round() as u32);
    [dim("width", fallback[0]), dim("height", fallback[1])]
}

impl Active {
    fn new(binding: &str) -> Self {
        let data: Value = serde_json::from_str(binding).unwrap_or_default();
        let file = data["file"].as_str().unwrap_or_default().to_string();
        // Documents saved by the two-board pilot did not store their natural size.
        let fallback = if file == "V2Home.dc.html" { [390, 1552] } else { [1280, 1395] };
        let full_size = dimensions(&data, fallback);
        let viewport = device(full_size);
        Self {
            owner: None,
            binding: binding.to_string(),
            origin: file.clone(),
            file,
            full_size,
            full: false,
            can_back: false,
            batching: false,
            source: data["sourceId"].as_str().unwrap_or_default().to_string(),
            viewport,
            worker: None,
            pending: 0,
            refreshing: false,
            refresh_until: None,
            wheel: None,
            waiting: Instant::now(),
            texture: None,
            error: None,
            result: Value::Null,
            focus: false,
            location: None,
            composing: String::new(),
            last_pointer: None,
            surface: None,
        }
    }

    fn launch(&mut self, ctx: &Context, folder: &Path) -> Result<(), String> {
        if !verified(folder, &self.source) {
            return Err(tr("Source folder missing or mismatched. Reconnect the original preview folder.").to_owned());
        }
        if !self.file.ends_with(".html") || self.file.contains(['/', '\\', '\0']) || self.file.starts_with('.') {
            return Err(tr("Unsupported preview board.").to_owned());
        }
        if self.worker.is_none() {
            self.worker = Some(Worker::start(ctx)?);
        }
        self.pending = 0;
        self.refreshing = false;
        self.refresh_until = Some(Instant::now() + Duration::from_secs(5));
        self.error = None;
        self.send(json!({"op":"open","root":folder,"file":self.file,"full":self.full,"width":self.viewport[0],"height":self.viewport[1]}))
    }

    fn send(&mut self, req: Value) -> Result<(), String> {
        let worker = self.worker.as_ref().ok_or("Reconnect the preview source.")?;
        if req["op"] == "reset" {
            self.full = req["full"].as_bool().unwrap_or_else(|| dimensions(&req, self.viewport) == self.full_size);
        }
        let batching = req["op"] == "batch";
        worker.requests.try_send(req).map_err(|e| e.to_string())?;
        if self.pending == 0 {
            self.waiting = Instant::now();
        }
        self.batching |= batching;
        self.pending += 1;
        Ok(())
    }

    // The source can animate or dismiss a toast without another user event. Limit
    // the extra work to a short period, and never queue redraws behind user input.
    fn refresh(&mut self, ctx: &Context) {
        if self.pending != 0 || self.error.is_some() || self.texture.is_none() {
            return;
        }
        let Some(end) = self.refresh_until else { return };
        let interval = Duration::from_millis(150);
        if let Some(delay) = interval.checked_sub(self.waiting.elapsed()) {
            ctx.request_repaint_after(delay);
            return;
        }
        if Instant::now() >= end {
            self.refresh_until = None;
        }
        match self.send(json!({"op":"frame"})) {
            Ok(()) => self.refreshing = true,
            Err(why) => self.error = Some(why),
        }
    }

    fn poll(&mut self, ctx: &Context, sequence: &mut u64) {
        while self.pending != 0 {
            let Some(worker) = &self.worker else { break };
            let reply = match worker.frames.try_recv() {
                Ok(v) => v,
                Err(std::sync::mpsc::TryRecvError::Empty) if self.waiting.elapsed() < Duration::from_secs(if self.batching { 240 } else { 25 }) => {
                    ctx.request_repaint_after(Duration::from_millis(80));
                    break;
                }
                Err(_) => Err(tr("The renderer stopped responding. Retry the preview.").to_owned()),
            };
            self.waiting = Instant::now();
            self.pending -= 1;
            if self.pending == 0 {
                self.batching = false;
            }
            let refresh = std::mem::take(&mut self.refreshing);
            if !refresh {
                *sequence = sequence.wrapping_add(1);
            }
            let frame = match reply {
                Ok(frame) => frame,
                Err(why) => {
                    self.error = Some(why);
                    self.worker = None;
                    self.pending = 0;
                    self.result = Value::Null;
                    break;
                }
            };
            if let Some(file) = frame.data["file"].as_str() {
                if self.file != file {
                    self.file = file.to_owned();
                    self.wheel = None;
                    self.composing.clear();
                }
                self.can_back = frame.data["can_back"] == true;
            }
            if refresh && frame.data["ok"] == true {
                self.result["png"] = frame.data["png"].clone();
                self.result["focus"] = frame.data["focus"].clone();
            } else {
                self.result = frame.data;
            }
            if self.result["ok"] != true {
                self.error = Some(self.result["error"].as_str().unwrap_or("Preview failed.").to_string());
                self.texture = None;
                self.focus = false;
                continue;
            }
            self.error = None;
            self.focus = self.result["focus"] == true;
            self.location = self.result["attempted_url"].as_str().filter(|url| Some(*url) != self.result["url"].as_str()).map(str::to_owned);
            if frame.clipboard
                && let Some(selection) = self.result["selection"].as_str().filter(|s| !s.is_empty())
            {
                ctx.copy_text(selection.to_owned());
            }
            if let Some(pixels) = frame.pixels {
                self.viewport = [pixels.width() as u32, pixels.height() as u32];
                if let Some(tex) = &mut self.texture {
                    tex.set(pixels, egui::TextureOptions::LINEAR);
                } else {
                    self.texture = Some(ctx.load_texture("Code preview", pixels, egui::TextureOptions::LINEAR));
                }
            }
        }
    }
}

pub fn stop(app: &mut FigApp) {
    app.ui.code_preview.leave();
    if let Some(id) = app.ui.present_active {
        crate::tabs::close_present(app, id);
    } else {
        app.ui.present = None;
    }
}

fn ensure_active(state: &mut State, ds: &figcraft_engine::DocState, ctx: &Context, binding: &str) {
    if state
        .active
        .as_ref()
        .is_none_or(|p| p.owner != Some(ds.uid) || p.binding != binding || (p.worker.is_some() && state.sources.get(ds, &p.source).is_none()))
    {
        let mut active = Active::new(binding);
        active.owner = Some(ds.uid);
        if let Some(path) = state.sources.get(ds, &active.source) {
            if let Err(why) = active.launch(ctx, path) {
                active.error = Some(why);
            }
        } else {
            active.error = Some(tr("Choose the original preview folder to reconnect this document.").to_owned());
        }
        state.active = Some(active);
    }
}

pub fn show(app: &mut FigApp, ui: &mut egui::Ui, binding: &str, frame: figcraft_doc::NodeId, live: bool) -> bool {
    if live {
        covers::advance(app, ui.ctx());
    } else {
        app.ui.code_preview.covers = None;
    }
    let state = &mut app.ui.code_preview;
    let Ok(ds) = app.session.ds() else { return false };
    let uid = ds.uid;
    ensure_active(state, ds, ui.ctx(), binding);
    let Some(p) = state.active.as_mut() else { return false };
    p.poll(ui.ctx(), &mut state.sequence);
    let folder = state.sources.get(ds, &p.source);
    // A static cover is opt-in: it modifies the owning document and may contain form data.
    let size = app
        .session
        .doc()
        .ok()
        .filter(|_| live && p.origin == p.file)
        .and_then(|d| d.node(frame))
        .filter(|node| node.plugin_data.get("figcraft.codePreview").is_some_and(|s| s == binding))
        .map(|node| [node.width.round() as u32, node.height.round() as u32]);
    let action = surface::draw(p, ui, folder, size, state.covers.as_ref());
    p.refresh(ui.ctx());
    match action {
        surface::Action::Close => return true,
        surface::Action::Connect => {
            let source = p.source.clone();
            app.pick_folder(tr("Reconnect preview folder"), move |app, folder| {
                if app.session.ds().is_ok_and(|ds| ds.uid == uid) && verified(&folder, &source) {
                    link(app, source, folder);
                    app.ui.code_preview.leave();
                } else {
                    app.show_error(tr("The chosen folder belongs to a different preview.").to_owned());
                }
            });
        }
        surface::Action::Cover => {
            if let Some(data) = p.result["png"].as_str().filter(|_| size == Some(p.viewport)) {
                let params = json!({"ids":[frame.0],"index":0,"data":data});
                if app.run("image.replace", params).is_some() {
                    app.toast(tr("Canvas cover updated. Present still runs the linked source."));
                }
            }
        }
        surface::Action::Generate => match covers::Job::begin(app, ui.ctx()) {
            Ok(job) => app.ui.code_preview.covers = Some(job),
            Err(why) => app.toast(why),
        },
        surface::Action::Cancel => app.ui.code_preview.covers = None,
        surface::Action::None => {}
    }
    false
}

/// A test launch can drive an existing Present tab, including when the OS occludes
/// its window. Repository tests can only open a root trusted by the launch environment.
pub fn control(app: &mut FigApp, ctx: &Context, params: &Value) -> Result<Value, String> {
    if std::env::var("FIGCRAFT_PREVIEW_TEST").as_deref() != Ok("1") {
        return Err("Preview testing is disabled for this launch.".to_owned());
    }
    let op = params["op"].as_str().ok_or("Missing preview operation")?;
    if op == "setHandoff" {
        resume_design(app);
        let id = figcraft_doc::NodeId(params["id"].as_u64().ok_or("Missing frame id")?);
        return handoff::apply(app, id, params["ready"].as_bool().ok_or("Missing ready flag")?);
    }
    if op == "overviewStatus" {
        let uid = app.session.ds().map_err(|e| e.to_string())?.uid;
        return app.ui.code_preview.overviews.get(&uid).map(overview::Overview::status).ok_or("No linked project".into());
    }
    if op == "openReactProject" {
        let root = PathBuf::from(std::env::var_os("FIGCRAFT_TEST_PROJECT").ok_or("No project approved at launch")?);
        if !root.is_absolute() || params.as_object().is_none_or(|o| o.len() != 1) {
            return Err("Only the project specified at launch can be opened here.".into());
        }
        react::open_project(app, root);
        return Ok(json!({"opened":app.session.ds().is_ok_and(|d|app.ui.code_preview.overviews.contains_key(&d.uid))}));
    }
    if op == "importUnified" {
        if params.as_object().is_none_or(|o| o.len() != 1) {
            return Err("Only a ZIP specified at launch can be imported here.".to_owned());
        }
        let path = PathBuf::from(std::env::var_os("FIGCRAFT_TEST_ZIP").ok_or("No approved ZIP for this launch")?);
        if !path.is_absolute() || path.is_symlink() || !path.is_file() {
            return Err("Choose a local ZIP for the test launch".to_owned());
        }
        return react::convert(app, &path);
    }
    if op == "repoOpen" || op.starts_with("design") {
        resume_design(app);
        return studio::control(app, ctx, op, params);
    }
    if matches!(op, "covers" | "coverStatus") {
        if app.ui.present.is_none() || !crate::tabs::present_owner_active(app) {
            return Err("No active presentation".into());
        }
        if op == "covers" && app.ui.code_preview.covers.is_none() {
            app.ui.code_preview.covers = Some(covers::Job::begin(app, ctx)?);
        }
        covers::advance(app, ctx);
        return Ok(app.ui.code_preview.cover_status.clone());
    }
    let state = &mut app.ui.code_preview;
    let ds = app.session.ds().map_err(|e| e.to_string())?;
    let present = app.ui.present.as_mut().ok_or("No active code preview")?;
    if op == "switch" {
        // Reuse only the helper process. Each board gets a new isolated browsing
        // context, and a test client can only select a frame in this presentation.
        let id = figcraft_doc::NodeId(params["id"].as_u64().ok_or("Missing frame id")?);
        let doc = app.session.doc().map_err(|e| e.to_string())?;
        let target = doc.node(id).and_then(|n| n.plugin_data.get("figcraft.codePreview")).ok_or("Not a code frame")?;
        let current = state.active.as_mut().ok_or("No active code preview")?;
        if current.pending != 0 {
            return Err("Preview busy".into());
        }
        let mut next = Active::new(target);
        next.owner = Some(ds.uid);
        if next.owner != current.owner || next.source != current.source {
            return Err("Different preview source".into());
        }
        if params["full"] == true {
            next.viewport = next.full_size;
            next.full = true;
        }
        let folder = state.sources.get(ds, &next.source).ok_or("Reconnect the preview source.")?;
        next.worker = current.worker.take();
        if let Err(why) = next.launch(ctx, folder) {
            current.worker = next.worker.take();
            return Err(why);
        }
        next.refresh_until = None;
        present.current = id;
        state.active = Some(next);
        ctx.request_repaint();
        return Ok(json!({"queued":true,"sequence":state.sequence}));
    }
    let binding = app
        .session
        .doc()
        .ok()
        .and_then(|d| d.node(present.current))
        .and_then(|n| n.plugin_data.get("figcraft.codePreview"))
        .ok_or("No active code preview")?;
    ensure_active(state, ds, ctx, binding);
    let active = state.active.as_mut().ok_or("No active code preview")?;
    // Automated callers explicitly request each frame to timestamp comparisons.
    active.refresh_until = None;
    active.poll(ctx, &mut state.sequence);
    match op {
        "status" => Ok(json!({"ready":active.texture.is_some()&&active.error.is_none(),"busy":active.pending!=0,
            "sequence":state.sequence,"error":active.error,"file":active.file,"width":active.viewport[0],"height":active.viewport[1],
            "can_back":active.can_back,"rect":active.surface.map(|r|[r.left(),r.top(),r.width(),r.height()]),"focus":active.focus})),
        "result" => Ok(active.result.clone()),
        "close" => {
            stop(app);
            ctx.request_repaint();
            Ok(json!({"closed":true}))
        }
        "batch" | "back" | "click" | "wheel" | "text" | "paste" | "key" | "frame" | "observe" | "reset" | "reload" => {
            if active.pending != 0 {
                return Err("Preview busy".into());
            }
            active.send(params.clone())?;
            ctx.request_repaint();
            Ok(json!({"queued":true,"sequence":state.sequence}))
        }
        _ => Err("Unsupported preview operation".into()),
    }
}

/// The desktop tool only edits a locally managed Design copy, never the
/// editor's linked checkout, a reference image or a file-selected path.
pub(crate) fn comment_source(app: &FigApp, id: figcraft_doc::NodeId) -> Option<(PathBuf, String)> {
    let ds = app.session.ds().ok()?;
    let n = ds.doc.node(id)?;
    if n.parent != Some(ds.page) || n.locked || !n.visible || n.plugin_data.contains_key("figcraft.designCopy") {
        return None;
    }
    let sources = &app.ui.code_preview.sources;
    let root = sources.managed(ds)?;
    let board = Active::new(n.plugin_data.get("figcraft.codePreview")?);
    if sources.get(ds, &board.source)?.as_path() != root || !verified(root, &board.source) {
        return None;
    }
    workspace::writable_existing(root).ok()?;
    Some((root.to_owned(), board.file))
}

pub(crate) fn comment_process(plan: bool) -> Result<std::process::Command, String> {
    let name = if plan { "agent_comment_plan.py" } else { "agent_comment.py" };
    let mut command = std::process::Command::new(worker::python());
    command.arg("-I").arg("-B").arg(worker::helper()?.with_file_name(name));
    Ok(command)
}

#[cfg(test)]
mod tests;

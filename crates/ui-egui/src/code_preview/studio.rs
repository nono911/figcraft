//! A focused editor over one authorized source board. Only the isolated worker
//! performs source operations. No paths or executable expressions pass from
//! the content into editor actions.
use super::{Active, Worker, designer::Designer, verified};
use crate::{FigApp, i18n::tr};
use egui::{Context, TextureHandle};
use figcraft_doc::NodeId;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const WATCH: Duration = Duration::from_millis(650);
const REPO_WATCH: Duration = Duration::from_millis(180);
const BINDING: &str = "figcraft.codePreview";

mod component;
pub(crate) use component::component_request;
pub(super) mod spread;
pub(crate) use spread::open_at;

enum Owner {
    Board { uid: u64, frame: NodeId, binding: String, root: PathBuf },
    Repository(PathBuf),
}

pub(super) struct Session {
    owner: Owner,
    inline: Option<spread::Board>,
    worker: Worker,
    view: Designer,
    texture: Option<TextureHandle>,
    data: Value,
    error: Option<String>,
    pending: bool,
    watching: bool,
    updated: Instant,
    changed: bool,
    stalled: bool,
    gesture: Option<GestureTrace>,
    // A dedicated worker keeps MCP Undo separate from pre-existing designer history.
    component_agent: Option<String>,
}

/// Per-window timings for the explicitly authorized editor test transport.
/// Measure only app pointer events. No frame capture, file or pointer coordinates.
#[derive(Default)]
struct GestureTrace {
    started: Option<Instant>,
    last: Option<egui::Pos2>,
    frames: Vec<Value>,
    released: Option<Instant>,
    settled_ms: Option<f64>,
}

impl GestureTrace {
    fn sample(&mut self, ctx: &Context, begin: Instant, submitted: bool, view: &Designer) {
        let (press, held, release, pos) =
            ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released(), i.pointer.interact_pos()));
        if press {
            self.started = Some(begin);
            self.last = pos;
            self.frames.clear();
            self.released = None;
            self.settled_ms = None;
        }
        let Some(start) = self.started else {
            return;
        };
        if !(held || press || release) || self.frames.len() >= 240 {
            return;
        }
        let moved = self.last != pos;
        self.last = pos;
        let draw_ms = begin.elapsed().as_secs_f64() * 1000.;
        self.frames.push(json!({"atMs":begin.duration_since(start).as_secs_f64()*1000.,"drawMs":draw_ms,
            "selected":view.automation_geometry()["selected"],"moved":moved,"press":press,"held":held,"release":release,"submitted":submitted}));
        if release {
            self.released = submitted.then_some(begin);
            self.started = None;
        }
    }
}

fn binding(app: &FigApp, frame: NodeId) -> Option<&str> {
    app.session.doc().ok()?.node(frame)?.plugin_data.get(BINDING).map(String::as_str)
}

pub(super) fn react_project(root: &std::path::Path) -> bool {
    let marker = root.join(".figcraft-react.json");
    marker.is_file() && !marker.is_symlink()
}

impl Session {
    fn valid(&self, app: &FigApp) -> bool {
        match &self.owner {
            Owner::Board { uid, frame, binding: link, root } => {
                app.session.active_read_only().is_none()
                    && app.session.ds().is_ok_and(|d| d.uid == *uid)
                    && app.preview_root(&Active::new(link).source) == Some(root)
                    && binding(app, *frame) == Some(link.as_str())
                    && app.ui.present.is_none()
                    && !app.ui.home
            }
            Owner::Repository(_) => repository_allowed(app),
        }
    }

    fn repository(&self) -> bool {
        matches!(self.owner, Owner::Repository(_))
    }

    fn canvas_tools(&self) -> bool {
        self.repository() || (self.data["react"] == true && self.data["unified"] == true)
    }

    fn send(&mut self, mut action: Value) -> Result<(), String> {
        if self.pending || self.stalled {
            return Err(tr("Wait for the current edit to finish.").to_owned());
        }
        if self.canvas_tools() && action.get("revision").is_none() && self.data["revision"].is_string() {
            action["revision"] = self.data["revision"].clone();
        }
        self.worker.requests.try_send(json!({"op":"design","action":action})).map_err(|e| e.to_string())?;
        if self.canvas_tools() {
            self.view.track_submission(&action);
        }
        self.pending = true;
        self.error = None;
        self.updated = Instant::now();
        Ok(())
    }

    fn watch(&mut self, ctx: &Context) {
        if self.stalled || self.data["conflict"] == true || self.error.is_some() {
            return;
        }
        let interval = if self.canvas_tools() { REPO_WATCH } else { WATCH };
        if !self.pending && !self.watching && self.updated.elapsed() >= interval {
            let cmd = json!({"op":"design","action":{"kind":"watch","dirty":self.view.dirty()}});
            if self.worker.requests.try_send(cmd).is_ok() {
                self.watching = true;
                self.updated = Instant::now();
            }
        }
        ctx.request_repaint_after(if self.pending || self.watching {
            Duration::from_millis(25)
        } else {
            interval.saturating_sub(self.updated.elapsed()).max(Duration::from_millis(16))
        });
    }

    fn poll(&mut self, ctx: &Context, sequence: &mut u64) {
        while self.watching || self.pending {
            let reply = match self.worker.frames.try_recv() {
                Ok(value) => value,
                Err(std::sync::mpsc::TryRecvError::Empty)
                    if self.updated.elapsed() < Duration::from_secs(if self.repository() { 120 } else { 30 }) =>
                {
                    ctx.request_repaint_after(Duration::from_millis(80));
                    break;
                }
                Err(_) => Err(tr(if self.repository() {
                    "The editor stopped responding. Close and reopen the repository."
                } else {
                    "The editor stopped responding. Close and reopen this board."
                })
                .to_owned()),
            };
            let watch = std::mem::take(&mut self.watching);
            self.updated = Instant::now();
            if !watch {
                *sequence += 1;
                self.pending = false;
            }
            let mut frame = match reply {
                Ok(frame) => frame,
                Err(message) => {
                    self.view.complete_submission(false);
                    self.error = Some(message);
                    self.stalled = true;
                    self.pending = false;
                    self.data["conflict"] = json!(true);
                    break;
                }
            };
            // A watch reply queued before switching frames belongs to the old board.
            // The worker serializes requests, so the very next response belongs to the open.
            if watch && self.pending && self.texture.is_none() {
                continue;
            }
            if frame.data["unchanged"] == true {
                if !watch {
                    self.view.complete_submission(true);
                }
                continue;
            }
            if frame.data["ok"] != true {
                if !watch {
                    self.view.complete_submission(false);
                }
                self.error = Some(frame.data["error"].as_str().unwrap_or("Unable to edit source.").to_owned());
                if frame.data["conflict"] == true || watch {
                    self.data["conflict"] = json!(true);
                }
                continue;
            }
            if watch && (self.view.dirty() || self.pending) {
                self.data["conflict"] = json!(true);
                self.error = Some(tr("The source changed while editing. Reload to continue.").to_owned());
                continue;
            }
            if self.data["revision"].is_string() && self.data["revision"] != frame.data["revision"] {
                self.changed = true;
            }
            if let Some(pixels) = frame.pixels.take() {
                if let Some(tex) = &mut self.texture {
                    tex.set(pixels, egui::TextureOptions::LINEAR);
                } else {
                    self.texture = Some(ctx.load_texture("Source canvas", pixels, egui::TextureOptions::LINEAR));
                }
            }
            self.error = None;
            if !watch {
                self.view.complete_submission(true);
            }
            if !watch
                && let Some(trace) = self.gesture.as_mut()
                && let Some(released) = trace.released.take()
            {
                trace.settled_ms = Some(released.elapsed().as_secs_f64() * 1000.);
            }
            self.data = frame.data;
        }
    }
}

fn begin(app: &mut FigApp, ctx: &Context, id: NodeId) -> Result<(), String> {
    begin_board(app, ctx, id, None)
}

fn begin_board(app: &mut FigApp, ctx: &Context, id: NodeId, component_agent: Option<&str>) -> Result<(), String> {
    if let Some(why) = app.session.active_read_only() {
        return Err(tr(why).to_owned());
    }
    if app.ui.present.is_some() || app.ui.home || app.ui.view_only.is_some() {
        return Err(tr("Select a source frame in the editor.").to_owned());
    }
    let uid = app.session.ds().map_err(|e| e.to_string())?.uid;
    if app.ui.code_preview.editor.as_ref().is_some_and(|s| s.repository() || s.pending || s.view.dirty()) {
        return Err(tr("Finish editing the current board first.").to_owned());
    }
    if component_agent.is_none() {
        super::duplicate::prepare(app, id)?;
    }
    let link = binding(app, id).ok_or("Select an imported source frame.")?.to_owned();
    let board = Active::new(&link);
    let root = app.preview_root(&board.source).cloned().ok_or("Reconnect the original source folder.")?;
    if !verified(&root, &board.source) || !board.file.ends_with(".html") || board.file.contains(['/', '\\']) || board.file.starts_with('.') {
        return Err(tr("Missing or unsafe source. Reconnect the original source folder.").to_owned());
    }
    if component_agent.is_some() {
        super::workspace::writable_existing(&root)?;
    } else {
        super::workspace::writable(app, &root)?;
    }
    let react = react_project(&root);
    let mut view = Designer::default();
    if let Some(s) = app.ui.code_preview.editor.as_ref().filter(|s| s.inline.is_some()) {
        view.inherit_navigation(&s.view);
    }
    let (worker, watching) = if component_agent.is_some() {
        (Worker::start(ctx)?, false)
    } else {
        match app.ui.code_preview.editor.take() {
            Some(s) if matches!(&s.owner, Owner::Board { uid: owner, root: path, .. } if *owner == uid && path == &root) && !s.stalled => {
                (s.worker, s.watching)
            }
            _ => match app.ui.code_preview.parked.take() {
                Some((owner, path, worker, watching)) if owner == uid && path == root => (worker, watching),
                _ => (Worker::start(ctx)?, false),
            },
        }
    };
    worker
        .requests
        .try_send(json!({"op":"open","editor":true,"root":root,"sourceId":board.source,"file":board.file,"full":true}))
        .map_err(|e| e.to_string())?;
    app.ui.code_preview.leave();
    app.ui.code_preview.editor = Some(Session {
        owner: Owner::Board { uid, frame: id, binding: link, root },
        inline: None,
        worker,
        texture: None,
        view,
        data: json!({"file":board.file,"react":react}),
        error: None,
        pending: true,
        watching,
        updated: Instant::now(),
        changed: false,
        stalled: false,
        gesture: None,
        component_agent: component_agent.map(str::to_owned),
    });
    ctx.request_repaint();
    Ok(())
}

pub(crate) fn repository_allowed(app: &FigApp) -> bool {
    app.session.tool.dev_mode && app.ui.right_tab == crate::RightTab::Inspect && app.ui.view_only.is_none()
}

fn require_repository_mode(app: &FigApp) -> Result<(), String> {
    if repository_allowed(app) { Ok(()) } else { Err(tr("Switch to Developer Mode in an editor window to edit a live repository.").to_owned()) }
}

/// Opening a repository never executes code from a document or an arbitrary control-channel path.
pub(crate) fn open_dialog(app: &mut FigApp) {
    if let Err(error) = require_repository_mode(app) {
        app.show_error(error);
        return;
    }
    app.pick_folder(tr("Open live repository"), |app, folder| match require_repository_mode(app).and_then(|()| repository_root(&folder)) {
        Ok(root) => app.ui.code_preview.trust_repository = Some(root),
        Err(error) => app.show_error(error),
    });
}

fn repository_root(folder: &Path) -> Result<PathBuf, String> {
    if !folder.is_absolute() {
        return Err(tr("Choose an absolute repository folder.").to_owned());
    }
    let root = folder.canonicalize().map_err(|e| e.to_string())?;
    let manifest = root.join("package.json");
    if !root.is_dir() || !manifest.is_file() || manifest.is_symlink() {
        return Err(tr("Choose a repository containing package.json.").to_owned());
    }
    Ok(root)
}

pub(crate) fn confirm_repository(app: &mut FigApp, ctx: &Context) {
    if !repository_allowed(app) {
        app.ui.code_preview.trust_repository = None;
        return;
    }
    let Some(root) = app.ui.code_preview.trust_repository.as_ref() else { return };
    let response = egui::Modal::new(egui::Id::unique("trust_live_repository")).show(ctx, |ui| {
        ui.set_width((ctx.content_rect().width() - 32.0).clamp(0.0, 460.0));
        ui.heading(tr("Allow direct source edits in Developer Mode?"));
        ui.label(root.display().to_string());
        ui.label(tr("FigCraft will run the repository’s development server, which executes local project code with your user permissions. Applied design edits write directly to real source files."));
        ui.label(tr("Only open a repository whose code and dependencies you trust."));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            let cancel = ui.button(tr("Cancel"));
            if ui.memory(|m| m.focused().is_none()) {
                cancel.request_focus();
            }
            (cancel.clicked(), ui.button(tr("Trust and allow source writes")).clicked())
        }).inner
    });
    let (cancel, trust) = response.inner;
    if trust || cancel || response.should_close() {
        let root = app.ui.code_preview.trust_repository.take();
        if trust
            && let Some(root) = root
            && let Err(error) = begin_repository(app, ctx, &root)
        {
            app.show_error(error);
        }
    }
}

fn begin_repository(app: &mut FigApp, ctx: &Context, folder: &Path) -> Result<(), String> {
    if app.ui.code_preview.editor.is_some() {
        return Err(tr("Close the current designer before opening another repository.").to_owned());
    }
    require_repository_mode(app)?;
    let root = repository_root(folder)?;
    if root != folder {
        return Err(tr("The repository path changed. Choose and trust it again.").to_owned());
    }
    let worker = Worker::start_repository(ctx)?;
    worker.requests.try_send(json!({"op":"repoOpen","root":root,"width":1280,"height":900})).map_err(|e| e.to_string())?;
    app.ui.code_preview.leave();
    app.ui.code_preview.editor = Some(Session {
        owner: Owner::Repository(root.clone()),
        inline: None,
        worker,
        view: Designer::live_repository(),
        texture: None,
        data: json!({"repository":true,"react":true,"source":root.display().to_string()}),
        error: None,
        pending: true,
        watching: false,
        updated: Instant::now(),
        changed: false,
        stalled: false,
        gesture: None,
        component_agent: None,
    });
    ctx.request_repaint();
    Ok(())
}

fn test_repository_root() -> Result<PathBuf, String> {
    let root = std::env::var_os("FIGCRAFT_REPO_TEST_ROOT").ok_or("Repository testing requires FIGCRAFT_REPO_TEST_ROOT")?;
    repository_root(Path::new(&root))
}

pub(crate) fn entry(app: &mut FigApp, ui: &mut egui::Ui) {
    let selection = app.session.selection();
    let [id] = selection.as_slice() else { return };
    let id = *id;
    let Some(link) = binding(app, id) else { return };
    let source = Active::new(link).source;
    let linked = app.preview_root(&source).filter(|root| verified(root, &source));
    let is_react = linked.is_some_and(|root| react_project(root));
    let connected = linked.is_some();
    ui.add_space(8.);
    ui.horizontal(|ui| {
        ui.add_space(8.);
        if is_react {
            if ui.button(tr("Select layers")).on_hover_text(tr("Double-click a layer directly on the canvas.")).clicked()
                && let Err(error) = spread::activate(app, ui.ctx(), id, None, true)
            {
                app.toast(error);
            }
            return;
        }
        let label = if connected { "Edit HTML & CSS" } else { "Connect project…" };
        let button = egui::Button::new(tr(label)).min_size(egui::vec2((ui.available_width() - 10.).max(100.), 32.));
        let hint = "Open the design canvas for linked HTML & CSS or React projects. Applied changes write to the linked source copy.";
        if !ui.add(button).on_hover_text(tr(hint)).clicked() {
            return;
        }
        let ctx = ui.ctx().clone();
        if connected {
            if let Err(error) = begin(app, &ctx, id) {
                app.show_error(error);
            }
        } else {
            let owner = app.session.ds().ok().map(|s| s.uid);
            app.pick_folder(tr("Choose the linked source folder to edit"), move |app, folder| {
                if owner != app.session.ds().ok().map(|s| s.uid) || !verified(&folder, &source) {
                    app.show_error(tr("Choose the original source folder for this document.").to_owned());
                    return;
                }
                super::link(app, source, folder);
                if let Err(error) = spread::open_connected(app, &ctx, id, None) {
                    app.show_error(error);
                }
            });
        }
    });
    if !connected {
        ui.small(tr("Reconnect a linked HTML or React project to edit its source."));
    }
    ui.add_space(8.);
}

fn act(app: &mut FigApp, action: Value) -> Result<Value, String> {
    let seq = app.ui.code_preview.sequence;
    let mut s = app.ui.code_preview.editor.take().ok_or("No active designer")?;
    if !s.valid(app) {
        return Err("Source frame closed.".into());
    }
    let kind = action["kind"].as_str().unwrap_or_default();
    if s.data["componentEditing"].as_str().is_some_and(|name| !name.is_empty()) && matches!(kind, "cover" | "present") {
        app.ui.code_preview.editor = Some(s);
        return Err(tr("Return to the board before presenting or updating its cover.").to_owned());
    }
    if s.repository() && kind == "close" {
        if s.view.dirty() {
            app.ui.code_preview.editor = Some(s);
            return Err(tr("Apply or discard the current draft first.").to_owned());
        }
        return Ok(json!({"done":true}));
    }
    if s.repository() && matches!(kind, "cover" | "present" | "shared" | "token") {
        app.ui.code_preview.editor = Some(s);
        return Err("This action requires an imported design board.".into());
    }
    if matches!(kind, "cover" | "present" | "close") {
        let Owner::Board { frame: id, .. } = &s.owner else {
            app.ui.code_preview.editor = Some(s);
            return Err("This action requires a board".into());
        };
        let id = *id;
        let leave = kind != "cover";
        if s.pending || s.view.dirty() {
            app.ui.code_preview.editor = Some(s);
            return Err(tr("Apply or discard the current draft first.").to_owned());
        }
        if (!leave || (s.changed && s.data["react"] != true))
            && s.data["componentEditing"].as_str().is_none()
            && s.data["conflict"] != true
            && s.error.is_none()
            && let Some(png) = s.data["png"].as_str()
        {
            if app.run("image.replace", json!({"ids":[id.0],"index":0,"data":png})).is_some() {
                s.changed = false;
                if !leave {
                    app.toast(tr("Canvas cover updated."));
                }
            } else {
                app.toast(tr("Could not update the cover. The linked source is unchanged by this action."));
            }
        }
        if !leave {
            app.ui.code_preview.editor = Some(s);
        } else if kind == "close" && s.inline.is_some() && !s.stalled {
            if let Owner::Board { uid, root, .. } = s.owner {
                app.ui.code_preview.parked = Some((uid, root, s.worker, s.watching));
            }
        } else if kind == "present" {
            app.run("proto.present", json!({"start":id.0})).ok_or("Could not enter Present.")?;
        }
        Ok(json!({"done":true}))
    } else {
        let r = s.send(action);
        if r.is_err() {
            s.view.complete_submission(false);
        }
        app.ui.code_preview.editor = Some(s);
        r?;
        Ok(json!({"queued":true,"sequence":seq}))
    }
}

fn selection_png(data: &Value, selected: u64) -> Result<Vec<u8>, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::Cursor;
    let unavailable = || tr("This layer is outside the preview.").to_owned();
    let node = data["nodes"].as_array().and_then(|items| items.iter().find(|n| n["id"] == selected)).ok_or_else(unavailable)?;
    let rect = &node["rect"];
    let dimension = |i: usize| rect[i].as_f64().filter(|n| n.is_finite()).ok_or_else(unavailable);
    let (x, y, w, h) = (dimension(0)?, dimension(1)?, dimension(2)?, dimension(3)?);
    let bytes = STANDARD.decode(data["png"].as_str().ok_or_else(unavailable)?).map_err(|e| e.to_string())?;
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    let sx = f64::from(img.width()) / data["width"].as_f64().filter(|n| *n > 0.).ok_or_else(unavailable)?;
    let sy = f64::from(img.height()) / data["height"].as_f64().filter(|n| *n > 0.).ok_or_else(unavailable)?;
    let left = (x * sx).floor() as u32;
    let top = (y * sy).floor() as u32;
    let right = (((x + w) * sx).ceil() as u32).min(img.width());
    let bottom = (((y + h) * sy).ceil() as u32).min(img.height());
    if left >= right || top >= bottom || w <= 0. || h <= 0. {
        return Err(unavailable());
    }
    let mut output = Cursor::new(Vec::new());
    img.crop_imm(left, top, right - left, bottom - top).write_to(&mut output, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(output.into_inner())
}

fn export_selection(app: &mut FigApp, id: u64) -> Result<(), String> {
    let s = app.ui.code_preview.editor.as_ref().ok_or("No active designer")?;
    if s.pending || s.view.dirty() || s.error.is_some() || s.data["conflict"] == true || !s.valid(app) {
        return Err(tr("Wait for the preview to finish updating.").into());
    }
    let bytes = selection_png(&s.data, id)?;
    app.pick_save(tr("Export selection as PNG"), "Selection.png", &["png"], move |app, path| {
        if path.extension().is_none_or(|ext| !ext.eq_ignore_ascii_case("png")) {
            app.show_error(tr("Choose a file with a .png extension.").to_owned());
            return;
        }
        match figcraft_engine::file_access::write(&path, &bytes) {
            Ok(()) => app.toast(tr("Selection exported.")),
            Err(e) => app.show_error(e.to_string()),
        }
    });
    Ok(())
}

pub(crate) fn show(app: &mut FigApp, ui: &mut egui::Ui) -> bool {
    if app.ui.code_preview.parked.as_ref().is_some_and(|(uid, ..)| app.ui.home || app.session.ds().ok().is_none_or(|ds| ds.uid != *uid)) {
        app.ui.code_preview.parked = None;
    }
    let Some(s) = app.ui.code_preview.editor.as_ref() else { return false };
    if !s.valid(app) {
        app.ui.code_preview.editor = None;
        return false;
    }
    let state = &mut app.ui.code_preview;
    let Some(mut s) = state.editor.take() else { return false };
    s.poll(ui.ctx(), &mut state.sequence);
    let begin = s.gesture.as_ref().map(|_| Instant::now());
    let result = if s.inline.is_some() && s.data["componentEditing"].as_str().is_none_or(str::is_empty) {
        spread::show(app, ui, &mut s)
    } else if let Owner::Board { uid, frame, .. } = &s.owner
        && s.data["componentEditing"].is_string()
        && let Some(overview) = app.ui.code_preview.overviews.get_mut(uid)
    {
        egui::CentralPanel::default()
            .show(ui, |ui| s.view.draw_page(ui, s.texture.as_ref(), &s.data, s.pending, s.error.as_deref(), None, Some((overview, *frame))))
            .inner
    } else {
        egui::CentralPanel::default().show(ui, |ui| s.view.draw(ui, s.texture.as_ref(), &s.data, s.pending, s.error.as_deref())).inner
    };
    if let (Some(begin), Some(trace)) = (begin, s.gesture.as_mut()) {
        trace.sample(ui.ctx(), begin, result.is_some(), &s.view);
    }
    if result.is_none() {
        s.watch(ui.ctx());
    } else {
        // After a manual edit, the agent cannot Undo the designer's work.
        s.component_agent = None;
    }
    app.ui.code_preview.editor = Some(s);
    if let Some(action) = result {
        let result = if action["kind"] == "switchBoard" || action["kind"] == "switchPage" {
            spread::switch(app, ui.ctx(), &action)
        } else if action["kind"] == "exportSelection" {
            export_selection(app, action["id"].as_u64().unwrap_or_default())
        } else {
            act(app, action).map(|_| ())
        };
        if let Err(e) = result {
            app.toast(e);
        }
        ui.ctx().request_repaint();
    }
    true
}

/// Replay a continuous gesture through the window host. Independent raw button
/// events lose their pressed state when AppKit reports no physical button down.
/// This only queues pointer input. Hit testing and source edits use the regular UI.
fn design_drag(ctx: &Context, params: &Value) -> Result<(), String> {
    use craft_keymap::Mods;
    use craft_ui::runtime::windows::{Released, WindowHost};

    let point = |field: &str| -> Result<egui::Pos2, String> {
        let p = &params[field];
        let Some((x, y)) = p[0].as_f64().zip(p[1].as_f64()) else {
            return Err(format!("Expected two window coordinates in {field}"));
        };
        let p = egui::pos2(x as f32, y as f32);
        if !p.is_finite() || !ctx.content_rect().contains(p) {
            return Err("Drag point outside this window".into());
        }
        Ok(p)
    };
    let from = point("from")?;
    let to = point("to")?;
    if from.distance(to) < 10.0 {
        return Err("A drag requires two distinct points".into());
    }
    let host = WindowHost::of(ctx);
    let viewport = ctx.viewport_id();
    if !host.injected_idle() {
        return Err("Another gesture is running".into());
    }
    let primary = Default::default();
    let steps = params["steps"].as_u64().unwrap_or(12);
    if !(2..=120).contains(&steps) {
        return Err("Expected 2 to 120 moves".into());
    }
    host.inject_click(viewport, from, primary, 1, Mods::NONE, true);
    for step in 1..=steps {
        host.inject_move(viewport, from.lerp(to, step as f32 / steps as f32), Mods::NONE, 0.0);
    }
    host.inject_release(viewport, Some(to), Released::Button(primary));
    ctx.request_repaint();
    Ok(())
}

/// Consistent test-only transport for the same editor and worker as pointer input.
/// The caller can select only a registered local frame or the launch-authorized test repository.
pub(super) fn control(app: &mut FigApp, ctx: &Context, op: &str, p: &Value) -> Result<Value, String> {
    if op == "repoOpen" {
        require_repository_mode(app)?;
        if p["writeThrough"] != true || p["op"] != "repoOpen" || p.as_object().is_none_or(|o| o.len() != 2) {
            return Err("Repository testing requires writeThrough: true and accepts no caller-supplied path".into());
        }
        let root = test_repository_root()?;
        begin_repository(app, ctx, &root)?;
        return Ok(json!({"queued":true,"sequence":app.ui.code_preview.sequence}));
    }
    if op == "designInline" {
        let id = NodeId(p["id"].as_u64().ok_or("Missing frame id")?);
        spread::activate(app, ctx, id, None, p["fit"] == true)?;
        return Ok(json!({"queued":true,"sequence":app.ui.code_preview.sequence}));
    }
    if op == "designOpen" {
        let id = NodeId(p["id"].as_u64().ok_or("Missing frame id")?);
        begin(app, ctx, id)?;
        return Ok(json!({"queued":true,"sequence":app.ui.code_preview.sequence}));
    }
    if app.ui.code_preview.editor.as_ref().is_some_and(Session::repository) && !repository_allowed(app) {
        app.ui.code_preview.editor = None;
        return Err("Live repository closed outside Developer Mode".into());
    }
    if app.ui.code_preview.editor.as_ref().is_some_and(|s| !s.valid(app)) {
        return Err("The active designer belongs to a different document.".into());
    }
    let state = &mut app.ui.code_preview;
    let Some(s) = state.editor.as_mut() else { return Err("No active designer".into()) };
    if let Owner::Repository(root) = &s.owner
        && test_repository_root()? != *root
    {
        return Err("The active repository is outside the trusted test root".into());
    }
    s.poll(ctx, &mut state.sequence);
    match op {
        "designStatus" => {
            s.watch(ctx);
            let trace = s.gesture.get_or_insert_with(GestureTrace::default);
            Ok(
                json!({"inline":s.inline.is_some(),"gesture":{"frames":trace.frames,"settledMs":trace.settled_ms},"file":s.data["file"],"busy":s.pending,"watching":s.watching,
                "error":s.error,"revision":s.data["revision"],"conflict":s.data["conflict"],"sequence":state.sequence,
                "ready":s.texture.is_some() && !s.pending && s.error.is_none(),"nodes":s.data["nodes"].as_array().map_or(0,Vec::len),
                "geometry":s.view.automation_geometry(),"react":s.data["react"],"source":s.data["source"],"dirty":s.view.dirty(),
                "unified":s.data["unified"],"componentEditing":s.data["componentEditing"],"repository":s.data["repository"],"framework":s.data["framework"],"route":s.data["route"],"width":s.data["width"],"height":s.data["height"],"viewport":s.data["viewport"]}),
            )
        }
        "designResult" => Ok(s.data.clone()),
        "designDrag" => {
            if !s.canvas_tools() || s.pending || s.texture.is_none() || s.view.dirty() || s.error.is_some() {
                return Err("Open a clean editable project and wait for the canvas".into());
            }
            design_drag(ctx, p)?;
            Ok(json!({"queued":true,"sequence":state.sequence}))
        }
        "design" => {
            if !p["action"].is_object() {
                return Err("Expected an edit action".into());
            }
            if s.view.dirty() {
                if p["action"]["kind"] == "reload" && !s.pending {
                    s.view.discard_draft();
                } else {
                    return Err(tr("Apply or discard the current draft first.").to_owned());
                }
            }
            let result = act(app, p["action"].clone());
            ctx.request_repaint();
            result
        }
        _ => Err("Unsupported design operation".into()),
    }
}

#[cfg(test)]
pub(super) fn test_drag(ui: &mut crate::layers_drag_tests::Ui, frame: NodeId, file: &std::path::Path, react: bool) {
    use egui::{Event, Pos2};
    type Harness = crate::layers_drag_tests::Ui;
    fn press(ui: &mut Harness, label: &str) {
        ui.frame(vec![]);
        let out = ui.frame_output(vec![]);
        let point = out
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == tr(label) => Some(t.pos + t.galley.size() / 2.0),
                _ => None,
            })
            .or_else(|| {
                let nodes = out.platform_output.accesskit_update?.nodes;
                let (_, node) = nodes.iter().find(|(_, n)| n.label() == Some(tr(label)))?;
                let b = node.bounds()?;
                Some(Pos2::new((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0))
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        ui.frame(vec![Event::PointerMoved(point)]);
        ui.button(point, true);
        ui.button(point, false);
    }
    fn ready(ui: &mut Harness) {
        let stop = Instant::now() + Duration::from_secs(30);
        loop {
            ui.frame(vec![]);
            let s = ui.app.ui.code_preview.editor.as_ref().expect("design canvas");
            assert!(s.error.is_none(), "{:?}", s.error);
            if !s.pending && s.texture.is_some() {
                return;
            }
            assert!(Instant::now() < stop, "design timeout");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let board_bytes = std::fs::read(file).unwrap();
    ui.app.session.set_selection(vec![frame]);
    ui.ctx.enable_accesskit();
    press(ui, if react { "Select layers" } else { "Edit HTML & CSS" });
    ready(ui);
    let siblings = |p: &&[Value]| p[0]["tag"] == "p" && p[1]["tag"] == "p" && p[0]["parent"] == p[1]["parent"] && p[0]["canMove"] == true;
    let s = ui.app.ui.code_preview.editor.as_ref().unwrap();
    let nodes = s.data["nodes"].as_array().unwrap();
    let mut path = file.to_path_buf();
    // The same paragraph pair can be owned by a reusable definition after import.
    if s.data["unified"] == true && !nodes.windows(2).any(|p| siblings(&p)) {
        let panel = nodes.iter().find(|n| n["canEditShared"] == true && n["tag"] == "div").expect("shared panel");
        let open = json!({"kind":"editShared","id":panel["id"]});
        act(&mut ui.app, open).unwrap();
        ready(ui);
        path = file.parent().unwrap().parent().unwrap().join("components/shared.tsx");
        assert_eq!(ui.app.ui.code_preview.editor.as_ref().unwrap().data["source"], "src/components/shared.tsx");
        press(ui, "Fit");
        ui.frame(vec![]);
    }
    let original = std::fs::read(&path).unwrap();
    let s = ui.app.ui.code_preview.editor.as_ref().unwrap();
    let area = s.view.board_area();
    let zoom = area.width() / s.data["width"].as_f64().unwrap() as f32;
    let nodes = s.data["nodes"].as_array().unwrap();
    let pair = nodes.windows(2).find(siblings).expect("movable siblings");
    let position = |r: &Value, x: f32, y: f32| -> Pos2 {
        let v = |i: usize| r[i].as_f64().unwrap() as f32;
        area.min + egui::vec2(v(0) + x * v(2), v(1) + y * v(3)) * zoom
    };
    let start = position(&pair[0]["rect"], 0.5, 0.5);
    let dest = position(&pair[1]["rect"], 0.5, 0.87);
    let corner = position(&pair[0]["rect"], 1., 1.);
    let drag = |ui: &mut Harness, a: Pos2, b: Pos2| {
        ui.frame(vec![Event::PointerMoved(a)]);
        ui.button(a, true);
        for i in 1..=6 {
            ui.frame(vec![Event::PointerMoved(a + (b - a) * (i as f32 / 6.))]);
        }
        ui.button(b, false);
        ready(ui);
    };
    drag(ui, start, dest);
    let moved = std::fs::read(&path).unwrap();
    assert!(moved != original, "reordered two source subtrees");
    if !react {
        assert_eq!(moved.len(), original.len(), "HTML move preserves the source bytes");
    }
    press(ui, "Undo");
    ready(ui);
    assert!(std::fs::read(&path).unwrap() == original);
    ui.frame(vec![Event::PointerMoved(start)]);
    ui.button(start, true);
    ui.button(start, false);
    drag(ui, corner, corner + egui::vec2(20., 12.));
    assert!(std::fs::read(&path).unwrap() != original, "resize changed source");
    press(ui, "Undo");
    ready(ui);
    assert!(std::fs::read(&path).unwrap() == original);
    assert_eq!(std::fs::read(file).unwrap(), board_bytes);
    if path != file {
        press(ui, "Back to board");
        ready(ui);
    }
    press(ui, "Close designer");
    assert!(ui.app.ui.code_preview.editor.is_none());
    println!("Editor pointer drag, resize and Undo round trip passed for frame {}", frame.0);
}

#[cfg(test)]
mod export_tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::Cursor;

    #[test]
    fn selection_export_clips_to_rendered_pixels_and_rejects_missing_layers() {
        let png = image::DynamicImage::new_rgba8(20, 24);
        let mut bytes = Cursor::new(Vec::new());
        png.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let data = json!({"width":10,"height":12,"png":STANDARD.encode(bytes.into_inner()),"nodes":[
            {"id":1,"rect":[-1,10,4,4]},{"id":2,"rect":[12,13,4,5]}
        ]});
        let saved = selection_png(&data, 1).unwrap();
        let rendered = image::load_from_memory(&saved).unwrap();
        assert_eq!((rendered.width(), rendered.height()), (6, 4));
        assert!(selection_png(&data, 2).is_err());
        assert!(selection_png(&data, 3).is_err());
    }
}

#[test]
fn live_repository_requires_dev_mode_and_explicit_write_through() {
    let mut ui = crate::layers_drag_tests::Ui::new(figcraft_engine::Session::empty());
    let app = &mut ui.app;
    let visible = |app: &FigApp| {
        crate::menus::palette_sections(app, "Open live repository", crate::menus::PaletteTab::All)
            .iter()
            .any(|(_, rows)| rows.iter().any(|row| row.key == "command:file.openLiveRepository"))
    };
    assert!(!visible(app));
    let request = json!({"op":"repoOpen","writeThrough":true});
    assert!(control(app, &ui.ctx, "repoOpen", &request).unwrap_err().contains("Developer Mode"));
    app.ui.right_tab = crate::RightTab::Inspect;
    assert!(control(app, &ui.ctx, "repoOpen", &request).unwrap_err().contains("Developer Mode"));
    app.session.tool.dev_mode = true;
    assert!(visible(app));
    for p in [json!({"op":"repoOpen"}), json!({"op":"repoOpen","writeThrough":false}), json!({"op":"repoOpen","writeThrough":true,"root":"."})] {
        assert!(control(app, &ui.ctx, "repoOpen", &p).unwrap_err().contains("writeThrough"));
    }
    app.ui.code_preview.trust_repository = Some(PathBuf::from("pending"));
    app.ui.right_tab = crate::RightTab::Design;
    confirm_repository(app, &ui.ctx);
    assert!(app.ui.code_preview.trust_repository.is_none());
    assert!(begin_repository(app, &ui.ctx, Path::new("pending")).unwrap_err().contains("Developer Mode"));
}

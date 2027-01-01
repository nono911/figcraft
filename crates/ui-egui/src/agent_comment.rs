//! Point at a layer, describe a change and review a bounded draft edit.
//! Team posts and private instructions share one entry point, never a submit action.
mod jobs;
mod native;
mod popup;
mod target;
#[cfg(test)]
mod tests;

use crate::{
    FigApp, code_preview,
    i18n::tr,
    icons::{self, Icon},
    theme::Tokens,
};
use egui::{Context, Key, Modifiers, Pos2, Rect, Response, Stroke, Ui, vec2};
use figcraft_doc::NodeId;
use figcraft_engine::ToolId;
use jobs::{Job, Task};
use serde_json::{Value, json};
use std::path::PathBuf;
use target::Board;

#[derive(Default)]
pub(crate) struct State {
    document: Option<(u64, NodeId)>,
    guide: bool,
    anchor: Option<(f64, f64)>,
    area: Option<[f64; 2]>,
    from_team: bool,
    ask_scope: bool,
    suggestions: bool,
    board: Option<Board>,
    map: Value,
    hover: Vec<Value>,
    level: usize,
    waiting: Option<Pos2>,
    selected: Option<Value>,
    prompt: String,
    focus: bool,
    all: bool,
    pending: Option<Task>,
    error: String,
    edits: Value,
    images: Option<[egui::TextureHandle; 2]>,
    receipt: Option<Receipt>,
}

enum Receipt {
    Native(native::Receipt),
    React(Value),
}

fn document(app: &FigApp) -> Option<(u64, NodeId)> {
    let ds = app.session.ds().ok()?;
    (ds.preview.is_none()
        && ds.text_edit.is_none()
        && !app.ui.home
        && app.ui.present.is_none()
        && !crate::chat::developer_mode(app)
        && !app.session.tool.dev_mode
        && !figcraft_engine::board::is_board(&ds.doc)
        && code_preview::integration::comment_allowed(app))
    .then_some((ds.uid, ds.page))
}

impl State {
    pub(crate) fn active(&self) -> bool {
        self.document.is_some() && !self.guide
    }
    fn writing(&self) -> bool {
        self.pending.as_ref().is_some_and(|t| matches!(t.kind, Job::Apply | Job::Undo))
    }
    fn start(&mut self, ctx: &Context, job: Job, req: Value) {
        self.error.clear();
        self.pending = Some(Task::start(ctx, job, req));
    }
    fn worker(&mut self, app: &FigApp, ctx: &Context, job: Job) -> Result<(), String> {
        let stale = tr("Draft changed. Select the layer again.");
        let board = self.board.as_ref().ok_or(stale)?;
        if document(app) != self.document || !board.valid(app) {
            return Err(stale.into());
        }
        let mut req = json!({"root":board.root,"file":board.file});
        match job {
            Job::Inspect => req["op"] = json!("inspect"),
            Job::Preview | Job::Apply => {
                req["op"] = json!(if job == Job::Preview { "preview" } else { "apply" });
                req["revision"] = self.map["revision"].clone();
                req["id"] = self.selected.as_ref().ok_or(stale)?["id"].clone();
                req["all"] = json!(self.all);
                req["edits"] = self.edits.clone();
            }
            Job::Undo => {
                let Some(Receipt::React(undo)) = &self.receipt else { return Err(stale.into()) };
                req["op"] = json!("undo");
                req["undo"] = undo.clone();
            }
            Job::Plan => return Err(stale.into()),
        }
        self.start(ctx, job, req);
        Ok(())
    }

    fn preview(&mut self, app: &FigApp, ctx: &Context, all: bool) -> Result<(), String> {
        self.all = all;
        self.ask_scope = false;
        self.images = None;
        if self.board.is_some() {
            self.worker(app, ctx, Job::Preview)?;
        } else if let Some(target) = &self.selected {
            self.images = native::preview(app, ctx, target, &self.edits);
        }
        Ok(())
    }
    fn proposal(&mut self, app: &FigApp, ctx: &Context, reply: &Value) -> Result<(), String> {
        if reply["edits"].as_object().is_none_or(|m| m.is_empty()) {
            return Err(tr("No supported edits for this layer.").into());
        }
        self.edits = reply["edits"].clone();
        let shared = self.selected.as_ref().and_then(|n| n["count"].as_u64()).is_some_and(|n| n > 1);
        match (shared, reply["scope"].as_str()) {
            (true, Some("all")) => self.preview(app, ctx, true),
            (true, Some("one")) | (false, _) => self.preview(app, ctx, false),
            _ => {
                self.ask_scope = true;
                Ok(())
            }
        }
    }

    fn poll(&mut self, app: &FigApp, ctx: &Context) -> Result<(), String> {
        let Some((kind, result)) = self.pending.as_ref().and_then(|task| task.poll().map(|r| (task.kind, r))) else { return Ok(()) };
        self.pending = None;
        let reply = result?;
        match kind {
            Job::Inspect => self.map = reply,
            Job::Plan => self.proposal(app, ctx, &reply)?,
            Job::Preview => self.images = Some(jobs::pictures(ctx, &reply)?),
            Job::Apply => {
                if reply["undo"].is_null() {
                    return Err(tr("Agent unavailable. Try again.").into());
                }
                self.receipt = Some(Receipt::React(reply["undo"].clone()));
            }
            Job::Undo => *self = Self::default(),
        }
        Ok(())
    }

    fn apply(&mut self, app: &mut FigApp, ctx: &Context) -> Result<(), String> {
        if self.ask_scope || self.pending.is_some() || self.receipt.is_some() || self.document != document(app) {
            return Err(tr("Draft changed. Select the layer again.").into());
        }
        if self.board.is_some() {
            if self.images.is_none() {
                return Err(tr("No supported edits for this layer.").into());
            }
            return self.worker(app, ctx, Job::Apply);
        }
        let target = self.selected.as_ref().ok_or(tr("Choose an editable layer."))?;
        self.receipt = Some(Receipt::Native(native::apply(app, target, &self.edits, self.all)?));
        Ok(())
    }
    fn undo(&mut self, app: &mut FigApp, ctx: &Context) -> Result<(), String> {
        match &self.receipt {
            Some(Receipt::Native(r)) => {
                native::undo(app, r)?;
                *self = Self::default();
                Ok(())
            }
            Some(Receipt::React(_)) => self.worker(app, ctx, Job::Undo),
            None => Ok(()),
        }
    }
}

pub(crate) fn leave(app: &mut FigApp) {
    if !app.ui.agent_comment.writing() {
        app.ui.agent_comment = State::default();
    }
}
fn toggle(app: &mut FigApp) {
    if app.ui.agent_comment.active() {
        leave(app);
        return;
    }
    let Some(scope) = document(app) else {
        app.toast(tr("Open a writable Design copy first."));
        return;
    };
    crate::toolbar::choose(app, ToolId::Move);
    app.ui.comments.close();
    app.ui.agent_comment.document = Some(scope);
    app.ui.nav.go(crate::a11y::Region::Canvas);
}
pub(crate) fn capture(app: &mut FigApp) -> bool {
    if !app.ui.agent_comment.active() {
        if app.ui.agent_comment.guide && app.session.tool.tool != ToolId::Comment {
            leave(app);
        }
        return false;
    }
    if document(app) != app.ui.agent_comment.document || app.session.tool.tool != ToolId::Move {
        if app.ui.agent_comment.writing() {
            if let Some(result) = app.ui.agent_comment.pending.as_ref().and_then(Task::poll) {
                app.ui.agent_comment = State::default();
                app.toast(result.err().unwrap_or_else(|| tr("Draft updated").into()));
            }
        } else {
            leave(app);
        }
        return false;
    }
    true
}
pub(crate) fn shortcut(app: &mut FigApp, ctx: &Context) -> bool {
    if crate::a11y::blocked(app) || app.session.ds().is_ok_and(|d| d.text_edit.is_some()) {
        return false;
    }
    // Preserve Shift+C over blank space when there are team pins to toggle;
    // Option+Shift+C is unambiguous even before pointing at a layer.
    if ctx.input(|i| i.key_pressed(Key::C))
        && document(app).is_some()
        && (ctx.input_mut(|i| i.consume_key(Modifiers::ALT | Modifiers::SHIFT, Key::C))
            || ((app.ui.agent_comment.active() || target::under_pointer(app, ctx) || app.session.doc().is_ok_and(|d| d.comments.is_empty()))
                && ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::C))))
    {
        toggle(app);
        ctx.request_repaint();
        return true;
    }
    if app.ui.agent_comment.active() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::C)) {
        crate::toolbar::choose(app, ToolId::Comment);
        return true;
    }
    false
}

/// The regular Comment tool still handles pins, mentions and drag regions.
pub(crate) fn guide(app: &mut FigApp, ui: &Ui, resp: &Response) {
    let scope = document(app);
    let mut s = std::mem::take(&mut app.ui.agent_comment);
    if !s.active() && app.session.tool.tool == ToolId::Comment && scope.is_some() && !crate::a11y::blocked(app) {
        if s.document != scope {
            s = State { document: scope, guide: true, ..Default::default() };
        }
        if let Err(e) = s.poll(app, ui.ctx()) {
            s.error = e;
        }
        if app.ui.comments.open.is_none() && !app.ui.comments.dragging() {
            let pos = if let Some((x, y, _)) = &app.ui.comments.draft { Some(app.to_screen(*x, *y)) } else { resp.hover_pos() };
            if let Some(p) = pos.filter(|p| app.canvas.rect.contains(*p))
                && s.pending.is_none()
            {
                let targets = s.targets(app, ui.ctx(), p);
                if let Some(node) = targets.first() {
                    target::outline(ui, s.bounds(app, node));
                }
            }
        }
    } else if s.guide {
        s = State::default();
    }
    app.ui.agent_comment = s;
}

pub(crate) fn team_option(app: &mut FigApp, ui: &mut Ui, x: f64, y: f64, text: &str) -> bool {
    let Some(scope) = document(app) else { return false };
    if !popup::recipient(ui, false) {
        return false;
    }
    let point = app.to_screen(x, y);
    let area = app.ui.comments.draft_area;
    let mut s = std::mem::take(&mut app.ui.agent_comment);
    if !s.guide || s.document != Some(scope) {
        s = State::default();
    }
    crate::toolbar::choose(app, ToolId::Move);
    if app.session.tool.tool != ToolId::Move {
        return false;
    }
    s.guide = false;
    s.document = Some(scope);
    s.waiting = Some(point);
    s.anchor = Some((x, y));
    s.area = area;
    s.from_team = true;
    s.prompt = text.to_owned();
    app.ui.comments.close();
    app.ui.agent_comment = s;
    ui.ctx().request_repaint();
    true
}

fn back_to_team(s: &mut State, app: &mut FigApp) {
    if let Some((x, y)) = s.anchor {
        crate::toolbar::choose(app, ToolId::Comment);
        if app.session.tool.tool == ToolId::Comment {
            crate::comments::start_draft_on(app, x, y, s.area);
            if let Some(d) = &mut app.ui.comments.draft {
                d.2 = std::mem::take(&mut s.prompt);
            }
            *s = State::default();
        }
    }
}

pub(crate) fn show(app: &mut FigApp, ui: &mut Ui, resp: &Response) {
    let ctx = ui.ctx();
    let mut s = std::mem::take(&mut app.ui.agent_comment);
    if let Err(e) = s.poll(app, ctx) {
        s.error = e;
    }
    if s.active() && s.receipt.is_none() && !s.writing() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        s = State::default();
    }
    if s.active() && !crate::a11y::blocked(app) {
        if s.selected.is_none() {
            s.point(app, ui, resp);
            if s.from_team && s.pending.is_none() && s.selected.is_none() {
                let warning = if s.error.is_empty() { tr("Choose an editable layer.").to_owned() } else { s.error.clone() };
                back_to_team(&mut s, app);
                app.toast(warning);
            }
        }
        if let Some(target) = s.selected.clone() {
            let rect = s.bounds(app, &target);
            target::outline(ui, rect);
            if let Err(e) = s.popup(app, ui, &target, rect) {
                s.error = e;
            }
        }
    }
    app.ui.agent_comment = s;
}

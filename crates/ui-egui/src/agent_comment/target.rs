use super::*;
use egui::Color32;
use figcraft_engine::cmd::comment;

// Keep the canvas marker legible against its white keyline and initial in either theme.
const MARKER: Color32 = Color32::from_rgb(220, 36, 54);

pub(super) fn pin(app: &FigApp, ui: &Ui, center: Pos2) {
    let painter = ui.painter();
    let r = Rect::from_center_size(center, vec2(30., 30.));
    let corners = egui::CornerRadius { nw: 15, ne: 15, se: 15, sw: 1 };
    painter.rect_filled(r, corners, MARKER);
    painter.rect_stroke(r, corners, Stroke::new(2., Color32::WHITE), egui::StrokeKind::Inside);
    let name = comment::user_name(&app.session);
    if name != comment::DEFAULT_AUTHOR
        && let Some(initial) = figcraft_engine::live::initials(&name).chars().next()
    {
        painter.text(center, egui::Align2::CENTER_CENTER, initial.to_string(), crate::theme::semibold(14.), Color32::WHITE);
    } else {
        icons::paint(painter, r.shrink(7.), Icon::Comment, Color32::WHITE);
    }
}

pub(super) struct Board {
    id: NodeId,
    pub root: PathBuf,
    pub file: String,
}

fn frame(app: &FigApp, id: NodeId) -> Option<Rect> {
    let ds = app.session.ds().ok()?;
    let n = ds.doc.node(id)?;
    let [a, b, c, d, _, _] = n.transform.as_coeffs();
    if a <= 0. || d <= 0. || b.abs() > 1e-6 || c.abs() > 1e-6 {
        return None;
    }
    let r = ds.doc.world_bounds(id)?;
    let rect = Rect::from_min_max(app.to_screen(r.x0, r.y0), app.to_screen(r.x1, r.y1));
    (rect.is_finite() && rect.is_positive()).then_some(rect)
}

impl Board {
    pub fn valid(&self, app: &FigApp) -> bool {
        frame(app, self.id).is_some() && code_preview::comment_source(app, self.id).is_some_and(|(root, file)| root == self.root && file == self.file)
    }
}

pub(super) fn rect(target: &Value) -> Rect {
    let v = |i: usize| target["rect"][i].as_f64().unwrap_or(0.) as f32;
    Rect::from_min_size(egui::pos2(v(0), v(1)), vec2(v(2), v(3)))
}

fn linked_at(app: &FigApp, pos: Pos2) -> Option<NodeId> {
    let ds = app.session.ds().ok()?;
    let id = app.session.hit_pick(&ds.doc, ds.page, app.to_page(pos), 0., true)?;
    std::iter::once(id).chain(ds.doc.ancestors(id)).find(|&id| ds.doc.node(id).is_some_and(|n| n.plugin_data.contains_key("figcraft.codePreview")))
}

fn chain(map: &Value, pos: Pos2) -> Vec<Value> {
    let Some(nodes) = map["nodes"].as_array() else { return vec![] };
    let mut node = nodes.iter().rev().find(|n| rect(n).contains(pos));
    let mut result = Vec::new();
    for _ in 0..64 {
        let Some(n) = node else { break };
        if n["allowed"].as_array().is_some_and(|v| !v.is_empty()) {
            result.push(n.clone())
        }
        if n["parent"].is_null() {
            break;
        }
        node = nodes.iter().find(|p| p["id"] == n["parent"]);
    }
    result
}

pub(super) fn outline(ui: &Ui, r: Rect) {
    let painter = ui.painter();
    let border = r.expand(1.);
    painter.rect_stroke(border, 5., Stroke::new(2.5, Color32::WHITE), egui::StrokeKind::Outside);
    painter.rect_stroke(border, 5., Stroke::new(1.5, MARKER), egui::StrokeKind::Outside);
}

impl State {
    pub(super) fn bounds(&self, app: &FigApp, node: &Value) -> Rect {
        let r = rect(node);
        if let Some(board) = &self.board
            && let Some(b) = frame(app, board.id)
        {
            return Rect::from_min_size(b.min + r.min.to_vec2() * b.size(), r.size() * b.size());
        }
        if let Some(id) = node["id"].as_u64()
            && let Ok(ds) = app.session.ds()
            && let Some(bounds) = ds.doc.world_bounds(NodeId(id))
        {
            return Rect::from_min_max(app.to_screen(bounds.x0, bounds.y0), app.to_screen(bounds.x1, bounds.y1));
        }
        r
    }

    pub(super) fn targets(&mut self, app: &FigApp, ctx: &Context, point: Pos2) -> Vec<Value> {
        let Some(id) = linked_at(app, point) else {
            self.error.clear();
            self.board = None;
            self.map = Value::Null;
            return native::hit(app, point);
        };
        if self.board.as_ref().is_none_or(|b| b.id != id) {
            let Some((root, file)) = code_preview::comment_source(app, id) else {
                self.error = tr("Open a writable Design copy first.").into();
                return vec![];
            };
            self.map = Value::Null;
            self.board = Some(Board { id, root, file });
            if let Err(e) = self.worker(app, ctx, Job::Inspect) {
                self.error = e;
            }
        }
        let Some(b) = frame(app, id) else { return vec![] };
        chain(&self.map, ((point - b.min) / b.size()).to_pos2())
    }

    pub(super) fn point(&mut self, app: &FigApp, ui: &Ui, resp: &Response) {
        let ctx = ui.ctx();
        let pos = ctx.input(|i| i.pointer.hover_pos()).filter(|p| resp.hovered() && app.canvas.rect.contains(*p));
        let click = !self.from_team && resp.clicked_by(egui::PointerButton::Primary);
        if click {
            self.waiting = pos;
        }
        let Some(point) = self.waiting.or(pos) else { return };
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        if self.pending.is_none() {
            let targets = self.targets(app, ctx, point);
            if targets.first().map(|v| &v["id"]) != self.hover.first().map(|v| &v["id"]) || self.level >= targets.len() {
                self.level = 0
            }
            self.hover = targets;
            if !self.hover.is_empty() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)) {
                self.level = (self.level + 1) % self.hover.len();
            }
            if self.pending.is_none()
                && self.waiting.take().is_some()
                && let Some(node) = self.hover.get(self.level)
            {
                if linked_at(app, point).is_none() {
                    self.board = None;
                    self.map = Value::Null;
                }
                if self.anchor.is_none() {
                    let p = app.to_page(point);
                    self.anchor = Some((p.x, p.y));
                }
                self.selected = Some(node.clone());
                self.focus = true;
                ctx.request_repaint();
                return;
            }
        }
        let t = Tokens::get(ctx);
        let label = if self.pending.is_some() {
            tr("Reading layers…").to_owned()
        } else if !self.error.is_empty() {
            self.error.clone()
        } else if let Some(node) = self.hover.get(self.level) {
            outline(ui, self.bounds(app, node));
            let name = node["label"].as_str().unwrap_or_default().chars().take(32).collect::<String>();
            if self.hover.len() > 1 { format!("{}    {}", name, tr("Tab · Parent")) } else { name }
        } else {
            tr("Select a layer to edit").to_owned()
        };
        let galley = ui.painter().layout(label, crate::theme::semibold(11.), t.text, 240.);
        let room = app.canvas.rect.shrink(3.);
        let size = galley.size() + vec2(16., 10.);
        let pill = Rect::from_min_size((point + vec2(14., 15.)).min(room.max - size).max(room.min), size);
        ui.painter().rect_filled(pill, 5., t.panel);
        ui.painter().rect_stroke(pill, 5., Stroke::new(1., t.border), egui::StrokeKind::Inside);
        ui.painter().galley(pill.min + vec2(8., 5.), galley, t.text);
    }
}

pub(super) fn under_pointer(app: &FigApp, ctx: &Context) -> bool {
    ctx.input(|i| i.pointer.hover_pos())
        .filter(|p| app.canvas.rect.contains(*p))
        .is_some_and(|p| linked_at(app, p).is_some() || !native::hit(app, p).is_empty())
}

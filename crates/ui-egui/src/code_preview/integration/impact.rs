//! A read-only camera on the existing canvas, scoped to one production offer.
mod changes;
mod compare;
mod grid;
mod images;
mod pixels;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Design,
    Compare,
    Production,
}
use super::{
    Action, BTreeMap, Context, Duration, FigApp, Instant, NodeId, Path, Receiver, TextureHandle, TryRecvError, Value, affected, affected::Board,
    json, mpsc, panel, run, tr, updates, workspace,
};
use crate::{icons::Icon, theme::Tokens, widgets};
use egui::{Align2, Rect, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

pub(super) struct Preview {
    row: Value,
    hashes: Value,
    boards: Vec<Board>,
    revision: u64,
    index: usize,
    all: bool,
    mode: Mode,
    split: f32,
    divider_grab: Option<f32>,
    pan_grab: Option<egui::Pos2>,
    highlights: changes::Highlights,
    fit_changes: bool,
    pan: Vec2,
    scale: f32,
    images: images::Images,
}

impl Preview {
    pub(super) fn new(app: &FigApp, row: &Value, hashes: &Value) -> Result<Self, String> {
        let ds = app.session.ds().map_err(|e| e.to_string())?;
        let boards = affected::collect(&ds.doc, row)?;
        let index = boards.iter().position(|b| b.page == ds.page).unwrap_or_default();
        Ok(Self {
            row: row.clone(),
            hashes: hashes.clone(),
            boards,
            revision: ds.revision,
            index,
            all: false,
            mode: Mode::Compare,
            split: 0.5,
            divider_grab: None,
            pan_grab: None,
            highlights: Default::default(),
            fit_changes: true,
            pan: Vec2::ZERO,
            scale: 1.,
            images: Default::default(),
        })
    }

    fn focus(&mut self, index: usize, all: bool) {
        self.highlights.selected = None;
        self.divider_grab = None;
        self.pan_grab = None;
        self.index = index;
        self.all = all;
        self.scale = 1.;
        self.pan = Vec2::ZERO;
    }

    fn step(&mut self, forward: bool) {
        let len = self.boards.len();
        let page = self.boards[self.index].page;
        let next = match (self.all, forward) {
            (true, _) if self.mode == Mode::Compare => {
                if forward {
                    0
                } else {
                    len - 1
                }
            }
            (true, true) => self.boards.iter().position(|b| b.page == page).unwrap_or_default(),
            (true, false) => self.boards.iter().rposition(|b| b.page == page).unwrap_or_default(),
            (false, true) => (self.index + 1) % len,
            (false, false) => (self.index + len - 1) % len,
        };
        self.focus(next, false);
    }

    fn bounds(&self) -> Rect {
        let current = &self.boards[self.index];
        if !self.all {
            return current.rect;
        }
        self.boards.iter().filter(|b| b.page == current.page).fold(current.rect, |r, b| r.union(b.rect))
    }

    fn canvas(&mut self, app: &mut FigApp, ui: &mut Ui, area: Rect, t: &Tokens) {
        if self.mode == Mode::Compare {
            if self.all {
                self.overview(ui, area, t);
            } else {
                self.compare(ui, area, t);
            }
            return;
        }
        let page = self.boards[self.index].page;
        let bounds = self.bounds();
        let fit = ((area.width() - 88.) / bounds.width()).min((area.height() - 72.) / bounds.height()).max(0.001);
        self.gestures(ui, &[area]);
        let zoom = fit * self.scale;
        let center = bounds.center() - self.pan / zoom;
        let mut background = ui.new_child(egui::UiBuilder::new().id_salt("impact_page").max_rect(area));
        background.set_clip_rect(area);
        crate::canvas::review_page(app, &mut background, page, center, zoom);
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0., t.canvas.gamma_multiply(0.68));
        let accent = crate::theme::canvas_accent(ui.ctx());
        let mut clicked = None;
        for (index, b) in self.boards.iter().enumerate().filter(|(i, b)| b.page == page && (self.all || *i == self.index)) {
            let r = Rect::from_min_size(area.center() + (b.rect.min - center) * zoom, b.rect.size() * zoom);
            if !r.intersects(area) {
                continue;
            }
            let hit = ui.interact(r.intersect(area), ui.scope_id().with(("impact_board", b.id.0)), egui::Sense::click()).on_hover_text(&b.name);
            crate::a11y::button(&hit, &b.name);
            if hit.clicked() {
                clicked = Some(index);
            }
            if let Some(pair) = self.images.frames.get(&b.file) {
                pair.paint(&painter, r, self.mode == Mode::Production, t, &self.highlights);
            } else if self.mode == Mode::Production {
                painter.rect_filled(r, 0., t.panel);
                painter.text(r.center(), Align2::CENTER_CENTER, tr("Loading production…"), crate::theme::regular(12.), t.text_secondary);
            }
            painter.rect_stroke(r, 1., Stroke::new(if hit.hovered() { 3. } else { 1.5 }, accent), StrokeKind::Outside);
            let label = Rect::from_min_size(r.left_top() - vec2(0., 21.), vec2(r.width(), 19.));
            painter.with_clip_rect(label.intersect(area)).text(label.left_center(), Align2::LEFT_CENTER, &b.name, crate::theme::regular(12.), t.text);
        }
        if let Some(index) = clicked {
            self.focus(index, false);
        }
    }

    fn heading(&mut self, ui: &mut Ui, close: &mut bool) {
        ui.spacing_mut().interact_size.y = 28.;
        ui.horizontal(|ui| {
            *close |= widgets::icon_button(ui, Icon::Close, tr("Close preview"));
            ui.strong(self.row["component"].as_str().unwrap_or_default());
            ui.separator();
            if self.mode == Mode::Compare {
                self.change_controls(ui);
                ui.separator();
            }
            let current = &self.boards[self.index];
            let mut go = None;
            egui::ComboBox::from_id_salt("impact_page_list")
                .width((ui.available_width() * 0.4).clamp(108., 270.))
                .truncate()
                .selected_text(&current.page_name)
                .show_ui(ui, |ui| {
                    for (i, b) in self.boards.iter().enumerate() {
                        if i > 0 && self.boards[i - 1].page == b.page {
                            continue;
                        }
                        let count = self.boards[i..].iter().take_while(|other| other.page == b.page).count();
                        if ui.selectable_label(b.page == current.page, format!("{} · {count}", b.page_name)).clicked() {
                            go = Some(i);
                        }
                    }
                });
            if let Some(i) = go {
                self.focus(i, self.mode != Mode::Compare);
            }
            let b = &self.boards[self.index];
            if !self.images.error.is_empty() {
                ui.label(&self.images.error);
            } else if !self.images.frames.contains_key(&b.file) {
                ui.spinner();
                ui.label(tr("Preparing preview…"));
            } else {
                let value = match self.mode {
                    Mode::Design => &self.images.draft_value,
                    Mode::Production => self.row["code"].as_str().unwrap_or_default(),
                    Mode::Compare if self.all => tr("All affected artboards"),
                    Mode::Compare => &b.name,
                };
                ui.add(egui::Label::new(value).truncate()).on_hover_text(value);
            }
        });
    }

    fn bar(&mut self, ui: &mut Ui, status: &str, enabled: bool) -> Option<&'static str> {
        let mut choice = None;
        ui.spacing_mut().interact_size.y = 28.;
        ui.horizontal_wrapped(|ui| {
            if widgets::icon_button(ui, Icon::ChevronLeft, tr("Previous artboard")) {
                self.step(false)
            }
            let page = self.boards[self.index].page;
            let total = self.boards.len();
            let count = if self.mode == Mode::Compare { total } else { self.boards.iter().filter(|b| b.page == page).count() };
            ui.label(if self.all { format!("{count} / {total}") } else { format!("{} / {total}", self.index + 1) });
            if widgets::icon_button(ui, Icon::ChevronRight, tr("Next artboard")) {
                self.step(true)
            }
            let label = if count == total { format!("{} {count}", tr("All")) } else { format!("{} ({count})", tr("All on page")) };
            if Action::Toggle(self.all).button(ui, &label).clicked() {
                self.focus(self.index, true);
            }
            ui.separator();
            let previous = self.mode;
            if Action::Toggle(self.mode == Mode::Design).button(ui, tr("Design")).clicked() {
                self.mode = Mode::Design;
            }
            let selected = self.mode == Mode::Compare;
            let compare = crate::icons::button(ui, Icon::LayoutH, 28., selected, tr("Compare"));
            crate::a11y::toggle(&compare, tr("Compare"), selected);
            if compare.clicked() {
                self.mode = Mode::Compare;
            }
            if Action::Toggle(self.mode == Mode::Production).button(ui, tr("Production")).clicked() {
                self.mode = Mode::Production;
            }
            if previous != self.mode {
                self.focus(self.index, self.all);
            }
            if self.mode == Mode::Compare {
                let active = self.highlights.selected.is_none() && !self.all && self.fit_changes && self.scale == 1. && self.pan == Vec2::ZERO;
                let label = if active { tr("Fit artboard") } else { tr("Fit changes") };
                if crate::icons::button(ui, Icon::FitContents, 28., false, label).clicked() {
                    self.fit_changes = !active;
                    self.focus(self.index, false);
                }
            }
            ui.separator();
            if status == "pending" && Action::Secondary.enabled(ui, tr("Keep Draft"), enabled).clicked() {
                choice = Some("keep");
            }
            if status != "pending" {
                ui.small(if status == "kept" { tr("Draft kept") } else { tr("Design updated") });
                if Action::Secondary.enabled(ui, tr("Undo"), enabled).clicked() {
                    choice = Some("undo");
                }
            }
            if status != "updated"
                && Action::Primary
                    .enabled(
                        ui,
                        tr("Update Design"),
                        enabled && self.images.error.is_empty() && self.boards.iter().all(|b| self.images.frames.contains_key(&b.file)),
                    )
                    .clicked()
            {
                choice = Some("update");
            }
        });
        choice
    }
}

pub(crate) fn show_preview(app: &mut FigApp, ui: &mut Ui) -> bool {
    let Some(mut preview) = app.ui.code_preview.integration.preview.take() else { return false };
    if !updates::editable(app) || app.session.tool.dev_mode || app.ui.present.is_some() || app.ui.code_preview.editor.is_some() {
        return false;
    }
    let state = &app.ui.code_preview.integration;
    let valid = state.inbox.rows.contains(&preview.row)
        && preview.hashes == state.production
        && app
            .session
            .ds()
            .is_ok_and(|ds| ds.revision == preview.revision || affected::collect(&ds.doc, &preview.row).is_ok_and(|v| v == preview.boards));
    if !valid {
        app.toast(tr("Affected artboards changed. Review the latest update."));
        app.ui.code_preview.integration.inbox.open = true;
        return false;
    }
    if let Ok(ds) = app.session.ds() {
        preview.revision = ds.revision;
    }
    let ctx = ui.ctx().clone();
    let mut close = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let adjusting = preview.mode == Mode::Compare && !preview.all && ctx.memory(|m| m.has_focus(compare::divider_id()));
    if !adjusting && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)) {
        preview.step(true);
    }
    if !adjusting && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
        preview.step(false);
    }
    let id = preview.row["id"].as_str().unwrap_or_default();
    let status = state.inbox.receipts[id].as_str().unwrap_or("pending").to_owned();
    let enabled = state.job.is_none();
    let err = state.inbox.error.clone();
    preview.images.tick(&ctx, &state.root, &preview.row, &preview.hashes, &preview.boards, preview.boards[preview.index].page);
    crate::tabs::tab_bar_locked(app, ui, true);
    let t = Tokens::get(&ctx);
    let mut action = None;
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| {
        let room = ui.max_rect();
        egui::Frame::NONE.fill(t.panel).inner_margin(10).show(ui, |ui| {
            ui.set_width(ui.available_width());
            preview.heading(ui, &mut close);
            if !err.is_empty() {
                ui.label(err);
            }
        });
        let bar = egui::Area::new(egui::Id::unique("impact_controls"))
            .order(egui::Order::Foreground)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(room.center_bottom() - vec2(0., 16.))
            .movable(false)
            .show(&ctx, |ui| {
                egui::Frame::NONE
                    .fill(t.panel)
                    .corner_radius(12)
                    .stroke(Stroke::new(1., t.border))
                    .shadow(egui::epaint::Shadow { offset: [0, 3], blur: 16, spread: 0, color: t.shadow })
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_max_width((room.width() - 48.).clamp(160., 800.));
                        action = preview.bar(ui, &status, enabled);
                    });
            });
        let mut area = ui.available_rect_before_wrap();
        area.max.y = bar.response.rect.top() - 8.;
        if area.width() > 100. && area.height() > 100. {
            preview.canvas(app, ui, area, &t);
        }
    });
    let mut state = std::mem::take(&mut app.ui.code_preview.integration);
    if let Some(action) = action {
        let row = &preview.row;
        let request = json!({"op":"draft_choice","choice":action,"previous":status,
            "root":state.root,"id":row["id"],"expected":row,"ready":row["ready"]});
        updates::submit(app, &ctx, &mut state, request);
        if action == "update" || (action == "undo" && status == "updated") {
            close = true;
            state.inbox.open = true;
        }
    }
    if !close {
        state.preview = Some(preview);
    } else {
        ctx.request_repaint();
    }
    app.ui.code_preview.integration = state;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers_drag_tests::Ui as Harness;
    use egui::{Event, Key};
    use figcraft_engine::Session;
    use std::{collections::BTreeSet, path::PathBuf};

    #[test]
    fn large_pair_uses_resized_texture_dimensions() {
        let mut bytes = std::io::Cursor::new(Vec::new());
        let img = image::RgbImage::new(120, 60);
        img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let texture = panel::preview_texture(&Context::default(), bytes.get_ref(), 40).unwrap();
        let [w, h] = texture.size();
        assert!(w <= 40 && w == 2 * h && h > 0);
    }

    fn key(ui: &mut Harness, key: Key) {
        let k = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        ui.frame(vec![k(true), k(false)]);
    }

    fn texture(out: &egui::FullOutput, id: egui::TextureId) -> (Rect, Rect) {
        out.shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id == id => Some((mesh.calc_bounds(), shape.clip_rect)),
                _ => None,
            })
            .expect("missing comparison image")
    }

    fn verify_pair(out: &egui::FullOutput, pair: &images::Pair) {
        let (left, lc) = texture(out, pair.design.id());
        let (right, rc) = texture(out, pair.production.id());
        let a = left.intersect(lc);
        let b = right.intersect(rc);
        assert!(a.is_positive() && b.is_positive() && a.right() < b.left());
        assert!((left.size() - right.size()).length() < 0.01);
        assert!((left.top() - right.top()).abs() < 0.01);
        for (frame, clip, boxes) in [(left, lc, &pair.draft_boxes), (right, rc, &pair.live_boxes)] {
            for rect in boxes {
                let visible = Rect::from_min_size(frame.min + rect.min.to_vec2() * frame.size(), rect.size() * frame.size());
                assert!(clip.contains_rect(visible), "highlight clipped: {visible:?} {clip:?}");
            }
        }
    }

    fn verify_changes(ui: &mut Harness) {
        use changes::Kind;
        let v = ui.app.ui.code_preview.integration.preview.as_mut().unwrap();
        v.focus(0, false);
        for pair in v.images.frames.values() {
            let kinds: Vec<_> = pair.changes.iter().map(|c| c.kind).collect();
            assert_eq!(kinds, [Kind::Remove, Kind::Add, Kind::Move]);
            let (removed, added, moved) = (&pair.changes[0], &pair.changes[1], &pair.changes[2]);
            assert!(removed.production.is_empty() && added.design.is_empty());
            assert!(removed.design[0].width() < pair.draft_boxes[0].width());
            assert!(added.production[0].left() > pair.live_boxes[0].left());
            assert!(moved.production[0].left() > moved.design[0].left());
        }
        let normal = ui.frame_output(vec![]);
        let v = ui.app.ui.code_preview.integration.preview.as_ref().unwrap();
        let pair = &v.images.frames[&v.boards[0].file];
        let frame = texture(&normal, pair.design.id()).0;
        let change = &pair.changes[2];
        let point = compare::project(frame, change.design[0]).center();
        let detail = change.detail.clone();
        let hovered = ui.frame_output(vec![Event::PointerMoved(point)]);
        assert!(hovered.shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==detail)));
        let mut seen = BTreeSet::new();
        for _ in 0..18 {
            ui.app.ui.code_preview.integration.preview.as_mut().unwrap().change_step(true);
            let output = ui.frame_output(vec![]);
            let v = ui.app.ui.code_preview.integration.preview.as_ref().unwrap();
            let i = v.highlights.selected.unwrap();
            assert!(seen.insert((v.index, i)));
            let pair = &v.images.frames[&v.boards[v.index].file];
            let c = &pair.changes[i];
            for (tex, boxes) in [(&pair.design, &c.design), (&pair.production, &c.production)] {
                let (frame, clip) = texture(&output, tex.id());
                for r in boxes {
                    let point = compare::project(frame, *r);
                    assert!(clip.contains_rect(point));
                    assert!(output.shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Rect(rect) if rect.rect==point && rect.fill.a()>0)));
                }
            }
        }
        let v = ui.app.ui.code_preview.integration.preview.as_mut().unwrap();
        v.change_step(true);
        assert_eq!((v.index, v.highlights.selected), (0, Some(0)));
        v.change_step(false);
        assert_eq!((v.index, v.highlights.selected), (5, Some(2)));
        v.highlights.hidden = true;
        let unmarked = ui.frame_output(vec![]);
        let v = ui.app.ui.code_preview.integration.preview.as_mut().unwrap();
        let pair = &v.images.frames[&v.boards[5].file];
        let (frame, _) = texture(&unmarked, pair.production.id());
        let point = compare::project(frame, pair.changes[2].production[0]);
        assert!(!unmarked.shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Rect(rect) if rect.rect==point)));
        v.highlights.hidden = false;
        v.focus(5, true);
        v.change_step(true);
        assert_eq!((v.index, v.highlights.selected), (0, Some(0)));
        v.focus(0, true);
        v.change_step(false);
        assert_eq!((v.index, v.highlights.selected), (5, Some(2)));
        v.focus(0, false);
        eprintln!("Verified 18 selected changes, clipped highlights, no duplicate pixels, hide, wrap and reverse");
    }

    fn verify_interactions(ui: &mut Harness) {
        let v = ui.app.ui.code_preview.integration.preview.as_mut().unwrap();
        v.focus(0, true);
        let grid = ui.frame_output(vec![]);
        let v = ui.app.ui.code_preview.integration.preview.as_ref().unwrap();
        for pair in v.images.frames.values() {
            verify_pair(&grid, pair);
        }
        let pair = &v.images.frames[&v.boards[0].file];
        let (left, right) = (pair.design.id(), pair.production.id());
        let card = texture(&grid, right).0.center();
        ui.button(card, true);
        ui.button(card, false);
        let out = ui.frame_output(vec![]);
        let v = ui.app.ui.code_preview.integration.preview.as_ref().unwrap();
        assert!(!v.all && v.index == 0);
        let (a, lc) = texture(&out, left);
        let (b, rc) = texture(&out, right);
        assert!(a.top() <= lc.top() + (lc.height() - a.height()).max(0.) * 0.5 + lc.height() * 0.05);
        let from = lc.center();
        let to = from + vec2(30., 19.);
        ui.drag_to(from, to);
        ui.button(to, false);
        let pan = ui.frame_output(vec![]);
        let delta = texture(&pan, left).0.min - a.min;
        assert!(delta.length() > 10. && (texture(&pan, right).0.min - b.min - delta).length() < 0.1);
        ui.button(rc.center(), true);
        ui.button(rc.center() - delta, false);
        let returned = ui.frame_output(vec![]);
        assert!((texture(&returned, left).0.min - a.min).length() < 0.1 && (texture(&returned, right).0.min - b.min).length() < 0.1);
        let zoom = ui.frame_output(vec![Event::PointerMoved(rc.center()), Event::Zoom(1.3)]);
        let w = texture(&zoom, right).0.width();
        assert!(w > b.width() && (texture(&zoom, left).0.width() - w).abs() < 0.01);
        let divider = lc.right_center().lerp(rc.left_center(), 0.5);
        let moved = divider + vec2(150., 0.);
        ui.button(divider, true);
        ui.button(moved, false);
        assert!(ui.app.ui.code_preview.integration.preview.as_ref().unwrap().split > 0.5, "fast release lost");
        ui.app.ui.code_preview.integration.preview.as_mut().unwrap().split = 0.5;
        ui.frame(vec![]);
        ui.drag_to(divider, moved);
        ui.button(moved, false);
        let resized = ui.frame_output(vec![]);
        assert!(texture(&resized, left).1.width() > lc.width() && texture(&resized, right).1.width() < rc.width());
        let v = ui.app.ui.code_preview.integration.preview.as_mut().unwrap();
        v.focus(0, false);
        v.fit_changes = false;
        let full = ui.frame_output(vec![]);
        assert!(texture(&full, left).0.width() < a.width());
        ui.app.ui.code_preview.integration.preview.as_mut().unwrap().fit_changes = true;
        eprintln!("Verified 6 simultaneous pairs, pointer selection, linked pan and zoom, divider resize and fit");
    }

    #[test]
    fn preview_crosses_pages_and_restores_the_camera_without_editing() {
        let Some(root) = std::env::var_os("FIGCRAFT_IMPACT_COPY").map(PathBuf::from) else { return };
        let mut ui = Harness::new(Session::empty());
        ui.app.set_design_folder(root.parent().unwrap().to_owned());
        ui.app.session.execute("file.open", &json!({"path":root.join("Project.figcraft")})).unwrap();
        ui.app.ui.home = false;
        for _ in 0..4 {
            ui.frame(vec![]);
        }
        let ds = ui.app.session.ds().unwrap();
        assert_eq!(ds.doc.nodes().filter(|n| n.plugin_data.contains_key("figcraft.codePreview")).count(), 485);
        let before = (ds.page, ds.view.clone(), ds.selection.clone(), ds.doc.clone());
        let state = &ui.app.ui.code_preview.integration;
        let preview = Preview::new(&ui.app, &state.inbox.rows[0], &state.production).unwrap();
        assert_eq!(preview.boards.len(), 6);
        ui.app.ui.code_preview.integration.preview = Some(preview);
        ui.app.ui.code_preview.integration.inbox.open = false;
        for _ in 0..1000 {
            ui.frame(vec![]);
            let view = ui.app.ui.code_preview.integration.preview.as_ref().unwrap();
            assert!(view.images.error.is_empty(), "{}", view.images.error);
            if view.images.frames.len() == 6 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(ui.app.ui.code_preview.integration.preview.as_ref().unwrap().mode, Mode::Compare);
        verify_changes(&mut ui);
        verify_interactions(&mut ui);
        let mut visited = BTreeSet::new();
        let mut pages = BTreeSet::new();
        for _ in 0..6 {
            let output = ui.frame_output(vec![]);
            let v = ui.app.ui.code_preview.integration.preview.as_ref().unwrap();
            let b = &v.boards[v.index];
            let pair = &v.images.frames[&b.file];
            assert!(!pair.draft_boxes.is_empty() && pair.draft_boxes.len() == pair.live_boxes.len());
            assert!(pair.live_boxes[0].width() > pair.draft_boxes[0].width());
            assert_eq!(v.bounds(), b.rect);
            visited.insert(b.id);
            pages.insert(b.page);
            verify_pair(&output, pair);
            for mode in [Mode::Production, Mode::Design, Mode::Compare] {
                ui.app.ui.code_preview.integration.preview.as_mut().unwrap().mode = mode;
                ui.frame(vec![]);
            }
            key(&mut ui, Key::ArrowRight);
        }
        assert_eq!(visited.len(), 6);
        assert_eq!(pages.len(), if std::env::var_os("FIGCRAFT_SPLIT_PAGES").is_some() { 2 } else { 1 });
        key(&mut ui, Key::ArrowLeft);
        assert_eq!(ui.app.ui.code_preview.integration.preview.as_ref().unwrap().index, 5);
        key(&mut ui, Key::Escape);
        assert!(ui.app.ui.code_preview.integration.preview.is_none());
        ui.frame(vec![]);
        let ds = ui.app.session.ds().unwrap();
        assert_eq!((ds.page, &ds.view, &ds.selection), (before.0, &before.1, &before.2));
        assert!(std::sync::Arc::ptr_eq(&ds.doc, &before.3));
        eprintln!("Verified all three modes on {} frames across {} pages, unchanged document, selection and viewport", visited.len(), pages.len());
    }
}

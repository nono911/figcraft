//! The active source layer tree is projected onto its original page rectangle.
//! All other frames keep using the native page renderer and its shared cover cache.
use super::{Active, BINDING, Session, begin, binding, react_project};
use crate::{FigApp, i18n::tr, theme::Tokens};
use egui::{Context, Pos2, Rect, Ui, pos2, vec2};
use figcraft_doc::NodeId;
use serde_json::{Value, json};

pub(super) struct Board {
    id: NodeId,
    page: NodeId,
    pick: Option<([f32; 2], bool)>,
    fit: bool,
}
pub(in crate::code_preview) struct Page<'a> {
    app: &'a mut FigApp,
    state: &'a mut Board,
}

fn bounds(app: &FigApp, id: NodeId) -> Option<figcraft_geom::Rect> {
    let ds = app.session.ds().ok()?;
    let n = ds.doc.node(id)?;
    let [a, b, c, d, _, _] = n.transform.as_coeffs();
    if n.parent != Some(ds.page)
        || n.locked
        || !n.visible
        || !n.plugin_data.contains_key(BINDING)
        || a <= 0.
        || d <= 0.
        || b.abs() > 1e-6
        || c.abs() > 1e-6
    {
        return None;
    }
    let r = ds.doc.world_bounds(id)?;
    (r.width() > 0. && r.height() > 0. && r.is_finite()).then_some(r)
}

fn screen(app: &FigApp, id: NodeId) -> Option<Rect> {
    let r = bounds(app, id)?;
    Some(Rect::from_min_max(app.to_screen(r.x0, r.y0), app.to_screen(r.x1, r.y1)))
}
fn locate(app: &FigApp, point: Pos2) -> Option<(NodeId, [f32; 2])> {
    let ds = app.session.ds().ok()?;
    if !app.canvas.rect.contains(point) {
        return None;
    }
    ds.doc.node(ds.page)?.children.iter().rev().find_map(|&id| {
        let r = screen(app, id)?;
        if !r.contains(point) {
            return None;
        }
        Some((id, [(point.x - r.min.x) / r.width(), (point.y - r.min.y) / r.height()]))
    })
}

pub(crate) fn open_at(app: &mut FigApp, ctx: &Context, point: Pos2) -> bool {
    if app.session.tool.tool != figcraft_engine::ToolId::Move
        || app.ui.view_only.is_some()
        || app.session.tool.dev_mode
        || app.session.ds().ok().is_none_or(|d| d.preview.is_some())
    {
        return false;
    }
    let Some((id, at)) = locate(app, point) else { return false };
    let Some(link) = binding(app, id) else { return false };
    let source = Active::new(link).source;
    let pick = Some((at, true));
    if let Some(root) = app.ui.code_preview.sources.get(&source) {
        if !react_project(root) {
            return false;
        }
        if let Err(e) = open_connected(app, ctx, id, pick) {
            app.toast(e);
        }
    } else {
        let owner = app.session.ds().ok().map(|d| d.uid);
        let ctx = ctx.clone();
        app.pick_folder(tr("Choose the linked project folder"), move |app, folder| {
            if owner != app.session.ds().ok().map(|d| d.uid) || !super::verified(&folder, &source) || bounds(app, id).is_none() {
                app.show_error(tr("Choose the original source folder for this document.").to_owned());
                return;
            }
            super::super::link(app, source, folder);
            if let Err(e) = open_connected(app, &ctx, id, pick) {
                app.show_error(e);
            }
        });
    }
    true
}

pub(super) fn open_connected(app: &mut FigApp, ctx: &Context, id: NodeId, pick: Option<([f32; 2], bool)>) -> Result<(), String> {
    let board = Active::new(binding(app, id).ok_or("Missing frame")?);
    if app.ui.code_preview.sources.get(&board.source).is_some_and(|r| react_project(r)) && bounds(app, id).is_some() {
        let fit = app.session.ds().is_ok_and(|d| d.view.zoom < 0.22);
        activate(app, ctx, id, pick, fit)
    } else {
        begin(app, ctx, id)
    }
}

pub(super) fn activate(app: &mut FigApp, ctx: &Context, id: NodeId, pick: Option<([f32; 2], bool)>, fit: bool) -> Result<(), String> {
    let ds = app.session.ds().map_err(|e| e.to_string())?;
    let page = ds.page;
    if !app.ui.code_preview.overviews.contains_key(&ds.uid) || ds.preview.is_some() || bounds(app, id).is_none() {
        return Err(tr("Select an unlocked, linked frame on this page.").to_owned());
    }
    let board = Active::new(binding(app, id).ok_or("Missing frame")?);
    if !app.ui.code_preview.sources.get(&board.source).is_some_and(|p| react_project(p)) {
        return Err(tr("Connect the original project folder first.").to_owned());
    }
    begin(app, ctx, id)?;
    if let Some(s) = app.ui.code_preview.editor.as_mut() {
        s.inline = Some(Board { id, page, pick, fit });
        s.data["unified"] = json!(true);
    }
    app.run("select.set", json!({"ids":[id.0]}));
    Ok(())
}

pub(super) fn switch(app: &mut FigApp, ctx: &Context, a: &Value) -> Result<(), String> {
    let id = NodeId(a["id"].as_u64().ok_or("Missing board")?);
    if app.ui.code_preview.editor.as_ref().is_none_or(|s| s.pending || s.view.dirty()) {
        return Err(tr("Finish editing before switching frames.").to_owned());
    }
    if a["kind"] == "switchPage" {
        app.run("page.select", json!({"id":id.0})).ok_or("Could not change page")?;
        super::act(app, json!({"kind":"close"}))?;
        return Ok(());
    }
    let pick = a["pick"][0].as_f64().zip(a["pick"][1].as_f64()).map(|(x, y)| ([x as f32, y as f32], a["double"] == true));
    activate(app, ctx, id, pick, a["fit"] == true)
}

pub(super) fn show(app: &mut FigApp, ui: &mut Ui, s: &mut Session) -> Option<Value> {
    // Block tab changes during a draft while keeping the strip and canvas stationary.
    crate::tabs::tab_bar_locked(app, ui, s.pending || s.view.dirty());
    if !s.valid(app) {
        return Some(json!({"kind":"close"}));
    }
    let state = s.inline.as_mut()?;
    if app.session.ds().ok().is_none_or(|d| d.page != state.page) || bounds(app, state.id).is_none() {
        return Some(json!({"kind":"close"}));
    }
    egui::CentralPanel::default()
        .show(ui, |ui| s.view.draw_page(ui, s.texture.as_ref(), &s.data, s.pending, s.error.as_deref(), Some(Page { app, state }), None))
        .inner
}

impl Page<'_> {
    pub(in crate::code_preview) fn zoom(&self) -> f32 {
        self.app.session.ds().map_or(1., |d| d.view.zoom as f32)
    }

    pub(in crate::code_preview) fn navigator(&self, ui: &mut Ui, enabled: bool) -> Option<Value> {
        let ds = self.app.session.ds().ok()?;
        let doc = &ds.doc;
        let mut action = None;
        ui.add_enabled_ui(enabled, |ui| {
            for (key, active, items, kind) in [
                ("Page", ds.page, doc.pages.as_slice(), "switchPage"),
                ("Frame", self.state.id, doc.node(ds.page).map(|n| n.children.as_slice()).unwrap_or_default(), "switchBoard"),
            ] {
                let Some(current) = doc.node(active) else { continue };
                ui.horizontal(|ui| {
                    ui.add_sized([43., 24.], egui::Label::new(egui::RichText::new(tr(key)).small()).truncate());
                    egui::ComboBox::from_id_salt(key).width(ui.available_width()).truncate().selected_text(&current.name).show_ui(ui, |ui| {
                        for &item in items {
                            let Some(n) = doc.node(item) else { continue };
                            if key == "Frame" && bounds(self.app, item).is_none() {
                                continue;
                            }
                            if ui.selectable_label(item == active, &n.name).clicked() && item != active {
                                action = Some(json!({"kind":kind,"id":item.0,"fit":true}));
                            }
                        }
                    });
                });
            }
        });
        ui.separator();
        action
    }

    pub(in crate::code_preview) fn background(&mut self, ui: &mut Ui, zoom: Option<f32>, navigate: bool) -> Rect {
        let app = &mut self.app;
        let room = ui.clip_rect();
        let mut background = ui.new_child(egui::UiBuilder::new().max_rect(room).id_salt("linked_page"));
        if navigate {
            crate::canvas::input::linked_navigation(app, &background);
        }
        let fit = std::mem::take(&mut self.state.fit);
        if let Ok(ds) = app.session.ds_mut() {
            ds.view.bottom_inset = 0.;
            if fit || zoom.is_some() {
                if fit {
                    ds.zoom_to_selection();
                } else if let Some(z) = zoom.filter(|v| *v > 0.) {
                    ds.view.set_zoom_at(f64::from(z), (ds.view.cx, ds.view.cy));
                } else {
                    ds.zoom_to_fit();
                }
                ds.revision += 1;
                ui.ctx().request_repaint();
            }
        }
        crate::canvas::linked_page(app, &mut background);
        let t = Tokens::get(ui.ctx());
        let active = screen(app, self.state.id).unwrap_or(Rect::ZERO);
        if let Ok(ds) = app.session.ds()
            && let Some(n) = ds.doc.node(ds.page)
        {
            let painter = ui.painter_at(room);
            for &id in &n.children {
                let Some(rect) = screen(app, id).filter(|r| r.expand(24.).intersects(room)) else { continue };
                let Some(node) = ds.doc.node(id) else { continue };
                let color = if id == self.state.id {
                    crate::theme::canvas_accent(ui.ctx())
                } else {
                    crate::theme::text_ink(t.text_secondary, crate::theme::canvas_page(ui.ctx()))
                };
                let label = rect.left_top() - vec2(0., 19.);
                let galley = painter.layout(node.name.clone(), egui::TextStyle::Small.resolve(ui.style()), color, rect.width().max(12.));
                painter.with_clip_rect(Rect::from_min_size(label, vec2(rect.width(), 17.)).intersect(room)).galley(label, galley, color);
                if id == self.state.id {
                    painter.rect_stroke(rect, 0., egui::Stroke::new(1., color), egui::StrokeKind::Outside);
                }
            }
        }
        active
    }

    pub(in crate::code_preview) fn detail(&mut self, ui: &Ui, revision: Option<&str>) -> crate::code_preview::sharp::Detail {
        crate::code_preview::sharp::draw(self.app, ui.painter(), Some((self.state.id, revision)))
    }
    pub(in crate::code_preview) fn take_pick(&mut self, rect: Rect) -> Option<(Pos2, bool)> {
        let ([x, y], double) = self.state.pick.take()?;
        Some((rect.min + vec2(x * rect.width(), y * rect.height()), double))
    }
    pub(in crate::code_preview) fn navigation(&self, ui: &Ui, active: Rect) -> Option<Value> {
        if egui::Popup::is_any_open(ui.ctx()) {
            return None;
        }
        if !ui.ctx().text_edit_focused() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return Some(json!({"kind":"close"}));
        }
        let (p, double) = ui.input(|i| {
            let ptr = &i.pointer;
            (
                ptr.interact_pos().filter(|_| ptr.primary_clicked() && !i.key_down(egui::Key::Space)),
                ptr.button_double_clicked(egui::PointerButton::Primary),
            )
        });
        let p = p.filter(|p| ui.clip_rect().contains(*p) && !active.expand(5.).contains(*p) && ui.ctx().layer_id_at(*p) == Some(ui.layer_id()))?;
        if let Some((id, at)) = locate(self.app, p) {
            return Some(json!({"kind":"switchBoard","id":id.0,"pick":at,"double":double,"fit":double && self.zoom()<0.22}));
        }
        Some(json!({"kind":"close"}))
    }

    pub(in crate::code_preview) fn show_drop_target(&self, ui: &Ui) {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos())
            && let Some((id, _)) = locate(self.app, pos)
            && id != self.state.id
            && let Some(rect) = screen(self.app, id)
        {
            ui.painter().rect_stroke(rect, 0., egui::Stroke::new(2., Tokens::get(ui.ctx()).accent_strong), egui::StrokeKind::Inside);
        }
    }
    pub(in crate::code_preview) fn cross_drop(&self, action: &Value) -> Option<Value> {
        let p = pos2(action["pos"][0].as_f64()? as f32, action["pos"][1].as_f64()? as f32);
        let (id, [x, y]) = locate(self.app, p)?;
        if id == self.state.id {
            return None;
        }
        let target = Active::new(binding(self.app, id)?);
        let source = Active::new(binding(self.app, self.state.id)?);
        if source.source != target.source || target.file == source.file {
            return None;
        }
        Some(json!({"kind":"moveAcross","id":action["id"],"mode":action["mode"],"revision":action["revision"],
            "targetBoard":target.file,"targetPoint":[x*target.full_size[0] as f32,y*target.full_size[1] as f32]}))
    }
}

#[cfg(test)]
mod tests;

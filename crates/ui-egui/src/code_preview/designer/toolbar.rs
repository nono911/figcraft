use super::{CanvasMode, Designer};
use crate::{
    code_preview::toolbar::{bar, choice, divider, icon, row, title},
    i18n::tr,
    icons::{self, Icon},
    theme::Tokens,
};
use egui::{Rect, Ui, pos2, vec2};
use serde_json::{Value, json};

impl Designer {
    fn view_zoom(&mut self, ui: &mut Ui) {
        let Some(zoom) = self.page_zoom else {
            self.canvas.zoom_controls(ui);
            return;
        };
        if icon(ui, Icon::Minus, "Zoom out", zoom > 0.02).clicked() {
            self.zoom_request = Some(zoom / 1.25);
        }
        ui.add_sized([42.0, 30.0], egui::Label::new(format!("{:.0}%", zoom * 100.)).halign(egui::Align::Center));
        if icon(ui, Icon::Plus, "Zoom in", zoom < 256.).clicked() {
            self.zoom_request = Some(zoom * 1.25);
        }
        if icon(ui, Icon::FitContents, "Fit page", true).clicked() {
            self.zoom_request = Some(0.0);
        }
    }

    pub(super) fn toolbar(&mut self, ui: &mut Ui, data: &Value, ready: bool, busy: bool, textured: bool) -> Option<Value> {
        let repository = self.react.repository;
        let component = self.react.unified && !self.component_editing.is_empty();
        let clean = !self.dirty();
        let enabled = ready && clean;
        let mut action = None;
        let rect = bar(ui);
        let w = rect.width();
        let wide = w >= 1000.0;
        let zoom = w >= 704.0;
        let history = w >= 510.0;
        let modes = self.react.canvas_tools();
        let mode_width = if wide { 116.0 } else { 34.0 };
        // Each group owns its space. Long paths cannot displace canvas controls.
        let center = Rect::from_center_size(rect.center(), vec2(if modes { 2.0 * mode_width + 8.0 } else { 0.0 }, 36.0));
        let mut left = row(ui, Rect::from_min_max(rect.min, pos2(center.left() - 4.0, rect.bottom())));
        let close = if self.page_zoom.is_some() {
            "Back to frames"
        } else if repository {
            "Close repository"
        } else {
            "Close designer"
        };
        let mut closing = false;
        if component {
            if icon(&mut left, Icon::ChevronLeft, "Back to board", enabled).clicked() {
                action = Some(json!({"kind":"backToBoard"}));
            }
        } else {
            closing = icon(&mut left, Icon::ChevronLeft, close, !busy || repository).clicked();
        }
        let (name, detail, status) = self.toolbar_status(data, ready, busy, clean, component);
        let repo_button = repository && w >= 510.0;
        let reserve = if repo_button { 100.0 } else { 68.0 };
        let width = (left.available_width() - reserve).min(240.0);
        if width >= 28.0 {
            let text = if name.is_empty() { "/" } else { &name };
            let measured = left.painter().layout_no_wrap(text.to_owned(), egui::TextStyle::Button.resolve(left.style()), left.visuals().text_color());
            title(&mut left, width.min(measured.size().x + 16.0).max(28.0), text, &detail);
        }
        if left.available_width() >= reserve - 10.0 {
            if busy {
                left.add(egui::Spinner::new().size(16.0)).on_hover_text(tr(status));
            } else {
                let t = Tokens::get(ui.ctx());
                let (r, resp) = left.allocate_exact_size(vec2(20.0, 24.0), egui::Sense::hover());
                if enabled {
                    icons::paint(left.painter(), Rect::from_center_size(r.center(), vec2(16.0, 16.0)), Icon::Check, t.success);
                } else {
                    left.painter().circle_filled(r.center(), 4.0, t.warning);
                }
                crate::a11y::label(&resp, tr(status));
                resp.on_hover_text(tr(status));
            }
        }
        if repo_button {
            let route = icon(&mut left, Icon::Board, "Route and viewport", true);
            egui::Popup::menu(&route).width(220.0).show(|ui| {
                self.routes(ui, data, enabled, &mut action);
            });
        }
        let more = icon(&mut left, Icon::Dots, "More actions", true);
        egui::Popup::menu(&more).width(240.0).show(|ui| {
            ui.label(&detail);
            ui.small(tr(status));
            ui.separator();
            if repository && !repo_button {
                self.routes(ui, data, enabled, &mut action);
                ui.separator();
            }
            if !history {
                Self::history(ui, data, enabled, &mut action);
            }
            if !zoom {
                ui.horizontal(|ui| self.view_zoom(ui));
                ui.separator();
            }
            if ui
                .add_enabled(!busy, egui::Button::new(tr(if clean { "Reload" } else { "Reload & discard" })))
                .on_hover_text(tr("Reload the current files and discard unsubmitted edits"))
                .clicked()
            {
                self.discard_draft();
                action = Some(json!({"kind":"reload"}));
                ui.close();
            }
            if !repository && !component && ui.add_enabled(enabled && textured, egui::Button::new(tr("Update cover"))).clicked() {
                action = Some(json!({"kind":"cover"}));
                ui.close();
            }
            if component && ui.add_enabled(!busy, egui::Button::new(tr(close))).clicked() {
                closing = true;
                ui.close();
            }
            if modes {
                ui.separator();
                ui.small(tr("Shift/Cmd select · Alt measure · Space drag to pan"));
            }
        });
        if closing {
            if clean {
                action = Some(json!({"kind":"close"}));
            } else {
                self.notice = Some("Apply or discard your edits before closing the designer.");
            }
        }
        if modes {
            ui.painter().rect_filled(center, 9, Tokens::get(ui.ctx()).field);
            let mut mid = row(ui, center.shrink(3.0));
            if !enabled || self.interact {
                mid.disable();
            }
            for (mode, glyph, label, help) in [
                (CanvasMode::Freeform, Icon::Move, "Freeform", "Move layers freely. Hold Alt to disable snapping."),
                (CanvasMode::Responsive, Icon::AutoLayout, "Responsive", "Reorder or reparent elements in their existing layout."),
            ] {
                let help = format!("{}\n{}", tr(label), tr(help));
                if choice(&mut mid, glyph, label, mode_width, Some(self.canvas_mode == mode), &help).clicked() {
                    self.canvas_mode = mode;
                }
            }
        }
        self.toolbar_right(ui, data, rect, center, ready, busy, clean, textured, &mut action);
        action
    }

    fn toolbar_status(&self, data: &Value, ready: bool, busy: bool, clean: bool, component: bool) -> (String, String, &'static str) {
        let repository = self.react.repository;
        let source = if self.react.source.is_empty() { &self.file } else { &self.react.source };
        let filename = source.rsplit('/').next().unwrap_or(source);
        let name = if component {
            &self.component_editing
        } else if repository {
            self.route.as_str()
        } else {
            if self.dev_mode { filename } else { super::chrome::board_name(filename) }
        };
        let kind = if repository {
            data["framework"].as_str().unwrap_or("Live repository")
        } else if self.react.enabled {
            "React source"
        } else {
            "Design source"
        };
        let detail = if self.dev_mode { format!("{}\n{}", tr(kind), source) } else { name.to_owned() };
        let status = if !self.dev_mode {
            if busy {
                "Updating…"
            } else if !clean {
                "Pending edits"
            } else if ready {
                "Synced"
            } else {
                "Not connected"
            }
        } else if busy {
            if repository && self.revision.is_empty() { "Starting development server…" } else { "Updating source…" }
        } else if !clean {
            "Unsubmitted edits"
        } else if ready {
            "Source synchronized"
        } else {
            "Source unavailable"
        };
        let title = if repository { format!("{} · {name}", tr("Live source")) } else { name.to_owned() };
        (title, detail, status)
    }

    fn toolbar_right(
        &mut self,
        ui: &mut Ui,
        data: &Value,
        rect: Rect,
        center: Rect,
        ready: bool,
        busy: bool,
        clean: bool,
        textured: bool,
        action: &mut Option<Value>,
    ) {
        let repository = self.react.repository;
        let component = self.react.unified && !self.component_editing.is_empty();
        let enabled = ready && clean;
        let can_present = !component && (repository || textured);
        let zoom = rect.width() >= 704.0;
        let history = rect.width() >= 510.0;
        let play_width = if rect.width() >= 1000.0 { 98.0 } else { 32.0 };
        let mut right_width = if history { 79.0 } else { 0.0 };
        if zoom {
            right_width += 155.0;
        }
        right_width += 32.0;
        if !component {
            right_width += play_width + 6.0;
        }
        let mut right = row(ui, Rect::from_min_max(pos2((rect.right() - right_width).max(center.right()), rect.top()), rect.max));
        if history {
            Self::history(&mut right, data, enabled, action);
            divider(&mut right);
        }
        if zoom {
            self.view_zoom(&mut right);
            divider(&mut right);
        }
        let dev = icons::button(&mut right, Icon::Code, 30.0, self.dev_mode, tr("Developer Mode"));
        crate::a11y::toggle(&dev, tr("Developer Mode"), self.dev_mode);
        if dev.clicked() {
            if repository {
                self.notice = Some("Close the live repository to leave Developer Mode.");
            } else if !clean || busy {
                self.notice = Some("Finish editing before switching modes.");
            } else {
                self.dev_mode = !self.dev_mode;
                self.show_diff = false;
                self.prototype_tab = false;
                self.interact = false;
                self.notice = None;
            }
        }
        if !component {
            right.add_space(6.0);
            let (glyph, label) = if !repository {
                (Icon::Play, "Present")
            } else if self.interact {
                (Icon::Pencil, "Design")
            } else {
                (Icon::Play, "Interact")
            };
            if !enabled || !can_present {
                right.disable();
            }
            if choice(&mut right, glyph, label, play_width, None, label).clicked() {
                if repository {
                    self.interact = !self.interact;
                    self.show_diff = false;
                } else {
                    *action = Some(json!({"kind":"present"}));
                }
            }
        }
    }

    fn history(ui: &mut Ui, data: &Value, enabled: bool, action: &mut Option<Value>) {
        for (kind, glyph, label) in [("undo", Icon::Undo, "Undo"), ("redo", Icon::Redo, "Redo")] {
            if icon(ui, glyph, label, enabled && data[kind] == true).clicked() {
                *action = Some(json!({"kind":kind}));
            }
        }
    }

    fn routes(&self, ui: &mut Ui, data: &Value, enabled: bool, action: &mut Option<Value>) {
        ui.add_enabled_ui(enabled, |ui| {
            for (label, width, height) in [("Mobile", 390, 844), ("Tablet", 768, 1024), ("Desktop", 1280, 900)] {
                if ui.selectable_label(self.viewport == [width, height], format!("{}   {} × {}", tr(label), width, height)).clicked() {
                    *action = Some(json!({"kind":"viewport","width":width,"height":height}));
                    ui.close();
                }
            }
            ui.separator();
            ui.strong(tr("Route"));
            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                for route in data["routes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if ui.selectable_label(self.route == route, route).clicked() {
                        *action = Some(json!({"kind":"route","route":route}));
                        ui.close();
                    }
                }
            });
        });
    }
}

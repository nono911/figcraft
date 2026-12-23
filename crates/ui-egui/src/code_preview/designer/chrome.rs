//! Shared panel navigation. The source inspector stays available as a
//! separate workspace so changing tabs never rewrites a layer or its draft.
use super::{Designer, Node, lookup, tr};
use crate::{
    icons::{self, Icon},
    theme::Tokens,
};
use egui::{Align2, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};
use serde_json::{Value, json};

pub(super) fn board_name(filename: &str) -> &str {
    [".dc.html", ".html", ".tsx", ".jsx"].into_iter().find_map(|ext| filename.strip_suffix(ext)).unwrap_or(filename)
}

pub(super) fn divider(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 11.0), Sense::hover());
    ui.painter().hline(r.expand(8.0).x_range(), r.center().y, Stroke::new(1.0, Tokens::get(ui.ctx()).border));
}

pub(super) fn tabs(ui: &mut Ui, second: &mut bool, first_label: &'static str, second_label: &'static str) {
    let t = Tokens::get(ui.ctx());
    let font = FontId::proportional(13.0);
    ui.spacing_mut().item_spacing.x = 3.0;
    let half = ((ui.available_width() - 3.) * 0.5).max(36.);
    for (value, key) in [(false, first_label), (true, second_label)] {
        let label = tr(key);
        let text = ui.painter().layout_no_wrap(label.into(), font.clone(), t.text);
        let (rect, resp) = ui.allocate_exact_size(vec2((text.size().x + 21.).min(half), 28.), Sense::click());
        if resp.clicked() {
            *second = value;
            resp.request_focus();
        }
        crate::a11y::toggle(&resp, label, *second == value);
        if *second == value || resp.hovered() || resp.has_focus() {
            ui.painter().rect_filled(rect, 6, if *second == value { t.field } else { t.hover });
        }
        if resp.has_focus() {
            ui.painter().rect_stroke(rect, 6, Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
        }
        ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            font.clone(),
            if *second == value { t.text } else { t.text_secondary },
        );
        if text.size().x > rect.width() {
            resp.on_hover_text(label);
        }
    }
}

fn asset(name: &str) -> (&str, Icon) {
    match name {
        "Div" => (tr("Frame"), Icon::Frame),
        "Section" => (tr("Section"), Icon::Section),
        "Span" => (tr("Text"), Icon::Text),
        "P" => (tr("Paragraph"), Icon::Text),
        "H1" => (tr("Heading"), Icon::Text),
        "H2" => (tr("Subheading"), Icon::Text),
        "Button" => (tr("Button"), Icon::Component),
        _ => (name, Icon::Component),
    }
}

impl Designer {
    pub(super) fn design_header(&mut self, ui: &mut Ui) {
        let mut prototype = self.prototype_tab;
        tabs(ui, &mut prototype, "Design", "Prototype");
        if prototype != self.prototype_tab {
            if self.dirty() {
                self.notice = Some("Finish editing before switching modes.");
            } else {
                self.prototype_tab = prototype;
            }
        }
    }

    pub(super) fn developer_header(&mut self, ui: &mut Ui) {
        if self.react.enabled {
            tabs(ui, &mut self.show_diff, "Inspect", "Source diff");
        } else {
            ui.strong(tr("Developer Mode"));
        }
    }

    pub(super) fn empty_panel(&self, ui: &mut Ui) {
        ui.add_space(6.);
        ui.strong(tr("Canvas"));
        ui.horizontal(|ui| {
            ui.label(tr("Size"));
            ui.label(format!("{} × {}", self.viewport[0], self.viewport[1]));
        });
        divider(ui);
        ui.label(tr("Select a layer to edit its properties."));
    }

    pub(super) fn prototype_panel(&mut self, ui: &mut Ui, selected: Option<&Node>, enabled: bool) -> Option<Value> {
        let mut result = None;
        egui::ScrollArea::vertical().id_salt("prototype_controls").show(ui, |ui| {
            ui.add_space(6.);
            ui.strong(tr("Preview"));
            ui.add_space(4.);
            let [w, h] = self.viewport;
            ui.horizontal(|ui| {
                ui.label(tr("Starting frame"));
                ui.add(egui::Label::new(board_name(&self.file)).truncate());
            });
            ui.small(format!("{w} × {h} px"));
            ui.add_space(6.);
            let can_play = enabled && self.component_editing.is_empty();
            let label = if self.interact {
                "Back to design"
            } else if self.react.repository {
                "Interact"
            } else {
                "Present"
            };
            if ui.add_enabled(can_play, egui::Button::new(tr(label)).min_size(vec2(ui.available_width(), 30.))).clicked() {
                if self.react.repository {
                    self.interact = !self.interact;
                    self.prototype_tab = false;
                } else {
                    result = Some(json!({"kind":"present"}));
                }
            }
            if !self.component_editing.is_empty() {
                ui.small(tr("Return to the board to start the preview."));
            }
            if !self.react.repository && !self.interact {
                divider(ui);
                ui.strong(tr("Cover"));
                ui.label(tr("Save the current frame as a static preview for this document."));
                if ui.add_enabled(can_play, egui::Button::new(tr("Update cover"))).clicked() {
                    result = Some(json!({"kind":"cover"}));
                }
            }
            if let Some(node) = selected {
                divider(ui);
                ui.strong(tr("Selection"));
                ui.add(egui::Label::new(node.design_name()).truncate());
                ui.small(tr("Use the preview to try existing interactions."));
            }
        });
        result
    }

    pub(super) fn design_library(&mut self, ui: &mut Ui, nodes: &[Node], editable: bool) -> Option<Value> {
        let t = Tokens::get(ui.ctx());
        ui.add(egui::TextEdit::singleline(&mut self.asset_query).hint_text(tr("Search components")).desired_width(f32::INFINITY));
        let target = self.selected.and_then(|id| lookup(nodes, id));
        let inside = target.is_some_and(Node::container);
        let sibling = target.is_some_and(Node::sibling_target);
        let mut position = self.insert_position.unwrap_or(if inside { "inside" } else { "after" });
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            for (key, value, available) in [("Before", "before", sibling), ("Inside", "inside", inside), ("After", "after", sibling)] {
                if ui.add_enabled(editable && available, egui::Button::selectable(position == value, tr(key))).clicked() {
                    position = value;
                    self.insert_position = Some(value);
                }
            }
        });
        ui.small(tr("Drag to the canvas or click to insert."));
        divider(ui);
        let destination = target.filter(|_| if position == "inside" { inside } else { sibling });
        let query = self.asset_query.trim().to_lowercase();
        let mut action = None;
        egui::ScrollArea::vertical().id_salt("design_assets").show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            let mut any = false;
            for item in &self.react.library {
                let (name, icon) = asset(&item.name);
                if !query.is_empty() && !name.to_lowercase().contains(&query) && !item.name.to_lowercase().contains(&query) {
                    continue;
                }
                any = true;
                ui.push_id((&item.source, &item.name), |ui| {
                    let (r, row) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 30.), if editable { Sense::click_and_drag() } else { Sense::hover() });
                    crate::a11y::button(&row, name);
                    if editable {
                        row.dnd_set_drag_payload(item.clone());
                        if row.clicked()
                            && let Some(node) = destination
                        {
                            action = Some(item.insert(node.id, position));
                        }
                    }
                    if row.hovered() || row.has_focus() {
                        ui.painter().rect_filled(r, 5, t.hover);
                    }
                    let color = if icon == Icon::Component { t.component } else { t.icon };
                    icons::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 15., r.center().y), vec2(16., 16.)), icon, color);
                    ui.painter().with_clip_rect(ui.clip_rect().intersect(r)).text(
                        pos2(r.left() + 32., r.center().y),
                        Align2::LEFT_CENTER,
                        name,
                        FontId::proportional(13.),
                        if editable { t.text } else { t.text_tertiary },
                    );
                    row.on_hover_text(name);
                });
            }
            if !any {
                ui.label(tr("No matching components."));
            }
        });
        action
    }

    pub(super) fn design_export(&self, ui: &mut Ui, node: &Node) -> Option<Value> {
        let mut result = None;
        egui::CollapsingHeader::new(tr("Export")).id_salt("design_frame_export").show(ui, |ui| {
            ui.small(tr("PNG of the visible area, including overlapping layers."));
            if ui
                .add_enabled(
                    !self.dirty() && node.rect.is_some() && self.selection.len() == 1,
                    egui::Button::new(tr("Export selection as PNG")).min_size(vec2(ui.available_width(), 28.)),
                )
                .clicked()
            {
                result = Some(json!({"kind":"exportSelection","id":node.id}));
            }
        });
        result
    }
}

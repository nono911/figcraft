mod canvas;
mod chrome;
mod design_panel;
mod geometry;
mod layer_panel;
mod model;
#[cfg(test)]
mod panel_tests;
mod properties;
mod selection;
#[cfg(test)]
mod tests;
mod toolbar;

use crate::i18n::tr;
use canvas::CanvasMode;
use egui::{Align, Layout, Rect, UiBuilder, pos2, vec2};
use model::{Draft, Node, ReactData, ancestors, lookup};
use selection::Clipboard;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};

#[derive(Default)]
pub(super) struct Designer {
    revision: String,
    nodes: Arc<Vec<Node>>,
    file: String,
    react: ReactData,
    show_diff: bool,
    dev_mode: bool,
    prototype_tab: bool,
    asset_query: String,
    selected: Option<u64>,
    selection: Vec<u64>,
    canvas_mode: CanvasMode,
    clipboard: Option<Clipboard>,
    component_editor: bool,
    component_editing: String,
    inspector: properties::Inspector,
    collapsed: HashSet<u64>,
    query: String,
    draft: Draft,
    focus_text: bool,
    canvas: canvas::Canvas,
    move_target: Option<u64>,
    submitted: Option<Value>,
    submission_done: bool,
    notice: Option<&'static str>,
    route: String,
    viewport: [u64; 2],
    show_library: bool,
    interact: bool,
    interaction_text: String,
    insert_position: Option<&'static str>,
    page_zoom: Option<f32>,
    zoom_request: Option<f32>,
}

fn viewport_size(data: &Value) -> [u64; 2] {
    let size = data.get("viewport").filter(|size| size.is_object()).unwrap_or(data);
    [size["width"].as_u64().unwrap_or_default(), size["height"].as_u64().unwrap_or_default()]
}

impl Designer {
    pub(super) fn live_repository() -> Self {
        Self { dev_mode: true, ..Self::default() }
    }

    pub(super) fn dirty(&self) -> bool {
        self.draft.dirty() || self.canvas.dragging() || self.canvas.editing_text()
    }

    pub(super) fn discard_draft(&mut self) {
        self.draft = Draft::from_node(self.selected.and_then(|id| lookup(&self.nodes, id)), &self.react);
        self.canvas.cancel_drag();
        self.canvas.cancel_text_edit();
        self.notice = None;
    }

    fn select(&mut self, nodes: &[Node], id: Option<u64>) -> bool {
        self.select_with(nodes, id, false)
    }

    fn select_with(&mut self, nodes: &[Node], id: Option<u64>, extend: bool) -> bool {
        let mut next = if extend { self.selection.clone() } else { Vec::new() };
        if let Some(id) = id {
            if extend && next.contains(&id) {
                next.retain(|selected| *selected != id);
            } else {
                next.push(id);
            }
        }
        let primary = next.last().copied();
        if next == self.selection && self.selected == primary {
            return true;
        }
        if self.draft.dirty() {
            self.notice = Some("Apply or discard your edits before selecting another element.");
            return false;
        }
        self.selection = next;
        if self.selected != primary {
            self.component_editor = false;
            self.selected = primary;
            self.move_target = None;
            self.insert_position = None;
            self.draft = Draft::from_node(primary.and_then(|id| lookup(nodes, id)), &self.react);
        }
        for id in &self.selection {
            for parent in ancestors(nodes, *id) {
                self.collapsed.remove(&parent);
            }
        }
        true
    }

    pub(super) fn automation_geometry(&self) -> Value {
        let board = self.canvas.board;
        json!({
            "selected": self.selected, "selection": self.selection,
            "developer":self.dev_mode,"prototype":self.prototype_tab,"library":self.show_library, "mode": self.canvas_mode.key(),
            "board": board.map(|r| [r.left(), r.top(), r.width(), r.height()]),
            "origin": board.map(|r| [r.left(), r.top()]), "scale": self.canvas.zoom_factor(),
            "viewport": self.canvas.viewport.map(|r| [r.left(), r.top(), r.width(), r.height()])
        })
    }

    pub(super) fn track_submission(&mut self, action: &Value) {
        self.submitted = Some(action.clone());
    }

    pub(super) fn complete_submission(&mut self, success: bool) {
        self.submission_done = success && self.submitted.is_some();
        if !success {
            self.submitted = None;
        }
    }

    fn needs_sync(&self, data: &Value) -> bool {
        self.revision != data["revision"].as_str().unwrap_or_default()
            || self.file != data["file"].as_str().unwrap_or_default()
            || self.route != data["route"].as_str().unwrap_or_default()
            || self.viewport != viewport_size(data)
            || self.react.repository != (data["repository"] == true)
            || self.react.enabled != (data["react"] == true)
            || self.react.unified != ReactData::is_unified(data)
            || self.component_editing != data["componentEditing"].as_str().unwrap_or_default()
            || self.submission_done
    }

    fn sync(&mut self, nodes: &[Node], data: &Value) {
        if self.needs_sync(data) {
            let revision = data["revision"].as_str().unwrap_or_default();
            let file = data["file"].as_str().unwrap_or_default();
            let route = data["route"].as_str().unwrap_or_default();
            let viewport = viewport_size(data);
            let component_editing = data["componentEditing"].as_str().unwrap_or_default();
            let previous_id = self.selected;
            let submitted = self.submitted.take();
            self.submission_done = false;
            let old_draft = std::mem::take(&mut self.draft);
            let context_changed = self.component_editing != component_editing
                || self.react.repository != (data["repository"] == true)
                || self.react.unified != ReactData::is_unified(data);
            let external = self.file != file || self.route != route || data["external"] == true || context_changed;
            if viewport != self.viewport {
                self.canvas = Default::default();
            }
            self.viewport = viewport;
            self.route = route.to_owned();
            self.component_editing = component_editing.to_owned();
            if external {
                self.canvas = Default::default();
                self.collapsed.clear();
                self.selected = None;
                self.selection.clear();
                self.component_editor = false;
                self.clipboard = None;
                if self.file != file || context_changed {
                    self.show_diff = false;
                }
            }
            self.revision = revision.to_owned();
            self.file = file.to_owned();
            self.react = ReactData::parse(data);
            if !self.react.repository {
                self.interact = false;
            }
            if data["destinationBoard"].is_string() {
                // The old positional id may now belong to a different sibling.
                self.selected = None;
                self.selection.clear();
            }
            self.selected = data["selected"].as_u64().or(self.selected).filter(|id| lookup(nodes, *id).is_some());
            if self.selected.is_none() && self.react.enabled {
                self.selected = nodes.first().map(|node| node.id);
            }
            if let Some(ids) = data["selection"].as_array().filter(|ids| !ids.is_empty()) {
                self.selection = ids.iter().filter_map(Value::as_u64).filter(|id| lookup(nodes, *id).is_some()).collect();
            } else if previous_id != self.selected || external {
                self.selection.clear();
            } else {
                self.selection.retain(|id| lookup(nodes, *id).is_some());
            }
            if let Some(id) = self.selected {
                self.selection.retain(|candidate| *candidate != id);
                self.selection.push(id);
            } else {
                self.selected = self.selection.last().copied();
            }
            if previous_id != self.selected {
                self.component_editor = false;
            }
            self.draft = Draft::from_node(self.selected.and_then(|id| lookup(nodes, id)), &self.react);
            self.notice = None;
            if !external
                && previous_id == self.selected
                && let Some(submitted) = submitted
            {
                self.draft.retain_unsubmitted(old_draft, &submitted);
            }
            self.move_target = None;
            self.canvas.cancel_drag();
        }
    }

    pub(super) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        texture: Option<&egui::TextureHandle>,
        data: &Value,
        busy: bool,
        error: Option<&str>,
    ) -> Option<Value> {
        self.draw_page(ui, texture, data, busy, error, None, None)
    }

    pub(super) fn inherit_navigation(&mut self, previous: &Self) {
        self.canvas_mode = previous.canvas_mode;
        self.dev_mode = previous.dev_mode;
    }

    pub(super) fn draw_page(
        &mut self,
        ui: &mut egui::Ui,
        texture: Option<&egui::TextureHandle>,
        data: &Value,
        busy: bool,
        error: Option<&str>,
        mut page: Option<super::studio::spread::Page<'_>>,
        focus: Option<super::sharp::Focus<'_>>,
    ) -> Option<Value> {
        self.page_zoom = page.as_ref().map(|p| p.zoom());
        self.zoom_request = None;
        if self.needs_sync(data) {
            self.nodes = Arc::new(Node::parse(data));
        }
        let nodes = Arc::clone(&self.nodes);
        self.sync(&nodes, data);
        let conflict = data["conflict"] == true;
        let ready = !busy && !conflict && !self.revision.is_empty();
        let clean = !self.dirty();
        let repository = self.react.repository;
        let canvas_tools = self.react.canvas_tools();
        let mut action = self.toolbar(ui, data, ready, busy, texture.is_some());
        self.draw_status(ui, ready, conflict, error, &mut action);
        ui.separator();

        let area = ui.available_rect_before_wrap();
        if area.width() < 140.0 || area.height() < 80.0 {
            return action;
        }
        let layers_width = (area.width() * 0.22).clamp(100.0, 248.0);
        let properties_width = (area.width() * 0.32).clamp(150.0, 304.0).min((area.width() - layers_width - 30.0).max(0.0));
        let left = Rect::from_min_max(area.min, pos2(area.left() + layers_width, area.bottom()));
        let right = Rect::from_min_max(pos2(area.right() - properties_width, area.top()), area.max);
        let center = Rect::from_min_max(pos2(left.right() + 1.0, area.top()), pos2(right.left() - 1.0, area.bottom()));
        if center.width() < 24.0 {
            return action;
        }
        ui.allocate_rect(area, egui::Sense::hover());
        let line = egui::Stroke::new(1.0, crate::theme::Tokens::get(ui.ctx()).border);
        for x in [left.right(), right.left()] {
            ui.painter().vline(x, area.y_range(), line);
        }
        let mut left_ui = panel(ui, "source_layers", left);
        if let Some(p) = page.as_ref() {
            action = action.or_else(|| p.navigator(&mut left_ui, ready && clean));
        }
        if canvas_tools {
            left_ui.horizontal(|ui| {
                chrome::tabs(ui, &mut self.show_library, "Layers", "Library");
            });
            chrome::divider(&mut left_ui);
        }
        let mut layers_focused = false;
        if canvas_tools && self.show_library {
            if let Some(insert) = self.library(&mut left_ui, &nodes, ready && clean && !self.interact)
                && action.is_none()
            {
                action = Some(insert);
            }
        } else {
            layers_focused = if self.dev_mode {
                self.layers(&mut left_ui, &nodes, busy || self.interact)
            } else {
                self.design_layers(&mut left_ui, &nodes, busy || self.interact)
            };
        }

        let mut middle = panel(ui, "source_canvas", center);
        if self.react.enabled && self.show_diff {
            self.canvas.board = None;
            self.canvas.viewport = None;
            source_diff(&mut middle, data);
        } else {
            self.canvas.dev_mode = self.dev_mode;
            self.canvas.interactive(self.interact);
            let event = if let Some(p) = page.as_mut() {
                middle.set_clip_rect(center.intersect(ui.clip_rect()));
                let board = p.background(&mut middle, self.zoom_request, !self.canvas.dragging() && !self.canvas.editing_text());
                let mut activated = None;
                if ready && let Some((point, double)) = p.take_pick(board) {
                    let hit = self.canvas.activate_at(data, &nodes, board, point, double, !self.draft.dirty());
                    if let Some(id) = hit.selected {
                        self.select(&nodes, Some(id));
                        self.component_editor = hit.edit_component;
                        activated = Some(id);
                    }
                }
                let dragging = self.canvas.dragging();
                let sharp = p.detail(
                    &middle,
                    (!self.interact && !conflict && data["componentEditing"].is_null()).then_some(self.revision.as_str()).filter(|s| !s.is_empty()),
                );
                let event = self.canvas.draw_board(
                    &mut middle,
                    texture,
                    data,
                    &nodes,
                    &self.selection,
                    self.canvas_mode,
                    ready && !self.draft.dirty(),
                    board,
                    &sharp,
                );
                if activated.is_some() {
                    ui.ctx().request_repaint();
                }
                if ready && clean && !dragging && !self.canvas.dragging() && !self.canvas.editing_text() && event.action.is_none() {
                    action = action.or_else(|| p.navigation(&middle, board));
                }
                if self.canvas.dragging() {
                    p.show_drop_target(&middle);
                }
                event
            } else {
                self.canvas.draw(
                    &mut middle,
                    texture,
                    data,
                    &nodes,
                    &self.selection,
                    if canvas_tools { self.canvas_mode } else { CanvasMode::Responsive },
                    ready && !self.draft.dirty(),
                    focus,
                )
            };
            let canvas_focused = event.focused;
            self.apply_canvas_event(&nodes, &mut action, event, busy);
            if canvas_tools
                && ready
                && clean
                && !self.interact
                && !self.canvas.editing_text()
                && (canvas_focused || layers_focused)
                && action.is_none()
            {
                action = self.selection_keyboard(ui, &nodes);
            }
        }

        let mut right_ui = panel(ui, "source_properties", right);
        if canvas_tools && !self.interact && !self.show_diff {
            if let Some(edit) = self.selection_toolbar(&mut right_ui, &nodes, ready && clean) {
                action = action.or(Some(edit));
            }
        } else if self.dev_mode {
            right_ui.horizontal(|ui| self.developer_header(ui));
        } else if !self.interact {
            right_ui.horizontal(|ui| self.design_header(ui));
        }
        chrome::divider(&mut right_ui);
        let editable = ready && !self.interact && action.is_none();
        let selected = self.selected.and_then(|id| lookup(&nodes, id));
        let edit = if self.interact || (self.prototype_tab && !self.dev_mode) {
            self.prototype_panel(&mut right_ui, selected, ready && clean && texture.is_some())
        } else if let Some(node) = selected {
            if self.dev_mode {
                self.properties(&mut right_ui, node, &nodes, editable, busy)
            } else {
                self.design_properties(&mut right_ui, node, &nodes, editable, busy)
            }
        } else {
            self.empty_panel(&mut right_ui);
            None
        };
        action = action.or(edit);

        if let Some(p) = page.as_ref() {
            self.page_action(ui, data, p, ready && clean, &mut action);
        }
        let mut action = action?;
        let kind = action["kind"].as_str().unwrap_or_default();
        if matches!(
            kind,
            "text"
                | "style"
                | "styles"
                | "group"
                | "ungroup"
                | "wrap"
                | "paste"
                | "extract"
                | "swap"
                | "move"
                | "duplicate"
                | "delete"
                | "undo"
                | "redo"
                | "prop"
                | "shared"
                | "token"
                | "class"
                | "module"
                | "insert"
                | "viewport"
                | "route"
                | "click"
                | "fill"
                | "editShared"
                | "backToBoard"
        ) {
            action["revision"] = json!(self.revision);
            self.submitted = Some(action.clone());
            self.notice = None;
        }
        if repository && action["kind"] == "reload" {
            action["revision"] = json!(self.revision);
        }
        // Keep the cursor and keyboard focus inside the relevant widget while editing.
        Some(action)
    }

    fn draw_status(&mut self, ui: &mut egui::Ui, ready: bool, conflict: bool, error: Option<&str>, action: &mut Option<Value>) {
        let canvas_tools = self.react.canvas_tools();
        if canvas_tools && self.interact {
            ui.horizontal_wrapped(|ui| {
                let caption = ui.label(tr("Focused input"));
                let response = ui
                    .add_enabled(
                        ready,
                        egui::TextEdit::singleline(&mut self.interaction_text)
                            .hint_text(tr("Click an input on the canvas first"))
                            .desired_width(200.0),
                    )
                    .labelled_by(caption.id);
                let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.add_enabled(ready, egui::Button::new(tr("Apply input"))).clicked() || enter) && ready {
                    *action = Some(json!({"kind":"fill","value":self.interaction_text}));
                }
                ui.small(tr("Reload resets the running app."));
            });
        }
        if let Some(why) = error {
            if self.dev_mode {
                ui.colored_label(ui.visuals().error_fg_color, why);
            } else {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    tr("Could not update this layer. Check the selection or open Developer Mode for details."),
                );
            }
        }
        if conflict {
            ui.colored_label(ui.visuals().error_fg_color, tr("The source changed outside the designer. Reload to continue editing."));
        }
        if let Some(notice) = self.notice {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(notice));
                if ui.button(tr("Dismiss")).clicked() {
                    self.notice = None;
                }
            });
        }
    }

    fn apply_canvas_event(&mut self, nodes: &[Node], action: &mut Option<Value>, event: canvas::CanvasEvent, busy: bool) {
        if let Some(notice) = event.notice {
            self.notice = Some(notice);
        }
        if !busy {
            if let Some(id) = event.selected {
                if self.select_with(nodes, Some(id), event.extend_selection) {
                    if event.edit_component {
                        self.component_editor = true;
                    }
                    if event.edit_text {
                        self.focus_text = true;
                    }
                }
            } else if event.clear_selection {
                self.select(nodes, None);
            }
        }
        if action.is_none() {
            *action = event.action.map(|mut edit| {
                if let Some(primary) = self.selected
                    && (edit["kind"] == "styles" && edit["edits"].as_array().is_some_and(|edits| edits.iter().any(|entry| entry["id"] == primary))
                        || edit["kind"] == "move" && edit["ids"].as_array().is_some_and(|ids| ids.iter().any(|id| id == primary)))
                {
                    edit["id"] = json!(primary);
                }
                edit
            });
        }
    }

    fn page_action(&mut self, ui: &egui::Ui, data: &Value, p: &super::studio::spread::Page<'_>, editable: bool, action: &mut Option<Value>) {
        if action.is_none()
            && editable
            && !self.canvas.editing_text()
            && !ui.ctx().text_edit_focused()
            && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Z))
        {
            let kind = if ui.input(|i| i.modifiers.shift) { "redo" } else { "undo" };
            if data[kind] == true {
                *action = Some(json!({"kind":kind}));
            }
        }
        if let Some(drop) = action.as_ref().filter(|a| a["kind"] == "crossDrop") {
            *action = p.cross_drop(drop);
            if action.is_none() {
                self.notice = Some("Drop on another editable frame on this page.");
            }
        }
    }

    fn library(&mut self, ui: &mut egui::Ui, nodes: &[Node], editable: bool) -> Option<Value> {
        if !self.dev_mode {
            return self.design_library(ui, nodes, editable);
        }
        ui.heading(tr("Component library"));
        let target = self.selected.and_then(|id| lookup(nodes, id));
        if let Some(target) = target {
            ui.small(format!("{} {}", tr("Insert at"), target.label()));
        } else {
            ui.small(tr("Select a target in Layers or on the canvas."));
        }
        let mut position = self.insert_position.unwrap_or_else(|| if target.is_some_and(Node::container) { "inside" } else { "after" });
        ui.horizontal_wrapped(|ui| {
            for (name, value, allowed) in [
                ("Before", "before", target.is_some_and(Node::sibling_target)),
                ("Inside", "inside", target.is_some_and(Node::container)),
                ("After", "after", target.is_some_and(Node::sibling_target)),
            ] {
                if ui.add_enabled(editable && allowed, egui::Button::selectable(position == value, tr(name))).clicked() {
                    position = value;
                    self.insert_position = Some(value);
                }
            }
        });
        ui.small(tr("Click to insert, or drag onto the canvas."));
        ui.separator();
        let valid_target = target.filter(|node| if position == "inside" { node.container() } else { node.sibling_target() });
        let mut action = None;
        egui::ScrollArea::vertical().id_salt("repository_library").show(ui, |ui| {
            if self.react.library.is_empty() {
                ui.label(tr("No reusable components found."));
            }
            for item in &self.react.library {
                ui.push_id((&item.source, &item.name), |ui| {
                    let response = ui
                        .add_enabled(
                            editable,
                            egui::Button::new(&item.name).sense(egui::Sense::click_and_drag()).min_size(vec2(ui.available_width(), 28.0)),
                        )
                        .on_hover_text(&item.source);
                    if editable {
                        response.dnd_set_drag_payload(item.clone());
                    }
                    if response.clicked()
                        && let Some(target) = valid_target
                    {
                        action = Some(item.insert(target.id, position));
                    }
                    ui.small(egui::RichText::new(&item.source).monospace());
                    ui.separator();
                });
            }
        });
        action
    }

    fn layers(&mut self, ui: &mut egui::Ui, nodes: &[Node], busy: bool) -> bool {
        ui.heading(tr("Layers"));
        let search = ui.add(egui::TextEdit::singleline(&mut self.query).hint_text(tr("Search layers")).desired_width(f32::INFINITY));
        search.on_hover_text(tr("Search element names or text"));
        ui.separator();
        let query = self.query.trim().to_lowercase();
        let mut shown = HashSet::new();
        if !query.is_empty() {
            for node in nodes.iter().filter(|n| n.label().to_lowercase().contains(&query)) {
                shown.insert(node.id);
                shown.extend(ancestors(nodes, node.id));
            }
        }
        let mut choice = None;
        let mut focused = false;
        egui::ScrollArea::vertical().id_salt("source_layers_scroll").show(ui, |ui| {
            if nodes.is_empty() {
                ui.label(tr("No elements loaded."));
            } else if !query.is_empty() && shown.is_empty() {
                ui.label(tr("No matching layers."));
            }
            for node in nodes {
                let parents = ancestors(nodes, node.id);
                if (query.is_empty() && parents.iter().any(|id| self.collapsed.contains(id))) || (!query.is_empty() && !shown.contains(&node.id)) {
                    continue;
                }
                ui.push_id(node.id, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space((parents.len().min(8) * 12) as f32);
                        let children = nodes.iter().any(|child| child.parent == Some(node.id));
                        if children {
                            let collapsed = self.collapsed.contains(&node.id);
                            let label = if collapsed { "+" } else { "−" };
                            let description = if collapsed { tr("Expand layer") } else { tr("Collapse layer") };
                            if ui.add_sized(vec2(24.0, 24.0), egui::Button::new(label).frame(false)).on_hover_text(description).clicked() {
                                if collapsed {
                                    self.collapsed.remove(&node.id);
                                } else {
                                    self.collapsed.insert(node.id);
                                }
                            }
                        } else {
                            ui.add_space(24.0);
                        }
                        let response = ui
                            .add_enabled(
                                !busy,
                                egui::Button::selectable(self.selection.contains(&node.id), node.label())
                                    .min_size(vec2(ui.available_width().max(24.0), 24.0))
                                    .truncate(),
                            )
                            .on_hover_text(node.label());
                        if response.clicked() {
                            response.request_focus();
                            let extend = self.react.canvas_tools() && ui.input(|i| i.modifiers.shift || i.modifiers.command);
                            choice = Some((node.id, extend, false, false));
                        }
                        if response.double_clicked() {
                            let component = node.component_target(self.react.repository, self.react.unified);
                            choice = Some((node.id, false, component, node.can_text && !component));
                        }
                        focused |= response.has_focus();
                    });
                });
            }
        });
        if let Some((id, extend, component, text)) = choice
            && self.select_with(nodes, Some(id), extend)
        {
            if component {
                self.component_editor = true;
            }
            if text {
                self.focus_text = true;
            }
        }
        focused
    }
}

fn source_diff(ui: &mut egui::Ui, data: &Value) {
    let diff = data["diff"].as_str().unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        ui.heading(tr("Last source diff"));
        if ui.add_enabled(!diff.is_empty(), egui::Button::new(tr("Copy diff"))).clicked() {
            ui.ctx().copy_text(diff.to_owned());
        }
    });
    ui.separator();
    if diff.is_empty() {
        ui.label(tr("Applied source edits will appear here."));
    } else {
        egui::ScrollArea::both().id_salt("react_source_diff_scroll").show(ui, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(diff).monospace()).selectable(true).wrap_mode(egui::TextWrapMode::Extend));
        });
    }
}

fn panel(ui: &mut egui::Ui, key: &str, rect: Rect) -> egui::Ui {
    ui.painter().rect_filled(rect, 0.0, ui.visuals().panel_fill);
    let mut child = ui.new_child(UiBuilder::new().id_salt(key).max_rect(rect.shrink(8.0)).layout(Layout::top_down(Align::Min)));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child
}

#[cfg(test)]
impl Designer {
    pub(super) fn board_area(&self) -> egui::Rect {
        self.canvas.board.expect("visible design surface")
    }
}

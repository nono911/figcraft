use super::{
    geometry::{self, Handle, Item},
    lookup,
    model::{LibraryItem, Node, ReactData, TextRun, ancestors},
};
use crate::i18n::tr;
use egui::{Color32, Key, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum CanvasMode {
    Freeform,
    #[default]
    Responsive,
}

impl CanvasMode {
    pub fn key(self) -> &'static str {
        match self {
            Self::Freeform => "freeform",
            Self::Responsive => "responsive",
        }
    }
}

#[derive(Default)]
pub(super) struct Canvas {
    zoom: Option<f32>,
    embedded_zoom: Option<f32>,
    pan: Vec2,
    interact: bool,
    pub(super) dev_mode: bool,
    drag: Option<Drag>,
    active_rect: Option<Item>,
    inline_text: Option<InlineText>,
    focus_on_draw: bool,
    pub(super) board: Option<Rect>,
    pub(super) viewport: Option<Rect>,
}

struct InlineText {
    id: u64,
    run: Option<usize>,
    rect: Option<Rect>,
    font_size: Option<f32>,
    original: String,
    value: String,
    revision: String,
    focus: bool,
}

enum Drag {
    Pan { start: Pos2, original: Vec2 },
    Elements { items: Vec<Item>, start: Pos2, bounds: Rect, handle: Option<Handle>, geometry: bool, neighbors: Vec<Rect> },
}

#[derive(Default)]
pub(super) struct CanvasEvent {
    pub selected: Option<u64>,
    pub extend_selection: bool,
    pub clear_selection: bool,
    pub edit_component: bool,
    pub edit_text: bool,
    pub focused: bool,
    pub notice: Option<&'static str>,
    pub action: Option<Value>,
}

struct DropTarget {
    id: u64,
    rect: Rect,
    position: &'static str,
    horizontal: bool,
}

#[derive(Clone, Copy)]
struct CanvasInput<'a> {
    data: &'a Value,
    nodes: &'a [Node],
    selection: &'a [u64],
    mode: CanvasMode,
    editable: bool,
    overview_board: Option<Rect>,
}

#[derive(Clone, Copy)]
struct BoardView {
    room: Rect,
    board: Rect,
    raw_size: Vec2,
    zoom: f32,
    pointer: Option<Pos2>,
}

struct BoardSelection<'a> {
    active_selection: Vec<u64>,
    active_items: Vec<Item>,
    selected_bounds: Option<Rect>,
    selected_node: Option<&'a Node>,
    hit_at: Option<(&'a Node, Rect)>,
}

fn transform(board: Rect, zoom: f32, rect: Rect) -> Rect {
    Rect::from_min_size(board.min + rect.min.to_vec2() * zoom, rect.size() * zoom)
}

fn hit<'a>(nodes: &'a [Node], point: Pos2, excluded: &HashSet<u64>) -> Option<(&'a Node, Rect)> {
    nodes.iter().rev().filter(|n| !excluded.contains(&n.id)).find_map(|node| {
        let rect = node.rects.iter().rev().find(|rect| rect.contains(point))?;
        (excluded.is_empty() || ancestors(nodes, node.id).is_disjoint(excluded)).then_some((node, *rect))
    })
}

// The inspector can populate an empty element, but a pointer gesture should
// only start typing on a visible label. A one-pixel status element is often
// present solely for assistive technology on a loading screen.
fn literal_hit(node: &Node, rect: Rect) -> bool {
    node.can_text
        && node.text_runs.is_empty()
        && rect.width() > 1.0
        && rect.height() > 1.0
        && node.text.as_ref().is_some_and(|t| !t.trim().is_empty())
}

// Paint order breaks ties between runs at the same nesting depth.
fn hit_text_run(nodes: &[Node], point: Pos2) -> Option<(&Node, &TextRun, Rect)> {
    nodes
        .iter()
        .filter_map(|node| {
            let (run, rect) =
                node.text_runs.iter().rev().find_map(|run| run.rects.iter().rev().find(|rect| rect.contains(point)).map(|rect| (run, *rect)))?;
            Some((node, run, rect))
        })
        .max_by_key(|(node, _, _)| ancestors(nodes, node.id).len())
}

fn drop_target(nodes: &[Node], excluded: &HashSet<u64>, point: Pos2, source: Option<&str>) -> Option<DropTarget> {
    let (mut node, mut rect) = hit(nodes, point, excluded)?;
    for _ in 0..nodes.len() {
        if source.is_none_or(|source| node.source == source) && (node.container() || node.sibling_target()) {
            let horizontal = node
                .parent
                .and_then(|parent| lookup(nodes, parent))
                .is_some_and(|parent| parent.css("display").contains("flex") && parent.css("flex-direction").starts_with("row"));
            let fraction = if horizontal { (point.x - rect.left()) / rect.width() } else { (point.y - rect.top()) / rect.height() };
            let position = if !node.sibling_target() || (node.container() && (0.28..=0.72).contains(&fraction)) {
                "inside"
            } else if fraction < 0.5 {
                "before"
            } else {
                "after"
            };
            return Some(DropTarget { id: node.id, rect, position, horizontal });
        }
        node = lookup(nodes, node.parent?)?;
        rect = node.rects.iter().find(|rect| rect.contains(point)).copied().or(node.rect)?;
    }
    None
}

fn selected_items(nodes: &[Node], selection: &[u64], picked: Option<Item>) -> Vec<Item> {
    geometry::items(nodes, selection, picked.filter(|item| lookup(nodes, item.id).is_some_and(|node| node.rects.contains(&item.rect))))
}

fn mapped_point(board: Rect, zoom: f32, point: Pos2) -> Pos2 {
    let delta = (point - board.min) / zoom;
    pos2(delta.x, delta.y)
}

fn show_ghost(
    painter: &egui::Painter,
    texture: &egui::TextureHandle,
    board: Rect,
    zoom: f32,
    raw_size: Vec2,
    item: Item,
    destination: Rect,
    border: Stroke,
) {
    let visible = item.rect.intersect(Rect::from_min_size(Pos2::ZERO, raw_size));
    if visible.is_positive() {
        let target = geometry::scale_rect(visible, item.rect, destination);
        let uv = Rect::from_min_max(
            pos2(visible.left() / raw_size.x, visible.top() / raw_size.y),
            pos2(visible.right() / raw_size.x, visible.bottom() / raw_size.y),
        );
        painter.image(texture.id(), transform(board, zoom, target), uv, Color32::from_white_alpha(230));
    }
    painter.rect_stroke(transform(board, zoom, destination), 0.0, border, StrokeKind::Outside);
}

fn show_size(painter: &egui::Painter, ui: &egui::Ui, rect: Rect, zoom: f32, tag: &str) {
    let label = format!("{}  {:.0} × {:.0}", tag, rect.width() / zoom, rect.height() / zoom);
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = painter.layout_no_wrap(label, font.clone(), ui.visuals().text_color());
    let label_rect = Rect::from_min_size(rect.left_top() - vec2(0.0, galley.size().y + 8.0), galley.size() + vec2(10.0, 4.0));
    painter.rect_filled(label_rect, 3.0, ui.visuals().panel_fill);
    painter.text(label_rect.center(), egui::Align2::CENTER_CENTER, galley.text(), font, ui.visuals().text_color());
}

fn show_drop(painter: &egui::Painter, board: Rect, zoom: f32, target: &DropTarget, accent: Color32) {
    let rect = transform(board, zoom, target.rect);
    match target.position {
        "inside" => {
            painter.rect_stroke(rect, 0.0, Stroke::new(2.0, accent), StrokeKind::Inside);
        }
        "before" | "after" => {
            let after = target.position == "after";
            let (a, b) = if target.horizontal {
                let x = if after { rect.right() } else { rect.left() };
                (pos2(x, rect.top()), pos2(x, rect.bottom()))
            } else {
                let y = if after { rect.bottom() } else { rect.top() };
                (pos2(rect.left(), y), pos2(rect.right(), y))
            };
            painter.line_segment([a, b], Stroke::new(4.0, accent));
        }
        _ => {}
    }
}

impl Canvas {
    pub fn zoom_factor(&self) -> f32 {
        self.embedded_zoom.or(self.zoom).unwrap_or(1.0)
    }

    pub fn interactive(&mut self, value: bool) {
        self.interact = value;
    }

    pub fn dragging(&self) -> bool {
        matches!(self.drag, Some(Drag::Elements { .. }))
    }

    pub fn cancel_drag(&mut self) {
        self.drag = None;
    }

    pub fn zoom_controls(&mut self, ui: &mut egui::Ui) {
        let zoom = self.zoom.unwrap_or(1.0);
        use crate::{code_preview::toolbar::icon, icons::Icon};
        if icon(ui, Icon::Minus, "Zoom out", zoom > 0.1).clicked() {
            self.zoom = Some((zoom / 1.25).max(0.1));
        }
        ui.add_sized([42.0, 30.0], egui::Label::new(format!("{:.0}%", zoom * 100.0)).halign(egui::Align::Center));
        if icon(ui, Icon::Plus, "Zoom in", zoom < 4.0).clicked() {
            self.zoom = Some((zoom * 1.25).min(4.0));
        }
        if icon(ui, Icon::FitContents, "Fit", true).clicked() {
            self.zoom = None;
            self.pan = Vec2::ZERO;
        }
    }

    pub fn editing_text(&self) -> bool {
        self.inline_text.is_some()
    }

    pub fn cancel_text_edit(&mut self) {
        self.inline_text = None;
    }

    fn begin_inline_text(&mut self, node: &Node, data: &Value) {
        if let Some(value) = &node.text {
            self.inline_text = Some(InlineText {
                id: node.id,
                run: None,
                rect: None,
                font_size: node.length("font-size"),
                original: value.clone(),
                value: value.clone(),
                revision: data["revision"].as_str().unwrap_or_default().to_owned(),
                focus: true,
            });
        }
    }

    fn pick_text_run(&mut self, data: &Value, nodes: &[Node], point: Pos2, out: &mut CanvasEvent) -> bool {
        let Some((node, run, rect)) = hit_text_run(nodes, point) else { return false };
        out.selected = Some(node.id);
        self.active_rect = node.rects.iter().find(|bounds| bounds.contains(point)).copied().map(|rect| Item { id: node.id, rect });
        self.begin_run_text(node, run, rect, data);
        true
    }

    fn begin_run_text(&mut self, node: &Node, run: &TextRun, rect: Rect, data: &Value) {
        self.inline_text = Some(InlineText {
            id: node.id,
            run: Some(run.index),
            rect: Some(rect),
            font_size: node.length("font-size"),
            original: run.text.clone(),
            value: run.text.clone(),
            revision: data["revision"].as_str().unwrap_or_default().to_owned(),
            focus: true,
        });
    }

    pub fn activate_at(&mut self, data: &Value, nodes: &[Node], board: Rect, point: Pos2, double: bool, editable: bool) -> CanvasEvent {
        let mut out = CanvasEvent::default();
        let Some(width) = data["width"].as_f64().map(|w| w as f32).filter(|w| *w > 0.0) else { return out };
        if !board.contains(point) {
            return out;
        }
        self.focus_on_draw = true;
        let point = mapped_point(board, board.width() / width, point);
        if editable && double && self.pick_text_run(data, nodes, point, &mut out) {
            return out;
        }
        if let Some((node, rect)) = hit(nodes, point, &HashSet::new()) {
            self.active_rect = Some(Item { id: node.id, rect });
            out.selected = Some(node.id);
            out.edit_component = double && node.component_target(data["repository"] == true, ReactData::is_unified(data));
            if editable && double && literal_hit(node, rect) && !out.edit_component {
                self.begin_inline_text(node, data);
            }
        } else {
            out.clear_selection = true;
        }
        out
    }

    pub fn draw(
        &mut self,
        ui: &mut egui::Ui,
        texture: Option<&egui::TextureHandle>,
        data: &Value,
        nodes: &[Node],
        selection: &[u64],
        mode: CanvasMode,
        editable: bool,
        focus: Option<crate::code_preview::sharp::Focus<'_>>,
    ) -> CanvasEvent {
        self.embedded_zoom = None;
        self.draw_impl(ui, texture, CanvasInput { data, nodes, selection, mode, editable, overview_board: None }, &[], focus)
    }

    pub fn draw_board(
        &mut self,
        ui: &mut egui::Ui,
        texture: Option<&egui::TextureHandle>,
        data: &Value,
        nodes: &[Node],
        selection: &[u64],
        mode: CanvasMode,
        editable: bool,
        board: Rect,
        sharp: &[(egui::TextureId, Rect)],
    ) -> CanvasEvent {
        self.embedded_zoom = data["width"].as_f64().map(|width| board.width() / width as f32).filter(|zoom| zoom.is_finite() && *zoom > 0.0);
        self.draw_impl(ui, texture, CanvasInput { data, nodes, selection, mode, editable, overview_board: Some(board) }, sharp, None)
    }

    fn draw_impl(
        &mut self,
        ui: &mut egui::Ui,
        texture: Option<&egui::TextureHandle>,
        input: CanvasInput<'_>,
        sharp: &[(egui::TextureId, Rect)],
        focus: Option<crate::code_preview::sharp::Focus<'_>>,
    ) -> CanvasEvent {
        let mut out = CanvasEvent::default();
        let CanvasInput { data, nodes, editable, overview_board, .. } = input;
        let room = if overview_board.is_some() { ui.clip_rect() } else { ui.available_rect_before_wrap() };
        self.viewport = Some(room.intersect(ui.clip_rect()));
        let response = if let Some(board) = overview_board {
            // Include handles that straddle a board edge. Keep an empty, valid rect for an offscreen board.
            let interaction = board.expand(5.0).intersect(room);
            let interaction = if interaction.is_positive() { interaction } else { Rect::from_min_size(room.min, Vec2::ZERO) };
            ui.interact(interaction, ui.scope_id().with("designer_board"), Sense::click_and_drag())
        } else {
            ui.allocate_rect(room, Sense::click_and_drag())
        };
        if self.focus_on_draw {
            response.request_focus();
            self.focus_on_draw = false;
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Image,
                true,
                tr(if self.interact { "Running application canvas" } else { "Editable source canvas" }),
            )
        });
        let painter = ui.painter().with_clip_rect(room);
        if overview_board.is_none() {
            painter.rect_filled(room, 0.0, ui.visuals().faint_bg_color);
        }
        let Some(tex) = texture else {
            self.board = None;
            painter.text(
                overview_board.unwrap_or(room).center(),
                egui::Align2::CENTER_CENTER,
                tr("Waiting for the source preview…"),
                egui::TextStyle::Body.resolve(ui.style()),
                ui.visuals().text_color(),
            );
            return out;
        };
        let Some(view) = self.layout_board(ui, &response, input, room, tex, &mut out) else { return out };
        let BoardView { board, zoom, pointer, .. } = view;
        let accent = ui.visuals().selection.stroke.color;
        let visible_board = board.intersect(room);
        let clip = if visible_board.is_positive() { visible_board } else { Rect::from_min_size(room.min, Vec2::ZERO) };
        let board_painter = if overview_board.is_some() { painter.with_clip_rect(clip) } else { painter.clone() };
        painter.rect_filled(board.translate(vec2(2.0, 3.0)), 2.0, Color32::from_black_alpha(45));
        board_painter.image(tex.id(), board, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        crate::code_preview::sharp::paint(&board_painter, sharp);
        if !self.interact
            && data["conflict"] != true
            && let Some(focus) = focus
        {
            crate::code_preview::sharp::focused(focus, &board_painter, board, data);
        }

        if self.interact {
            if editable
                && response.clicked()
                && let Some(point) = pointer.filter(|p| board.contains(*p))
            {
                response.request_focus();
                let point = (point - board.min) / zoom;
                out.action = Some(json!({"kind":"click","x":point.x,"y":point.y}));
            }
            return out;
        }

        if editable && egui::DragAndDrop::has_payload_of_type::<LibraryItem>(ui.ctx()) {
            if let Some(point) = pointer.filter(|p| room.contains(*p) && board.contains(*p))
                && let Some(target) = drop_target(nodes, &HashSet::new(), mapped_point(board, zoom, point), None)
            {
                show_drop(&painter, board, zoom, &target, accent);
                if ui.input(|i| i.pointer.any_released())
                    && let Some(item) = egui::DragAndDrop::take_payload::<LibraryItem>(ui.ctx())
                {
                    out.action = Some(item.insert(target.id, target.position));
                }
            }
            return out;
        }

        let selection = self.selection(input, view, &out);
        self.paint_selection(ui, &response, &painter, input, view, &selection);
        let stopped = response.drag_stopped();
        if let Some(drag) = &self.drag {
            self.paint_drag(ui, &painter, &board_painter, tex, input, view, drag, stopped, &mut out);
        }
        let escaped = ui.input(|i| i.key_pressed(Key::Escape));
        if stopped || escaped || (self.drag.is_some() && !ui.input(|i| i.pointer.any_down())) {
            self.drag = None;
        }
        if escaped {
            out.action = None;
        }
        if self.inline_text.is_some() {
            self.draw_inline_text(ui, nodes, data, board, zoom, editable, &mut out);
            return out;
        }
        if self.click_selection(ui, &response, input, view, &selection, &mut out) {
            return out;
        }
        self.keyboard_selection(ui, &response, input, &selection, &mut out);
        out
    }

    fn layout_board(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        input: CanvasInput<'_>,
        room: Rect,
        tex: &egui::TextureHandle,
        out: &mut CanvasEvent,
    ) -> Option<BoardView> {
        let CanvasInput { data, overview_board, .. } = input;
        let raw_size =
            vec2(data["width"].as_f64().map_or(tex.size_vec2().x, |v| v as f32), data["height"].as_f64().map_or(tex.size_vec2().y, |v| v as f32));
        if raw_size.x <= 0.0 || raw_size.y <= 0.0 || !raw_size.is_finite() {
            return None;
        }
        let zoom = overview_board
            .map_or_else(|| self.zoom.unwrap_or_else(|| ((room.width() - 40.0) / raw_size.x).clamp(0.1, 1.0)), |board| board.width() / raw_size.x);
        if !zoom.is_finite() || zoom <= 0.0 {
            return None;
        }
        if overview_board.is_none() {
            self.zoom = Some(zoom);
        } else {
            self.embedded_zoom = Some(zoom);
        }
        let board_size = raw_size * zoom;
        let anchor = pos2(room.center().x - board_size.x * 0.5, room.top() + ((room.height() - board_size.y) * 0.5).max(20.0));
        let pointer = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
        if overview_board.is_none() && response.hovered() && self.drag.is_none() {
            let (scroll, zoom_delta, command) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.command || i.modifiers.ctrl));
            if zoom_delta != 1.0 || (command && scroll.y != 0.0) {
                let scale = if zoom_delta != 1.0 { zoom_delta } else { (scroll.y * 0.005).exp() };
                let next = (zoom * scale).clamp(0.1, 4.0);
                if let Some(pointer) = pointer {
                    let anchor_next =
                        pos2(room.center().x - raw_size.x * next * 0.5, room.top() + ((room.height() - raw_size.y * next) * 0.5).max(20.0));
                    let relative = (pointer - anchor - self.pan) / zoom;
                    self.pan = pointer - anchor_next - relative * next;
                }
                self.zoom = Some(next);
                ui.ctx().request_repaint();
            } else {
                self.pan += scroll;
            }
        }
        let zoom = if overview_board.is_some() { zoom } else { self.zoom.unwrap_or(zoom) };
        let board_size = raw_size * zoom;
        let anchor = pos2(room.center().x - board_size.x * 0.5, room.top() + ((room.height() - board_size.y) * 0.5).max(20.0));
        let board = overview_board.unwrap_or_else(|| Rect::from_min_size(anchor + self.pan, board_size));
        let mut view = BoardView { room, board, raw_size, zoom, pointer };
        self.begin_drag(ui, response, input, view, out);
        if let Some(Drag::Pan { start, original }) = &self.drag
            && let Some(pointer) = pointer
        {
            self.pan = *original + (pointer - *start);
        }
        // Keep part of the board within the viewport when navigating a large source image.
        let keep_x = (room.width().min(board_size.x) * 0.5).clamp(0.0, 32.0);
        let keep_y = (room.height().min(board_size.y) * 0.5).clamp(0.0, 32.0);
        self.pan.x = self.pan.x.clamp(room.left() - anchor.x - board_size.x + keep_x, room.right() - anchor.x - keep_x);
        self.pan.y = self.pan.y.clamp(room.top() - anchor.y - board_size.y + keep_y, room.bottom() - anchor.y - keep_y);
        view.board = overview_board.unwrap_or_else(|| Rect::from_min_size(anchor + self.pan, board_size));
        self.board = Some(view.board);

        Some(view)
    }

    fn begin_drag(&mut self, ui: &egui::Ui, response: &egui::Response, input: CanvasInput<'_>, view: BoardView, out: &mut CanvasEvent) {
        let CanvasInput { data, nodes, selection, editable, overview_board, .. } = input;
        let BoardView { board, zoom, pointer, raw_size, .. } = view;
        let canvas_tools = ReactData::has_canvas_tools(data);
        let viewport = |size| Rect::from_min_size(Pos2::ZERO, size);
        let start = ui.input(|i| i.pointer.press_origin()).or(pointer);
        if self.drag.is_none()
            && !self.interact
            && self.inline_text.is_none()
            && !egui::DragAndDrop::has_payload_of_type::<LibraryItem>(ui.ctx())
            && (response.drag_started_by(PointerButton::Primary) || response.drag_started_by(PointerButton::Middle))
            && let Some(start) = start
        {
            response.request_focus();
            let point = mapped_point(board, zoom, start);
            let modifiers = ui.input(|i| i.modifiers);
            let additive = canvas_tools && (modifiers.shift || modifiers.command);
            let current_items = selected_items(nodes, selection, self.active_rect);
            let on_handle = geometry::bounds(&current_items).and_then(|bounds| {
                Handle::at(transform(board, zoom, bounds), start)
                    .filter(|_| {
                        geometry::same_source(nodes, &current_items)
                            && current_items
                                .iter()
                                .all(|item| lookup(nodes, item.id).is_some_and(|node| geometry::layout_editable(node, canvas_tools)))
                    })
                    .map(|handle| (bounds, handle))
            });
            let picked = hit(nodes, point, &HashSet::new());
            let explicit_pan =
                response.drag_started_by(PointerButton::Middle) || ui.input(|i| i.key_down(Key::Space)) || (!canvas_tools && modifiers.shift);
            if explicit_pan || (picked.is_none() && on_handle.is_none()) {
                if overview_board.is_none() {
                    self.drag = Some(Drag::Pan { start, original: self.pan });
                }
            } else if editable {
                if let Some((bounds, handle)) = on_handle {
                    let neighbors = if canvas_tools { geometry::candidates(nodes, &current_items, viewport(raw_size)) } else { Vec::new() };
                    self.drag = Some(Drag::Elements { items: current_items, start, bounds, handle: Some(handle), geometry: true, neighbors });
                } else if let Some(picked) = picked {
                    self.begin_element_drag(input, view, start, point, additive, &current_items, picked, out);
                }
            }
        }
    }

    fn begin_element_drag(
        &mut self,
        input: CanvasInput<'_>,
        view: BoardView,
        start: Pos2,
        point: Pos2,
        additive: bool,
        current_items: &[Item],
        (node, rect): (&Node, Rect),
        out: &mut CanvasEvent,
    ) {
        let CanvasInput { data, nodes, selection, mode, .. } = input;
        let canvas_tools = ReactData::has_canvas_tools(data);
        let raw_size = view.raw_size;
        let viewport = |size| Rect::from_min_size(Pos2::ZERO, size);
        let already = selection.contains(&node.id)
            || (selection.len() > 1
                && current_items.iter().any(|item| {
                    item.rect.contains(point) && lookup(nodes, item.id).is_some_and(|selected| geometry::movable(selected, mode, canvas_tools))
                }));
        let mut ids = selection.to_vec();
        let mut active = self.active_rect;
        if !already || ids.is_empty() {
            if !additive {
                ids.clear();
            }
            ids.push(node.id);
            out.selected = Some(node.id);
            out.extend_selection = additive;
            active = Some(Item { id: node.id, rect });
            self.active_rect = active;
        }
        let items = selected_items(nodes, &ids, active);
        let direct_geometry = mode == CanvasMode::Freeform || items.iter().all(|item| lookup(nodes, item.id).is_some_and(Node::absolute));
        let movable = items.iter().all(|item| {
            lookup(nodes, item.id).is_some_and(|node| if direct_geometry { geometry::movable(node, mode, canvas_tools) } else { node.can_move })
        });
        if movable
            && geometry::same_source(nodes, &items)
            && let Some(bounds) = geometry::bounds(&items)
        {
            let neighbors = if canvas_tools && direct_geometry { geometry::candidates(nodes, &items, viewport(raw_size)) } else { Vec::new() };
            self.drag = Some(Drag::Elements { items, start, bounds, handle: None, geometry: direct_geometry, neighbors });
        } else if canvas_tools && !geometry::same_source(nodes, &items) {
            out.notice = Some("Select layers belonging to one editable source file.");
        } else if canvas_tools && direct_geometry {
            out.notice = Some("Direct geometry is unavailable for these layers. Use editable layout properties.");
        }
    }

    fn selection<'a>(&self, input: CanvasInput<'a>, view: BoardView, out: &CanvasEvent) -> BoardSelection<'a> {
        let CanvasInput { nodes, selection, overview_board, .. } = input;
        let BoardView { room, board, zoom, pointer, .. } = view;
        let hit_at = pointer
            .filter(|p| room.contains(*p) && overview_board.is_none_or(|board| board.contains(*p)))
            .and_then(|p| hit(nodes, mapped_point(board, zoom, p), &HashSet::new()));
        let active_selection = if let Some(id) = out.selected {
            if out.extend_selection {
                let mut ids = selection.to_vec();
                ids.push(id);
                ids
            } else {
                vec![id]
            }
        } else {
            selection.to_vec()
        };
        let active_items = selected_items(nodes, &active_selection, self.active_rect);
        let selected_bounds = geometry::bounds(&active_items);
        let selected_node = active_selection.last().and_then(|id| lookup(nodes, *id));
        BoardSelection { active_selection, active_items, selected_bounds, selected_node, hit_at }
    }

    fn paint_selection(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        painter: &egui::Painter,
        input: CanvasInput<'_>,
        view: BoardView,
        selection: &BoardSelection<'_>,
    ) {
        let CanvasInput { data, nodes, editable, overview_board, .. } = input;
        let BoardView { room, board, zoom, pointer, raw_size } = view;
        let BoardSelection { active_selection, active_items, selected_bounds, selected_node, hit_at } = selection;
        let (selected_bounds, selected_node, hit_at) = (*selected_bounds, *selected_node, *hit_at);
        let canvas_tools = ReactData::has_canvas_tools(data);
        let viewport = |size| Rect::from_min_size(Pos2::ZERO, size);
        let accent = ui.visuals().selection.stroke.color;
        let border = Stroke::new(2.0, accent);
        if self.drag.is_none()
            && response.hovered()
            && let Some((node, rect)) = hit_at
            && !active_selection.contains(&node.id)
        {
            painter.rect_stroke(transform(board, zoom, rect), 0.0, Stroke::new(1.5, accent), StrokeKind::Outside);
        }
        if self.drag.is_none() || !self.dragging() {
            for id in active_selection {
                if let Some(node) = lookup(nodes, *id) {
                    for rect in &node.rects {
                        painter.rect_stroke(transform(board, zoom, *rect), 0.0, border, StrokeKind::Outside);
                    }
                }
            }
            if let Some(bounds) = selected_bounds {
                let mapped = transform(board, zoom, bounds);
                if active_items.len() > 1 {
                    painter.rect_stroke(mapped, 0.0, border, StrokeKind::Outside);
                }
                if editable
                    && active_items.iter().all(|item| lookup(nodes, item.id).is_some_and(|node| geometry::layout_editable(node, canvas_tools)))
                {
                    for handle in Handle::visible(mapped) {
                        let handle_rect = Rect::from_center_size(handle.point(mapped), vec2(8.0, 8.0));
                        painter.rect_filled(handle_rect, 1.0, ui.visuals().panel_fill);
                        painter.rect_stroke(handle_rect, 1.0, border, StrokeKind::Outside);
                    }
                    if let Some(handle) =
                        pointer.filter(|p| overview_board.is_none_or(|board| board.expand(5.0).contains(*p))).and_then(|p| Handle::at(mapped, p))
                    {
                        ui.ctx().set_cursor_icon(handle.cursor());
                    }
                }
                if room.intersects(mapped) {
                    let label = if active_selection.len() > 1 {
                        format!("{} {}", active_selection.len(), tr("selected"))
                    } else {
                        selected_node
                            .map(|node| {
                                if self.dev_mode {
                                    format!("<{}>", if node.component.is_empty() { &node.tag } else { &node.component })
                                } else {
                                    node.design_kind().to_owned()
                                }
                            })
                            .unwrap_or_default()
                    };
                    show_size(painter, ui, mapped, zoom, &label);
                }
                if canvas_tools && response.hovered() && ui.input(|i| i.modifiers.alt) {
                    let neighbors = hit_at
                        .filter(|(node, _)| !active_selection.contains(&node.id))
                        .map(|(_, rect)| vec![rect])
                        .unwrap_or_else(|| geometry::candidates(nodes, active_items, viewport(raw_size)));
                    geometry::show_distances(
                        painter,
                        bounds,
                        &neighbors,
                        |p| board.min + p.to_vec2() * zoom,
                        accent,
                        &egui::TextStyle::Small.resolve(ui.style()),
                        ui.visuals().panel_fill,
                    );
                }
            }
        }
    }

    fn paint_drag(
        &self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        board_painter: &egui::Painter,
        tex: &egui::TextureHandle,
        input: CanvasInput<'_>,
        view: BoardView,
        drag: &Drag,
        stopped: bool,
        out: &mut CanvasEvent,
    ) {
        let CanvasInput { data, nodes, mode, editable, overview_board, .. } = input;
        let BoardView { room, board, zoom, raw_size, pointer } = view;
        let Some(pointer) = pointer else { return };
        let canvas_tools = ReactData::has_canvas_tools(data);
        let accent = ui.visuals().selection.stroke.color;
        let border = Stroke::new(2.0, accent);
        match drag {
            Drag::Pan { .. } => {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            Drag::Elements { items, start, bounds, handle, geometry: direct_geometry, neighbors } => {
                let delta = (pointer - *start) / zoom;
                let modifiers = ui.input(|i| i.modifiers);
                let keep_ratio = modifiers.shift && handle.is_some();
                let raw = if let Some(handle) = handle { handle.resize(*bounds, delta, keep_ratio) } else { bounds.translate(delta) };
                let (ghost, guides) = if canvas_tools && *direct_geometry && !modifiers.alt && !keep_ratio {
                    geometry::snap(raw, neighbors, *handle, 6.0 / zoom)
                } else {
                    (raw, Vec::new())
                };
                ui.ctx().set_cursor_icon(handle.map(Handle::cursor).unwrap_or(egui::CursorIcon::Grabbing));
                for item in items {
                    let original = transform(board, zoom, item.rect);
                    board_painter.rect_filled(original, 0.0, ui.visuals().panel_fill.gamma_multiply(0.65));
                    let destination = geometry::scale_rect(item.rect, *bounds, ghost);
                    if canvas_tools {
                        show_ghost(painter, tex, board, zoom, raw_size, *item, destination, border);
                    } else {
                        painter.rect_stroke(transform(board, zoom, destination), 0.0, border, StrokeKind::Outside);
                    }
                }
                if items.len() > 1 {
                    painter.rect_stroke(transform(board, zoom, ghost), 0.0, border, StrokeKind::Outside);
                }
                if stopped && editable && overview_board.is_some_and(|board| !board.contains(pointer)) && handle.is_none() {
                    if items.len() == 1 {
                        out.action = Some(cross_drop(items[0].id, pointer, mode, data));
                    } else {
                        out.notice = Some("Move one layer at a time between boards.");
                    }
                } else if *direct_geometry {
                    let ghost_mapped = transform(board, zoom, ghost);
                    show_size(painter, ui, ghost_mapped, zoom, tr(if handle.is_some() { "Resize" } else { "Move" }));
                    geometry::show_guides(painter, ghost, &guides, |p| board.min + p.to_vec2() * zoom, accent);
                    if canvas_tools {
                        geometry::show_distances(
                            painter,
                            ghost,
                            neighbors,
                            |p| board.min + p.to_vec2() * zoom,
                            accent,
                            &egui::TextStyle::Small.resolve(ui.style()),
                            ui.visuals().panel_fill,
                        );
                    }
                    if stopped && editable && room.contains(pointer) && delta.length() >= 1.0 {
                        out.action = geometry::geometry_action(nodes, items, *bounds, ghost, mode, handle.is_some(), canvas_tools);
                    }
                } else if room.contains(pointer) && overview_board.is_none_or(|board| board.contains(pointer)) {
                    let excluded = items.iter().map(|item| item.id).collect();
                    let source = items.first().and_then(|item| lookup(nodes, item.id)).map(|node| node.source.as_str());
                    if let Some(target) = drop_target(nodes, &excluded, mapped_point(board, zoom, pointer), source) {
                        show_drop(painter, board, zoom, &target, accent);
                        if stopped && editable {
                            let ids: Vec<u64> = items.iter().map(|item| item.id).collect();
                            let mut action = json!({"kind":"move","id":ids[0],"target":target.id,"position":target.position});
                            if canvas_tools {
                                action["ids"] = json!(ids);
                            }
                            out.action = Some(action);
                        }
                    }
                }
            }
        }
    }

    /// A text-editing gesture takes over this frame and skips keyboard selection.
    fn click_selection(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        input: CanvasInput<'_>,
        view: BoardView,
        selection: &BoardSelection<'_>,
        out: &mut CanvasEvent,
    ) -> bool {
        let CanvasInput { data, nodes, editable, overview_board, .. } = input;
        let BoardView { room, board, zoom, pointer, .. } = view;
        let hit_at = selection.hit_at;
        let canvas_tools = ReactData::has_canvas_tools(data);
        let repository = data["repository"] == true;
        let unified = ReactData::is_unified(data);
        if response.clicked() || response.double_clicked() {
            response.request_focus();
            if editable
                && response.double_clicked()
                && let Some(point) = pointer.filter(|p| room.contains(*p) && board.contains(*p))
                && self.pick_text_run(data, nodes, mapped_point(board, zoom, point), out)
            {
                ui.ctx().request_repaint();
                return true;
            }
            if let Some((node, rect)) = hit_at {
                let additive = canvas_tools && ui.input(|i| i.modifiers.shift || i.modifiers.command);
                out.selected = Some(node.id);
                out.extend_selection = additive && !response.double_clicked();
                self.active_rect = Some(Item { id: node.id, rect });
                out.edit_component = response.double_clicked() && node.component_target(repository, unified);
                out.edit_text = response.double_clicked() && literal_hit(node, rect) && !out.edit_component;
                if overview_board.is_some() && editable && out.edit_text {
                    self.begin_inline_text(node, data);
                    out.edit_text = false;
                    out.focused = false;
                    ui.ctx().request_repaint();
                    return true;
                }
            } else if canvas_tools && overview_board.is_none_or(|board| pointer.is_some_and(|p| board.contains(p))) {
                out.clear_selection = true;
            }
        }
        false
    }

    fn keyboard_selection(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        input: CanvasInput<'_>,
        selection: &BoardSelection<'_>,
        out: &mut CanvasEvent,
    ) {
        let CanvasInput { data, nodes, mode, editable, overview_board, .. } = input;
        let BoardSelection { active_items, selected_bounds, selected_node, .. } = selection;
        let (selected_bounds, selected_node) = (*selected_bounds, *selected_node);
        let canvas_tools = ReactData::has_canvas_tools(data);
        let repository = data["repository"] == true;
        let unified = ReactData::is_unified(data);
        out.focused = response.has_focus();
        if canvas_tools
            && out.focused
            && editable
            && selected_node.is_some_and(|node| geometry::movable(node, mode, canvas_tools) && (mode == CanvasMode::Freeform || node.absolute()))
        {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(response.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() });
            });
        }
        if out.focused
            && editable
            && self.drag.is_none()
            && let Some(node) = selected_node
        {
            let keys = ui.input(|i| {
                (
                    i.key_pressed(Key::Delete),
                    i.key_pressed(Key::Enter),
                    i.key_pressed(Key::ArrowLeft),
                    i.key_pressed(Key::ArrowRight),
                    i.key_pressed(Key::ArrowUp),
                    i.key_pressed(Key::ArrowDown),
                    i.modifiers,
                )
            });
            if !canvas_tools && keys.0 && node.can_delete {
                out.action = Some(json!({"kind":"delete","id":node.id}));
            } else if keys.1 {
                out.selected = Some(node.id);
                if let Some((run, rect)) = node.text_runs.iter().find_map(|run| run.rects.first().map(|rect| (run, *rect))) {
                    self.begin_run_text(node, run, rect, data);
                    out.focused = false;
                    ui.ctx().request_repaint();
                    return;
                }
                out.edit_component = node.component_target(repository, unified);
                out.edit_text = node.can_text && node.text_runs.is_empty() && !out.edit_component;
                if overview_board.is_some() && out.edit_text {
                    self.begin_inline_text(node, data);
                    out.edit_text = false;
                    out.focused = false;
                    ui.ctx().request_repaint();
                }
            } else if !keys.6.command
                && !keys.6.alt
                && active_items.iter().all(|item| {
                    lookup(nodes, item.id)
                        .is_some_and(|node| geometry::movable(node, mode, canvas_tools) && (mode == CanvasMode::Freeform || node.absolute()))
                })
                && let Some(bounds) = selected_bounds
            {
                let amount = if keys.6.shift { 10.0 } else { 1.0 };
                let delta = vec2((i32::from(keys.3) - i32::from(keys.2)) as f32, (i32::from(keys.5) - i32::from(keys.4)) as f32) * amount;
                if delta != Vec2::ZERO {
                    out.action = geometry::geometry_action(nodes, active_items, bounds, bounds.translate(delta), mode, false, canvas_tools);
                }
            }
        }
    }

    fn draw_inline_text(&mut self, ui: &mut egui::Ui, nodes: &[Node], data: &Value, board: Rect, zoom: f32, editable: bool, out: &mut CanvasEvent) {
        let Some(edit) = &mut self.inline_text else { return };
        if !editable || data["revision"].as_str() != Some(edit.revision.as_str()) {
            self.inline_text = None;
            return;
        }
        let Some(rect) = edit.rect.or_else(|| {
            self.active_rect.filter(|item| item.id == edit.id).map(|item| item.rect).or_else(|| lookup(nodes, edit.id).and_then(|node| node.rect))
        }) else {
            self.inline_text = None;
            return;
        };
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            self.inline_text = None;
            self.focus_on_draw = true;
            ui.ctx().request_repaint();
            return;
        }
        let bounds = transform(board, zoom, rect);
        let text_rect =
            Rect::from_min_size(bounds.min, vec2(bounds.width().max(100.0), bounds.height().max(24.0))).intersect(board).intersect(ui.clip_rect());
        if !text_rect.is_positive() {
            return;
        }
        let clip = ui.clip_rect();
        ui.set_clip_rect(clip.intersect(board));
        let multiline = edit.run.is_none() && edit.original.contains('\n');
        let edit_id = ui.scope_id().with(("inline_board_text", edit.id, edit.run));
        let widget = if multiline { egui::TextEdit::multiline(&mut edit.value) } else { egui::TextEdit::singleline(&mut edit.value) };
        let widget = if edit.run.is_some() || edit.font_size.is_some() {
            let size = (edit.font_size.unwrap_or(rect.height() * 0.8) * zoom).clamp(12.0, 256.0);
            widget.font(egui::FontId::proportional(size)).margin(vec2(0.0, 0.0))
        } else {
            widget
        };
        let enter = ui.input(|i| i.key_pressed(Key::Enter) && (!multiline || i.modifiers.command));
        let response = ui.put(text_rect, widget.id(edit_id).desired_width(text_rect.width()).hint_text(tr("Edit text")));
        crate::a11y::text(&response, tr("Edit text"), &edit.value);
        ui.set_clip_rect(clip);
        if edit.focus {
            response.request_focus();
            edit.focus = false;
        } else if response.lost_focus() || enter {
            if edit.value != edit.original {
                let mut action = json!({"kind":"text","id":edit.id,"value":edit.value,"revision":edit.revision});
                if let Some(run) = edit.run {
                    action["run"] = json!(run);
                }
                out.action = Some(action);
            }
            self.inline_text = None;
            if enter {
                self.focus_on_draw = true;
                ui.ctx().request_repaint();
            }
        }
    }
}

fn cross_drop(id: u64, position: Pos2, mode: CanvasMode, data: &Value) -> Value {
    json!({"kind":"crossDrop", "id":id, "pos":[position.x, position.y], "revision":data["revision"], "mode":mode.key()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_activation_prefers_deepest_run_across_overlapping_rectangles() {
        let data = json!({"width":100,"revision":"revision","nodes":[
            {"id":1,"tag":"p","rect":[0,0,100,100],"canText":true,"text":"Parent","textRuns":[
                {"index":0,"text":"Parent","rects":[[10,10,35,20]],"bound":false}
            ]},
            {"id":2,"parent":1,"tag":"span","rect":[10,10,20,20],"textRuns":[
                {"index":3,"text":"ไทย","rects":[[12,12,10,10]],"bound":true}
            ]}
        ]});
        let nodes = Node::parse(&data);
        let mut canvas = Canvas::default();
        let board = Rect::from_min_size(pos2(200.0, 100.0), vec2(50.0, 50.0));
        let event = canvas.activate_at(&data, &nodes, board, pos2(208.0, 108.0), true, true);
        assert_eq!(event.selected, Some(2));
        let edit = canvas.inline_text.as_ref().unwrap();
        assert_eq!(edit.run, Some(3));
        assert_eq!(edit.value, "ไทย");
        assert_eq!(edit.rect, Some(Rect::from_min_size(pos2(12.0, 12.0), vec2(10.0, 10.0))));
        canvas.cancel_text_edit();
        let event = canvas.activate_at(&data, &nodes, board, pos2(245.0, 145.0), true, true);
        assert_eq!(event.selected, Some(1));
        assert!(!canvas.editing_text(), "outside direct text must not edit aggregate text");
    }

    #[test]
    fn overview_activation_picks_deepest_layer_and_starts_inline_text() {
        let data = json!({"width":100,"revision":"revision","nodes":[
            {"id":1,"tag":"div","rect":[0,0,100,100]},
            {"id":2,"tag":"span","rect":[10,10,20,20],"text":"Hello", "canText":true}
        ]});
        let nodes = Node::parse(&data);
        let mut canvas = Canvas::default();
        let board = Rect::from_min_size(pos2(200.0, 100.0), vec2(50.0, 50.0));
        let event = canvas.activate_at(&data, &nodes, board, pos2(210.0, 110.0), true, true);
        assert_eq!(event.selected, Some(2));
        assert!(canvas.editing_text());
        canvas.cancel_text_edit();
        assert!(!canvas.editing_text());
        let event = canvas.activate_at(&data, &nodes, board, pos2(190.0, 110.0), true, true);
        assert!(event.selected.is_none());
        assert!(!canvas.editing_text());
    }
}

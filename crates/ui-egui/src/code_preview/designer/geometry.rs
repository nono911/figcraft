use super::{
    canvas::CanvasMode,
    lookup,
    model::{Node, ancestors, px},
};
use egui::{Align2, Color32, CursorIcon, Painter, Pos2, Rect, Stroke, Vec2, pos2, vec2};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy)]
pub(super) struct Item {
    pub id: u64,
    pub rect: Rect,
}

// Zero denotes an edge midpoint; negative and positive denote the minimum
// and maximum edges respectively.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Handle(pub i8, pub i8);

impl Handle {
    pub const ALL: [Self; 8] = [Self(-1, -1), Self(0, -1), Self(1, -1), Self(1, 0), Self(1, 1), Self(0, 1), Self(-1, 1), Self(-1, 0)];

    pub fn point(self, rect: Rect) -> Pos2 {
        let edge = |axis, min, center, max| match axis {
            -1 => min,
            1 => max,
            _ => center,
        };
        pos2(edge(self.0, rect.left(), rect.center().x, rect.right()), edge(self.1, rect.top(), rect.center().y, rect.bottom()))
    }

    pub fn cursor(self) -> CursorIcon {
        match (self.0, self.1) {
            (0, _) => CursorIcon::ResizeVertical,
            (_, 0) => CursorIcon::ResizeHorizontal,
            (x, y) if x == y => CursorIcon::ResizeNwSe,
            _ => CursorIcon::ResizeNeSw,
        }
    }

    // A 10 pt hit radius on each edge can consume the entire layer at overview zoom.
    // Hide the affected handles from both painting and picking so the center stays draggable.
    pub fn visible(rect: Rect) -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(move |h| (h.0 == 0 || rect.width() >= 28.0) && (h.1 == 0 || rect.height() >= 28.0))
    }

    pub fn at(rect: Rect, p: Pos2) -> Option<Self> {
        Self::visible(rect)
            .map(|handle| (handle, handle.point(rect).distance_sq(p)))
            .filter(|(_, distance)| *distance <= 100.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(handle, _)| handle)
    }

    pub fn resize(self, rect: Rect, delta: Vec2, proportional: bool) -> Rect {
        let mut resized = rect;
        if self.0 < 0 {
            resized.min.x = (rect.min.x + delta.x).min(rect.max.x - 1.0);
        } else if self.0 > 0 {
            resized.max.x = (rect.max.x + delta.x).max(rect.min.x + 1.0);
        }
        if self.1 < 0 {
            resized.min.y = (rect.min.y + delta.y).min(rect.max.y - 1.0);
        } else if self.1 > 0 {
            resized.max.y = (rect.max.y + delta.y).max(rect.min.y + 1.0);
        }
        if proportional && self.0 != 0 && self.1 != 0 {
            let scale = resized.size() / rect.size();
            let scale = if (scale.x - 1.0).abs() >= (scale.y - 1.0).abs() { scale.x } else { scale.y };
            let scale = scale.max(1.0 / rect.width()).max(1.0 / rect.height());
            let size = rect.size() * scale;
            if self.0 < 0 {
                resized.min.x = rect.max.x - size.x
            } else {
                resized.max.x = rect.min.x + size.x
            }
            if self.1 < 0 { resized.min.y = rect.max.y - size.y } else { resized.max.y = rect.min.y + size.y }
        }
        resized
    }
}

pub(super) fn roots(nodes: &[Node], selection: &[u64]) -> Vec<u64> {
    let ids: HashSet<u64> = selection.iter().copied().collect();
    nodes.iter().filter(|node| ids.contains(&node.id) && ancestors(nodes, node.id).is_disjoint(&ids)).map(|node| node.id).collect()
}

pub(super) fn items(nodes: &[Node], selection: &[u64], picked: Option<Item>) -> Vec<Item> {
    roots(nodes, selection)
        .into_iter()
        .filter_map(|id| {
            let node = lookup(nodes, id)?;
            let rect = picked.filter(|item| item.id == id).map(|item| item.rect).or(node.rect).or_else(|| node.rects.first().copied())?;
            Some(Item { id, rect })
        })
        .collect()
}

pub(super) fn bounds(items: &[Item]) -> Option<Rect> {
    items.iter().map(|item| item.rect).reduce(Rect::union)
}

pub(super) fn scale_rect(rect: Rect, from: Rect, to: Rect) -> Rect {
    let scale = to.size() / from.size();
    Rect::from_min_size(to.min + (rect.min - from.min) * scale, rect.size() * scale)
}

fn absolute_origin(nodes: &[Node], node: &Node, rect: Rect) -> Pos2 {
    let origin = if let Some(parent) = node.containing_block {
        parent.min
            + vec2(
                node.containing_block_border[3] - node.containing_block_scroll[0],
                node.containing_block_border[0] - node.containing_block_scroll[1],
            )
    } else if node.css("position") == "fixed" {
        Pos2::ZERO
    } else if let Some(parent) = node.offset_parent {
        parent.min + vec2(node.offset_parent_border[3] - node.offset_parent_scroll[0], node.offset_parent_border[0] - node.offset_parent_scroll[1])
    } else {
        let mut parent = node.parent.and_then(|id| lookup(nodes, id));
        let mut origin = Pos2::ZERO;
        // Legacy snapshots do not include an actual offset-parent rect.
        for _ in 0..nodes.len() {
            let Some(ancestor) = parent else { break };
            if ancestor.css("position") != "static" && !ancestor.css("position").is_empty() {
                if let Some(bounds) = ancestor.rects.iter().find(|bounds| bounds.contains(rect.center())).or(ancestor.rect.as_ref()) {
                    origin =
                        bounds.min + vec2(ancestor.length("border-left-width").unwrap_or(0.0), ancestor.length("border-top-width").unwrap_or(0.0));
                }
                break;
            }
            parent = ancestor.parent.and_then(|id| lookup(nodes, id));
        }
        origin
    };
    pos2(
        node.length("left").unwrap_or(rect.left() - origin.x - node.length("margin-left").unwrap_or(0.0)),
        node.length("top").unwrap_or(rect.top() - origin.y - node.length("margin-top").unwrap_or(0.0)),
    )
}

pub(super) fn same_source(nodes: &[Node], items: &[Item]) -> bool {
    let Some(source) = items.first().and_then(|item| lookup(nodes, item.id)).map(|node| &node.source) else { return false };
    items.len() <= 256 && items.iter().all(|item| lookup(nodes, item.id).is_some_and(|node| &node.source == source))
}

pub(super) fn layout_editable(node: &Node, canvas_tools: bool) -> bool {
    if canvas_tools { node.can_layout && node.axis_aligned_pixels != Some(false) } else { node.can_style }
}

pub(super) fn movable(node: &Node, mode: CanvasMode, canvas_tools: bool) -> bool {
    if node.absolute() || mode == CanvasMode::Freeform { layout_editable(node, canvas_tools) } else { node.can_move }
}

fn geometry_values(
    nodes: &[Node],
    node: &Node,
    from: Rect,
    to: Rect,
    mode: CanvasMode,
    resize: bool,
    canvas_tools: bool,
) -> BTreeMap<&'static str, String> {
    let mut values = BTreeMap::new();
    let delta = to.min - from.min;
    if resize {
        let change = to.size() - from.size();
        if change.x.abs() > 0.05 {
            let width = node.length("width").unwrap_or(from.width());
            values.insert("width", px((width + change.x).max(1.0)));
        }
        if change.y.abs() > 0.05 {
            let height = node.length("height").unwrap_or(from.height());
            values.insert("height", px((height + change.y).max(1.0)));
        }
        if canvas_tools && node.css("display") == "inline" && !values.is_empty() {
            values.insert("display", "inline-block".into());
        }
    }
    let changed_x = delta.x.abs() > 0.05 || (node.absolute() && resize && values.contains_key("width"));
    let changed_y = delta.y.abs() > 0.05 || (node.absolute() && resize && values.contains_key("height"));
    if (node.absolute() || mode == CanvasMode::Freeform) && (changed_x || changed_y) {
        let position = node.css("position");
        let origin = if node.absolute() {
            absolute_origin(nodes, node, from)
        } else if position == "relative" {
            pos2(
                node.length("left").unwrap_or(-node.length("right").unwrap_or(0.0)),
                node.length("top").unwrap_or(-node.length("bottom").unwrap_or(0.0)),
            )
        } else {
            values.insert("position", "relative".into());
            Pos2::ZERO
        };
        if !resize || changed_x {
            values.insert("left", px(origin.x + delta.x));
            if canvas_tools && !matches!(node.css("right"), "" | "auto") {
                values.insert("right", "auto".into());
            }
        }
        if !resize || changed_y {
            values.insert("top", px(origin.y + delta.y));
            if canvas_tools && !matches!(node.css("bottom"), "" | "auto") {
                values.insert("bottom", "auto".into());
            }
        }
    }
    values
}

pub(super) fn geometry_action(
    nodes: &[Node],
    items: &[Item],
    from: Rect,
    to: Rect,
    mode: CanvasMode,
    resize: bool,
    canvas_tools: bool,
) -> Option<Value> {
    if !same_source(nodes, items) {
        return None;
    }
    let mut edits = Vec::new();
    for item in items {
        let node = lookup(nodes, item.id)?;
        if !layout_editable(node, canvas_tools) {
            return None;
        }
        let target = scale_rect(item.rect, from, to);
        let values = geometry_values(nodes, node, item.rect, target, mode, resize, canvas_tools);
        if !values.is_empty() {
            edits.push(json!({"id":item.id,"values":values}));
        }
    }
    let edit = edits.first()?;
    if canvas_tools {
        Some(json!({"kind":"styles","id":edit["id"],"ids": items.iter().map(|item| item.id).collect::<Vec<_>>(),"edits":edits}))
    } else {
        Some(json!({"kind":"style","id":edit["id"],"values":edit["values"]}))
    }
}

pub(super) fn candidates(nodes: &[Node], items: &[Item], viewport: Rect) -> Vec<Rect> {
    let excluded: HashSet<u64> = items.iter().map(|item| item.id).collect();
    let parents: HashSet<Option<u64>> = items.iter().filter_map(|item| lookup(nodes, item.id)).map(|node| node.parent).collect();
    let mut rects = vec![viewport];
    for node in nodes {
        if (parents.contains(&node.parent) || parents.contains(&Some(node.id)))
            && !excluded.contains(&node.id)
            && ancestors(nodes, node.id).is_disjoint(&excluded)
        {
            rects.extend(node.rects.iter().copied());
        }
    }
    rects
}

#[derive(Clone, Copy)]
pub(super) struct Guide {
    vertical: bool,
    value: f32,
    neighbor: Rect,
}

fn axis(rect: Rect, x: bool) -> [f32; 3] {
    if x { [rect.left(), rect.center().x, rect.right()] } else { [rect.top(), rect.center().y, rect.bottom()] }
}

pub(super) fn snap(rect: Rect, candidates: &[Rect], handle: Option<Handle>, threshold: f32) -> (Rect, Vec<Guide>) {
    let mut result = rect;
    let mut guides = Vec::new();
    for x in [true, false] {
        let direction = handle.map(|handle| if x { handle.0 } else { handle.1 });
        if direction == Some(0) {
            continue;
        }
        let anchors = axis(rect, x);
        let anchor_slice = match direction {
            Some(-1) => &anchors[..1],
            Some(1) => &anchors[2..],
            _ => &anchors[..],
        };
        let mut best: Option<(f32, f32, Rect)> = None;
        for candidate in candidates {
            for value in axis(*candidate, x) {
                for anchor in anchor_slice {
                    let delta = value - *anchor;
                    if delta.abs() <= threshold && best.is_none_or(|(best, _, _)| delta.abs() < best.abs()) {
                        best = Some((delta, value, *candidate));
                    }
                }
            }
        }
        if let Some((delta, value, neighbor)) = best {
            match (x, direction) {
                (true, Some(-1)) if result.width() - delta >= 1.0 => result.min.x += delta,
                (true, Some(1)) if result.width() + delta >= 1.0 => result.max.x += delta,
                (false, Some(-1)) if result.height() - delta >= 1.0 => result.min.y += delta,
                (false, Some(1)) if result.height() + delta >= 1.0 => result.max.y += delta,
                (true, None) => result = result.translate(vec2(delta, 0.0)),
                (false, None) => result = result.translate(vec2(0.0, delta)),
                _ => continue,
            }
            guides.push(Guide { vertical: x, value, neighbor });
        }
    }
    (result, guides)
}

pub(super) fn show_guides(painter: &Painter, rect: Rect, guides: &[Guide], map: impl Fn(Pos2) -> Pos2, color: Color32) {
    for guide in guides {
        let (a, b) = if guide.vertical {
            (pos2(guide.value, rect.top().min(guide.neighbor.top())), pos2(guide.value, rect.bottom().max(guide.neighbor.bottom())))
        } else {
            (pos2(rect.left().min(guide.neighbor.left()), guide.value), pos2(rect.right().max(guide.neighbor.right()), guide.value))
        };
        painter.line_segment([map(a), map(b)], Stroke::new(1.0, color));
        for point in [a, b] {
            painter.circle_filled(map(point), 2.5, color);
        }
    }
}

pub(super) fn show_distances(
    painter: &Painter,
    rect: Rect,
    neighbors: &[Rect],
    map: impl Fn(Pos2) -> Pos2,
    color: Color32,
    font: &egui::FontId,
    background: Color32,
) {
    let mut gaps: [Option<(f32, Pos2, Pos2)>; 4] = [None; 4];
    for neighbor in neighbors {
        let mut offer = |index: usize, a: Pos2, b: Pos2| {
            let gap = a.distance(b);
            if gap > 0.5 && gaps[index].is_none_or(|(existing, _, _)| gap < existing) {
                gaps[index] = Some((gap, a, b));
            }
        };
        let overlap_x = (rect.left().max(neighbor.left()), rect.right().min(neighbor.right()));
        let overlap_y = (rect.top().max(neighbor.top()), rect.bottom().min(neighbor.bottom()));
        if overlap_y.0 < overlap_y.1 {
            let y = (overlap_y.0 + overlap_y.1) * 0.5;
            if neighbor.right() <= rect.left() {
                offer(0, pos2(neighbor.right(), y), pos2(rect.left(), y));
            }
            if neighbor.left() >= rect.right() {
                offer(1, pos2(rect.right(), y), pos2(neighbor.left(), y));
            }
            if neighbor.contains_rect(rect) {
                offer(0, pos2(neighbor.left(), y), pos2(rect.left(), y));
                offer(1, pos2(rect.right(), y), pos2(neighbor.right(), y));
            }
        }
        if overlap_x.0 < overlap_x.1 {
            let x = (overlap_x.0 + overlap_x.1) * 0.5;
            if neighbor.bottom() <= rect.top() {
                offer(2, pos2(x, neighbor.bottom()), pos2(x, rect.top()));
            }
            if neighbor.top() >= rect.bottom() {
                offer(3, pos2(x, rect.bottom()), pos2(x, neighbor.top()));
            }
            if neighbor.contains_rect(rect) {
                offer(2, pos2(x, neighbor.top()), pos2(x, rect.top()));
                offer(3, pos2(x, rect.bottom()), pos2(x, neighbor.bottom()));
            }
        }
    }
    for (gap, a, b) in gaps.into_iter().flatten() {
        let (a, b) = (map(a), map(b));
        let normal = (b - a).normalized().rot90() * 3.0;
        let stroke = Stroke::new(1.0, color);
        painter.line_segment([a, b], stroke);
        for point in [a, b] {
            painter.line_segment([point - normal, point + normal], stroke);
        }
        let text = format!("{gap:.0}");
        let galley = painter.layout_no_wrap(text, font.clone(), color);
        let label = Rect::from_center_size(a.lerp(b, 0.5), galley.size() + vec2(8.0, 4.0));
        painter.rect_filled(label, 2.0, background);
        painter.text(label.center(), Align2::CENTER_CENTER, galley.text(), font.clone(), color);
    }
}

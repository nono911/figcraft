//! The design-facing layer tree for measured source elements.
use super::{Designer, model::Node};
use crate::{
    a11y,
    i18n::tr,
    icons::{self, Icon},
    theme::{self, Tokens},
};
use egui::{Color32, Id, Key, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::collections::{HashMap, HashSet};

impl Node {
    /// A source primitive has the design type of its rendered element. Shared calls remain
    /// instances even when their measured root is an ordinary HTML element.
    pub(super) fn design_icon(&self) -> Icon {
        if self.scope == "instance" || self.can_edit_shared {
            return Icon::Instance;
        }
        if self.scope == "component" || self.scope == "definition" || (self.scope == "shared" && self.parent.is_none()) {
            return Icon::Component;
        }
        if self.custom_component() {
            return Icon::Instance;
        }
        match self.tag.as_str() {
            "svg" | "path" | "g" | "circle" | "ellipse" | "line" | "polygon" | "polyline" | "rect" | "use" => Icon::Vector,
            "img" | "picture" | "image" => Icon::Image,
            "video" => Icon::Video,
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "label" | "strong" | "b" | "em" | "i" | "small" | "text" | "code" | "legend"
            | "caption" | "figcaption" => Icon::Text,
            "span" | "div" if self.text.as_deref().is_some_and(|text| !text.trim().is_empty()) => Icon::Text,
            _ => Icon::Frame,
        }
    }

    pub(super) fn design_kind(&self) -> &'static str {
        match self.design_icon() {
            Icon::Instance => "Instance",
            Icon::Component => "Component",
            Icon::Vector => "Vector",
            Icon::Image => "Image",
            Icon::Video => "Video",
            Icon::Text => "Text",
            _ => "Frame",
        }
    }

    /// No raw source names, class selectors or aggregate descendant text in the design view.
    pub(super) fn design_name(&self) -> String {
        let kind = self.design_icon();
        if matches!(kind, Icon::Instance) && !self.component.is_empty() {
            return humanize_component(&self.component);
        }
        let semantic = self.semantic_name();
        for key in ["aria-label", "alt", "placeholder", "title"] {
            if let Some(value) = self.props.get(key).and_then(|value| short_text(value)) {
                return value;
            }
        }
        if let Some(value) = self.text.as_deref().and_then(short_text) {
            return value;
        }
        // The live measurement's label can be the entire subtree's text. Only use it for
        // elements with their own content or label, where it names the element itself.
        if (matches!(kind, Icon::Text | Icon::Image | Icon::Video | Icon::Vector)
            || matches!(semantic, "Button" | "Link" | "Input" | "Checkbox" | "Radio button" | "Select" | "Text area"))
            && !self.live_label.eq_ignore_ascii_case(&self.tag)
            && let Some(value) = short_text(&self.live_label)
        {
            return value;
        }
        tr(semantic).to_owned()
    }

    fn custom_component(&self) -> bool {
        // Normalized boards use named primitives (Div, H1, Svg, TextInput, Page, …) and
        // distinct shared call metadata. A repository has intrinsic tags and custom calls.
        !self.component.is_empty()
            && (!self.component.eq_ignore_ascii_case(&self.tag) || self.tag.starts_with(|ch: char| ch.is_ascii_uppercase()))
            && !matches!(self.component.as_str(), "Page" | "TextInput" | "ScIf" | "ScFor" | "Slot")
    }

    fn semantic_name(&self) -> &'static str {
        let kind = self.design_kind();
        if kind != "Frame" && kind != "Text" {
            return kind;
        }
        let role = self.props.get("role").map_or("", String::as_str);
        match (self.tag.as_str(), role) {
            ("body" | "html" | "x-dc", _) => "Page",
            ("header", _) | (_, "banner") => "Header",
            ("footer", _) | (_, "contentinfo") => "Footer",
            ("main", _) | (_, "main") => "Main content",
            ("nav", _) | (_, "navigation") => "Navigation",
            ("aside", _) | (_, "complementary") => "Sidebar",
            (_, "dialog" | "alertdialog") | ("dialog", _) => "Dialog",
            ("article", _) | (_, "article") => "Article",
            ("section", _) | (_, "region") => "Section",
            ("form", _) | (_, "form") => "Form",
            ("ul" | "ol" | "dl", _) | (_, "list") => "List",
            ("li", _) | (_, "listitem") => "List item",
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", _) | (_, "heading") => "Heading",
            ("button", _) | (_, "button") => "Button",
            ("a", _) | (_, "link") => "Link",
            ("input", _) if self.props.get("type").is_some_and(|ty| ty == "checkbox") => "Checkbox",
            ("input", _) if self.props.get("type").is_some_and(|ty| ty == "radio") => "Radio button",
            ("input", _) | (_, "textbox") => "Input",
            ("select", _) | (_, "combobox") => "Select",
            ("textarea", _) => "Text area",
            ("table", _) | (_, "table") => "Table",
            ("tr", _) | (_, "row") => "Table row",
            ("td" | "th", _) | (_, "cell") => "Cell",
            ("label", _) => "Label",
            _ if kind == "Text" => "Text",
            _ if matches!(self.css("display"), "grid" | "inline-grid") => "Grid",
            _ if matches!(self.css("display"), "flex" | "inline-flex") => {
                if self.css("flex-direction").starts_with("column") {
                    "Column"
                } else {
                    "Row"
                }
            }
            _ => "Frame",
        }
    }
}

fn short_text(value: &str) -> Option<String> {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return None;
    }
    // Keep logical Unicode order and bound label sizes; the painter elides to the row width.
    let mut chars = normalized.chars();
    let mut name: String = chars.by_ref().take(120).collect();
    if chars.next().is_some() {
        name.push('…');
    }
    Some(name)
}

fn humanize_component(component: &str) -> String {
    let component = component.rsplit('.').next().unwrap_or(component);
    let mut name = String::new();
    let mut previous = None::<char>;
    let mut chars = component.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_uppercase()
            && previous.is_some_and(|prev| {
                prev.is_ascii_lowercase()
                    || prev.is_ascii_digit()
                    || (prev.is_ascii_uppercase() && chars.peek().is_some_and(char::is_ascii_lowercase))
            })
        {
            name.push(' ');
        }
        name.push(ch);
        previous = Some(ch);
    }
    name
}

struct Tree {
    index: HashMap<u64, usize>,
    children: Vec<Vec<usize>>,
    roots: Vec<usize>,
}

impl Tree {
    fn new(nodes: &[Node]) -> Self {
        let index: HashMap<_, _> = nodes.iter().enumerate().map(|(i, node)| (node.id, i)).collect();
        let mut children = vec![Vec::new(); nodes.len()];
        let mut roots = Vec::new();
        for (i, node) in nodes.iter().enumerate() {
            if let Some(parent) = node.parent.and_then(|parent| index.get(&parent)) {
                children[*parent].push(i);
            } else {
                roots.push(i);
            }
        }
        Self { index, children, roots }
    }

    fn ancestors<'a>(&'a self, nodes: &'a [Node], i: usize) -> impl Iterator<Item = u64> + 'a {
        let mut parent = nodes[i].parent;
        let mut seen = HashSet::new();
        std::iter::from_fn(move || {
            let id = parent.filter(|id| seen.insert(*id))?;
            parent = self.index.get(&id).and_then(|i| nodes[*i].parent);
            Some(id)
        })
    }

    fn rows(&self, nodes: &[Node], collapsed: &HashSet<u64>, selection: &[u64], query: &str) -> Vec<LayerRow> {
        let mut names: Vec<_> = nodes.iter().map(Node::design_name).collect();
        let mut counts = HashMap::<_, usize>::new();
        for (n, name) in nodes.iter().zip(&names) {
            *counts.entry((n.parent, name.clone())).or_default() += 1;
        }
        let mut ordinal = HashMap::<_, usize>::new();
        for (n, name) in nodes.iter().zip(&mut names) {
            let key = (n.parent, name.clone());
            if counts[&key] > 1 {
                let number = ordinal.entry(key).or_default();
                *number += 1;
                name.push_str(&format!(" {}", *number));
            }
        }
        let mut shown = HashSet::new();
        let searching = !query.is_empty();
        if searching {
            for (i, n) in nodes.iter().enumerate() {
                if names[i].to_lowercase().contains(query) || n.text.as_ref().is_some_and(|text| text.to_lowercase().contains(query)) {
                    shown.insert(n.id);
                    for id in self.ancestors(nodes, i) {
                        if !shown.insert(id) {
                            break;
                        }
                    }
                }
            }
        }
        let mut rows = Vec::new();
        let mut remaining: Vec<_> = self.roots.iter().rev().map(|i| (*i, 0, None)).collect();
        let mut visited = HashSet::new();
        let selected: HashSet<_> = selection.iter().copied().collect();
        while let Some((i, depth, inside)) = remaining.pop() {
            let node = &nodes[i];
            if !visited.insert(i) || (searching && !shown.contains(&node.id)) {
                continue;
            }
            let selected = selected.contains(&node.id);
            let child_inside = if selected { Some(node.design_icon()) } else { inside };
            let has_children = !self.children[i].is_empty() && (!searching || self.children[i].iter().any(|c| shown.contains(&nodes[*c].id)));
            rows.push(LayerRow { i, depth, name: std::mem::take(&mut names[i]), has_children, selected, inside });
            if searching || !collapsed.contains(&node.id) {
                remaining.extend(self.children[i].iter().rev().map(|child| (*child, depth + 1, child_inside)));
            }
        }
        rows
    }
}

struct LayerRow {
    i: usize,
    depth: usize,
    name: String,
    has_children: bool,
    selected: bool,
    inside: Option<Icon>,
}

fn component(icon: Icon) -> bool {
    matches!(icon, Icon::Component | Icon::Instance)
}

fn row_id(scope: Id, id: u64) -> Id {
    scope.with(("design_layer_row", id))
}

const ROW: f32 = 28.0;

impl Designer {
    pub(super) fn design_layers(&mut self, ui: &mut Ui, nodes: &[Node], busy: bool) -> bool {
        let t = Tokens::get(ui.ctx());
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(16.0, 24.0), Sense::hover());
            icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(14.0, 14.0)), Icon::Search, t.icon_secondary);
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.query).hint_text(tr("Search layers")).desired_width((ui.available_width() - 26.0).max(20.0)),
            );
            a11y::text(&search, tr("Search layers"), &self.query);
            if !self.query.is_empty() && icons::button(ui, Icon::Close, 24.0, false, tr("Clear search")).clicked() {
                self.query.clear();
            }
        });
        ui.add_space(4.0);
        let tree = Tree::new(nodes);
        let scope = ui.scope_id();
        let seen = scope.with(("last_layer_selection", &self.file, &self.route, &self.component_editing));
        let previous = ui.data(|data| data.get_temp::<Option<u64>>(seen)).flatten();
        let reveal = previous != self.selected;
        if reveal {
            ui.data_mut(|data| data.insert_temp(seen, self.selected));
            if let Some(i) = self.selected.and_then(|id| tree.index.get(&id)) {
                for id in tree.ancestors(nodes, *i) {
                    self.collapsed.remove(&id);
                }
            }
        }
        let query = self.query.trim().to_lowercase();
        let rows = tree.rows(nodes, &self.collapsed, &self.selection, &query);
        if rows.is_empty() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(tr(if query.is_empty() { "No elements loaded." } else { "No matching layers." })).color(t.text_secondary),
                )
                .wrap(),
            );
            return false;
        }
        let mut choice = None;
        let mut focused = false;
        let mut focus_next = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("design_layers_scroll").show_viewport(ui, |ui, viewport| {
            let top = ui.max_rect().top();
            let left = ui.max_rect().left();
            let width = ui.available_width().max(1.0);
            let pitch = ROW + 1.0;
            ui.set_height((rows.len() as f32 * pitch).max(viewport.height()));
            ui.set_width(width);
            a11y::container(ui, egui::accesskit::Role::Tree, tr("Layers"));
            if reveal && let Some(i) = rows.iter().position(|row| Some(nodes[row.i].id) == self.selected) {
                ui.scroll_to_rect(Rect::from_min_size(pos2(left, top + i as f32 * pitch), vec2(width, ROW)), None);
            }
            let first = (viewport.min.y / pitch).floor().max(0.0) as usize;
            let last = ((viewport.max.y / pitch).ceil() as usize).saturating_add(1).min(rows.len());
            for (i, row) in rows.iter().enumerate().take(last).skip(first) {
                let node = &nodes[row.i];
                let rect = Rect::from_min_size(pos2(left, top + i as f32 * pitch), vec2(width, ROW));
                let open = !query.is_empty() || !self.collapsed.contains(&node.id);
                let rtl = crate::widgets::rtl(ui);
                let indent = (row.depth as f32 * 12.0).min((width - 64.0).max(0.0));
                let disclosure = rect.left() + indent + 12.0;
                let x = |x: f32| crate::widgets::flip_x(rtl, rect, x);
                let disclosure_rect = Rect::from_center_size(pos2(x(disclosure), rect.center().y), vec2(24.0, ROW));
                let click_rect = if row.has_children {
                    if rtl {
                        Rect::from_min_max(rect.min, pos2(disclosure_rect.left(), rect.bottom()))
                    } else {
                        Rect::from_min_max(pos2(disclosure_rect.right(), rect.top()), rect.max)
                    }
                } else {
                    rect
                };
                let response = ui.interact(click_rect, row_id(scope, node.id), if busy { Sense::hover() } else { Sense::click() });
                a11y::tree_item(
                    &response,
                    &row.name,
                    &a11y::RowInfo {
                        kind: tr(node.design_kind()),
                        depth: row.depth,
                        selected: row.selected,
                        expanded: row.has_children.then_some(open),
                        hidden: false,
                        locked: false,
                    },
                );
                if busy {
                    a11y::disabled(&response);
                }
                let glyph = node.design_icon();
                paint_row(ui, &t, rect, &response, row, glyph);
                if row.has_children {
                    if query.is_empty() {
                        let disclosure_button = ui.interact(disclosure_rect, scope.with(("design_layer_disclosure", node.id)), Sense::click());
                        let label = if open { tr("Collapse layer") } else { tr("Expand layer") };
                        a11y::button(&disclosure_button, label);
                        if disclosure_button.clicked() {
                            if open {
                                self.collapsed.insert(node.id);
                            } else {
                                self.collapsed.remove(&node.id);
                            }
                        }
                        if disclosure_button.hovered() {
                            ui.painter().rect_filled(disclosure_rect.shrink(3.0), 4.0, t.hover);
                        }
                        disclosure_button.on_hover_text(label);
                    }
                    icons::paint(
                        ui.painter(),
                        Rect::from_center_size(disclosure_rect.center(), vec2(12.0, 12.0)),
                        crate::widgets::disclosure_icon(open, rtl),
                        t.icon_secondary,
                    );
                }
                let ink = if component(glyph) { t.component } else { t.text };
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(pos2(x(disclosure + 23.0), rect.center().y), vec2(14.0, 14.0)),
                    glyph,
                    if component(glyph) { t.component } else { t.icon },
                );
                let start = disclosure + 35.0;
                crate::bidi::paint_name_from(
                    ui.painter(),
                    pos2(x(start), rect.center().y),
                    rtl,
                    &row.name,
                    if row.depth == 0 || row.selected { theme::semibold(12.0) } else { theme::regular(12.0) },
                    ink,
                    (rect.right() - start - 5.0).max(1.0),
                );
                if response.clicked() {
                    response.request_focus();
                    let extend = self.react.canvas_tools() && ui.input(|input| input.modifiers.shift || input.modifiers.command);
                    choice = Some((node.id, extend, false, false));
                }
                if response.double_clicked() {
                    let component = node.component_target(self.react.repository, self.react.unified);
                    choice = Some((node.id, false, component, node.can_text && !component));
                }
                if response.has_focus() && !busy {
                    focused = true;
                    ui.memory_mut(|m| {
                        m.set_focus_lock_filter(
                            response.id,
                            egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() },
                        )
                    });
                    let key = |key| ui.input(|input| !input.modifiers.command && !input.modifiers.alt && input.key_pressed(key));
                    let next = if key(Key::ArrowUp) {
                        i.checked_sub(1)
                    } else if key(Key::ArrowDown) {
                        (i + 1 < rows.len()).then_some(i + 1)
                    } else if key(Key::ArrowLeft) && query.is_empty() && row.has_children && open {
                        self.collapsed.insert(node.id);
                        None
                    } else if key(Key::ArrowRight) && query.is_empty() && row.has_children && !open {
                        self.collapsed.remove(&node.id);
                        None
                    } else if key(Key::ArrowLeft) {
                        node.parent.and_then(|id| rows.iter().position(|r| nodes[r.i].id == id))
                    } else if key(Key::ArrowRight) && row.has_children && open {
                        (i + 1 < rows.len()).then_some(i + 1)
                    } else {
                        None
                    };
                    if let Some(next) = next {
                        let id = nodes[rows[next].i].id;
                        choice = Some((id, false, false, false));
                        focus_next = Some(row_id(scope, id));
                        ui.scroll_to_rect(Rect::from_min_size(pos2(left, top + next as f32 * pitch), vec2(width, ROW)), None);
                    }
                }
                response.on_hover_text(format!("{} · {}", row.name, tr(node.design_kind())));
            }
        });
        if let Some((id, extend, edit_component, edit_text)) = choice
            && self.select_with(nodes, Some(id), extend)
        {
            if let Some(focus) = focus_next {
                ui.memory_mut(|m| m.request_focus(focus));
            }
            if edit_component {
                self.component_editor = true;
            }
            if edit_text {
                self.focus_text = true;
            }
        }
        focused
    }
}

fn paint_row(ui: &Ui, t: &Tokens, rect: Rect, response: &Response, row: &LayerRow, glyph: Icon) {
    let bg = if row.selected {
        if component(glyph) { t.component_row } else { t.selected_row }
    } else if response.hovered() {
        t.hover
    } else if row.inside.is_some_and(component) {
        t.component_row_child
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 4.0, bg);
    if row.selected {
        let x = if crate::widgets::rtl(ui) { rect.right() - 1.0 } else { rect.left() + 1.0 };
        ui.painter().vline(x, rect.top() + 5.0..=rect.bottom() - 5.0, Stroke::new(2.0, if component(glyph) { t.component } else { t.accent_strong }));
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect.shrink(1.0), 4.0, Stroke::new(1.0, t.focus), StrokeKind::Inside);
        a11y::own_focus(response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn design_names_keep_visible_text_and_shared_component_types() {
        let nodes = Node::parse(&json!({"nodes":[
            {"id":1,"tag":"div","component":"Div","label":"แดชบอร์ด รายการอื่น","computed":{"display":"flex","flex-direction":"column"}},
            {"id":2,"tag":"h1","component":"H1","parent":1,"text":"แดชบอร์ด"},
            {"id":3,"tag":"div","component":"PatientProfileCard","scope":"instance","parent":1,"canEditShared":true},
            {"id":4,"tag":"svg","component":"Svg","parent":3},
            {"id":5,"tag":"div","scope":"shared","component":"Div"}
        ]}));
        assert_eq!(nodes[0].design_name(), "Column");
        assert_eq!(nodes[1].design_name(), "แดชบอร์ด");
        assert_eq!(nodes[1].design_icon(), Icon::Text);
        assert_eq!(nodes[2].design_name(), "Patient Profile Card");
        assert_eq!(nodes[2].design_icon(), Icon::Instance);
        assert_eq!(nodes[3].design_icon(), Icon::Vector);
        assert_eq!(nodes[4].design_icon(), Icon::Component);
    }

    #[test]
    fn search_reveals_ancestors_and_disambiguates_siblings() {
        let nodes = Node::parse(&json!({"nodes":[
            {"id":1,"tag":"main"},
            {"id":2,"tag":"div","parent":1},
            {"id":3,"tag":"div","parent":1},
            {"id":4,"tag":"span","parent":3,"text":"กำหนดการ"}
        ]}));
        let tree = Tree::new(&nodes);
        let collapsed = HashSet::from([3]);
        let rows = tree.rows(&nodes, &collapsed, &[], "");
        assert_eq!(rows.len(), 3);
        assert_ne!(rows[1].name, rows[2].name);
        let rows = tree.rows(&nodes, &collapsed, &[1], "กำหนดการ");
        assert_eq!(rows.iter().map(|row| nodes[row.i].id).collect::<Vec<_>>(), vec![1, 3, 4]);
        assert_eq!(rows[2].depth, 2);
        assert_eq!(rows[2].inside, Some(Icon::Frame));
        assert!(tree.rows(&nodes, &collapsed, &[], "<span>").is_empty());
    }
}

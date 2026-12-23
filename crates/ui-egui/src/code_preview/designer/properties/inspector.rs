//! Source-aware canvas controls. Presets produce ordinary CSS drafts, so users can
//! inspect and combine edits before committing a single undoable change.
use super::{Designer, FieldDraft, Node, Ui, Value, json, lookup, tr};
use std::collections::BTreeMap;

#[derive(Default)]
pub(in super::super) struct Inspector {
    name: String,
    slot: bool,
    token_target: usize,
    token_filter: String,
    swap_filter: String,
    breakpoint: usize,
    selection: Option<u64>,
}

#[derive(Clone, Copy)]
pub(in super::super) enum Size {
    Hug,
    Fill,
    Fixed,
}

pub(in super::super) fn sizing(node: &Node, parent: Option<&Node>, axis: &str, size: Size) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    let width = axis == "width";
    let main_axis =
        parent.is_some_and(|p| matches!(p.css("display"), "flex" | "inline-flex") && (p.css("flex-direction").starts_with("column") != width));
    let fill = matches!(size, Size::Fill);
    if main_axis {
        values.insert("flex-grow".into(), if fill { "1" } else { "0" }.into());
        values.insert("flex-shrink".into(), if fill { "1" } else { "0" }.into());
        values.insert("flex-basis".into(), if fill { "0px" } else { "auto" }.into());
    }
    let value = match size {
        Size::Fixed => {
            let Some(rect) = node.rect else { return BTreeMap::new() };
            values.insert("box-sizing".into(), "border-box".into());
            format!("{:.2}px", if width { rect.width() } else { rect.height() })
        }
        Size::Hug => "fit-content".into(),
        Size::Fill if main_axis => {
            values.insert(format!("min-{axis}"), "0px".into());
            "auto".into()
        }
        Size::Fill => {
            values.insert("box-sizing".into(), "border-box".into());
            "100%".into()
        }
    };
    values.insert(axis.into(), value);
    values
}

pub(in super::super) fn pin(node: &Node, right: bool, bottom: bool) -> Option<BTreeMap<String, String>> {
    let rect = node.rect?;
    let parent = node.containing_block?;
    let [t, r, b, l] = node.containing_block_border;
    let [sx, sy] = node.containing_block_scroll;
    let x = if right { parent.right() - r - rect.right() - sx } else { rect.left() - parent.left() - l + sx };
    let y = if bottom { parent.bottom() - b - rect.bottom() - sy } else { rect.top() - parent.top() - t + sy };
    let mut values = BTreeMap::from([
        ("position".into(), "absolute".into()),
        ("box-sizing".into(), "border-box".into()),
        ("width".into(), format!("{:.2}px", rect.width())),
        ("height".into(), format!("{:.2}px", rect.height())),
    ]);
    for side in ["left", "right", "top", "bottom"] {
        values.insert(side.into(), "auto".into());
        values.insert(format!("margin-{side}"), "0px".into());
    }
    values.insert(if right { "right" } else { "left" }.into(), format!("{x:.2}px"));
    values.insert(if bottom { "bottom" } else { "top" }.into(), format!("{y:.2}px"));
    Some(values)
}

fn set(draft: &mut FieldDraft, values: &[(&str, &str)]) {
    draft.values.extend(values.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
}

fn layout(ui: &mut Ui, node: &Node, nodes: &[Node], draft: &mut FieldDraft) {
    let parent = node.parent.and_then(|id| lookup(nodes, id));
    if node.can_layout && !node.can_style {
        ui.small(tr("This component does not forward styles. Moving or sizing it adds a frame around this instance."));
    }
    ui.horizontal_wrapped(|ui| {
        for (label, direction) in [("Row", "row"), ("Column", "column"), ("Grid", "grid")] {
            let grid = direction == "grid";
            let field = |k: &str| draft.values.get(k).filter(|v| !v.is_empty()).map_or_else(|| node.css(k), String::as_str).to_owned();
            let active = if grid { field("display") == "grid" } else { field("display") == "flex" && field("flex-direction") == direction };
            if ui.selectable_label(active, tr(label)).clicked() {
                if grid {
                    set(draft, &[("display", "grid"), ("grid-template-columns", "repeat(2, minmax(0, 1fr))")]);
                } else {
                    set(draft, &[("display", "flex"), ("flex-direction", direction)]);
                }
            }
        }
        if ui.button(tr("Block")).clicked() {
            set(draft, &[("display", "block")]);
        }
    });
    egui::Grid::new("layout_sizes").num_columns(4).spacing([6.0, 4.0]).show(ui, |ui| {
        for (label, axis) in [("Width", "width"), ("Height", "height")] {
            ui.label(tr(label));
            for (label, size) in [("Hug", Size::Hug), ("Fill", Size::Fill), ("Fixed", Size::Fixed)] {
                if ui.small_button(tr(label)).clicked() {
                    draft.values.extend(sizing(node, parent, axis, size));
                }
            }
            ui.end_row();
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.small(tr("Align"));
        for (label, value) in [("Start", "start"), ("Center", "center"), ("End", "end"), ("Stretch", "stretch")] {
            if ui.small_button(tr(label)).clicked() {
                set(draft, &[("align-items", value)]);
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.small(tr("Gap"));
        for gap in ["0px", "4px", "8px", "12px", "16px", "24px", "32px"] {
            if ui.small_button(gap.trim_end_matches("px")).clicked() {
                set(draft, &[("gap", gap)]);
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.small(tr("Padding"));
        for pad in ["0px", "4px", "8px", "12px", "16px", "24px", "32px"] {
            if ui.small_button(pad.trim_end_matches("px")).clicked() {
                set(draft, &[("padding", pad)]);
            }
        }
    });
    egui::CollapsingHeader::new(tr("Pin to container")).show(ui, |ui| {
        ui.small(tr("Absolute positioning removes this layer from normal flow. Pinning preserves its current size and resets margins."));
        ui.horizontal_wrapped(|ui| {
            for (label, right, bottom) in
                [("Top left", false, false), ("Top right", true, false), ("Bottom left", false, true), ("Bottom right", true, true)]
            {
                if ui
                    .add_enabled(
                        node.containing_block.is_some()
                            && node.axis_aligned_pixels != Some(false)
                            && node.can_layout
                            && matches!(node.css("transform"), "" | "none"),
                        egui::Button::new(tr(label)),
                    )
                    .clicked()
                    && let Some(values) = pin(node, right, bottom)
                {
                    draft.values.extend(values);
                }
            }
            if ui.button(tr("Return to flow")).clicked() {
                set(draft, &[("position", "static"), ("left", "auto"), ("top", "auto"), ("right", "auto"), ("bottom", "auto")]);
            }
        });
    });
}

const TOKEN_FIELDS: [(&str, &str); 9] = [
    ("Fill", "background-color"),
    ("Text", "color"),
    ("Radius", "border-radius"),
    ("Gap", "gap"),
    ("Padding", "padding"),
    ("Font size", "font-size"),
    ("Border", "border-color"),
    ("Shadow", "box-shadow"),
    ("Gradient", "background-image"),
];

fn tokens(ui: &mut Ui, state: &mut Inspector, names: &[String], draft: &mut FieldDraft) {
    if names.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(tr("Bind token to layer")).show(ui, |ui| {
        ui.small(tr("Reference a CSS variable on this layer."));
        ui.horizontal_wrapped(|ui| {
            for (i, (label, _)) in TOKEN_FIELDS.iter().enumerate() {
                ui.selectable_value(&mut state.token_target, i, tr(label));
            }
        });
        ui.add(egui::TextEdit::singleline(&mut state.token_filter).hint_text(tr("Find a CSS variable")).desired_width(f32::INFINITY));
        let filter = state.token_filter.to_lowercase();
        egui::ScrollArea::vertical().id_salt("tokens").max_height(145.0).show(ui, |ui| {
            for name in names.iter().filter(|n| n.to_lowercase().contains(&filter)) {
                if ui.button(name).clicked() {
                    draft.values.insert(TOKEN_FIELDS[state.token_target].1.into(), format!("var({name})"));
                }
            }
        });
    });
}

// Match one literal Tailwind utility family at a time. Preserve classes on
// other breakpoints, states and arbitrary variants, including hover:md:*.
fn grid_columns(class_name: &str, prefix: &str, columns: u8) -> String {
    let family = format!("{prefix}grid-cols-");
    let mut classes: Vec<&str> = class_name.split_whitespace().filter(|word| !word.starts_with(&family)).collect();
    let value = format!("{family}{columns}");
    classes.push(&value);
    classes.join(" ")
}

impl Designer {
    pub(super) fn layout_editor(&mut self, ui: &mut Ui, node: &Node, nodes: &[Node], ready: bool) {
        ui.add_enabled_ui(ready && (node.can_style || node.can_layout), |ui| {
            egui::CollapsingHeader::new(tr("Auto layout")).id_salt("live_auto_layout").default_open(true).show(ui, |ui| {
                layout(ui, node, nodes, &mut self.draft.style);
                tokens(ui, &mut self.inspector, &self.react.token_names, &mut self.draft.style);
                if self.draft.style.dirty() {
                    let changes = self.draft.style.changes();
                    for (name, value) in changes.iter().take(6) {
                        ui.small(format!("{name}  {}", if value.is_empty() { tr("Remove") } else { value }));
                    }
                    if changes.len() > 6 {
                        ui.small(format!("+ {}", changes.len() - 6));
                    }
                }
            });
        });
        if self.react.repository
            && let Some(classes) = self.draft.class_name.as_mut()
            && classes.split_whitespace().any(|word| word == "grid" || word.contains("grid-cols-"))
        {
            ui.add_enabled_ui(ready, |ui| {
                egui::CollapsingHeader::new(tr("Tailwind grid breakpoints")).show(ui, |ui| {
                    let prefixes = ["", "sm:", "md:", "lg:", "xl:", "2xl:"];
                    ui.horizontal_wrapped(|ui| {
                        for (idx, prefix) in prefixes.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.inspector.breakpoint,
                                idx,
                                if idx == 0 { tr("Base") } else { prefix.trim_end_matches(':') },
                            );
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("Columns"));
                        for n in [1, 2, 3, 4, 6, 12] {
                            if ui.small_button(n.to_string()).clicked() {
                                *classes = grid_columns(classes, prefixes[self.inspector.breakpoint], n);
                            }
                        }
                    });
                    ui.small(tr("Use Apply classes to save this breakpoint."));
                });
            });
        }
    }
}

impl Designer {
    pub(in super::super) fn component_panel(&mut self, ui: &mut Ui, node: &Node, nodes: &[Node], ready: bool) -> Option<Value> {
        if self.inspector.selection != Some(node.id) {
            self.inspector.selection = Some(node.id);
            self.inspector.name.clear();
            self.inspector.slot = false;
            self.inspector.swap_filter.clear();
        }
        let mut result = None;
        let clean = ready && !self.draft.dirty();
        let parent = node.parent.and_then(|id| lookup(nodes, id));
        let shared = parent.filter(|n| node.scope == "instance" && n.scope == "shared");
        let calls: Vec<_> = nodes.iter().filter(|n| node.scope == "shared" && n.parent == Some(node.id) && n.scope == "instance").collect();
        let can_extract = if self.react.unified && self.selection.len() > 1 {
            let ids = &self.selection;
            let siblings: Vec<_> = nodes.iter().filter(|n| n.source == node.source && n.source_parent == node.source_parent).collect();
            let positions: Vec<_> = siblings.iter().enumerate().filter(|(_, n)| n.can_extract && ids.contains(&n.id)).map(|(i, _)| i).collect();
            positions.len() == ids.len() && positions.windows(2).all(|pair| pair[1] == pair[0] + 1)
        } else {
            node.can_extract || self.selection.len() > 1
        };
        let edit_shared = self.react.unified && node.can_edit_shared;
        if !can_extract && !node.can_swap && shared.is_none() && calls.is_empty() && !self.component_editor && !edit_shared {
            return None;
        }
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(self.component_editor, tr("Component editor")).clicked() {
                self.component_editor = !self.component_editor;
            }
            if edit_shared {
                if ui.add_enabled(clean, egui::Button::new(tr("Edit shared"))).clicked() {
                    result = Some(json!({"kind":"editShared","id":node.id}));
                }
            } else if let Some(root) = shared
                && ui.add_enabled(clean, egui::Button::new(tr("Edit shared"))).clicked()
            {
                self.select(nodes, Some(root.id));
                self.component_editor = true;
            }
        });
        if self.selected != Some(node.id) || !self.component_editor {
            return result;
        }
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.add_enabled_ui(clean, |ui| {
                if !calls.is_empty() {
                    ui.small(tr("Choose which instance to edit."));
                    for call in calls {
                        let label = if self.dev_mode {
                            format!("{} · {} {}", call.component, tr("line"), call.source_line.unwrap_or(0))
                        } else {
                            call.design_name()
                        };
                        if ui.button(label).on_hover_text(if self.dev_mode { call.source.clone() } else { call.design_name() }).clicked() {
                            self.select(nodes, Some(call.id));
                            self.component_editor = true;
                        }
                    }
                }
                if node.can_swap {
                    ui.strong(tr("Swap instance"));
                    ui.add(egui::TextEdit::singleline(&mut self.inspector.swap_filter).hint_text(tr("Find component")).desired_width(f32::INFINITY));
                    let filter = self.inspector.swap_filter.to_lowercase();
                    egui::ScrollArea::vertical().id_salt("swap_picker").max_height(120.0).show(ui, |ui| {
                        let mut count = 0;
                        for item in &self.react.swap_library {
                            if item.name == node.component || !item.name.to_lowercase().contains(&filter) {
                                continue;
                            }
                            count += 1;
                            if ui.button(&item.name).on_hover_text(if self.dev_mode { &item.source } else { &item.name }).clicked() {
                                result = Some(json!({"kind":"swap","id":node.id,"name":item.name,"source":item.source}));
                            }
                        }
                        if count == 0 {
                            ui.small(tr("No matching components."));
                        }
                    });
                    ui.small(tr("Choose a component with matching content."));
                }
                if can_extract {
                    ui.strong(tr("Create component"));
                    let name = &mut self.inspector.name;
                    ui.add(egui::TextEdit::singleline(name).hint_text("ProfileCard").desired_width(f32::INFINITY));
                    let valid = name.len() <= 80
                        && name.starts_with(|c: char| c.is_ascii_uppercase())
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                    let slot_allowed = node.container() || self.selection.len() > 1;
                    ui.add_enabled(slot_allowed, egui::Checkbox::new(&mut self.inspector.slot, tr("Keep nested layers editable")));
                    ui.small(tr(if self.react.repository && self.dev_mode {
                        "Creates a reusable component here. Next.js route components stay local."
                    } else {
                        "Creates a reusable component in this project."
                    }));
                    if ui.add_enabled(valid, egui::Button::new(tr("Create and replace"))).clicked() {
                        let ids = if self.selection.contains(&node.id) { self.selection.clone() } else { vec![node.id] };
                        result = Some(json!({"kind":"extract","id":node.id,"ids":ids,"name":name,"slot":slot_allowed && self.inspector.slot}));
                    }
                } else if !node.can_swap && shared.is_none() && node.scope != "shared" {
                    ui.small(tr("Choose an editable layer to create a component."));
                }
            });
        });
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flex_fill_respects_parent_direction() {
        let mut row = Node::default();
        row.computed.insert("display".into(), "flex".into());
        let child = Node::default();
        assert_eq!(sizing(&child, Some(&row), "width", Size::Fill)["flex-grow"], "1");
        assert_eq!(sizing(&child, Some(&row), "height", Size::Fill)["height"], "100%");
        row.computed.insert("flex-direction".into(), "column-reverse".into());
        assert_eq!(sizing(&child, Some(&row), "height", Size::Fill)["flex-basis"], "0px");
        assert_eq!(sizing(&child, Some(&row), "width", Size::Hug)["width"], "fit-content");
    }

    #[test]
    fn pin_preserves_scrolled_container_coordinates() {
        use egui::{Rect, pos2, vec2};
        let node = Node {
            rect: Some(Rect::from_min_size(pos2(90., 80.), vec2(40., 30.))),
            containing_block: Some(Rect::from_min_size(pos2(20., 10.), vec2(300., 200.))),
            containing_block_border: [1., 2., 3., 4.],
            containing_block_scroll: [6., 5.],
            ..Default::default()
        };
        let a = pin(&node, false, false).unwrap();
        assert_eq!((&*a["left"], &*a["top"]), ("72.00px", "74.00px"));
        let b = pin(&node, true, true).unwrap();
        assert_eq!((&*b["right"], &*b["bottom"]), ("182.00px", "92.00px"));
        assert_eq!(b["left"], "auto");
    }

    #[test]
    fn breakpoint_preserves_other_variants() {
        assert_eq!(
            grid_columns("grid grid-cols-1 md:grid-cols-2 hover:md:grid-cols-4 gap-4", "md:", 3),
            "grid grid-cols-1 hover:md:grid-cols-4 gap-4 md:grid-cols-3"
        );
    }
}

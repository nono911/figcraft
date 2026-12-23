pub(super) mod inspector;
use super::{Designer, Draft, Node, ancestors, lookup, model::FieldDraft};
use crate::i18n::tr;
use egui::{Color32, Ui, vec2};
pub(super) use inspector::Inspector;
use serde_json::{Value, json};

struct Field {
    label: &'static str,
    key: &'static str,
}

const fn field(label: &'static str, key: &'static str) -> Field {
    Field { label, key }
}

const GEOMETRY: &[Field] = &[
    field("Width", "width"),
    field("Height", "height"),
    field("Left", "left"),
    field("Top", "top"),
    field("Right", "right"),
    field("Bottom", "bottom"),
    field("Box sizing", "box-sizing"),
    field("Minimum width", "min-width"),
    field("Maximum width", "max-width"),
    field("Minimum height", "min-height"),
    field("Maximum height", "max-height"),
];

const SPACING: &[Field] = &[
    field("Padding", "padding"),
    field("Padding top", "padding-top"),
    field("Padding right", "padding-right"),
    field("Padding bottom", "padding-bottom"),
    field("Padding left", "padding-left"),
    field("Margin", "margin"),
    field("Margin top", "margin-top"),
    field("Margin right", "margin-right"),
    field("Margin bottom", "margin-bottom"),
    field("Margin left", "margin-left"),
];

const TYPOGRAPHY: &[Field] = &[
    field("Font family", "font-family"),
    field("Font size", "font-size"),
    field("Font weight", "font-weight"),
    field("Line height", "line-height"),
    field("Letter spacing", "letter-spacing"),
];

const FLEX_GRID: &[Field] = &[
    field("Gap", "gap"),
    field("Row gap", "row-gap"),
    field("Column gap", "column-gap"),
    field("Grid columns", "grid-template-columns"),
    field("Grid rows", "grid-template-rows"),
];

const APPEARANCE: &[Field] = &[
    field("Background image / gradient", "background-image"),
    field("Opacity", "opacity"),
    field("Border width", "border-width"),
    field("Corner radius", "border-radius"),
    field("Box shadow", "box-shadow"),
];

pub(super) const BUTTON_VARIANTS: &[&str] = &["original", "primary", "secondary", "danger"];
pub(super) const BUTTON_SIZES: &[&str] = &["original", "small", "medium", "large"];
const BUTTON_DEFAULTS: &[(&str, &[&str])] = &[("default variant", BUTTON_VARIANTS), ("default size", BUTTON_SIZES)];

pub(super) fn css_color(value: &str) -> Option<Color32> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix("#") {
        if hex.len() == 6 || hex.len() == 8 {
            let parsed = u32::from_str_radix(hex, 16).ok()?;
            let (rgb, alpha) = if hex.len() == 8 { (parsed >> 8, parsed as u8) } else { (parsed, 255) };
            return Some(Color32::from_rgba_unmultiplied((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, alpha));
        }
        return None;
    }
    if value == "transparent" {
        return Some(Color32::TRANSPARENT);
    }
    let body = value.strip_prefix("rgb(").or_else(|| value.strip_prefix("rgba("))?.strip_suffix(")")?;
    let values: Vec<f32> = body.split([',', ' ', '/']).filter(|s| !s.trim().is_empty()).map(|s| s.trim().parse()).collect::<Result<_, _>>().ok()?;
    if values.len() < 3 || values.len() > 4 {
        return None;
    }
    Some(Color32::from_rgba_unmultiplied(
        values[0].clamp(0.0, 255.0) as u8,
        values[1].clamp(0.0, 255.0) as u8,
        values[2].clamp(0.0, 255.0) as u8,
        (values.get(3).copied().unwrap_or(1.0).clamp(0.0, 1.0) * 255.0).round() as u8,
    ))
}

fn css_field(ui: &mut Ui, draft: &mut FieldDraft, node: &Node, field: &Field, color: bool, choices: &[&str]) -> bool {
    let mut apply = false;
    ui.push_id(field.key, |ui| {
        let label = ui.label(tr(field.label));
        let value = draft.values.entry(field.key.to_owned()).or_default();
        let computed = node.css(field.key);
        ui.horizontal(|ui| {
            if color {
                let mut rgba = css_color(if value.is_empty() { computed } else { value }).unwrap_or(Color32::TRANSPARENT).to_srgba_unmultiplied();
                if ui.color_edit_button_srgba_unmultiplied(&mut rgba).on_hover_text(tr("Choose a color")).labelled_by(label.id).changed() {
                    *value = format!("#{:02x}{:02x}{:02x}{:02x}", rgba[0], rgba[1], rgba[2], rgba[3]);
                }
            }
            let reset_width = 34.0;
            let width = (ui.available_width() - reset_width - if choices.is_empty() { 0.0 } else { 62.0 }).max(42.0);
            let response = ui.add(egui::TextEdit::singleline(value).hint_text(computed.to_owned()).desired_width(width)).labelled_by(label.id);
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                apply = true;
            }
            if !choices.is_empty() {
                egui::ComboBox::from_id_salt("choices")
                    .width(38.0)
                    .selected_text("…")
                    .show_ui(ui, |ui| {
                        for choice in choices {
                            if ui.selectable_label(value.as_str() == *choice, *choice).clicked() {
                                *value = (*choice).to_owned();
                            }
                        }
                    })
                    .response
                    .on_hover_text(tr("Choose a value"))
                    .labelled_by(label.id);
            }
            if ui.add_enabled(!value.is_empty(), egui::Button::new("×")).on_hover_text(tr("Remove declaration")).labelled_by(label.id).clicked() {
                value.clear();
            }
        });
    });
    apply
}

fn fields(ui: &mut Ui, draft: &mut FieldDraft, node: &Node, fields: &[Field]) -> bool {
    let mut apply = false;
    for field in fields {
        apply |= css_field(ui, draft, node, field, false, &[]);
    }
    apply
}

fn style_fields(ui: &mut Ui, draft: &mut FieldDraft, node: &Node, expanded: bool, canvas_tools: bool) -> bool {
    let mut apply = false;
    egui::CollapsingHeader::new(tr("Size and position")).default_open(expanded).show(ui, |ui| {
        apply |= css_field(ui, draft, node, &field("Position", "position"), false, &["static", "relative", "absolute", "fixed", "sticky"]);
        apply |= fields(ui, draft, node, GEOMETRY);
        if canvas_tools {
            apply |= fields(ui, draft, node, &[field("Stack order", "z-index"), field("Aspect ratio", "aspect-ratio")]);
            apply |= css_field(ui, draft, node, &field("Overflow", "overflow"), false, &["visible", "hidden", "auto", "scroll", "clip"]);
        }
    });
    egui::CollapsingHeader::new(tr("Appearance")).default_open(expanded).show(ui, |ui| {
        apply |= css_field(ui, draft, node, &field("Background color", "background-color"), true, &[]);
        apply |= css_field(ui, draft, node, &field("Border color", "border-color"), true, &[]);
        apply |= css_field(ui, draft, node, &field("Border style", "border-style"), false, &["none", "solid", "dashed", "dotted", "double"]);
        apply |= fields(ui, draft, node, APPEARANCE);
        if canvas_tools {
            apply |= css_field(ui, draft, node, &field("Filter", "filter"), false, &["none", "blur(4px)", "blur(8px)", "blur(16px)"]);
            apply |= css_field(ui, draft, node, &field("Backdrop filter", "backdrop-filter"), false, &["none", "blur(8px)", "blur(16px)"]);
        }
    });
    egui::CollapsingHeader::new(tr("Typography")).default_open(expanded).show(ui, |ui| {
        apply |= css_field(ui, draft, node, &field("Text color", "color"), true, &[]);
        apply |= fields(ui, draft, node, TYPOGRAPHY);
        apply |= css_field(ui, draft, node, &field("Text alignment", "text-align"), false, &["left", "center", "right", "justify", "start", "end"]);
    });
    egui::CollapsingHeader::new(tr("Spacing")).default_open(false).show(ui, |ui| {
        apply |= fields(ui, draft, node, SPACING);
    });
    egui::CollapsingHeader::new(tr("Layout")).default_open(false).show(ui, |ui| {
        apply |= css_field(
            ui,
            draft,
            node,
            &field("Display", "display"),
            false,
            &["block", "inline", "inline-block", "flex", "inline-flex", "grid", "inline-grid", "none"],
        );
        apply |= css_field(ui, draft, node, &field("Direction", "flex-direction"), false, &["row", "row-reverse", "column", "column-reverse"]);
        apply |= css_field(ui, draft, node, &field("Wrapping", "flex-wrap"), false, &["nowrap", "wrap", "wrap-reverse"]);
        let aligned = &["normal", "start", "end", "center", "stretch", "flex-start", "flex-end", "space-between", "space-around", "space-evenly"];
        apply |= css_field(ui, draft, node, &field("Justify content", "justify-content"), false, aligned);
        apply |= css_field(ui, draft, node, &field("Align items", "align-items"), false, aligned);
        apply |= css_field(ui, draft, node, &field("Align content", "align-content"), false, aligned);
        apply |= fields(ui, draft, node, FLEX_GRID);
        if canvas_tools {
            apply |= fields(
                ui,
                draft,
                node,
                &[
                    field("Grow", "flex-grow"),
                    field("Shrink", "flex-shrink"),
                    field("Basis", "flex-basis"),
                    field("Grid column", "grid-column"),
                    field("Grid row", "grid-row"),
                ],
            );
            apply |= css_field(ui, draft, node, &field("Align self", "align-self"), false, &["auto", "start", "center", "end", "stretch"]);
        }
    });
    apply
}

fn named_field(ui: &mut Ui, name: &str, fields: &mut FieldDraft, choices: &[&str]) -> bool {
    let mut apply = false;
    ui.push_id(name, |ui| {
        let label = ui.label(name);
        ui.horizontal(|ui| {
            if let Some(value) = fields.values.get_mut(name) {
                let width = (ui.available_width() - 68.0).max(42.0);
                if choices.is_empty() {
                    let response = ui.add(egui::TextEdit::singleline(value).desired_width(width).hint_text(tr("Empty string"))).labelled_by(label.id);
                    apply = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                } else {
                    egui::ComboBox::from_id_salt("options")
                        .width(width - 10.0)
                        .selected_text(value.as_str())
                        .show_ui(ui, |ui| {
                            for choice in choices {
                                ui.selectable_value(value, (*choice).to_owned(), *choice);
                            }
                        })
                        .response
                        .labelled_by(label.id);
                }
            }
            apply |= ui.add_enabled(fields.changed(name), egui::Button::new(tr("Apply"))).labelled_by(label.id).clicked();
        });
    });
    apply && fields.changed(name)
}

impl Designer {
    pub(super) fn properties(&mut self, ui: &mut Ui, node: &Node, nodes: &[Node], ready: bool, busy: bool) -> Option<Value> {
        let canvas_tools = self.react.canvas_tools();
        ui.strong(node.label());
        if self.react.enabled {
            if !node.component.is_empty() && (!self.react.repository || node.component != node.tag) {
                ui.label(format!("{}  {}", tr("Component"), node.component));
            }
            let source = if node.source.is_empty() { &self.react.source } else { &node.source };
            if let Some(line) = node.source_line {
                ui.label(egui::RichText::new(format!("{}:{}", source, line)).monospace().small());
            } else {
                ui.small(source);
            }
            if canvas_tools {
                ui.small(tr(match node.scope.as_str() {
                    "shared" => "Shared component source — edits affect its uses.",
                    "instance" => "Component instance — edits affect this call site.",
                    _ => "Element source",
                }));
            }
        }
        if node.rects.len() > 1 {
            ui.label(format!("{} {}. {}", node.rects.len(), tr("rendered instances"), tr("Source edits affect all instances.")));
        }
        if let Some(rect) = node.rect {
            ui.label(format!("{:.0} × {:.0} px", rect.width(), rect.height()));
        }
        if !node.reason.is_empty() {
            ui.label(&node.reason);
        }
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let frame = canvas_tools && !node.can_style && node.can_layout;
            let multi = canvas_tools && self.selection.len() > 1;
            let style_label = if multi {
                "Apply to selection"
            } else if frame {
                "Apply frame"
            } else if self.react.repository {
                "Apply inline styles"
            } else if !self.component_editing.is_empty() {
                "Apply to definition"
            } else if self.react.enabled {
                "Apply instance styles"
            } else {
                "Apply styles"
            };
            let compatible = !multi
                || (self.selection.len() <= 256
                    && self.selection.iter().all(|&id| lookup(nodes, id).is_some_and(|item| item.can_layout && item.source == node.source)));
            if ui
                .add_enabled(ready && compatible && (node.can_style || frame) && self.draft.style.dirty(), egui::Button::new(tr(style_label)))
                .clicked()
            {
                action = self.draft.style_action();
            }
            if multi && !compatible {
                ui.small(tr("Choose editable layers from a single source file."));
            }
            if ui.add_enabled(!busy && self.draft.dirty(), egui::Button::new(tr("Discard edits"))).clicked() {
                self.draft = Draft::from_node(Some(node), &self.react);
                self.notice = None;
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().id_salt("source_properties_scroll").show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if canvas_tools {
                let edit = self.component_panel(ui, node, nodes, ready);
                if action.is_none() {
                    action = edit;
                }
                if self.selected != Some(node.id) {
                    return;
                }
                self.layout_editor(ui, node, nodes, ready);
            }
            if self.react.enabled {
                if let Some(edit) = self.react_properties(ui, node, ready)
                    && action.is_none()
                {
                    action = Some(edit);
                }
                if self.react.repository
                    && let Some(edit) = self.repository_properties(ui, node, ready)
                    && action.is_none()
                {
                    action = Some(edit);
                }
                ui.separator();
            }
            if let Some(text) = self.draft.text.as_mut() {
                let label = ui.label(tr("Text"));
                let response = ui
                    .add_enabled(
                        ready && node.can_text,
                        egui::TextEdit::multiline(text).id_salt("source_text").desired_width(f32::INFINITY).desired_rows(3),
                    )
                    .labelled_by(label.id);
                if self.focus_text && node.can_text && ready {
                    response.request_focus();
                    self.focus_text = false;
                }
                if ui.add_enabled(ready && node.can_text && self.draft.text_changed(), egui::Button::new(tr("Apply text"))).clicked() {
                    action = self.draft.text_action();
                }
                if !node.can_text {
                    ui.label(tr("This text is controlled by the source."));
                }
            } else {
                self.focus_text = false;
            }
            ui.separator();
            if self.react.enabled {
                ui.strong(tr(if self.react.repository {
                    "Inline styles"
                } else if !self.component_editing.is_empty() {
                    "Definition styles"
                } else {
                    "Instance styles"
                }));
            }
            if !node.can_style {
                ui.label(tr(if canvas_tools && node.can_layout {
                    "Use Auto layout to size the instance frame."
                } else {
                    "Styles are read-only for this element."
                }));
            }
            let apply = ui
                .add_enabled_ui(ready && node.can_style, |ui| {
                    ui.small(tr("Enter a CSS value. Empty fields show the computed style."));
                    ui.push_id("instance_styles", |ui| style_fields(ui, &mut self.draft.style, node, !canvas_tools, canvas_tools)).inner
                })
                .inner;
            if apply && action.is_none() {
                action = self.draft.style_action();
            }
            ui.separator();
            ui.heading(tr("Arrange"));
            ui.add_enabled_ui(ready && !self.draft.dirty(), |ui| {
                if let Some(edit) = arrange(ui, node, nodes, &mut self.move_target, self.react.unified)
                    && action.is_none()
                {
                    action = Some(edit);
                }
            });
        });
        if canvas_tools && action.as_ref().is_some_and(|edit| edit["kind"] == "style") && (!node.can_style || self.selection.len() > 1) {
            let ids = if self.selection.contains(&node.id) { self.selection.clone() } else { vec![node.id] };
            let compatible = ids.len() <= 256 && ids.iter().all(|&id| lookup(nodes, id).is_some_and(|n| n.can_layout && n.source == node.source));
            if !compatible {
                self.notice = Some("Choose editable layers from a single source file.");
                return None;
            }
            let values = self.draft.style.changes();
            let edits: Vec<_> = ids.iter().map(|id| json!({"id":id,"values":values})).collect();
            return Some(json!({"kind":"styles","id":node.id,"ids":ids,"edits":edits}));
        }
        action
    }

    fn repository_properties(&mut self, ui: &mut Ui, node: &Node, ready: bool) -> Option<Value> {
        let mut action = None;
        if let Some(class_name) = self.draft.class_name.as_mut() {
            let label = ui.label(tr("className (Tailwind / CSS classes)"));
            let response =
                ui.add_enabled(ready, egui::TextEdit::multiline(class_name).desired_width(f32::INFINITY).desired_rows(3)).labelled_by(label.id);
            let submit = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command);
            if (ui.add_enabled(ready && self.draft.class_changed(), egui::Button::new(tr("Apply classes"))).clicked() || submit) && ready {
                action = self.draft.class_action();
            }
        }
        if let Some(module) = &node.module {
            egui::CollapsingHeader::new(tr("CSS module")).id_salt("repository_css_module").default_open(true).show(ui, |ui| {
                ui.small(&module.source);
                ui.strong(&module.selector);
                ui.small(tr("This rule affects every use of the CSS class."));
                let keys: Vec<String> = self.draft.module.values.keys().cloned().collect();
                for name in keys {
                    if ui.add_enabled_ui(ready, |ui| named_field(ui, &name, &mut self.draft.module, &[])).inner && action.is_none() {
                        action = self.draft.module_action();
                    }
                }
                if ui.add_enabled(ready && self.draft.module.dirty(), egui::Button::new(tr("Apply CSS module styles"))).clicked() && action.is_none()
                {
                    action = self.draft.module_action();
                }
            });
        }
        action
    }

    fn react_properties(&mut self, ui: &mut Ui, node: &Node, ready: bool) -> Option<Value> {
        let mut action = None;
        let keys: Vec<String> = self
            .draft
            .props
            .values
            .keys()
            .filter(|name| {
                self.react.repository || node.component != "Button" || !BUTTON_DEFAULTS.iter().any(|(default, _)| name.as_str() == *default)
            })
            .cloned()
            .collect();
        if !keys.is_empty() {
            let title = if keys.iter().any(|name| self.draft.props.changed(name)) { "Component props (edited)" } else { "Component props" };
            egui::CollapsingHeader::new(tr(title)).id_salt("react_props").default_open(true).show(ui, |ui| {
                for name in keys {
                    let options: Vec<_> = node.prop_options.get(&name).into_iter().flatten().map(String::as_str).collect();
                    let choices: &[&str] = if self.react.repository || self.react.unified && !options.is_empty() {
                        &options
                    } else {
                        match (node.component.as_str(), name.as_str()) {
                            ("Button", "variant") => &["inherit", "original", "primary", "secondary", "danger"],
                            ("Button", "size") => &["inherit", "original", "small", "medium", "large"],
                            _ => &[],
                        }
                    };
                    if ui.add_enabled_ui(ready && node.props.contains_key(&name), |ui| named_field(ui, &name, &mut self.draft.props, choices)).inner
                        && action.is_none()
                    {
                        action = self.draft.property_action(&name);
                    }
                }
            });
        }
        if self.react.repository {
            return action;
        }
        if !node.component.is_empty() && (!self.react.unified || node.can_shared_style.unwrap_or(!node.can_edit_shared)) {
            let default_dirty = node.component == "Button" && BUTTON_DEFAULTS.iter().any(|(name, _)| self.draft.props.changed(name));
            let title = if self.draft.shared.dirty() || default_dirty { "Shared component styles (edited)" } else { "Shared component styles" };
            egui::CollapsingHeader::new(tr(title)).id_salt("react_shared").show(ui, |ui| {
                ui.label(format!("{} {}. {}", tr("Component"), node.component, tr("Shared edits affect every occurrence in this project.")));
                if node.component == "Button" && BUTTON_DEFAULTS.iter().any(|(name, _)| self.draft.props.values.contains_key(*name)) {
                    ui.small(egui::RichText::new("src/components/index.tsx").monospace());
                    ui.small(tr("Defaults affect Button instances using their default option."));
                    for &(name, choices) in BUTTON_DEFAULTS {
                        if self.draft.props.values.contains_key(name)
                            && ui
                                .add_enabled_ui(ready && node.props.contains_key(name), |ui| named_field(ui, name, &mut self.draft.props, choices))
                                .inner
                            && action.is_none()
                        {
                            action = self.draft.property_action(name);
                        }
                    }
                    ui.separator();
                }
                let apply = ui
                    .add_enabled_ui(ready, |ui| {
                        ui.small(tr("Enter a shared CSS override."));
                        ui.push_id("shared_styles", |ui| style_fields(ui, &mut self.draft.shared, node, false, false)).inner
                    })
                    .inner;
                if (ui.add_enabled(ready && self.draft.shared.dirty(), egui::Button::new(tr("Apply shared styles"))).clicked() || apply)
                    && action.is_none()
                {
                    action = self.draft.shared_action();
                }
            });
        }
        if !self.draft.tokens.values.is_empty() {
            let title = if self.draft.tokens.dirty() { "Design tokens (edited)" } else { "Design tokens" };
            egui::CollapsingHeader::new(tr(title)).id_salt("react_tokens").show(ui, |ui| {
                ui.label(tr("Token edits affect every use of the variable."));
                let keys: Vec<String> = self.draft.tokens.values.keys().cloned().collect();
                ui.add_enabled_ui(ready, |ui| {
                    for name in keys {
                        if named_field(ui, &name, &mut self.draft.tokens, &[]) && action.is_none() {
                            action = self.draft.token_action(&name);
                        }
                    }
                });
            });
        }
        action
    }
}

fn arrange(ui: &mut Ui, node: &Node, nodes: &[Node], target: &mut Option<u64>, unified: bool) -> Option<Value> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(node.can_duplicate, egui::Button::new(tr("Duplicate"))).clicked() {
            action = Some(json!({"kind":"duplicate","id":node.id}));
        }
        if ui.add_enabled(node.can_delete, egui::Button::new(tr("Delete"))).clicked() {
            action = Some(json!({"kind":"delete","id":node.id}));
        }
    });
    let mut siblings = nodes.iter().filter(|n| {
        if unified { n.source_parent == node.source_parent && n.source == node.source && n.sibling_target() } else { n.parent == node.parent }
    });
    let previous = siblings.by_ref().take_while(|n| n.id != node.id).last();
    let next = siblings.next();
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(node.can_move && previous.is_some(), egui::Button::new(tr("Move earlier"))).clicked()
            && let Some(previous) = previous
        {
            action = Some(json!({"kind":"move","id":node.id,"target":previous.id,"position":"before"}));
        }
        if ui.add_enabled(node.can_move && next.is_some(), egui::Button::new(tr("Move later"))).clicked()
            && let Some(next) = next
        {
            action = Some(json!({"kind":"move","id":node.id,"target":next.id,"position":"after"}));
        }
    });
    if node.can_move {
        let caption = ui.label(tr("Move to element"));
        let candidates = nodes
            .iter()
            .filter(|other| other.id != node.id && !ancestors(nodes, other.id).contains(&node.id) && (!unified || other.source == node.source));
        egui::ComboBox::from_id_salt("move_target")
            .width((ui.available_width() - 10.0).max(60.0))
            .selected_text(target.and_then(|id| lookup(nodes, id)).map(Node::label).unwrap_or_else(|| tr("Select target").to_owned()))
            .show_ui(ui, |ui| {
                for other in candidates {
                    ui.selectable_value(target, Some(other.id), other.label());
                }
            })
            .response
            .labelled_by(caption.id);
        let selected = target.and_then(|id| lookup(nodes, id));
        ui.horizontal_wrapped(|ui| {
            for (name, position, allowed) in [
                ("Before", "before", selected.is_some_and(|n| if unified { n.sibling_target() } else { n.parent.is_some() })),
                ("After", "after", selected.is_some_and(|n| if unified { n.sibling_target() } else { n.parent.is_some() })),
                ("Inside", "inside", selected.is_some_and(Node::container)),
            ] {
                if ui.add_enabled(allowed, egui::Button::new(tr(name))).clicked()
                    && let Some(id) = *target
                {
                    action = Some(json!({"kind":"move","id":node.id,"target":id,"position":position}));
                }
            }
        });
    }
    ui.add_space(vec2(0.0, 12.0).y);
    action
}

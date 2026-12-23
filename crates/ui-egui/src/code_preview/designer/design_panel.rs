//! The visual inspector for source-backed design layers. Each completed edit
//! travels through the source designer's existing transactional action model.
use super::{
    Designer, Node, lookup,
    model::{Draft, FieldDraft},
    properties::{
        css_color,
        inspector::{Size, pin, sizing},
    },
};
use crate::{
    i18n::tr,
    icons::{self, Icon},
    theme::Tokens,
};
use egui::{Button, Color32, DragValue, Rect, RichText, Sense, TextEdit, Ui, Vec2, vec2};
use serde_json::{Value, json};

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(7.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(RichText::new(tr(title)).strong());
}

fn secondary(ui: &mut Ui, text: &str) {
    let theme = Tokens::get(ui.ctx());
    ui.label(RichText::new(tr(text)).small().color(theme.text_secondary));
}

fn icon_toggle(ui: &mut Ui, icon: Icon, label: &str, selected: bool, size: Vec2) -> bool {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let t = Tokens::get(ui.ctx());
    let response = response.on_hover_text(tr(label));
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, tr(label)));
    let fill = if selected {
        t.selected_row
    } else if response.hovered() || response.has_focus() {
        t.hover
    } else {
        t.field
    };
    ui.painter().rect_filled(rect, 5, fill);
    if response.has_focus() {
        ui.painter().rect_stroke(rect, 5, egui::Stroke::new(1.0, t.focus), egui::StrokeKind::Inside);
    }
    let color = if !ui.is_enabled() {
        t.text_tertiary
    } else if selected {
        t.accent_text
    } else {
        t.icon
    };
    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), icon, color);
    response.clicked()
}

fn value<'a>(draft: &'a FieldDraft, node: &'a Node, key: &str) -> &'a str {
    draft.values.get(key).filter(|v| !v.is_empty() || draft.changed(key)).map_or_else(|| node.css(key), String::as_str)
}

fn set(draft: &mut FieldDraft, key: &str, value: impl Into<String>) {
    draft.values.insert(key.to_owned(), value.into());
}

fn px(value: f32) -> String {
    format!("{value:.2}px")
}

fn number(value: &str, unit: &str) -> Option<f32> {
    let value = if value == "0" { value } else { value.strip_suffix(unit)? };
    value.trim().parse::<f32>().ok().filter(|value| value.is_finite())
}

#[derive(Clone, Copy, Default)]
struct Change {
    edited: bool,
    commit: bool,
}

fn drag(ui: &mut Ui, field: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, suffix: &str, width: f32) -> Change {
    let response = ui
        .add_sized(
            [width.max(42.0), 28.0],
            DragValue::new(value)
                .speed(0.5)
                .range(range)
                .clamp_existing_to_range(false)
                .prefix(format!("{}  ", tr(field)))
                .suffix(suffix)
                .max_decimals(2)
                .update_while_editing(false),
        )
        .on_hover_text(tr(field));
    Change {
        edited: response.changed(),
        commit: response.drag_stopped() || (response.changed() && !response.dragged() && !response.is_pointer_button_down_on()),
    }
}

fn length(ui: &mut Ui, node: &Node, draft: &mut FieldDraft, label: &str, key: &str, fallback: f32, width: f32) -> bool {
    ui.push_id(key, |ui| {
        let current = value(draft, node, key);
        let mut number = number(current, "px").or_else(|| self::number(node.css(key), "px")).unwrap_or(fallback);
        let edit = drag(ui, label, &mut number, 0.0..=100000.0, "", width);
        if edit.edited {
            set(draft, key, px(number));
        }
        edit.commit && draft.changed(key)
    })
    .inner
}

fn string_field(ui: &mut Ui, label: &str, current: &str, multiline: bool) -> (String, Change) {
    ui.push_id(label, |ui| {
        let caption = ui.label(RichText::new(tr(label)).small());
        let mut value = current.to_owned();
        let edit = if multiline { TextEdit::multiline(&mut value).desired_rows(2) } else { TextEdit::singleline(&mut value) };
        let response =
            ui.add_sized([ui.available_width(), if multiline { 44.0 } else { 26.0 }], edit.desired_width(f32::INFINITY)).labelled_by(caption.id);
        let commit = response.lost_focus() && !ui.input(|i| i.key_pressed(egui::Key::Escape));
        (value, Change { edited: response.changed(), commit })
    })
    .inner
}

fn font_picker(ui: &mut Ui, node: &Node, nodes: &[Node], draft: &mut FieldDraft) -> bool {
    let caption = ui.label(RichText::new(tr("Font")).small());
    let mut commit = false;
    let current = value(draft, node, "font-family");
    let current = if current.contains("var(") { node.css("font-family") } else { current };
    let family = current.split(',').next().unwrap_or_default().trim().trim_matches(['"', '\'']).to_owned();
    let title = if family.is_empty() { tr("Default") } else { &family };
    egui::ComboBox::from_id_salt("design_font_family")
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(ui.available_width())
        .selected_text(title)
        .show_ui(ui, |ui| {
            let search_id = ui.scope_id().with("search");
            let mut search = ui.data(|d| d.get_temp::<String>(search_id)).unwrap_or_default();
            ui.add(TextEdit::singleline(&mut search).hint_text(tr("Search fonts")).desired_width(ui.available_width()));
            ui.data_mut(|d| d.insert_temp(search_id, search.clone()));
            let query = search.to_lowercase();
            let mut fonts = std::collections::BTreeMap::new();
            for layer in nodes {
                let stack = layer.css("font-family");
                let primary = stack.split(',').next().unwrap_or("").trim().trim_matches(['"', '\'']);
                if !primary.is_empty() && !primary.contains("var(") {
                    fonts.entry(primary.to_owned()).or_insert_with(|| stack.to_owned());
                }
            }
            for name in figcraft_text::installed_families()
                .into_iter()
                .chain(["Arial", "Helvetica", "Times New Roman", "Courier New", "Verdana", "Thonburi"].map(String::from))
            {
                if name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')) {
                    fonts.entry(name.clone()).or_insert(name);
                }
            }
            for (name, stack) in fonts {
                if name.to_lowercase().contains(&query) && ui.selectable_label(name == family, &name).clicked() {
                    if family != name {
                        set(draft, "font-family", stack);
                        commit = true;
                    }
                    ui.data_mut(|d| d.remove::<String>(search_id));
                    ui.close();
                }
            }
        })
        .response
        .labelled_by(caption.id);
    commit
}

fn choice(ui: &mut Ui, node: &Node, draft: &mut FieldDraft, label: &str, key: &str, options: &[(&str, &str)]) -> bool {
    let mut changed = false;
    let current = value(draft, node, key).to_owned();
    let display = options.iter().find(|(_, value)| *value == current).map_or(current.as_str(), |(label, _)| tr(label));
    ui.push_id(key, |ui| {
        let caption = ui.label(RichText::new(tr(label)).small());
        egui::ComboBox::from_id_salt("select")
            .width(ui.available_width())
            .selected_text(display)
            .show_ui(ui, |ui| {
                for (label, v) in options {
                    if ui.selectable_label(*v == current, tr(label)).clicked() && *v != current {
                        set(draft, key, *v);
                        changed = true;
                    }
                }
            })
            .response
            .labelled_by(caption.id);
    });
    changed
}

fn property_name(name: &str) -> String {
    let mut result = String::new();
    for (i, c) in name.trim_start_matches('-').chars().enumerate() {
        if c == '-' || c == '_' {
            result.push(' ');
        } else if i == 0 {
            result.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            result.push(' ');
            result.push(c);
        } else {
            result.push(c);
        }
    }
    result
}

fn color_hex(color: Color32) -> String {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    if a == 255 { format!("#{r:02X}{g:02X}{b:02X}") } else { format!("#{r:02X}{g:02X}{b:02X}{a:02X}") }
}

fn color(ui: &mut Ui, node: &Node, draft: &mut FieldDraft, label: &str, key: &str, palette: &super::model::ReactData) -> bool {
    let tokens = &palette.token_names;
    ui.push_id(key, |ui| {
        let caption = ui.label(RichText::new(tr(label)).small());
        ui.horizontal(|ui| {
            let current = value(draft, node, key).to_owned();
            let parsed = css_color(&current).or_else(|| css_color(node.css(key)));
            let mut rgba = parsed.unwrap_or(Color32::TRANSPARENT).to_srgba_unmultiplied();
            let picker_id = ui.auto_id_with("popup");
            let was_open = egui::Popup::is_id_open(ui.ctx(), picker_id);
            let result = ui.color_edit_button_srgba_unmultiplied(&mut rgba).labelled_by(caption.id).on_hover_text(tr("Choose color"));
            if result.changed() {
                set(draft, key, color_hex(Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3])));
            }
            let closed = was_open && !egui::Popup::is_id_open(ui.ctx(), picker_id);
            // Outside clicks close the popup before the next frame's button is drawn.
            let pending_id = picker_id.with("changed");
            let pending = ui.data(|data| data.get_temp::<bool>(pending_id)).unwrap_or(false) || result.changed();
            ui.data_mut(|data| data.insert_temp(pending_id, pending && egui::Popup::is_id_open(ui.ctx(), picker_id)));
            let mut commit = (closed || pending && !egui::Popup::is_id_open(ui.ctx(), picker_id)) && draft.changed(key);
            let mut text = if current.starts_with("var(") {
                parsed.map_or_else(|| tr("Variable").to_owned(), color_hex)
            } else if draft.changed(key) {
                value(draft, node, key).to_owned()
            } else {
                parsed.map_or_else(|| current.clone(), color_hex)
            };
            let width = (ui.available_width() - if tokens.is_empty() { 0.0 } else { 33.0 }).max(42.0);
            let response = ui.add_sized([width, 28.0], TextEdit::singleline(&mut text)).labelled_by(caption.id);
            if response.changed() {
                set(draft, key, text);
            }
            commit |= response.lost_focus() && draft.changed(key) && !ui.input(|i| i.key_pressed(egui::Key::Escape));
            if !tokens.is_empty() {
                ui.menu_button("◇", |ui| {
                    ui.strong(tr("Color styles"));
                    let filter_id = ui.scope_id().with("color_filter");
                    let mut search = ui.data(|d| d.get_temp::<String>(filter_id)).unwrap_or_default();
                    ui.add(TextEdit::singleline(&mut search).hint_text(tr("Search styles")).desired_width(210.));
                    ui.data_mut(|d| d.insert_temp(filter_id, search.clone()));
                    let query = search.to_lowercase();
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        for token in tokens {
                            let label = property_name(token);
                            if !label.to_lowercase().contains(&query) {
                                continue;
                            }
                            let swatch = palette.tokens.get(token).and_then(|v| css_color(v));
                            if swatch.is_none() && palette.tokens.contains_key(token) {
                                continue;
                            }
                            let selected = current == format!("var({token})");
                            let clicked = ui
                                .horizontal(|ui| {
                                    if let Some(color) = swatch {
                                        let (r, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
                                        ui.painter().rect_filled(r, 4, color);
                                        ui.painter().rect_stroke(r, 4, egui::Stroke::new(1., Tokens::get(ui.ctx()).border), egui::StrokeKind::Inside);
                                    }
                                    ui.selectable_label(selected, label).clicked()
                                })
                                .inner;
                            if clicked {
                                ui.data_mut(|d| d.remove::<String>(filter_id));
                                set(draft, key, format!("var({token})"));
                                commit = true;
                                ui.close();
                            }
                        }
                    });
                })
                .response
                .on_hover_text(tr("Use variable"));
            }
            commit
        })
        .inner
    })
    .inner
}

fn measured_position(node: &Node, parent: Option<&Node>) -> Option<(f32, f32)> {
    let rect = node.rect?;
    let origin = if node.absolute() {
        node.containing_block.map(|r| {
            r.min
                + vec2(
                    node.containing_block_border[3] - node.containing_block_scroll[0],
                    node.containing_block_border[0] - node.containing_block_scroll[1],
                )
        })
    } else {
        parent.and_then(|p| p.rect).map(|r| r.min)
    }
    .unwrap_or(egui::Pos2::ZERO);
    Some((rect.left() - origin.x, rect.top() - origin.y))
}

fn position(ui: &mut Ui, node: &Node, nodes: &[Node], draft: &mut FieldDraft, editable: bool, multi: bool, ready: bool) -> bool {
    section(ui, "Position and size");
    let Some(rect) = node.rect else {
        secondary(ui, "No measured bounds for this layer.");
        return false;
    };
    let parent = node.parent.and_then(|id| lookup(nodes, id));
    let (mx, my) = measured_position(node, parent).unwrap_or_default();
    let coord_editable = ready && editable && !multi && node.absolute() && node.axis_aligned_pixels != Some(false) && node.containing_block.is_some();
    let mut commit = false;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        for (label, key, opposite, measured, margin) in [("X", "left", "right", mx, "margin-left"), ("Y", "top", "bottom", my, "margin-top")] {
            ui.push_id(key, |ui| {
                let m = node.length(margin).unwrap_or_default();
                let mut val = if draft.changed(key) { number(value(draft, node, key), "px").map(|v| v + m).unwrap_or(measured) } else { measured };
                let result = ui.add_enabled_ui(coord_editable, |ui| drag(ui, label, &mut val, -100000.0..=100000.0, "", width)).inner;
                if result.edited {
                    set(draft, key, px(val - m));
                    set(draft, opposite, "auto");
                }
                commit |= result.commit && draft.changed(key);
            });
        }
    });
    let lock_id = ui.scope_id().with("aspect_lock").with(node.id);
    let mut locked = ui.data(|data| data.get_temp::<bool>(lock_id)).unwrap_or(false);
    ui.add_enabled_ui(ready && editable && !multi && node.axis_aligned_pixels != Some(false), |ui| {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 28.0 - ui.spacing().item_spacing.x * 2.0) / 2.0;
            for (label, key, other, measured, opposite) in
                [("W", "width", "height", rect.width(), rect.height()), ("H", "height", "width", rect.height(), rect.width())]
            {
                ui.push_id(key, |ui| {
                    let mut v = if draft.changed(key) { number(value(draft, node, key), "px").unwrap_or(measured) } else { measured };
                    let result = drag(ui, label, &mut v, 1.0..=100000.0, "", width);
                    if result.edited {
                        set(draft, "box-sizing", "border-box");
                        set(draft, key, px(v));
                        if node.css("display") == "inline" {
                            set(draft, "display", "inline-block");
                        }
                        if locked {
                            set(draft, other, px(v * opposite / measured));
                        }
                    }
                    commit |= result.commit && draft.changed(key);
                });
            }
            if icon_toggle(ui, if locked { Icon::LinkOn } else { Icon::LinkOff }, "Constrain proportions", locked, vec2(28.0, 28.0)) {
                locked = !locked;
                ui.data_mut(|data| data.insert_temp(lock_id, locked));
            }
        });
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            for (axis, caption) in [("width", "Horizontal sizing"), ("height", "Vertical sizing")] {
                let actual = value(draft, node, axis);
                let main_axis = parent.is_some_and(|p| {
                    matches!(p.css("display"), "flex" | "inline-flex") && (p.css("flex-direction").starts_with("column") != (axis == "width"))
                });
                let label = match actual {
                    "fit-content" | "max-content" => "Hug",
                    "100%" => "Fill",
                    "auto" | "" if main_axis && value(draft, node, "flex-grow") == "1" => "Fill",
                    _ if node.style.get(axis).is_some_and(|v| v.ends_with("px")) || draft.changed(axis) && actual.ends_with("px") => "Fixed",
                    _ => "Auto",
                };
                egui::ComboBox::from_id_salt(axis)
                    .width(width)
                    .selected_text(tr(label))
                    .show_ui(ui, |ui| {
                        for (name, mode) in [("Fixed", Size::Fixed), ("Hug contents", Size::Hug), ("Fill container", Size::Fill)] {
                            if ui.selectable_label(false, tr(name)).clicked() {
                                draft.values.extend(sizing(node, parent, axis, mode));
                                commit = true;
                            }
                        }
                    })
                    .response
                    .on_hover_text(tr(caption));
            }
        });
    });
    if !coord_editable && !multi {
        secondary(ui, "Position follows the parent layout.");
    }
    if multi {
        secondary(ui, "Resize and move the selection on the canvas.");
    }
    commit
}

fn alignment_values(column: bool, reverse: bool, x: usize, y: usize) -> (&'static str, &'static str) {
    let main = if column { y } else { x };
    let cross = if column { x } else { y };
    let main = if reverse { 2 - main } else { main };
    (["flex-start", "center", "flex-end"][main], ["flex-start", "center", "flex-end"][cross])
}

fn layout(ui: &mut Ui, node: &Node, draft: &mut FieldDraft) -> bool {
    section(ui, "Auto layout");
    let current = value(draft, node, "display").to_owned();
    let direction = value(draft, node, "flex-direction").to_owned();
    let flex = matches!(current.as_str(), "flex" | "inline-flex");
    let grid = matches!(current.as_str(), "grid" | "inline-grid");
    let column = direction.starts_with("column");
    let mut commit = false;
    ui.horizontal(|ui| {
        let size = vec2((ui.available_width() - ui.spacing().item_spacing.x * 3.0) / 4.0, 28.0);
        for (icon, caption, active, display, dir) in [
            (Icon::Frame, "Normal flow", !flex && !grid, "block", ""),
            (Icon::LayoutH, "Horizontal layout", flex && !column, "flex", "row"),
            (Icon::LayoutV, "Vertical layout", flex && column, "flex", "column"),
            (Icon::LayoutGrid, "Grid layout", grid, "grid", ""),
        ] {
            if icon_toggle(ui, icon, caption, active, size) && !active {
                set(draft, "display", display);
                if !dir.is_empty() {
                    set(draft, "flex-direction", dir);
                }
                if display == "grid" {
                    set(draft, "grid-template-columns", "repeat(2, minmax(0, 1fr))");
                }
                commit = true;
            }
        }
    });
    if flex {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                let justify = value(draft, node, "justify-content").to_owned();
                let align = value(draft, node, "align-items").to_owned();
                let normalized = |v: &str| match v {
                    "start" | "normal" => "flex-start".to_owned(),
                    "end" => "flex-end".to_owned(),
                    _ => v.to_owned(),
                };
                let t = Tokens::get(ui.ctx());
                let labels = [
                    ["Top left", "Top center", "Top right"],
                    ["Middle left", "Center", "Middle right"],
                    ["Bottom left", "Bottom center", "Bottom right"],
                ];
                for (y, row) in labels.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (x, label) in row.iter().enumerate() {
                            let (j, a) = alignment_values(column, direction.ends_with("reverse"), x, y);
                            let active = normalized(&justify) == j && normalized(&align) == a;
                            let (rect, response) = ui.allocate_exact_size(vec2(21.0, 18.0), Sense::click());
                            let response = response.on_hover_text(tr(label));
                            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), active, tr(label)));
                            ui.painter().rect_filled(
                                rect,
                                3,
                                if active {
                                    t.selected_row
                                } else if response.hovered() {
                                    t.hover
                                } else {
                                    t.field
                                },
                            );
                            ui.painter().circle_filled(
                                rect.center(),
                                if active { 3.0 } else { 1.5 },
                                if active { t.accent_strong } else { t.icon_secondary },
                            );
                            if response.has_focus() {
                                ui.painter().rect_stroke(rect, 3, egui::Stroke::new(1.0, t.focus), egui::StrokeKind::Inside);
                            }
                            if response.clicked() {
                                set(draft, "justify-content", j);
                                set(draft, "align-items", a);
                                commit = true;
                            }
                        }
                    });
                }
            });
            ui.vertical(|ui| {
                commit |= {
                    let width = ui.available_width();
                    length(ui, node, draft, "Gap", "gap", 0.0, width)
                };
                let wrap = value(draft, node, "flex-wrap") != "nowrap" && !value(draft, node, "flex-wrap").is_empty();
                if icon_toggle(ui, Icon::LayoutWrap, "Wrap contents", wrap, vec2(30.0, 28.0)) {
                    set(draft, "flex-wrap", if wrap { "nowrap" } else { "wrap" });
                    commit = true;
                }
            });
        });
        commit |= choice(
            ui,
            node,
            draft,
            "Distribution",
            "justify-content",
            &[
                ("Start", "flex-start"),
                ("Center", "center"),
                ("End", "flex-end"),
                ("Space between", "space-between"),
                ("Space around", "space-around"),
                ("Space evenly", "space-evenly"),
            ],
        );
    } else if grid {
        commit |= {
            let width = ui.available_width();
            length(ui, node, draft, "Gap", "gap", 0.0, width)
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Columns"));
            for count in [1, 2, 3, 4] {
                if ui.small_button(count.to_string()).clicked() {
                    set(draft, "grid-template-columns", format!("repeat({count}, minmax(0, 1fr))"));
                    commit = true;
                }
            }
        });
    }
    ui.label(RichText::new(tr("Padding")).small());
    for sides in [[("L", "padding-left"), ("R", "padding-right")], [("T", "padding-top"), ("B", "padding-bottom")]] {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            for (caption, key) in sides {
                commit |= length(ui, node, draft, caption, key, 0.0, width);
            }
        });
    }
    if node.containing_block.is_some() && node.axis_aligned_pixels != Some(false) && matches!(node.css("transform"), "" | "none") && node.can_layout {
        egui::CollapsingHeader::new(tr("Pin to container")).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, right, bottom) in
                    [("Top left", false, false), ("Top right", true, false), ("Bottom left", false, true), ("Bottom right", true, true)]
                {
                    if ui.small_button(tr(label)).clicked()
                        && let Some(values) = pin(node, right, bottom)
                    {
                        draft.values.extend(values);
                        commit = true;
                    }
                }
            });
            if node.absolute() && ui.button(tr("Return to flow")).clicked() {
                for (key, val) in [("position", "static"), ("left", "auto"), ("right", "auto"), ("top", "auto"), ("bottom", "auto")] {
                    set(draft, key, val);
                }
                commit = true;
            }
        });
    }
    commit
}

fn appearance(ui: &mut Ui, node: &Node, draft: &mut FieldDraft) -> bool {
    section(ui, "Appearance");
    let mut commit = false;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        let mut opacity = number(value(draft, node, "opacity"), "").unwrap_or(1.0) * 100.0;
        let edit = drag(ui, "Opacity", &mut opacity, 0.0..=100.0, "%", width);
        if edit.edited {
            set(draft, "opacity", format!("{:.3}", opacity / 100.0));
        }
        commit |= edit.commit && draft.changed("opacity");
        commit |= length(ui, node, draft, "Radius", "border-radius", 0.0, width);
    });
    commit
}

fn typography(ui: &mut Ui, node: &Node, nodes: &[Node], draft: &mut FieldDraft, palette: &super::model::ReactData) -> bool {
    section(ui, "Typography");
    let mut commit = font_picker(ui, node, nodes, draft);
    ui.horizontal(|ui| {
        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        commit |= length(ui, node, draft, "Size", "font-size", 16.0, width);
        ui.push_id("font-weight", |ui| {
            let current = value(draft, node, "font-weight").to_owned();
            egui::ComboBox::from_id_salt("weight")
                .width(width)
                .selected_text(match current.as_str() {
                    "400" | "normal" => tr("Regular"),
                    "500" => tr("Medium"),
                    "600" => tr("Semibold"),
                    "700" | "bold" => tr("Bold"),
                    _ => current.as_str(),
                })
                .show_ui(ui, |ui| {
                    for (label, weight) in
                        [("Light", "300"), ("Regular", "400"), ("Medium", "500"), ("Semibold", "600"), ("Bold", "700"), ("Black", "900")]
                    {
                        if ui.selectable_label(current == weight, tr(label)).clicked() {
                            set(draft, "font-weight", weight);
                            commit = true;
                        }
                    }
                })
                .response
                .on_hover_text(tr("Font weight"));
        });
    });
    ui.horizontal(|ui| {
        let active = value(draft, node, "text-align").to_owned();
        let width = (ui.available_width() - ui.spacing().item_spacing.x * 2.0) / 3.0;
        for (icon, caption, v) in
            [(Icon::AlignLeft, "Align left", "left"), (Icon::AlignHCenter, "Align center", "center"), (Icon::AlignRight, "Align right", "right")]
        {
            if icon_toggle(ui, icon, caption, active == v || active == "start" && v == "left", vec2(width, 28.0)) {
                set(draft, "text-align", v);
                commit = true;
            }
        }
    });
    let line = node.length("line-height").unwrap_or_else(|| node.length("font-size").unwrap_or(16.) * 1.2);
    let width = ui.available_width();
    commit |= length(ui, node, draft, "Line height", "line-height", line, width);
    commit |= color(ui, node, draft, "Text color", "color", palette);
    commit
}

fn image_focal_point(position: &str) -> Option<[f32; 2]> {
    let parts: Vec<_> = position.split_ascii_whitespace().collect();
    let horizontal = |part: &str| match part {
        "left" => Some(0.0),
        "center" => Some(50.0),
        "right" => Some(100.0),
        _ => number(part, "%"),
    };
    let vertical = |part: &str| match part {
        "top" => Some(0.0),
        "center" => Some(50.0),
        "bottom" => Some(100.0),
        _ => number(part, "%"),
    };
    match parts.as_slice() {
        [] => Some([50.0, 50.0]),
        [one] if matches!(*one, "top" | "bottom") => Some([50.0, vertical(one)?]),
        [one] => Some([horizontal(one)?, 50.0]),
        [first, second] => horizontal(first).zip(vertical(second)).or_else(|| horizontal(second).zip(vertical(first))).map(|(x, y)| [x, y]),
        _ => None,
    }
}

fn image_asset_name(path: &str) -> &str {
    path.split(['?', '#']).next().unwrap_or(path).rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("Image")
}

fn image_asset_choices(paths: &[String]) -> Vec<(&str, String)> {
    let mut paths: Vec<_> = paths.iter().map(String::as_str).collect();
    paths.sort_unstable();
    paths.dedup();
    let mut counts = std::collections::HashMap::new();
    for path in &paths {
        *counts.entry(image_asset_name(path)).or_insert(0) += 1;
    }
    let mut ordinal = std::collections::HashMap::new();
    paths
        .into_iter()
        .map(|path| {
            let name = image_asset_name(path);
            let label = if counts[name] > 1 {
                let index = ordinal.entry(name).and_modify(|nth| *nth += 1).or_insert(1);
                format!("{name} ({index})")
            } else {
                name.to_owned()
            };
            (path, label)
        })
        .collect()
}

fn image_properties(ui: &mut Ui, node: &Node, draft: &mut Draft, style_ready: bool, ready: bool) -> (bool, Option<Value>) {
    section(ui, "Image");
    let mut action = None;
    // An asset picker is only offered for a source that the backend has validated as editable.
    if let Some(current) = draft.props.values.get("src").cloned() {
        let options = node.prop_options.get("src").map_or(&[][..], Vec::as_slice);
        let choices = image_asset_choices(options);
        let current_label =
            choices.iter().find(|(path, _)| *path == current).map_or_else(|| image_asset_name(&current).to_owned(), |(_, label)| label.clone());
        ui.add_enabled_ui(ready && !choices.is_empty(), |ui| {
            let caption = ui.label(RichText::new(tr("Replace image")).small());
            egui::ComboBox::from_id_salt("image_asset")
                .width(ui.available_width())
                .selected_text(current_label)
                .show_ui(ui, |ui| {
                    for (path, label) in choices {
                        if ui.selectable_label(path == current, label).clicked() && path != current {
                            set(&mut draft.props, "src", path);
                            action = draft.property_action("src");
                        }
                    }
                })
                .response
                .labelled_by(caption.id);
        });
    } else {
        secondary(ui, "Image source is read-only.");
    }
    let mut commit = false;
    ui.add_enabled_ui(style_ready, |ui| {
        let current = value(&draft.style, node, "object-fit").to_owned();
        let current = if current.is_empty() { "fill" } else { current.as_str() };
        ui.push_id("image_fit", |ui| {
            let options = [("Cover", "cover"), ("Contain", "contain"), ("Fill", "fill"), ("Original size", "none"), ("Scale down", "scale-down")];
            let caption = ui.label(RichText::new(tr("Crop")).small());
            let selected = options.iter().find(|(_, mode)| *mode == current).map_or(tr("Custom"), |(label, _)| tr(label));
            egui::ComboBox::from_id_salt("mode")
                .width(ui.available_width())
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    for (label, mode) in options {
                        if ui.selectable_label(mode == current, tr(label)).clicked() && mode != current {
                            set(&mut draft.style, "object-fit", mode);
                            commit = true;
                        }
                    }
                })
                .response
                .labelled_by(caption.id);
        });
        let position = value(&draft.style, node, "object-position");
        let focal = image_focal_point(position).or_else(|| image_focal_point(node.css("object-position")));
        if let Some(mut values) = focal {
            ui.label(RichText::new(tr("Focal point")).small());
            ui.horizontal(|ui| {
                let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                for (idx, label) in [(0, "X"), (1, "Y")] {
                    let edit = ui.push_id(label, |ui| drag(ui, label, &mut values[idx], 0.0..=100.0, "%", width)).inner;
                    if edit.edited {
                        set(&mut draft.style, "object-position", format!("{:.2}% {:.2}%", values[0], values[1]));
                    }
                    commit |= edit.commit && draft.style.changed("object-position");
                }
            });
        } else {
            secondary(ui, "Custom focal point");
            if ui.button(tr("Center image")).clicked() {
                set(&mut draft.style, "object-position", "50% 50%");
                commit = true;
            }
        }
    });
    if let Some(current) = draft.props.values.get("alt").cloned() {
        ui.add_enabled_ui(ready && node.props.contains_key("alt"), |ui| {
            let (description, edit) = string_field(ui, "Description", &current, true);
            if edit.edited {
                set(&mut draft.props, "alt", description);
            }
            if edit.commit && action.is_none() {
                action = draft.property_action("alt");
            }
        });
    }
    (commit, action)
}

fn has_inner_layout(node: &Node, nodes: &[Node]) -> bool {
    // Text and replaced elements have intrinsic content layout. SVG follows its own geometry.
    if node.text.is_some()
        || matches!(node.design_icon(), Icon::Text | Icon::Image | Icon::Vector | Icon::Video)
        || matches!(
            node.tag.as_str(),
            "img"
                | "picture"
                | "image"
                | "video"
                | "svg"
                | "path"
                | "g"
                | "circle"
                | "ellipse"
                | "line"
                | "polygon"
                | "polyline"
                | "rect"
                | "use"
                | "input"
                | "textarea"
        )
    {
        return false;
    }
    node.container() || nodes.iter().any(|child| child.parent == Some(node.id))
}

fn edited_style(draft: &Draft, node: &Node, ids: &[u64], canvas_tools: bool) -> Option<Value> {
    if !canvas_tools || ids.len() <= 1 && node.can_style {
        return draft.style_action();
    }
    let ids = if ids.contains(&node.id) { ids.to_vec() } else { vec![node.id] };
    let values = draft.style.changes();
    if values.is_empty() {
        return None;
    }
    let edits: Vec<_> = ids.iter().map(|id| json!({"id": id, "values": values})).collect();
    Some(json!({"kind":"styles", "id":node.id, "ids":ids, "edits":edits}))
}

impl Designer {
    pub(super) fn design_properties(&mut self, ui: &mut Ui, node: &Node, nodes: &[Node], ready: bool, busy: bool) -> Option<Value> {
        let canvas_tools = self.react.canvas_tools();
        let multi = canvas_tools && self.selection.len() > 1;
        let compatible = !multi
            || self.selection.len() <= 256
                && self.selection.iter().all(|&id| lookup(nodes, id).is_some_and(|n| n.can_layout && n.can_style && n.source == node.source));
        let style_ready = ready && compatible && node.can_style;
        let layout_ready = ready && compatible && (node.can_style || canvas_tools && node.can_layout);
        let mut action = None;
        let mut commit = false;
        egui::ScrollArea::vertical().id_salt("design_inspector").auto_shrink([false, false]).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            let t = Tokens::get(ui.ctx());
            ui.visuals_mut().widgets.inactive.bg_fill = t.field;
            ui.visuals_mut().widgets.inactive.weak_bg_fill = t.field;
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                icons::paint(ui.painter(), rect, node.design_icon(), t.icon);
                let title = if multi { format!("{} {}", self.selection.len(), tr("selected layers")) } else { node.design_name() };
                ui.add(egui::Label::new(RichText::new(title).strong()).truncate());
            });
            if !multi {
                if node.design_name() != tr(node.design_kind()) {
                    secondary(ui, node.design_kind());
                }
            } else if compatible {
                secondary(ui, "Values shown for the active layer. Edits affect the selection.");
            } else {
                secondary(ui, "Choose editable layers in one file to edit together.");
            }
            if node.rects.len() > 1 {
                secondary(ui, "Edits affect all rendered occurrences of this layer.");
            }
            if !node.reason.is_empty() && !node.can_style && !node.can_layout {
                secondary(ui, "This layer is read-only.");
            }
            commit |= position(ui, node, nodes, &mut self.draft.style, layout_ready, multi, ready);
            let image = node.tag == "img";
            if image && !multi {
                let (edited, replacement) = image_properties(ui, node, &mut self.draft, style_ready, ready);
                commit |= edited;
                action = replacement;
            }
            let shared_parent =
                node.parent.and_then(|id| lookup(nodes, id)).is_some_and(|parent| node.scope == "instance" && parent.scope == "shared");
            let shared_calls = node.scope == "shared" && nodes.iter().any(|child| child.parent == Some(node.id) && child.scope == "instance");
            let component_controls = canvas_tools
                && (node.can_extract
                    || node.can_swap
                    || self.react.unified && node.can_edit_shared
                    || shared_parent
                    || shared_calls
                    || self.component_editor);
            if component_controls && !multi {
                section(ui, "Component");
                let component_action = self.component_panel(ui, node, nodes, ready);
                if action.is_none() {
                    action = component_action;
                }
                if self.selected != Some(node.id) {
                    return;
                }
            }
            if self.react.enabled && !multi {
                // Enumerated component options are meaningful design controls. Generic element
                // attributes and source-bound properties remain in the developer inspector.
                let keys: Vec<_> = self
                    .draft
                    .props
                    .values
                    .keys()
                    .filter(|name| {
                        node.prop_options.get(*name).is_some_and(|options| !options.is_empty())
                            && !matches!(name.as_str(), "aria-label" | "title" | "id" | "className" | "style" | "href" | "src" | "alt")
                    })
                    .cloned()
                    .collect();
                if !keys.is_empty() {
                    section(ui, "Component properties");
                    for name in keys {
                        let options: Vec<_> = node.prop_options.get(&name).into_iter().flatten().collect();
                        ui.add_enabled_ui(ready && node.props.contains_key(&name), |ui| {
                            let current = self.draft.props.values[&name].clone();
                            if options.is_empty() {
                                let (value, changed) = string_field(ui, &name, &current, false);
                                if changed.edited {
                                    set(&mut self.draft.props, &name, value);
                                }
                                if changed.commit && action.is_none() {
                                    action = self.draft.property_action(&name);
                                }
                            } else {
                                let caption = ui.label(RichText::new(property_name(&name)).small());
                                egui::ComboBox::from_id_salt(&name)
                                    .width(ui.available_width())
                                    .selected_text(property_name(&current))
                                    .show_ui(ui, |ui| {
                                        for option in options {
                                            if ui.selectable_label(option == &current, property_name(option)).clicked() {
                                                set(&mut self.draft.props, &name, option.as_str());
                                                if action.is_none() {
                                                    action = self.draft.property_action(&name);
                                                }
                                            }
                                        }
                                    })
                                    .response
                                    .labelled_by(caption.id);
                            }
                        });
                    }
                }
            }
            if !multi && let Some(text) = self.draft.text.as_mut() {
                section(ui, "Content");
                let caption = ui.label(RichText::new(tr("Text")).small());
                let resp = ui
                    .add_enabled(
                        ready && node.can_text,
                        TextEdit::multiline(text).id_salt("design_text").desired_rows(3).desired_width(f32::INFINITY),
                    )
                    .labelled_by(caption.id);
                if self.focus_text && ready && node.can_text {
                    resp.request_focus();
                    self.focus_text = false;
                }
                if ready
                    && node.can_text
                    && (resp.lost_focus() || (resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command)))
                    && action.is_none()
                {
                    action = self.draft.text_action();
                }
                if !node.can_text {
                    secondary(ui, "Text is controlled by the source.");
                }
            } else {
                self.focus_text = false;
            }
            if !multi && has_inner_layout(node, nodes) {
                ui.add_enabled_ui(layout_ready, |ui| {
                    commit |= layout(ui, node, &mut self.draft.style);
                });
            }
            if !node.can_style {
                secondary(ui, "Appearance is read-only for this layer.");
            }
            ui.add_enabled_ui(style_ready, |ui| {
                if node.text.is_some() || node.design_icon() == Icon::Text {
                    commit |= typography(ui, node, nodes, &mut self.draft.style, &self.react);
                }
                commit |= appearance(ui, node, &mut self.draft.style);
                if !image {
                    section(ui, "Fill");
                    commit |= color(ui, node, &mut self.draft.style, "Color", "background-color", &self.react);
                    let has_image = !matches!(value(&self.draft.style, node, "background-image"), "" | "none");
                    if has_image {
                        if ui.button(tr("Remove image or gradient")).clicked() {
                            set(&mut self.draft.style, "background-image", "none");
                            commit = true;
                        }
                    } else if ui.button(tr("Add gradient")).clicked() {
                        let fill = css_color(value(&self.draft.style, node, "background-color"))
                            .filter(|c| c.a() > 0)
                            .unwrap_or(Color32::from_rgb(85, 128, 196));
                        set(&mut self.draft.style, "background-image", format!("linear-gradient(135deg, {}, #FFFFFF)", color_hex(fill)));
                        commit = true;
                    }
                }
                section(ui, "Stroke");
                commit |= color(ui, node, &mut self.draft.style, "Color", "border-color", &self.react);
                commit |= {
                    let width = ui.available_width();
                    length(ui, node, &mut self.draft.style, "Weight", "border-width", 0.0, width)
                };
                commit |= choice(
                    ui,
                    node,
                    &mut self.draft.style,
                    "Style",
                    "border-style",
                    &[("None", "none"), ("Solid", "solid"), ("Dashed", "dashed"), ("Dotted", "dotted"), ("Double", "double")],
                );
                section(ui, "Effects");
                let has_shadow = !matches!(value(&self.draft.style, node, "box-shadow"), "" | "none");
                if ui.button(tr(if has_shadow { "Remove shadow" } else { "Add shadow" })).clicked() {
                    set(&mut self.draft.style, "box-shadow", if has_shadow { "none" } else { "0px 4px 12px rgba(0,0,0,0.16)" });
                    commit = true;
                }
                if has_shadow {
                    ui.horizontal_wrapped(|ui| {
                        for (label, preset) in [
                            ("Soft", "0px 2px 8px rgba(0,0,0,0.12)"),
                            ("Medium", "0px 4px 12px rgba(0,0,0,0.16)"),
                            ("Strong", "0px 8px 24px rgba(0,0,0,0.24)"),
                        ] {
                            if ui.selectable_label(value(&self.draft.style, node, "box-shadow") == preset, tr(label)).clicked() {
                                set(&mut self.draft.style, "box-shadow", preset);
                                commit = true;
                            }
                        }
                    });
                }
            });
            // Keep recovery controls below the editing sections so a drag never moves its own widget.
            if self.draft.dirty() && !busy {
                section(ui, "Pending edits");
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(ready && compatible, Button::new(tr("Save edits"))).clicked() {
                        if self.draft.style.dirty() && layout_ready {
                            commit = true;
                        } else if action.is_none() && !multi {
                            action = self
                                .draft
                                .text_action()
                                .filter(|_| node.can_text)
                                .or_else(|| self.draft.props.values.keys().find_map(|name| self.draft.property_action(name)))
                                .or_else(|| self.draft.shared_action())
                                .or_else(|| self.draft.class_action())
                                .or_else(|| self.draft.module_action())
                                .or_else(|| self.draft.tokens.values.keys().find_map(|name| self.draft.token_action(name)));
                        }
                    }
                    if ui.button(tr("Discard edits")).clicked() {
                        self.discard_draft();
                        commit = false;
                    }
                });
            }
            if action.is_none() && !multi {
                action = self.design_export(ui, node);
            }
            ui.add_space(12.0);
        });
        if action.is_none() && commit && layout_ready && self.selected == Some(node.id) {
            action = edited_style(&self.draft, node, &self.selection, canvas_tools);
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alignment_follows_main_axis_and_reversal() {
        assert_eq!(alignment_values(false, false, 2, 0), ("flex-end", "flex-start"));
        assert_eq!(alignment_values(true, false, 2, 0), ("flex-start", "flex-end"));
        assert_eq!(alignment_values(true, true, 2, 0), ("flex-end", "flex-end"));
    }
    #[test]
    fn measured_coordinates_include_containing_block_scroll_and_border() {
        let node = Node {
            rect: Some(Rect::from_min_size(egui::pos2(100.0, 90.0), vec2(50.0, 30.0))),
            containing_block: Some(Rect::from_min_size(egui::pos2(12.0, 20.0), vec2(200.0, 200.0))),
            containing_block_border: [3.0, 0.0, 0.0, 4.0],
            containing_block_scroll: [7.0, 11.0],
            computed: [("position".to_owned(), "absolute".to_owned())].into_iter().collect(),
            ..Default::default()
        };
        assert_eq!(measured_position(&node, None), Some((91.0, 78.0)));
    }
    #[test]
    fn image_focal_point_preserves_axes_and_rejects_lengths() {
        assert_eq!(image_focal_point("25% 80%"), Some([25.0, 80.0]));
        assert_eq!(image_focal_point("bottom left"), Some([0.0, 100.0]));
        assert_eq!(image_focal_point("top"), Some([50.0, 0.0]));
        assert_eq!(image_focal_point("12px 25%"), None);
    }
    #[test]
    fn asset_picker_disambiguates_filenames_without_revealing_paths() {
        let paths = vec!["/a/logo.png".to_owned(), "/b/logo.png".to_owned(), "/b/photo.jpg".to_owned()];
        let choices = image_asset_choices(&paths);
        assert_eq!(
            choices,
            vec![("/a/logo.png", "logo.png (1)".to_owned()), ("/b/logo.png", "logo.png (2)".to_owned()), ("/b/photo.jpg", "photo.jpg".to_owned())]
        );
    }
    #[test]
    fn batch_style_drafts_keep_primary_and_every_selected_layer() {
        let node = Node { id: 3, can_style: true, ..Default::default() };
        let mut draft = Draft::from_node(Some(&node), &Default::default());
        set(&mut draft.style, "opacity", "0.5");
        let action = edited_style(&draft, &node, &[2, 3], true).expect("batch edit");
        assert_eq!(action["kind"], "styles");
        assert_eq!(action["id"], 3);
        assert_eq!(action["edits"][0]["values"]["opacity"], "0.5");
        assert_eq!(action["edits"][1]["id"], 3);
    }
}

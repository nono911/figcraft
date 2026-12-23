use super::{Active, tr};
use egui::{Event, ImeEvent, Key, Rect, Ui, pos2, vec2};
use serde_json::{Value, json};
use std::path::PathBuf;

pub(super) enum Action {
    None,
    Close,
    Connect,
    Cover,
    Generate,
    Cancel,
}

fn key_name(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::Enter => "Enter",
        Key::Tab => "Tab",
        Key::Escape => "Escape",
        Key::Backspace => "Backspace",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::ArrowUp => "ArrowUp",
        Key::ArrowDown => "ArrowDown",
        Key::ArrowLeft => "ArrowLeft",
        Key::ArrowRight => "ArrowRight",
        Key::PageDown => "PageDown",
        Key::PageUp => "PageUp",
        _ => return None,
    })
}

fn translate(event: Event, p: &mut Active) -> Option<Value> {
    match event {
        Event::Text(text) if p.composing.is_empty() && !text.is_empty() => Some(json!({"op":"text","text":text})),
        Event::Paste(text) => Some(json!({"op":"paste","text":text})),
        Event::Copy => Some(json!({"op":"copy"})),
        Event::Cut => Some(json!({"op":"cut"})),
        Event::Ime(ImeEvent::Commit(text)) => {
            p.composing.clear();
            Some(json!({"op":"text","text":text}))
        }
        Event::Ime(ImeEvent::Preedit { text, .. }) => {
            p.composing = text;
            None
        }
        Event::Key { key, pressed: true, modifiers, .. } if p.composing.is_empty() => {
            let name = if modifiers.command && key == Key::A { "a" } else { key_name(key)? };
            let chord = format!("{}{}{}", if modifiers.command { "Meta+" } else { "" }, if modifiers.shift { "Shift+" } else { "" }, name);
            Some(json!({"op":"key","key":chord}))
        }
        _ => None,
    }
}

fn send(p: &mut Active, req: Value) {
    p.refresh_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(4));
    if let Err(why) = p.send(req) {
        p.error = Some(why);
    }
}

pub(super) fn draw(p: &mut Active, ui: &mut Ui, folder: Option<&PathBuf>, size: Option<[u32; 2]>, covers: Option<&super::covers::Job>) -> Action {
    let mut action = Action::None;
    egui::CentralPanel::default().show(ui, |ui| {
        let ctx = ui.ctx().clone();
        let close = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::W));
        let reload = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::R));
        use super::toolbar::{bar, choice, icon, row, title};
        use crate::icons::Icon;
        let rect = bar(ui);
        let wide = rect.width() >= 720.0;
        let segment = if wide { 116.0 } else { 34.0 };
        let center = Rect::from_center_size(rect.center(), vec2(2.0 * segment + 8.0, 36.0));
        let mut left = row(ui, Rect::from_min_max(rect.min, pos2(center.left() - 4.0, rect.bottom())));
        if icon(&mut left, Icon::Close, "Close preview", true).clicked() || close {
            action = Action::Close;
        }
        if p.can_back && icon(&mut left, Icon::ChevronLeft, "Back", true).clicked() {
            send(p, json!({"op":"back"}));
        }
        if let Some(folder) = folder
            && (icon(&mut left, Icon::Reset, "Reload", true).clicked() || reload)
        {
            if p.worker.is_some() && super::verified(folder, &p.source) {
                send(p, json!({"op":"reload"}));
            } else if let Err(why) = p.launch(&ctx, folder) {
                p.error = Some(why);
            }
        }
        let width = left.available_width().min(200.0);
        title(&mut left, width, p.file.strip_suffix(".dc.html").unwrap_or(&p.file), &p.file);
        let pending = p.pending > usize::from(p.refreshing);
        if let Some(dim) = size {
            let full = dim == p.viewport;
            ui.painter().rect_filled(center, 9, crate::theme::Tokens::get(ui.ctx()).field);
            let mut mid = row(ui, center.shrink(3.0));
            if pending || p.texture.is_none() {
                mid.disable();
            }
            for (next, glyph, label) in [(false, Icon::Preview, "Device view"), (true, Icon::FitContents, "Full board")] {
                let help = format!("{}\n{}", tr(label), tr("Reset the preview to change its display size"));
                if choice(&mut mid, glyph, label, segment, Some(full == next), &help).clicked() && full != next {
                    let [width, height] = if next { dim } else { super::device(dim) };
                    send(p, json!({"op":"reset","width":width,"height":height,"full":next}));
                }
            }
        }
        let mut right = row(ui, Rect::from_min_max(pos2(center.right() + 4.0, rect.top()), rect.max));
        right.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(job) = covers {
                if icon(ui, Icon::Close, "Cancel covers", true).clicked() {
                    action = Action::Cancel;
                }
                ui.label(format!("{}/{}", job.done + job.errors, job.total)).on_hover_text(tr("Covers"));
            } else if size.is_some() && p.texture.is_some() {
                let menu = icon(ui, Icon::Image, "Covers", true);
                egui::Popup::menu(&menu).show(|ui| {
                    if size == Some(p.viewport)
                        && !pending
                        && ui
                            .button(tr("Set canvas cover"))
                            .on_hover_text(tr("Replace the first fill with this frame, including any visible form values"))
                            .clicked()
                    {
                        action = Action::Cover;
                        ui.close();
                    }
                    if ui
                        .button(tr("Generate missing covers"))
                        .on_hover_text(tr(
                            "Run each uncovered board in a new isolated context and add its opening view to the canvas. Close to cancel.",
                        ))
                        .clicked()
                    {
                        action = Action::Generate;
                        ui.close();
                    }
                });
            }
            if pending {
                ui.add(egui::Spinner::new().size(16.0));
            }
            if ui.available_width() >= 104.0 {
                ui.label(format!("{} × {}", p.viewport[0], p.viewport[1]));
            }
        });
        if let Some(link) = &p.location {
            ui.label(tr("Outside preview")).on_hover_text(link);
        }
        if p.error.is_some() && ui.button(tr("Reconnect folder…")).clicked() {
            action = Action::Connect;
        }
        ui.separator();
        if let Some(error) = &p.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let Some(tex) = &p.texture else {
            if p.pending > usize::from(p.refreshing) {
                ui.label(tr("Starting isolated preview…"));
            }
            return;
        };
        let room = ui.available_rect_before_wrap();
        let raw = tex.size_vec2();
        let fit = (room.width() / raw.x).min(room.height() / raw.y).clamp(0.01, 1.0);
        let rect = Rect::from_center_size(room.center(), raw * fit);
        p.surface = Some(rect);
        let response = ui.allocate_rect(rect, egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, tr("Interactive code preview")));
        ui.painter().image(tex.id(), rect, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), egui::Color32::WHITE);
        if response.clicked()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            response.request_focus();
            p.last_pointer = Some(pointer);
            let pt = (pointer - rect.min) / fit;
            send(p, json!({"op":"click","x":pt.x,"y":pt.y}));
        }
        if response.hovered()
            && let Some(pointer) = ctx.pointer_hover_pos()
        {
            let delta = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|event| match event {
                        Event::MouseWheel { delta, unit, .. } => Some(*delta * if *unit == egui::MouseWheelUnit::Line { 20.0 } else { 1.0 }),
                        _ => None,
                    })
                    .fold(egui::Vec2::ZERO, |a, b| a + b)
            });
            if delta != egui::Vec2::ZERO {
                let pt = (pointer - rect.min) / fit;
                let wheel = p.wheel.get_or_insert((pt, egui::Vec2::ZERO));
                wheel.0 = pt;
                wheel.1 -= delta / fit;
            }
        }
        // A trackpad can emit many wheel events while Chromium is drawing one frame.
        if p.pending == 0
            && let Some((pt, delta)) = p.wheel.take()
        {
            send(p, json!({"op":"wheel","x":pt.x,"y":pt.y,"dx":delta.x,"dy":delta.y}));
        }
        if response.has_focus() || p.focus {
            if p.focus {
                let cursor = Rect::from_min_size(p.last_pointer.unwrap_or(rect.center()), vec2(1., 18.));
                ctx.output_mut(|o| {
                    o.ime = Some(egui::output::IMEOutput {
                        owner: response.id,
                        context_generation: 1,
                        purpose: egui::IMEPurpose::Normal,
                        rect: cursor,
                        cursor_rect: cursor,
                        should_interrupt_composition: false,
                        reset_request: None,
                        change_cause: Default::default(),
                        surrounding_text: Default::default(),
                    })
                });
            }
            if !p.composing.is_empty() {
                ui.painter().text(
                    p.last_pointer.unwrap_or(rect.center()),
                    egui::Align2::LEFT_BOTTOM,
                    &p.composing,
                    egui::TextStyle::Body.resolve(ui.style()),
                    ui.visuals().text_color(),
                );
            }
            for event in ui.input(|i| i.events.clone()) {
                if let Some(req) = translate(event, p) {
                    send(p, req);
                }
            }
        }
    });
    action
}

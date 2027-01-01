use super::*;
use code_preview::integration::Action::{Primary, Secondary};

fn property(key: &str) -> &str {
    match key {
        "color" => tr("Text color"),
        "backgroundColor" => tr("Background color"),
        "fontSize" => tr("Font size"),
        "fontWeight" => tr("Font weight"),
        "borderRadius" => tr("Corner radius"),
        "opacity" => tr("Opacity"),
        "width" => tr("Width"),
        "height" => tr("Height"),
        "text" => tr("Text"),
        _ => key,
    }
}

fn previews(ui: &mut Ui, images: &[egui::TextureHandle; 2], node: &Value) {
    let r = super::target::rect(node);
    if node.get("uid").is_some() {
        let size = images[0].size_vec2().max(images[1].size_vec2());
        ui.columns(2, |cols| {
            for ((col, img), label) in cols.iter_mut().zip(images).zip([tr("Before"), tr("After")]) {
                col.small(label);
                let scale = (col.available_width() / size.x).min(102. / size.y);
                let image = col.add(egui::Image::new((img.id(), img.size_vec2() * scale)));
                crate::a11y::image(&image, label);
            }
        });
        return;
    }
    let size = images[0].size_vec2();
    let center = r.center().to_vec2() * size;
    let crop = (r.size() * size * 1.6).max(vec2(260., 120.)).min(size);
    let min = (center - crop * 0.5).max(egui::Vec2::ZERO).min(size - crop);
    let uv = Rect::from_min_size((min / size).to_pos2(), crop / size);
    ui.columns(2, |cols| {
        for ((col, img), label) in cols.iter_mut().zip(images).zip([tr("Before"), tr("After")]) {
            col.small(label);
            let scale = (col.available_width() / crop.x).min(102. / crop.y);
            let image = col.add(egui::Image::new((img.id(), crop * scale)).uv(uv));
            crate::a11y::image(&image, label);
        }
    });
}

use crate::theme::{regular, semibold};
use egui::{Align2, Color32, RichText, Sense, pos2};
const BLUE: Color32 = Color32::from_rgb(35, 117, 228);

/// Checking this only changes the recipient. Sending always takes a separate action.
pub(super) fn recipient(ui: &mut Ui, checked: bool) -> bool {
    let t = Tokens::get(ui.ctx());
    let label = tr("Send to Agents");
    let (r, resp) = ui.allocate_exact_size(vec2(148.0_f32.min(ui.available_width()), 28.), Sense::click());
    crate::a11y::checkbox(&resp, label, checked);
    let box_rect = Rect::from_center_size(pos2(r.left() + 9., r.center().y), vec2(18., 18.));
    if checked {
        ui.painter().rect_filled(box_rect, 5., BLUE);
        icons::paint(ui.painter(), box_rect.shrink(1.5), Icon::Check, Color32::WHITE);
    } else {
        ui.painter().rect_stroke(box_rect, 5., Stroke::new(1.3, t.text_secondary), egui::StrokeKind::Inside);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(r, 5., Stroke::new(1., t.focus), egui::StrokeKind::Outside);
    }
    ui.painter().text(pos2(box_rect.right() + 8., r.center().y), Align2::LEFT_CENTER, label, regular(14.), t.text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tr("Send the selected layer and your message to the model in the Agent tab. Edits stay in the draft."))
        .clicked()
}

fn send_button(ui: &mut Ui, ready: bool) -> bool {
    let t = Tokens::get(ui.ctx());
    let (r, res) = ui.allocate_exact_size(vec2(28., 28.), if ready { Sense::click() } else { Sense::hover() });
    let c = r.center();
    ui.painter().circle_filled(c, 14., if ready { BLUE } else { t.hover });
    if res.has_focus() {
        ui.painter().circle_stroke(c, 15., Stroke::new(1., t.focus));
    }
    let arrow = Stroke::new(1.8, if ready { Color32::WHITE } else { t.text_secondary });
    ui.painter().line_segment([c + vec2(0., 6.), c - vec2(0., 6.)], arrow);
    for x in [-5., 5.] {
        ui.painter().line_segment([c + vec2(x, -1.), c - vec2(0., 6.)], arrow);
    }
    let label = tr("Send request");
    crate::a11y::button(&res, label);
    ready && res.on_hover_text(label).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

#[derive(Default)]
enum Action {
    #[default]
    None,
    Team,
    Send,
    Settings,
    Edit,
    Scope(bool),
    ChangeScope,
    Apply,
    Undo,
    Keep,
}

impl State {
    fn composer(&mut self, ui: &mut Ui, node: &Value, recipient_label: Option<&str>) -> Action {
        let t = Tokens::get(ui.ctx());
        let mut enter = false;
        let mut settings = false;
        ui.horizontal_top(|ui| {
            let color = if t.dark { Color32::from_rgb(155, 200, 255) } else { Color32::from_rgb(22, 86, 179) };
            let chip = egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(8, 3))
                .corner_radius(12)
                .fill(if t.dark { Color32::from_rgb(36, 61, 100) } else { Color32::from_rgb(231, 240, 253) })
                .show(ui, |ui| {
                    ui.label(RichText::new("@Agents").font(regular(14.)).color(color));
                });
            let hint = recipient_label.unwrap_or(tr("Connect a model"));
            let chip = chip.response.interact(egui::Sense::click()).on_hover_text(hint).on_hover_cursor(egui::CursorIcon::PointingHand);
            crate::a11y::button(&chip, &format!("@Agents · {hint}"));
            settings = chip.clicked();
            let edit = egui::TextEdit::multiline(&mut self.prompt)
                .id_salt("agent_comment_request")
                .font(regular(14.))
                .frame(egui::Frame::NONE)
                .desired_rows(2)
                .desired_width(ui.available_width())
                .char_limit(1000)
                .hint_text(tr("What should change here?"))
                .return_key(egui::KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
            let response = ui.add(edit);
            if self.focus {
                response.request_focus();
                self.focus = false;
            }
            enter = response.has_focus() && ui.input_mut(|i| !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::Enter));
        });
        if settings {
            return Action::Settings;
        }
        let ready = !self.prompt.trim().is_empty();
        let mut action = Action::None;
        ui.horizontal(|ui| {
            if recipient(ui, true) {
                action = Action::Team;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if (send_button(ui, ready) || enter && ready) && matches!(action, Action::None) {
                    action = Action::Send;
                }
                if crate::widgets::icon_button(ui, Icon::Plus, tr("Add a suggestion")) {
                    self.suggestions = !self.suggestions;
                }
            });
        });
        if self.suggestions {
            ui.horizontal_wrapped(|ui| {
                for (prop, label, prompt) in [
                    ("fontSize", tr("Larger text"), tr("Increase the font size by 2 px")),
                    ("borderRadius", tr("Round corners"), tr("Set the corner radius to 12 px")),
                    ("opacity", tr("Opacity"), tr("Set opacity to 80%")),
                ] {
                    if node["allowed"].as_array().is_some_and(|v| v.iter().any(|k| k == prop)) && Secondary.button(ui, label).clicked() {
                        if !self.prompt.is_empty() {
                            self.prompt.push('\n');
                        }
                        self.prompt.push_str(prompt);
                        self.suggestions = false;
                        self.focus = true;
                    }
                }
            });
        }
        action
    }
    fn content(&mut self, ui: &mut Ui, node: &Value, recipient_label: Option<&str>) -> Action {
        let t = Tokens::get(ui.ctx());
        if !self.error.is_empty() {
            ui.colored_label(t.warning, &self.error);
        }
        if let Some(job) = &self.pending {
            let label = match job.kind {
                Job::Apply => tr("Applying changes…"),
                Job::Undo => tr("Undoing changes…"),
                _ => tr("Preparing changes…"),
            };
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(label);
            });
            return Action::None;
        }
        let mut action = Action::None;
        if self.receipt.is_some() {
            ui.horizontal_wrapped(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(18., 18.), Sense::hover());
                icons::paint(ui.painter(), r, Icon::Check, t.success);
                ui.label(RichText::new(tr("Draft updated")).font(semibold(13.)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if Primary.button(ui, tr("Keep")).clicked() {
                        action = Action::Keep
                    }
                    if Secondary.button(ui, tr("Undo")).clicked() {
                        action = Action::Undo
                    }
                });
            });
            return action;
        }
        if self.edits.is_null() {
            return self.composer(ui, node, recipient_label);
        }
        let n = node["count"].as_u64().unwrap_or(1);
        let all = crate::i18n::trf("All {n}", &[("n", &n)]);
        if self.ask_scope {
            ui.label(RichText::new(crate::i18n::trf("This appears in {n} places. Where should it change?", &[("n", &n)])).font(semibold(14.)));
            ui.columns(2, |cols| {
                if Secondary.wide(&mut cols[0], tr("Only here")).clicked() {
                    action = Action::Scope(false);
                }
                if Secondary.wide(&mut cols[1], &all).clicked() {
                    action = Action::Scope(true);
                }
            });
            return action;
        }
        if n > 1 {
            ui.horizontal(|ui| {
                ui.strong(if self.all { &all } else { tr("Only here") });
                if ui.link(tr("Change scope")).clicked() {
                    action = Action::ChangeScope;
                }
            });
        }
        if let Some(images) = &self.images {
            previews(ui, images, node);
        }
        if let Some(edits) = self.edits.as_object() {
            egui::ScrollArea::vertical().max_height(78.).show(ui, |ui| {
                for (k, v) in edits {
                    let old = if k == "text" { &node["text"] } else { &node["style"][k] };
                    ui.label(format!("{}   {}  →  {}", property(k), old.as_str().unwrap_or("—"), v.as_str().unwrap_or("—")));
                }
            });
        }
        let detaches = !self.all && node["detaches"] == true;
        if detaches {
            ui.colored_label(t.warning, tr("This copy will stop receiving shared edits."));
        }
        ui.columns(2, |cols| {
            if Secondary.wide(&mut cols[0], tr("Edit request")).clicked() {
                action = Action::Edit;
            }
            let valid = self.board.is_none() || self.images.is_some();
            let apply = if detaches { tr("Detach and apply") } else { tr("Apply") };
            if cols[1].add_enabled_ui(valid, |ui| Primary.wide(ui, apply)).inner.clicked() {
                action = Action::Apply;
            }
        });
        action
    }
    pub(super) fn popup(&mut self, app: &mut FigApp, canvas: &Ui, node: &Value, rect: Rect) -> Result<(), String> {
        let ctx = canvas.ctx();
        let t = Tokens::get(ctx);
        let anchor = self.anchor.map(|(x, y)| app.to_screen(x, y)).unwrap_or(rect.center());
        let room = crate::comments::popover_bounds(app.canvas.rect, ctx.content_rect()).shrink(6.);
        let width = (room.width() - 32.).clamp(162., 274.);
        // Leave the selected text readable. On large panels stay near the click.
        let compact = rect.width() <= 260. && rect.height() <= 110.;
        let span = width + 72.;
        let right_edge = if compact { rect.right() + 6. } else { anchor.x };
        let left_edge = if compact { rect.left() - 6. } else { anchor.x };
        let right = right_edge + span <= room.right();
        let beside = right || left_edge - span >= room.left();
        let x = if right {
            right_edge + 38.
        } else if beside {
            left_edge - width - 66.
        } else {
            anchor.x - width * 0.5
        };
        let y = if compact && !beside { rect.bottom() + 12. } else { anchor.y - 32. };
        let pos = pos2(x.max(room.left()), y.max(room.top()));
        app.chat.ensure_loaded(app.services.agent_config_path());
        let recipient_label = jobs::selected(app).map(jobs::label);
        let panel = egui::Area::new(egui::Id::unique("point_edit_popover"))
            .order(egui::Order::Foreground)
            .movable(false)
            .fixed_pos(pos)
            .constrain_to(room)
            .show(ctx, |ui| {
                crate::comments::popover_frame(&t)
                    .corner_radius(16)
                    .stroke(Stroke::new(1., BLUE))
                    .inner_margin(egui::Margin::symmetric(13, 10))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 8.;
                        self.content(ui, node, recipient_label.as_deref())
                    })
                    .inner
            });
        let bubble = panel.response.rect;
        let pin = pos2(if right { bubble.left() - 22. } else { bubble.right() + 22. }, bubble.top() + 18.);
        target::pin(app, canvas, pin);
        match panel.inner {
            Action::Team => back_to_team(self, app),
            Action::Settings => crate::chat::comment_connections(app, ctx),
            Action::Send => {
                self.suggestions = false;
                self.error.clear();
                if let Some(provider) = jobs::selected(app).cloned() {
                    self.pending = Some(Task::submit(ctx, jobs::plan(node, &self.prompt), provider));
                } else {
                    crate::chat::comment_connections(app, ctx);
                    app.chat.error = Some(tr("Connect a model first.").to_owned());
                }
            }
            Action::Edit => {
                self.edits = Value::Null;
                self.error.clear();
                self.images = None;
                self.focus = true;
                self.all = false;
            }
            Action::Scope(all) => {
                self.error.clear();
                self.preview(app, ctx, all)?;
            }
            Action::ChangeScope => {
                self.ask_scope = true;
                self.images = None;
                self.error.clear();
            }
            Action::Apply => self.apply(app, ctx)?,
            Action::Undo => self.undo(app, ctx)?,
            Action::Keep => *self = Self::default(),
            Action::None => return Ok(()),
        }
        ctx.request_repaint();
        Ok(())
    }
}

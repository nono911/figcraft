//! Common chrome for the source editor and the running preview.
use crate::{
    a11y,
    i18n::tr,
    icons::{self, Icon},
    theme::Tokens,
};
use egui::{Align, Align2, FontId, Layout, Rect, Response, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};

pub(super) const SIZE: f32 = 30.0;

pub(super) fn bar(ui: &mut Ui) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover()).0
}

pub(super) fn row(ui: &mut Ui, rect: Rect) -> Ui {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing.x = 2.0;
    child
}

pub(super) fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(13.0, 18.0), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(1.0, Tokens::get(ui.ctx()).border));
}

pub(super) fn title(ui: &mut Ui, width: f32, name: &str, detail: &str) {
    if width >= 28.0 {
        ui.add_sized([width, SIZE], egui::Label::new(egui::RichText::new(name).strong()).truncate()).on_hover_text(detail);
    }
}

pub(super) fn icon(ui: &mut Ui, glyph: Icon, label: &str, enabled: bool) -> Response {
    ui.add_enabled_ui(enabled, |ui| icons::button(ui, glyph, SIZE, false, tr(label))).inner.on_disabled_hover_text(tr(label))
}

/// Fixed hit targets keep the mode switch centered across both modes and translations.
pub(super) fn choice(ui: &mut Ui, glyph: Icon, label: &str, width: f32, selected: Option<bool>, help: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(vec2(width, SIZE), Sense::click());
    let primary = selected.is_none();
    let active = selected == Some(true);
    let label = tr(label);
    if let Some(on) = selected {
        a11y::toggle(&resp, label, on);
    } else {
        a11y::button(&resp, label);
    }
    let down = resp.is_pointer_button_down_on();
    let bg = if primary {
        if down || resp.hovered() { t.accent_hover } else { t.accent }
    } else if active {
        t.panel
    } else if down {
        t.pressed
    } else if resp.hovered() {
        t.hover
    } else {
        t.field
    };
    let fg = if primary {
        t.accent_on
    } else if active {
        t.accent_text
    } else {
        t.text_secondary
    };
    if primary {
        crate::theme::accent_box(ui.painter(), &t, r, egui::CornerRadius::same(7), bg);
    } else {
        ui.painter().rect_filled(r, 7, bg);
    }
    if active || resp.has_focus() {
        ui.painter().rect_stroke(r, 7, Stroke::new(1.0, if resp.has_focus() { t.accent } else { t.border }), StrokeKind::Inside);
    }
    let font = FontId::proportional(13.0);
    let text = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), fg);
    let x = if text.size().x + 32.0 <= width {
        let x = r.center().x - (text.size().x + 6.0) / 2.0;
        ui.painter().text(pos2(x + 14.0, r.center().y), Align2::LEFT_CENTER, label, font, fg);
        x
    } else {
        r.center().x
    };
    icons::paint(ui.painter(), Rect::from_center_size(pos2(x, r.center().y), vec2(16.0, 16.0)), glyph, fg);
    resp.on_hover_text(tr(help)).on_disabled_hover_text(tr(help))
}

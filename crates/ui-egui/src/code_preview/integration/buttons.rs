//! Text actions shared by the review window, notification menu and preview bar.
use crate::theme;
use egui::{Button, Response, RichText, Stroke, Ui, vec2};

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Primary,
    Secondary,
    Toggle(bool),
}

impl Action {
    pub(crate) fn button(self, ui: &mut Ui, label: &str) -> Response {
        self.enabled(ui, label, true)
    }

    pub(super) fn enabled(self, ui: &mut Ui, label: &str, enabled: bool) -> Response {
        self.draw(ui, label, enabled, false)
    }

    pub(crate) fn wide(self, ui: &mut Ui, label: &str) -> Response {
        self.draw(ui, label, true, true)
    }

    fn draw(self, ui: &mut Ui, label: &str, enabled: bool, wide: bool) -> Response {
        let t = theme::Tokens::get(ui.ctx());
        let (fill, outline, text) = match self {
            Self::Primary => (t.accent, t.focus, t.accent_on),
            Self::Toggle(true) => (t.selected_row, t.focus, t.text),
            _ => (t.panel, t.text_tertiary, t.text),
        };
        let primary = matches!(self, Self::Primary);
        // Keep the button in its parent's wrapping layout. Only this widget
        // overrides the app's normally transparent resting state.
        let previous = ui.style().clone();
        ui.spacing_mut().button_padding.x = 12.;
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.weak_bg_fill = fill;
        widgets.inactive.bg_stroke = Stroke::new(if matches!(self, Self::Toggle(true)) { 2. } else { 1. }, outline);
        widgets.hovered.weak_bg_fill = if primary { t.accent_hover } else { t.hover };
        widgets.hovered.bg_stroke = Stroke::new(1., if primary { t.focus } else { t.text_secondary });
        widgets.active.weak_bg_fill = if primary { t.accent_hover } else { t.pressed };
        widgets.active.bg_stroke = Stroke::new(1.5, t.focus);
        let title = RichText::new(label).font(theme::semibold(12.)).color(text);
        let button = Button::new(title).frame(true).corner_radius(6);
        let response = if wide {
            ui.add_sized(vec2(ui.available_width(), 34.), button.wrap())
        } else {
            let button = button.min_size(vec2(0., 30.));
            let button = if ui.layout().main_wrap() { button } else { button.wrap() };
            ui.add_enabled(enabled, button)
        };
        ui.set_style(previous);
        if let Self::Toggle(selected) = self {
            crate::a11y::toggle(&response, label, selected);
        }
        if response.has_focus() {
            ui.painter().rect_stroke(response.rect.expand(2.), 8., Stroke::new(2., t.focus), egui::StrokeKind::Outside);
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_review_actions_have_visible_edges_and_do_not_restyle_the_next_control() {
        for theme in [theme::Tokens::light(), theme::Tokens::dark()] {
            let ctx = egui::Context::default();
            theme::install_fonts(&ctx, false, 0);
            theme::apply(&ctx, theme);
            let mut targets = Vec::new();
            let mut output = ctx.run_ui(Default::default(), |ui| {
                targets.clear();
                ui.set_width(160.);
                let before = ui.style().clone();
                targets.push(Action::Secondary.wide(ui, "Review production updates").rect);
                targets.push(Action::Primary.button(ui, "Apply resolution").rect);
                targets.push(Action::Toggle(false).button(ui, "Production").rect);
                assert_eq!(ui.style(), &before);
            });
            output.textures_delta.clear();
            for target in targets {
                assert!(
                    output.shapes.iter().any(|shape| matches!(&shape.shape,
                        egui::epaint::Shape::Rect(rect) if rect.rect.contains(target.center())
                            && !rect.stroke.is_empty() && rect.stroke.color != theme.panel
                    )),
                    "missing resting outline at {target:?}"
                );
            }
        }
    }
}

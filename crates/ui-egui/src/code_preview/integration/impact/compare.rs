//! Two clipped views share one camera. The grid and the split never add document nodes.
use super::{Align2, Icon, Preview, Rect, Stroke, StrokeKind, Tokens, Ui, Vec2, grid, images, pos2, tr, vec2};
use crate::{a11y, theme};
use egui::{Color32, Id, Key, Modifiers, Painter, Sense};

pub(super) fn divider_id() -> Id {
    Id::unique("production_review_divider")
}

pub(super) fn project(frame: Rect, rect: Rect) -> Rect {
    Rect::from_min_size(frame.min + rect.min.to_vec2() * frame.size(), rect.size() * frame.size())
}

impl images::Pair {
    pub(super) fn paint(&self, p: &Painter, frame: Rect, live: bool, t: &Tokens, highlights: &super::changes::Highlights) {
        let texture = if live { &self.production } else { &self.design };
        p.image(texture.id(), frame, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
        highlights.paint(p, frame, live, &self.changes, t);
    }

    fn target(&self, board: Rect, changes: bool, selected: Option<usize>) -> Rect {
        if !changes {
            return board;
        }
        let mut bounds = Rect::NOTHING;
        if let Some(c) = selected.and_then(|i| self.changes.get(i)) {
            for r in c.boxes() {
                bounds = bounds.union(project(board, *r));
            }
        } else if !self.changes.is_empty() {
            for r in self.changes.iter().flat_map(super::changes::Change::boxes).chain(&self.draft_boxes).chain(&self.live_boxes) {
                bounds = bounds.union(project(board, *r));
            }
        }
        if !bounds.is_positive() {
            return board;
        }
        bounds.expand2(vec2(bounds.width().max(140.) * 0.40, bounds.height().max(60.) * 0.75)).intersect(board)
    }
}

fn pointer(ui: &Ui) -> (Option<egui::Pos2>, Option<egui::Pos2>, bool) {
    // A quick pointer move and release can arrive together before egui
    // reports a drag. Retain the original grab offset through the release.
    ui.input(|i| {
        let event_pos = |down| {
            i.events.iter().rev().find_map(|event| match event {
                egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed, pos, .. } if *pressed == down => Some(*pos),
                _ => None,
            })
        };
        (event_pos(true), event_pos(false), i.pointer.primary_down())
    })
}

impl Preview {
    pub(super) fn gestures(&mut self, ui: &mut Ui, panes: &[Rect]) {
        let (down, up, held) = pointer(ui);
        if let Some(p) = down.filter(|p| panes.iter().any(|r| r.contains(*p)) && ui.ctx().layer_id_at(*p) == Some(ui.layer_id())) {
            self.pan_grab = Some(p - self.pan);
        }
        if let Some(start) = self.pan_grab
            && let Some(end) = up.or_else(|| ui.input(|i| i.pointer.interact_pos()))
        {
            self.pan = end - start;
        }
        if !held {
            self.pan_grab = None;
        }
        for (i, pane) in panes.iter().enumerate() {
            ui.interact(*pane, ui.scope_id().with(("review_pan", i)), Sense::drag());
            if let Some(p) = ui.ctx().pointer_hover_pos().filter(|p| pane.contains(*p) && ui.rect_contains_pointer(*pane)) {
                let (factor, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta));
                let scale = (self.scale * factor).clamp(0.125, 12.);
                self.pan += (p - pane.center() - self.pan) * (1. - scale / self.scale) + scroll;
                self.scale = scale;
            }
        }
    }

    fn divider(&mut self, ui: &mut Ui, area: Rect, t: &Tokens) -> [Rect; 2] {
        let gutter = |split| Rect::from_center_size(pos2(area.left() + area.width() * split, area.center().y), vec2(24., area.height()));
        let response = ui
            .interact(gutter(self.split), divider_id(), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
            .on_hover_text(tr("Drag to resize. Double-click to reset."));
        let (down, up, held) = pointer(ui);
        let handle = gutter(self.split);
        if let Some(p) = down.filter(|p| handle.contains(*p) && ui.ctx().layer_id_at(*p) == Some(ui.layer_id())) {
            self.divider_grab = Some(p.x - handle.center().x);
        }
        if response.double_clicked() {
            self.split = 0.5;
        } else if let Some(offset) = self.divider_grab
            && let Some(p) = up.or_else(|| response.interact_pointer_pos())
        {
            self.split = ((p.x - offset - area.left()) / area.width()).clamp(0.25, 0.75);
        }
        if !held {
            self.divider_grab = None;
        }
        if response.drag_stopped() || response.double_clicked() {
            response.surrender_focus();
        }
        if response.has_focus() {
            ui.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                    self.split = (self.split - 0.05).max(0.25);
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                    self.split = (self.split + 0.05).min(0.75);
                }
                if i.consume_key(Modifiers::NONE, Key::Home) {
                    self.split = 0.5;
                }
            });
        }
        a11y::slider(&response, tr("Design pane width"), Some(f64::from((self.split * 100.).round())), 25., 75.);
        let gap = gutter(self.split);
        let p = ui.painter_at(area);
        let color = if response.hovered() || response.dragged() || response.has_focus() { t.accent_edge } else { t.border_strong };
        p.line_segment([gap.center_top(), gap.center_bottom()], Stroke::new(1., color));
        let handle = Rect::from_center_size(gap.center(), vec2(22., 38.));
        p.rect_filled(handle, 10., t.panel);
        p.rect_stroke(handle, 10., Stroke::new(1., color), StrokeKind::Inside);
        crate::icons::paint(&p, Rect::from_center_size(gap.center(), Vec2::splat(14.)), Icon::DistributeH, t.icon);
        [Rect::from_min_max(area.min, gap.left_bottom()), Rect::from_min_max(gap.right_top(), area.max)]
    }

    pub(super) fn compare(&mut self, ui: &mut Ui, area: Rect, t: &Tokens) {
        let mut panes = self.divider(ui, area, t);
        let b = &self.boards[self.index];
        for (i, pane) in panes.iter_mut().enumerate() {
            let title = if i == 0 { tr("Design") } else { tr("Production") };
            let value = if i == 0 { self.images.draft_value.as_str() } else { self.row["code"].as_str().unwrap_or_default() };
            let header = Rect::from_min_size(pane.min, vec2(pane.width(), 36.));
            let mut row = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("compare_title", i))
                    .max_rect(header.shrink2(vec2(12., 0.)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            row.set_clip_rect(header);
            row.strong(title);
            if self.images.frames.contains_key(&b.file) {
                row.separator();
                row.add(egui::Label::new(value).truncate()).on_hover_text(value);
            }
            pane.min.y = header.bottom();
        }
        self.gestures(ui, &panes);
        let b = &self.boards[self.index];
        let Some(pair) = self.images.frames.get(&b.file) else { return };
        let target = pair.target(b.rect, self.fit_changes, self.highlights.selected);
        let width = panes[0].width().min(panes[1].width());
        // Keep useful board context at the edges. Compute this before gestures so
        // the pointer anchor stays stable when zooming either pane.
        let size = (vec2(width, panes[0].height()) - Vec2::splat(24.)).max(Vec2::splat(1.));
        let fit = (size.x / target.width()).min(size.y / target.height()).min(if self.highlights.selected.is_some() { 2. } else { 1. });
        let travel = (b.rect.size() - size / fit).max(Vec2::ZERO) * 0.5;
        let center = target.center().clamp(b.rect.center() - travel, b.rect.center() + travel);
        let zoom = fit * self.scale;
        for (i, pane) in panes.iter().enumerate() {
            let painter = ui.painter_at(*pane);
            let frame = Rect::from_min_size(pane.center() + self.pan + (b.rect.min - center) * zoom, b.rect.size() * zoom);
            let visible = frame.intersect(*pane);
            if visible.is_positive() {
                let side = if i == 0 { tr("Design") } else { tr("Production") };
                a11y::image_at(ui, ui.scope_id().with(("compare_side", i)), visible, &format!("{side} · {}", b.name));
            }
            pair.paint(&painter, frame, i == 1, t, &self.highlights);
            painter.rect_stroke(frame, 1., Stroke::new(1., t.border), StrokeKind::Outside);
        }
    }

    pub(super) fn overview(&mut self, ui: &mut Ui, area: Rect, t: &Tokens) {
        self.gestures(ui, &[area]);
        let aspect = self.boards.iter().map(|b| b.rect.aspect_ratio()).sum::<f32>() / self.boards.len() as f32;
        let cards = grid::cells(area.shrink(12.), self.boards.len(), (aspect * 2.).clamp(1.4, 3.));
        let mut clicked = None;
        for (index, (cell, b)) in cards.iter().zip(&self.boards).enumerate() {
            let card = Rect::from_center_size(area.center() + self.pan + (cell.center() - area.center()) * self.scale, cell.size() * self.scale);
            let visible = card.intersect(area);
            if !visible.is_positive() {
                continue;
            }
            let title = match self.images.frames.get(&b.file) {
                Some(pair) if !self.highlights.hidden => format!("{} {} · {}", tr("Changes"), pair.changes.len(), b.name),
                _ => b.name.clone(),
            };
            let label = format!("{} · {title}", b.page_name);
            let hit = ui
                .interact(visible, ui.scope_id().with(("pair", b.id.0)), Sense::click())
                .on_hover_text(&label)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            a11y::button(&hit, &label);
            if hit.clicked() {
                clicked = Some(index);
            }
            let p = ui.painter_at(visible);
            p.rect_filled(card, 8., t.panel);
            p.rect_stroke(
                card,
                8.,
                if hit.hovered() || hit.has_focus() { Stroke::new(2., t.focus) } else { Stroke::new(1., t.border) },
                StrokeKind::Inside,
            );
            let header = if card.height() > 90. { 44. } else { 0. };
            if header > 0. {
                p.with_clip_rect(card.shrink(6.).intersect(visible)).text(
                    card.center_top() + vec2(0., 13.),
                    Align2::CENTER_CENTER,
                    &title,
                    theme::semibold(12.),
                    t.text,
                );
            }
            let inset = (card.width().min(card.height()) * 0.04).min(8.);
            for i in 0..2 {
                let x = card.left() + card.width() * (0.25 + 0.5 * i as f32);
                let y = card.top() + header;
                let size = vec2(card.width() * 0.5 - inset * 2., card.height() - header - inset);
                if header > 0. {
                    p.text(
                        pos2(x, y - 12.),
                        Align2::CENTER_CENTER,
                        if i == 0 { tr("Design") } else { tr("Production") },
                        theme::regular(11.),
                        t.text_secondary,
                    );
                }
                let fit = (size.x / b.rect.width()).min(size.y / b.rect.height());
                let frame = Rect::from_center_size(pos2(x, y + size.y * 0.5), b.rect.size() * fit);
                if let Some(pair) = self.images.frames.get(&b.file) {
                    pair.paint(&p, frame, i == 1, t, &self.highlights);
                } else {
                    p.rect_filled(frame, 3., t.field);
                }
            }
        }
        if let Some(index) = clicked {
            self.focus(index, false);
        }
    }
}

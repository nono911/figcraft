//! One entry per semantic edit or unexplained cluster of rendered pixels.
use super::{Preview, Rect, Tokens, Ui, Value, images, pixels, tr, vec2};
use crate::{
    a11y,
    icons::{self, Icon},
};
use egui::{Color32, ColorImage, Painter, Stroke, StrokeKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Add,
    Remove,
    Text,
    Style,
    Move,
    Pixels,
}

pub(super) struct Change {
    pub(super) kind: Kind,
    pub(super) design: Vec<Rect>,
    pub(super) production: Vec<Rect>,
    pub(super) detail: String,
}

impl Change {
    fn parse(value: &Value) -> Result<Self, String> {
        let invalid = || tr("Invalid preview highlight.").to_owned();
        let field = |k: &str| value[k].as_str().ok_or_else(invalid);
        let kind = match field("kind")? {
            "add" => Kind::Add,
            "remove" => Kind::Remove,
            "text" => Kind::Text,
            "style" => Kind::Style,
            "move" => Kind::Move,
            _ => return Err(invalid()),
        };
        let design = images::rects(&value["design"])?;
        let production = images::rects(&value["production"])?;
        if design.is_empty() && production.is_empty() {
            return Err(invalid());
        }
        let (before, after, property) = (field("before")?, field("after")?, field("property")?);
        let detail = match kind {
            Kind::Add => format!("{} · {after}", tr("Added")),
            Kind::Remove => format!("{} · {before}", tr("Removed")),
            Kind::Text => format!("{} · {before} → {after}", tr("Text")),
            Kind::Move => format!("{} · {before} → {after}", tr("Layout")),
            _ => format!("{property} · {before} → {after}"),
        };
        Ok(Self { kind, design, production, detail })
    }

    pub(super) fn boxes(&self) -> impl Iterator<Item = &Rect> {
        self.design.iter().chain(&self.production)
    }

    fn color(&self, t: &Tokens, live: bool) -> Color32 {
        match self.kind {
            Kind::Text if live => t.tab_groups[7],
            Kind::Add => t.tab_groups[7],
            Kind::Remove | Kind::Text => t.tab_groups[4],
            Kind::Move => t.tab_groups[1],
            Kind::Style => t.tab_groups[5],
            Kind::Pixels => t.component,
        }
    }
}

pub(super) fn detect(
    board: &Value,
    design: &ColorImage,
    production: &ColorImage,
    draft_boxes: &[Rect],
    live_boxes: &[Rect],
) -> Result<Vec<Change>, String> {
    let list = board["changes"].as_array().ok_or(tr("Invalid preview highlight."))?;
    let mut changes = list.iter().map(Change::parse).collect::<Result<Vec<_>, _>>()?;
    let mut mask: Vec<_> = changes.iter().flat_map(Change::boxes).copied().collect();
    // Removing a prefix also shifts the unchanged glyphs. Mask both measured
    // text runs in the pixel pass, but only paint the changed ranges.
    if list.iter().any(|v| v["property"] == "text") {
        // Font ink can extend outside the line box (e.g. Thai vowels).
        mask.extend(draft_boxes.iter().chain(live_boxes).map(|r| r.expand2(vec2(1. / design.width() as f32, 3. / design.height() as f32))));
    }
    for r in pixels::regions(design, production, &mask) {
        changes.push(Change { kind: Kind::Pixels, design: vec![r], production: vec![r], detail: tr("Rendered difference").to_owned() });
    }
    Ok(changes)
}

#[derive(Default)]
pub(super) struct Highlights {
    pub(super) hidden: bool,
    pub(super) selected: Option<usize>,
}

impl Highlights {
    pub(super) fn paint(&self, p: &Painter, frame: Rect, live: bool, changes: &[Change], t: &Tokens) {
        if self.hidden {
            return;
        }
        let mut hover = None;
        let pointer = p.ctx().pointer_hover_pos().filter(|pt| p.clip_rect().contains(*pt) && p.ctx().layer_id_at(*pt) == Some(p.layer_id()));
        for (index, change) in changes.iter().enumerate() {
            let color = change.color(t, live);
            let active = self.selected == Some(index);
            for r in if live { &change.production } else { &change.design } {
                let target = super::compare::project(frame, *r);
                if !p.clip_rect().intersects(target) {
                    continue;
                }
                let hot = pointer.is_some_and(|pt| target.expand(2.).contains(pt));
                let width = if active || hot { 2.5 } else { 1.25 };
                p.rect_filled(target, 2., color.gamma_multiply(if active || hot { 0.23 } else { 0.13 }));
                p.rect_stroke(target, 2., Stroke::new(width + 1.5, t.panel), StrokeKind::Outside);
                p.rect_stroke(target, 2., Stroke::new(width, color), StrokeKind::Outside);
                // Keep a non-colour cue for each category without covering the content.
                if target.height() >= 12. && target.width() >= 16. {
                    let mark = match change.kind {
                        Kind::Add => "+",
                        Kind::Remove => "−",
                        Kind::Text if live => "+",
                        Kind::Text => "−",
                        Kind::Style => "Aa",
                        Kind::Move => "↔",
                        Kind::Pixels => "Δ",
                    };
                    let pos = target.left_top() + vec2(7., -11.);
                    let badge = Rect::from_center_size(pos, vec2(20., 16.));
                    if p.clip_rect().contains_rect(badge) {
                        p.rect_filled(badge, 4., t.panel);
                        p.rect_stroke(badge, 4., Stroke::new(1., color), StrokeKind::Inside);
                        p.text(pos, egui::Align2::CENTER_CENTER, mark, crate::theme::semibold(11.), t.text);
                    }
                }
                if hot {
                    hover = Some(change);
                }
            }
        }
        if let (Some(pt), Some(change)) = (pointer, hover) {
            let font = crate::theme::semibold(12.);
            let galley = p.layout(change.detail.clone(), font, t.text, (p.clip_rect().width() - 28.).clamp(40., 360.));
            let size = galley.size() + vec2(20., 12.);
            let mut origin = pt + vec2(12., 16.);
            if origin.y + size.y > p.clip_rect().bottom() {
                origin.y = pt.y - size.y - 12.;
            }
            origin = origin.min(p.clip_rect().max - size).max(p.clip_rect().min);
            let tip = Rect::from_min_size(origin, size);
            p.rect_filled(tip, 6., t.panel);
            p.rect_stroke(tip, 6., Stroke::new(1., t.border_strong), StrokeKind::Inside);
            p.galley(origin + vec2(10., 6.), galley, t.text);
        }
    }
}

impl Preview {
    pub(super) fn change_step(&mut self, forward: bool) {
        let mut index = match (self.all, forward) {
            (true, true) => 0,
            (true, false) => self.boards.len() - 1,
            _ => self.index,
        };
        let mut previous = self.highlights.selected;
        for _ in 0..=self.boards.len() {
            let n = self.images.frames.get(&self.boards[index].file).map_or(0, |p| p.changes.len());
            let next = if forward { Some(previous.map_or(0, |i| i + 1)) } else { previous.unwrap_or(n).checked_sub(1) };
            if let Some(i) = next.filter(|i| *i < n) {
                self.focus(index, false);
                self.fit_changes = true;
                self.highlights.selected = Some(i);
                return;
            }
            index = if forward { (index + 1) % self.boards.len() } else { (index + self.boards.len() - 1) % self.boards.len() };
            previous = None;
        }
    }

    pub(super) fn change_controls(&mut self, ui: &mut Ui) {
        let visible = !self.highlights.hidden;
        let name = tr("Show changes");
        let toggle = icons::button(ui, if visible { Icon::Eye } else { Icon::EyeOff }, 28., visible, name);
        a11y::toggle(&toggle, name, visible);
        if toggle.clicked() {
            self.highlights.hidden = visible;
        }
        if self.highlights.hidden {
            return;
        }
        if !self.images.error.is_empty() {
            return;
        }
        let Some(counts) = self.boards.iter().map(|b| self.images.frames.get(&b.file).map(|p| p.changes.len())).collect::<Option<Vec<_>>>() else {
            ui.spinner();
            return;
        };
        let n = counts.iter().sum::<usize>();
        if n == 0 {
            ui.label(tr("No differences"));
        } else {
            if icons::button(ui, Icon::ChevronLeft, 26., false, tr("Previous change")).clicked() {
                self.change_step(false);
            }
            let current = &self.images.frames[&self.boards[self.index].file].changes;
            let offset = counts[..self.index].iter().sum::<usize>();
            let selected = self.highlights.selected.and_then(|i| current.get(i).map(|c| (i, c)));
            let label = if let Some((i, _)) = selected {
                format!("{} / {n}", offset + i + 1)
            } else {
                format!("{} · {}", tr("Changes"), if self.all { n } else { current.len() })
            };
            let detail = selected.map(|(_, c)| c.detail.as_str()).unwrap_or(tr("Show changes"));
            let status = ui.add_sized([82., 26.], egui::Label::new(&label).truncate()).on_hover_text(detail);
            a11y::announce(&status, &format!("{label} · {detail}"));
            if icons::button(ui, Icon::ChevronRight, 26., false, tr("Next change")).clicked() {
                self.change_step(true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, detect};
    use egui::{Color32, ColorImage, Rect, pos2};
    use serde_json::json;

    #[test]
    fn merges_rendered_and_semantic_results_without_double_counting() {
        let draft = ColorImage::filled([100, 100], Color32::WHITE);
        let mut live = draft.clone();
        for x in [10, 20, 80] {
            for y in 10..17 {
                live[(x, y)] = Color32::BLACK;
            }
        }
        let board = json!({"changes":[{"kind":"remove","before":"A","after":"","property":"text",
            "design":[[0.1,0.1,0.04,0.09]],"production":[]} ]});
        let run = Rect::from_min_max(pos2(0.10, 0.10), pos2(0.35, 0.19));
        let changes = detect(&board, &draft, &live, &[run], &[run]).unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].kind, Kind::Remove);
        assert!(changes[0].design[0].width() < run.width());
        assert_eq!(changes[1].kind, Kind::Pixels);
        assert!(changes[1].production[0].left() > run.right());
        assert!(detect(&json!({"changes":[]}), &draft, &draft, &[], &[]).unwrap().is_empty());
    }
}

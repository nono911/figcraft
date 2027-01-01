use egui::{Rect, pos2, vec2};

/// Fit equally sized Design + Production pairs, centering each row independently.
pub(super) fn cells(area: Rect, count: usize, aspect: f32) -> Vec<Rect> {
    if count == 0 || !area.is_positive() || !area.is_finite() || !aspect.is_finite() || aspect <= 0.0 {
        return Vec::new();
    }

    let mut columns = 1;
    let mut height = 0.0;
    let mut gap = 0.0;
    for cols in 1..=count {
        let rows = count.div_ceil(cols);
        // Reserve at most a tenth of the smaller slot dimension for the gutter.
        let gutter = 16.0_f32.min(0.1 * (area.width() / cols as f32).min(area.height() / rows as f32));
        let w = (area.width() - gutter * (cols - 1) as f32) / cols as f32;
        let h = (area.height() - gutter * (rows - 1) as f32) / rows as f32;
        let fit = h.min(w / aspect);
        if fit > height {
            columns = cols;
            height = fit;
            gap = gutter;
        }
    }

    let size = vec2(height * aspect, height);
    let stride = size + egui::Vec2::splat(gap);
    let rows = count.div_ceil(columns);
    let top = area.center().y - (rows - 1) as f32 * stride.y * 0.5;
    (0..count)
        .map(|i| {
            let row = i / columns;
            let in_row = columns.min(count - row * columns);
            let x = area.center().x + ((i % columns) as f32 - (in_row - 1) as f32 * 0.5) * stride.x;
            Rect::from_center_size(pos2(x, top + row as f32 * stride.y), size).intersect(area)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_pairs_adapt_to_canvas_shape() {
        let wide = cells(Rect::from_min_size(pos2(20., 40.), vec2(1500., 500.)), 6, 2.);
        let tall = cells(Rect::from_min_size(pos2(20., 40.), vec2(1000., 750.)), 6, 2.);
        for (cards, columns) in [(wide, 3), (tall, 2)] {
            assert_eq!(cards.len(), 6);
            assert!(cards[columns - 1].left() > cards[0].right());
            assert!(cards[columns].top() > cards[0].bottom());
            assert!(cards.iter().all(|r| (r.width() / r.height() - 2.).abs() < 0.001));
        }
    }

    #[test]
    fn incomplete_row_is_centered() {
        let area = Rect::from_min_size(pos2(100., 50.), vec2(1000., 750.));
        let cards = cells(area, 5, 2.);
        assert!(cards[4].top() > cards[3].bottom());
        assert!((cards[4].center().x - area.center().x).abs() < 0.001);
    }

    #[test]
    fn dense_overview_keeps_every_pair_visible_and_separate() {
        let area = Rect::from_min_size(pos2(-5., 7.), vec2(13., 9.));
        let cards = cells(area, 101, 1.7);
        assert_eq!(cards.len(), 101);
        for (index, card) in cards.iter().enumerate() {
            assert!(card.is_positive() && area.contains_rect(*card));
            assert!(cards[..index].iter().all(|other| !other.intersects(*card)));
        }
    }
}

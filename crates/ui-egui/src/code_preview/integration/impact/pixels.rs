//! Find residual visual changes outside the known layer highlights.
use egui::{ColorImage, Rect, pos2};

const MAX_SIDE: usize = 2048;
const TILE: usize = 5;
const MAX_REGIONS: usize = 32;

#[derive(Clone, Copy, Default)]
struct Cluster {
    bounds: Option<Rect>,
    count: usize,
}

impl Cluster {
    fn add(&mut self, rect: Rect, count: usize) {
        self.bounds = Some(self.bounds.map_or(rect, |b| b.union(rect)));
        self.count += count;
    }
}

// Match sample centres in normalized board coordinates, independent of export scale.
fn samples(length: usize, size: usize) -> Vec<usize> {
    (0..size).map(|i| (((2 * i + 1) as u64 * length as u64) / (2 * size) as u64) as usize).collect()
}

pub(super) fn regions(design: &ColorImage, production: &ColorImage, ignored: &[Rect]) -> Vec<Rect> {
    for img in [design, production] {
        if img.size.contains(&0) || img.width().checked_mul(img.height()) != Some(img.pixels.len()) {
            return Vec::new();
        }
    }
    let w = design.width().min(production.width()).min(MAX_SIDE);
    let h = design.height().min(production.height()).min(MAX_SIDE);
    let cols = w.div_ceil(TILE);
    let rows = h.div_ceil(TILE);
    let mut tiles = vec![Cluster::default(); cols * rows];
    let dx = samples(design.width(), w);
    let px = samples(production.width(), w);
    let dy = samples(design.height(), h);
    let py = samples(production.height(), h);

    // Scanline events keep even overlapping highlights linear in the row width plus highlight count.
    let mut events = vec![0i32; w + 1];
    for y in 0..h {
        events.fill(0);
        let cy = (y as f32 + 0.5) / h as f32;
        for r in ignored.iter().take(1024) {
            if cy >= r.top() && cy < r.bottom() && r.is_positive() {
                let edge = |x: f32| (((x * w as f32 - 0.5).ceil()) as usize).min(w);
                events[edge(r.left())] += 1;
                events[edge(r.right())] -= 1;
            }
        }
        let mut depth = 0;
        for x in 0..w {
            depth += events[x];
            if depth != 0 {
                continue;
            }
            let a = design[(dx[x], dy[y])].to_array();
            let b = production[(px[x], py[y])].to_array();
            if a.into_iter().zip(b).any(|(a, b)| a.abs_diff(b) > 16) {
                let point = |i, j| pos2(i as f32 / w as f32, j as f32 / h as f32);
                tiles[y / TILE * cols + x / TILE].add(Rect::from_min_max(point(x, y), point(x + 1, y + 1)), 1);
            }
        }
    }
    clusters(tiles, cols, rows)
}

// Connect nearby glyph strokes in eight directions. Keep pixel bounds, not tile edges.
fn clusters(mut tiles: Vec<Cluster>, cols: usize, rows: usize) -> Vec<Rect> {
    let mut pending = Vec::new();
    let mut changes = Vec::new();
    for start in 0..tiles.len() {
        if tiles[start].count == 0 {
            continue;
        }
        let mut group = std::mem::take(&mut tiles[start]);
        pending.push(start);
        while let Some(i) = pending.pop() {
            let (x, y) = (i % cols, i / cols);
            for row in y.saturating_sub(1)..=(y + 1).min(rows - 1) {
                for col in x.saturating_sub(1)..=(x + 1).min(cols - 1) {
                    let j = row * cols + col;
                    let cell = &mut tiles[j];
                    if let Some(rect) = cell.bounds.take() {
                        group.add(rect, std::mem::take(&mut cell.count));
                        pending.push(j);
                    }
                }
            }
        }
        if group.count >= 4
            && let Some(rect) = group.bounds
        {
            changes.push((group.count, rect));
        }
    }
    changes.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
    changes.into_iter().take(MAX_REGIONS).map(|(_, r)| r).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    #[test]
    fn groups_strokes_tightly_and_excludes_semantic_changes_and_noise() {
        let a = ColorImage::filled([100, 50], Color32::WHITE);
        let mut b = ColorImage::filled(a.size, Color32::from_gray(250));
        b[(90, 40)] = Color32::BLACK;
        for x in [4, 8, 12, 61, 62] {
            for y in 5..15 {
                b[(x, y)] = Color32::BLACK;
            }
        }
        let all = regions(&a, &b, &[]);
        assert_eq!(all.len(), 2);
        let mask = Rect::from_min_max(pos2(0.6, 0.), pos2(0.7, 1.));
        let residual = regions(&a, &b, &[mask, mask]);
        assert_eq!(residual.len(), 1);
        assert_eq!(residual[0], Rect::from_min_max(pos2(0.04, 0.1), pos2(0.13, 0.3)));
    }

    #[test]
    fn compares_scaled_exports_and_finds_changes_at_last_pixel() {
        let mut a = ColorImage::filled([16, 12], Color32::WHITE);
        let mut b = ColorImage::filled([32, 24], Color32::WHITE);
        for x in 0..8 {
            for y in 0..12 {
                a[(x, y)] = Color32::RED;
                for i in 0..4 {
                    b[(2 * x + i % 2, 2 * y + i / 2)] = Color32::RED;
                }
            }
        }
        assert!(regions(&a, &b, &[]).is_empty());
        for y in 8..12 {
            a[(15, y)] = Color32::TRANSPARENT;
        }
        let diff = regions(&a, &b, &[]);
        assert_eq!(diff.len(), 1);
        assert!(diff[0].contains(pos2(1., 1.)));
    }
}

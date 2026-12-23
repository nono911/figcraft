//! Visible regions in board CSS coordinates, and the GPU textures we can afford to keep.
use egui::{Rect, TextureHandle, pos2};
use std::{collections::HashMap, hash::Hash};

const TILE_PIXELS: u32 = 1408;
pub(super) const MAX_CACHE_BYTES: usize = 96 << 20;
pub(super) const MAX_CACHE_ENTRIES: usize = 256;

/// An integral CSS clip captured at an integral device scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Tile {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) scale: u32,
}

/// Plan whole grid cells intersecting the viewport so a pan can reuse its previous tiles.
/// Each destination is the whole tile; the painter clips it to the visible viewport.
pub(super) fn tiles(board: Rect, clip: Rect, size: [u32; 2], ppp: f32) -> Vec<(Tile, Rect)> {
    let visible = board.intersect(clip);
    if size.contains(&0) || !board.is_finite() || !visible.is_positive() || !ppp.is_finite() || ppp <= 0.0 {
        return Vec::new();
    }
    let zoom_x = f64::from(board.width()) / f64::from(size[0]);
    let zoom_y = f64::from(board.height()) / f64::from(size[1]);
    let effective = zoom_x.max(zoom_y) * f64::from(ppp);
    // Include a native-resolution PNG at 100%, accepting small rounding errors
    // in the board's points and the monitor's pixel ratio.
    if !effective.is_finite() || effective < 0.999 {
        return Vec::new();
    }
    let scale = (effective - 0.001).ceil().clamp(1.0, 8.0) as u32;
    let step = TILE_PIXELS / scale;

    let cells = |min: f32, max: f32, origin: f32, zoom: f64, length: u32| {
        let index = |point: f32| (f64::from(point) - f64::from(origin)) / (zoom * f64::from(step));
        let count = length.div_ceil(step);
        (index(min).floor() as u32).min(count)..(index(max).ceil() as u32).min(count)
    };
    let columns = cells(visible.left(), visible.right(), board.left(), zoom_x, size[0]);
    let rows = cells(visible.top(), visible.bottom(), board.top(), zoom_y, size[1]);
    // Shared edges must go to the same physical pixel. At an integral effective
    // zoom this also aligns each texture texel with the screen pixel grid.
    let snap = |point: f64| ((point * f64::from(ppp) + 0.5).floor() / f64::from(ppp)) as f32;
    let destination =
        |x: u32, y: u32| pos2(snap(f64::from(board.left()) + f64::from(x) * zoom_x), snap(f64::from(board.top()) + f64::from(y) * zoom_y));

    let mut result = Vec::new();
    for row in rows {
        for column in columns.clone() {
            let x = column * step;
            let y = row * step;
            let width = step.min(size[0] - x);
            let height = step.min(size[1] - y);
            let rect = Rect::from_min_max(destination(x, y), destination(x + width, y + height));
            if rect.intersect(visible).is_positive() {
                result.push((Tile { x, y, width, height, scale }, rect));
            }
        }
    }

    // The part under the viewer's eye should arrive first, even if a narrow
    // strip of another tile happens to have a closer tile center.
    let center = visible.center();
    result.sort_unstable_by(|(a, ra), (b, rb)| {
        ra.distance_sq_to_pos(center)
            .total_cmp(&rb.distance_sq_to_pos(center))
            .then_with(|| ra.center().distance_sq(center).total_cmp(&rb.center().distance_sq(center)))
            .then_with(|| (a.y, a.x).cmp(&(b.y, b.x)))
    });
    result
}

struct Entry {
    texture: TextureHandle,
    bytes: usize,
    used: u64,
}

/// An LRU with a byte limit and a separate entry limit for very small edge tiles.
/// Each entry owns its handle. Dropping an entry lets egui release its texture.
pub(super) struct Cache<K> {
    entries: HashMap<K, Entry>,
    bytes: usize,
    tick: u64,
}

impl<K> Default for Cache<K> {
    fn default() -> Self {
        Self { entries: HashMap::new(), bytes: 0, tick: 0 }
    }
}

impl<K: Clone + Hash + Eq> Cache<K> {
    pub(super) fn get(&mut self, key: &K) -> Option<&TextureHandle> {
        let entry = self.entries.get_mut(key)?;
        self.tick = self.tick.wrapping_add(1);
        entry.used = self.tick;
        Some(&entry.texture)
    }

    pub(super) fn insert(&mut self, key: K, texture: TextureHandle) {
        let bytes = texture.byte_size();
        if let Some(old) = self.entries.remove(&key) {
            self.bytes -= old.bytes;
        }
        if bytes == 0 || bytes > MAX_CACHE_BYTES {
            return;
        }
        while self.bytes + bytes > MAX_CACHE_BYTES || self.entries.len() >= MAX_CACHE_ENTRIES {
            let Some(oldest) = self.entries.iter().max_by_key(|(_, entry)| self.tick.wrapping_sub(entry.used)).map(|(key, _)| key.clone()) else {
                break;
            };
            if let Some(old) = self.entries.remove(&oldest) {
                self.bytes -= old.bytes;
            }
        }
        self.tick = self.tick.wrapping_add(1);
        self.entries.insert(key, Entry { texture, bytes, used: self.tick });
        self.bytes += bytes;
    }

    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, ColorImage, Context, TextureOptions, vec2};

    #[test]
    fn native_and_retina_resolution_depend_on_physical_zoom() {
        let size = [1200, 800];
        let board = Rect::from_min_size(pos2(13.25, 41.25), vec2(1200.0, 800.0));
        assert!(tiles(board, board, size, 0.9).is_empty());
        for (ppp, scale) in [(1.0, 1), (2.0, 2), (2.5, 3)] {
            let result = tiles(board, board, size, ppp);
            assert!(!result.is_empty());
            assert!(result.iter().all(|(tile, _)| tile.scale == scale));
        }
        let enlarged = board.scale_from_center(5.0);
        let visible = Rect::from_center_size(enlarged.center(), vec2(500.0, 400.0));
        assert!(tiles(enlarged, visible, size, 2.0).iter().all(|(tile, _)| tile.scale == 8));
    }

    #[test]
    fn clipped_tiles_are_bounded_and_reusable_across_pans() {
        let size = [3217, 2193];
        let board = Rect::from_min_size(pos2(-310.25, -740.25), vec2(3217.0, 2193.0));
        let visible = Rect::from_min_max(pos2(2200.0, 900.0), pos2(3000.0, 1600.0));
        let first = tiles(board, visible, size, 2.0);
        assert!(!first.is_empty());
        let all = tiles(board, board, size, 2.0);
        assert!(first.len() < all.len());
        assert!(first.iter().all(|(tile, rect)| {
            tile.width > 0
                && tile.height > 0
                && tile.x + tile.width <= size[0]
                && tile.y + tile.height <= size[1]
                && tile.width * tile.scale <= 1536
                && tile.height * tile.scale <= 1536
                && rect.intersect(visible).is_positive()
                && all.contains(&(*tile, *rect))
        }));
        let moved = tiles(board.translate(vec2(12.0, 4.0)), visible, size, 2.0);
        assert!(moved.iter().any(|(tile, _)| first.iter().any(|(old, _)| old == tile)));
        assert!(tiles(board, Rect::NOTHING, size, 2.0).is_empty());
        assert!(tiles(board, board, [0, 100], 2.0).is_empty());
    }

    #[test]
    fn neighboring_tiles_share_edges_and_align_to_retina_pixels() {
        let size = [2100, 1133];
        let board = Rect::from_min_size(pos2(-11.25, -20.75), vec2(2100.0, 1133.0));
        let result = tiles(board, board, size, 2.0);
        let by_tile: HashMap<_, _> = result.iter().map(|(t, r)| ((t.x, t.y), *r)).collect();
        for (tile, rect) in &result {
            for edge in [rect.left(), rect.right(), rect.top(), rect.bottom()] {
                assert_eq!((edge * 2.0).fract(), 0.0);
            }
            assert_eq!(rect.width() * 2.0, (tile.width * tile.scale) as f32);
            assert_eq!(rect.height() * 2.0, (tile.height * tile.scale) as f32);
            if let Some(right) = by_tile.get(&(tile.x + tile.width, tile.y)) {
                assert_eq!(rect.right(), right.left());
            }
            if let Some(bottom) = by_tile.get(&(tile.x, tile.y + tile.height)) {
                assert_eq!(rect.bottom(), bottom.top());
            }
        }
        let css_area: u64 = result.iter().map(|(t, _)| u64::from(t.width) * u64::from(t.height)).sum();
        assert_eq!(css_area, u64::from(size[0]) * u64::from(size[1]));
    }

    #[test]
    fn requests_prioritize_the_visible_center_over_full_board_center() {
        let size = [3700, 2800];
        let board = Rect::from_min_size(pos2(0.0, 0.0), vec2(3700.0, 2800.0));
        let visible = Rect::from_min_max(pos2(2150.0, 1310.0), pos2(3650.0, 2710.0));
        let result = tiles(board, visible, size, 2.0);
        assert!(result.len() > 1);
        assert!(result[0].1.contains(visible.center()));
        assert!(result.windows(2).all(|pair| pair[0].1.distance_sq_to_pos(visible.center()) <= pair[1].1.distance_sq_to_pos(visible.center())));
    }

    fn texture(ctx: &Context, size: [usize; 2]) -> TextureHandle {
        ctx.load_texture("tile", ColorImage::filled(size, Color32::WHITE), TextureOptions::LINEAR)
    }

    #[test]
    fn bytes_limit_evicts_least_recently_used_and_replacement_is_accounted_for() {
        let ctx = Context::default();
        let large = texture(&ctx, [1024, 1024]);
        let mut cache = Cache::default();
        // A shared test texture exercises the logical byte budget without
        // allocating the same large image for every entry.
        let capacity = MAX_CACHE_BYTES / large.byte_size();
        for index in 0..capacity {
            cache.insert(index, large.clone());
        }
        assert!(cache.get(&0).is_some());
        cache.insert(capacity, large.clone());
        assert!(cache.bytes() <= MAX_CACHE_BYTES);
        assert!(cache.get(&0).is_some());
        assert!(cache.get(&1).is_none());
        let before = cache.bytes();
        let small = texture(&ctx, [16, 16]);
        let id = small.id();
        let saved = large.byte_size() - small.byte_size();
        cache.insert(capacity, small);
        assert_eq!(cache.bytes(), before - saved);
        assert_eq!(cache.get(&capacity).map(TextureHandle::id), Some(id));
    }

    #[test]
    fn many_small_tiles_do_not_leave_unbounded_metadata() {
        let ctx = Context::default();
        let tiny = texture(&ctx, [1, 1]);
        let mut cache = Cache::default();
        for index in 0..MAX_CACHE_ENTRIES {
            cache.insert(index, tiny.clone());
        }
        assert!(cache.get(&0).is_some());
        for index in MAX_CACHE_ENTRIES..MAX_CACHE_ENTRIES * 2 - 1 {
            cache.insert(index, tiny.clone());
        }
        assert!(cache.len() <= MAX_CACHE_ENTRIES);
        assert!(cache.get(&0).is_some());
        assert!(cache.get(&1).is_none());
        assert!(cache.get(&(MAX_CACHE_ENTRIES * 2 - 2)).is_some());
        assert_eq!(cache.bytes(), cache.len() * tiny.byte_size());
    }
}

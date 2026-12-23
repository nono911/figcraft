//! Screen-only detail for linked boards. Source geometry stays in CSS coordinates.
//! Each pass derives the work list from the current viewport. At most one capture
//! can outlive a pan, zoom or edit; it cannot overwrite another revision's pixels.
mod plan;
use super::{Active, FigApp, Worker, verified};
use egui::{Color32, Context, Painter, Rect, TextureId, pos2};
use figcraft_doc::NodeId;
use plan::{Cache, Tile};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct Key {
    file: String,
    revision: String,
    component: Option<String>,
    tile: Tile,
}
struct Region {
    id: NodeId,
    key: Key,
    rect: Rect,
    clip: Rect,
}

#[derive(Default)]
pub(super) struct Renderer {
    worker: Option<Worker>,
    flight: Option<(Key, Instant)>,
    cache: Cache<Key>,
    retry: Option<Instant>,
    error: Option<String>,
    requested: usize,
    ready: usize,
    limited: bool,
    last_use: Option<Instant>,
    #[cfg(test)]
    pub(super) drawn: Vec<(NodeId, u32, TextureId, Rect)>,
}

pub(super) type Detail = Vec<(TextureId, Rect)>;

pub(super) fn paint(painter: &Painter, detail: &[(TextureId, Rect)]) {
    let uv = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
    for &(id, rect) in detail {
        painter.image(id, rect, uv, Color32::WHITE);
    }
}

impl Renderer {
    pub(super) fn status(&self) -> Value {
        json!({"visible":self.requested, "drawn":self.ready, "inFlight":self.flight.is_some(),
            "bytes":self.cache.bytes(),"entries":self.cache.len(),"limited":self.limited,"error":self.error})
    }

    fn poll(&mut self, ctx: &Context) -> Result<(), String> {
        let (Some((_, start)), Some(worker)) = (&self.flight, &self.worker) else { return Ok(()) };
        let frame = match worker.frames.try_recv() {
            Ok(frame) => frame?,
            Err(TryRecvError::Empty) if start.elapsed() < Duration::from_secs(25) => {
                ctx.request_repaint_after(Duration::from_millis(250));
                return Ok(());
            }
            _ => return Err("Detail renderer stopped responding.".into()),
        };
        let Some((key, _)) = self.flight.take() else { return Ok(()) };
        let t = key.tile;
        let pixels = frame
            .pixels
            .filter(|image| frame.data["ok"] == true && image.size == [(t.width * t.scale) as usize, (t.height * t.scale) as usize])
            .ok_or_else(|| frame.data["error"].as_str().unwrap_or("Unexpected tile size.").to_owned())?;
        self.cache.insert(key, ctx.load_texture("Linked board detail", pixels, egui::TextureOptions::LINEAR));
        self.error = None;
        self.retry = None;
        Ok(())
    }

    fn schedule(&mut self, ctx: &Context, root: &Path, source: &str, key: Key) -> Result<(), String> {
        if !verified(root, source) {
            return Err("React project disconnected.".into());
        }
        if self.worker.is_none() {
            self.worker = Some(Worker::start(ctx)?);
        }
        let t = key.tile;
        let message = json!({"op":"sharpTile","file":key.file,"sourceId":source,"root":root,"key":key.revision,"component":key.component,
            "scale":t.scale,"x":t.x,"y":t.y,"width":t.width,"height":t.height});
        if let Some(worker) = &self.worker {
            worker.requests.try_send(message).map_err(|e| e.to_string())?;
            self.flight = Some((key, Instant::now()));
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        Ok(())
    }

    fn fail(&mut self, ctx: &Context, error: String) {
        self.worker = None;
        self.flight = None;
        self.error = Some(error);
        self.retry = Some(Instant::now() + Duration::from_secs(3));
        ctx.request_repaint_after(Duration::from_secs(3));
    }

    fn present(&mut self, painter: &Painter, root: &Path, source: &str, regions: Vec<Region>, active: Option<NodeId>) -> Detail {
        let ctx = painter.ctx();
        if let Err(e) = self.poll(ctx) {
            self.fail(ctx, e);
        }
        self.requested = regions.len();
        self.ready = 0;
        self.limited = false;
        #[cfg(test)]
        self.drawn.clear();
        let mut foreground = Vec::new();
        let mut first = None;
        let mut bytes = 0;
        // Do not thrash the cache on giant displays. Keep the center and
        // selected frame first; the base render still covers the perimeter.
        for (i, region) in regions.into_iter().enumerate() {
            let tile = region.key.tile;
            bytes += (tile.width * tile.height * tile.scale * tile.scale) as usize * 4;
            if bytes > plan::MAX_CACHE_BYTES || i >= plan::MAX_CACHE_ENTRIES {
                self.limited = true;
                break;
            }
            if let Some(tex) = self.cache.get(&region.key) {
                self.ready += 1;
                #[cfg(test)]
                self.drawn.push((region.id, tile.scale, tex.id(), region.rect));
                if active == Some(region.id) {
                    foreground.push((tex.id(), region.rect));
                } else {
                    painter.with_clip_rect(region.clip).image(tex.id(), region.rect, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
                }
            } else if first.is_none() {
                first = Some(region.key);
            }
        }
        if let Some(key) = first {
            self.last_use = Some(Instant::now());
            if self.flight.is_none()
                && self.retry.is_none_or(|when| Instant::now() >= when)
                && let Err(e) = self.schedule(ctx, root, source, key)
            {
                self.fail(ctx, e);
            }
        } else if self.flight.is_none()
            && self.worker.is_some()
            && let Some(used) = self.last_use
        {
            let wait = Duration::from_secs(15).saturating_sub(used.elapsed());
            if wait.is_zero() {
                self.worker = None;
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        foreground
    }
}

/// Edit shared isolates the original definition inside the same board viewport.
/// Use the same worker and budget, but keep its pixels separate from instances.
pub(super) type Focus<'a> = (&'a mut super::overview::Overview, NodeId);
pub(super) fn focused((overview, id): Focus<'_>, painter: &Painter, board: Rect, data: &Value) {
    let (Some(component), Some(file), Some(revision)) = (data["componentEditing"].as_str(), data["file"].as_str(), data["revision"].as_str()) else {
        return;
    };
    let size = super::dimensions(data, [0, 0]);
    let clip = painter.clip_rect();
    let regions = plan::tiles(board, clip, size, painter.ctx().pixels_per_point())
        .into_iter()
        .map(|(tile, rect)| Region {
            id,
            clip,
            rect,
            key: Key { file: file.to_owned(), revision: revision.to_owned(), tile, component: Some(component.to_owned()) },
        })
        .collect();
    let (renderer, folder, source) = overview.detail_parts();
    let layers = renderer.present(painter, folder, source, regions, Some(id));
    paint(painter, &layers);
}

// Return the current board's tiles separately so selection, carets and drag
// feedback always paint above them. Other boards paint over the overview only.
pub(crate) fn draw(app: &mut FigApp, painter: &Painter, active: Option<(NodeId, Option<&str>)>) -> Detail {
    let Ok(ds) = app.session.ds() else { return vec![] };
    let Some(overview) = app.ui.code_preview.overviews.get(&ds.uid) else { return vec![] };
    if ds.preview.is_some() || ds.view.pixel_preview_scale().is_some() {
        return vec![];
    }
    let Some(page) = ds.doc.node(ds.page) else { return vec![] };
    let clip = painter.clip_rect().intersect(app.canvas.rect);
    let ppp = painter.ctx().pixels_per_point();
    let mut candidates = Vec::new();
    let mut above = Vec::new();
    for &id in page.children.iter().rev() {
        let Some(node) = ds.doc.node(id).filter(|n| n.visible) else { continue };
        let Some(b) = ds.doc.world_bounds(id) else { continue };
        let board = Rect::from_min_max(app.to_screen(b.x0, b.y0), app.to_screen(b.x1, b.y1));
        let shown = board.intersect(clip);
        if !shown.is_positive() {
            continue;
        }
        let covered = above.iter().any(|r: &Rect| r.intersect(shown).is_positive());
        above.push(shown);
        let is_active = active.is_some_and(|(a, _)| a == id);
        let [a, b, c, d, _, _] = node.transform.as_coeffs();
        if !is_active
            && (covered
                || !node.children.is_empty()
                || node.opacity < 1.
                || a <= 0.
                || d <= 0.
                || b.abs() > 1e-6
                || c.abs() > 1e-6
                || node.corners != Default::default()
                || !node.effects.is_empty()
                || !node.strokes.is_empty())
        {
            continue;
        }
        let Some(binding) = node.plugin_data.get("figcraft.codePreview") else { continue };
        let link = Active::new(binding);
        let Some(saved) = overview.detail_key(&link.source, &link.file) else { continue };
        let revision = if is_active {
            let Some((_, Some(rev))) = active else { continue };
            rev
        } else {
            saved
        };
        let size = link.full_size;
        let tiles = plan::tiles(board, clip, size, ppp);
        if tiles.is_empty() {
            continue;
        }
        candidates.push((!is_active, shown.center().distance_sq(clip.center()), id, shown, link.file, revision.to_owned(), tiles));
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut regions = Vec::new();
    for (_, _, id, clip, file, revision, tiles) in candidates {
        for (tile, rect) in tiles {
            regions.push(Region { id, clip, rect, key: Key { file: file.clone(), revision: revision.clone(), component: None, tile } });
        }
    }
    let Some(overview) = app.ui.code_preview.overviews.get_mut(&ds.uid) else { return vec![] };
    let (renderer, folder, source) = overview.detail_parts();
    let prior = renderer.error.is_some();
    let detail = renderer.present(painter, folder, source, regions, active.map(|a| a.0));
    if !prior && renderer.error.is_some() {
        app.toast(super::tr("High-resolution preview unavailable. Retrying."));
    }
    detail
}

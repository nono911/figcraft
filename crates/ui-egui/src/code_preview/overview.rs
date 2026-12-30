//! Project-linked React covers are a view, not document edits. Cache one
//! derived render snapshot for the active page, never in history or exports.
use super::{Active, FigApp, PathBuf, Worker, verified};
use base64::{Engine, engine::general_purpose::STANDARD};
use egui::Context;
use figcraft_color::{ImageScaleMode, Paint, PaintKind};
use figcraft_doc::{Document, ImageData, NodeId};
use figcraft_engine::DocState;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant, UNIX_EPOCH},
};

const INTERVAL: Duration = Duration::from_millis(650);
const BATCH: usize = 8;
const LIMIT: usize = 96 * 1024 * 1024;

struct Cover {
    key: String,
    hash: String,
    image: ImageData,
    bytes: usize,
    used: Instant,
}

struct Page {
    base: Arc<Document>,
    id: NodeId,
    targets: Vec<(NodeId, String, figcraft_geom::Rect)>,
    shown: Option<Arc<Document>>,
}

impl Page {
    fn has_image(&self, file: &str) -> bool {
        self.targets.iter().any(|(id, name, _)| {
            name == file
                && self
                    .base
                    .node(*id)
                    .and_then(|node| node.fills.first())
                    .is_some_and(|paint| matches!(&paint.kind, PaintKind::Image(image) if self.base.images.contains_key(&image.image)))
        })
    }
}

pub(super) struct Overview {
    pub(super) detail: super::sharp::Renderer,
    source: String,
    folder: PathBuf,
    saved: u64,
    page: Option<Page>,
    baseline: HashMap<String, String>,
    covers: HashMap<String, Cover>,
    worker: Option<Worker>,
    sent: Option<Instant>,
    sent_names: Vec<String>,
    visible: Vec<String>,
    pending: Vec<String>,
    view: Option<[f64; 4]>,
    due: Instant,
    error: Option<String>,
}

impl Overview {
    pub(super) fn new(source: String, folder: PathBuf) -> Self {
        let saved = folder
            .join("Project.figcraft")
            .symlink_metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |t| t.as_nanos() as u64);
        Self {
            detail: Default::default(),
            source,
            folder,
            saved,
            page: None,
            baseline: HashMap::new(),
            covers: HashMap::new(),
            worker: None,
            sent: None,
            sent_names: Vec::new(),
            visible: Vec::new(),
            pending: Vec::new(),
            view: None,
            due: Instant::now(),
            error: None,
        }
    }

    fn bind(&mut self, ds: &DocState) {
        if self.page.as_ref().is_some_and(|p| p.id == ds.page && Arc::ptr_eq(&p.base, &ds.doc)) {
            return;
        }
        let targets = ds
            .doc
            .top_frames(ds.page)
            .into_iter()
            .filter_map(|id| {
                let node = ds.doc.node(id)?;
                if !node.visible {
                    return None;
                }
                let binding = node.plugin_data.get("figcraft.codePreview")?;
                let board = Active::new(binding);
                (board.source == self.source).then_some((id, board.file, ds.doc.world_bounds(id)?))
            })
            .collect();
        if self.page.as_ref().is_none_or(|page| page.id != ds.page) {
            self.pending.clear();
            self.visible.clear();
        }
        self.page = Some(Page { base: ds.doc.clone(), id: ds.page, targets, shown: None });
        self.view = None;
        self.rebuild();
    }

    /// Only refresh boards that intersect the actual canvas. Newly visible boards
    /// enter the queue immediately, in order of proximity to the viewport centre.
    fn prioritize(&mut self, ds: &DocState) {
        let (left, top) = ds.view.origin();
        let right = left + ds.view.vw / ds.view.zoom.max(1e-9);
        let bottom = top + ds.view.vh / ds.view.zoom.max(1e-9);
        let view = [left, top, right, bottom];
        if self.view == Some(view) {
            return;
        }
        self.view = Some(view);
        let Some(page) = &self.page else { return };
        let mut visible: Vec<_> = page
            .targets
            .iter()
            .filter_map(|(_, name, bounds)| {
                if bounds.x1 < left || bounds.x0 > right || bounds.y1 < top || bounds.y0 > bottom {
                    return None;
                }
                let distance = (bounds.center().x - ds.view.cx).hypot(bounds.center().y - ds.view.cy);
                Some((distance, name))
            })
            .collect();
        visible.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut unique = HashSet::new();
        let visible: Vec<_> = visible.into_iter().filter(|&(_, name)| unique.insert(name)).map(|(_, name)| name.clone()).collect();
        let previous: HashSet<_> = self.visible.iter().collect();
        let mut newly_visible: Vec<_> = visible.iter().filter(|name| !previous.contains(name)).cloned().collect();
        if !newly_visible.is_empty() {
            self.due = Instant::now();
        }
        let now = Instant::now();
        for name in &visible {
            if let Some(cover) = self.covers.get_mut(name) {
                cover.used = now;
            }
        }
        let pending: HashSet<_> = self.pending.iter().collect();
        newly_visible.extend(visible.iter().filter(|name| previous.contains(name) && pending.contains(name)).cloned());
        self.pending = newly_visible;
        self.visible = visible;
    }

    fn trim_cache(&mut self) -> bool {
        let mut bytes: usize = self.covers.values().map(|cover| cover.bytes).sum();
        if bytes <= LIMIT {
            return false;
        }
        let visible: HashSet<_> = self.visible.iter().collect();
        let mut oldest: Vec<_> = self.covers.iter().map(|(name, cover)| (visible.contains(name), cover.used, name.clone())).collect();
        oldest.sort_unstable();
        for (_, _, name) in oldest {
            if bytes <= LIMIT {
                break;
            }
            if let Some(cover) = self.covers.remove(&name) {
                bytes -= cover.bytes;
            }
        }
        true
    }

    fn rebuild(&mut self) {
        let Some(page) = self.page.as_mut() else { return };
        let mut doc = page.base.clone();
        for (id, name, _) in &page.targets {
            let Some(cover) = self.covers.get(name) else { continue };
            if doc.images.contains_key(&cover.hash)
                && doc
                    .node(*id)
                    .and_then(|node| node.fills.first())
                    .is_some_and(|fill| matches!(&fill.kind, PaintKind::Image(image) if image.image == cover.hash && image.rendition.is_none()))
            {
                continue;
            }
            let d = Arc::make_mut(&mut doc);
            d.images.insert(cover.hash.clone(), cover.image.clone());
            let Ok(node) = d.get_mut(*id) else { continue };
            if let Some(fill) = node.fills.first_mut() {
                match &mut fill.kind {
                    PaintKind::Image(img) => {
                        img.image.clone_from(&cover.hash);
                        img.rendition = None;
                    }
                    kind => *kind = Paint::image(cover.hash.clone(), ImageScaleMode::Fill).kind,
                }
            } else {
                node.fills.push(Paint::image(cover.hash.clone(), ImageScaleMode::Fill));
            }
        }
        page.shown = (!Arc::ptr_eq(&doc, &page.base)).then_some(doc);
    }

    fn accept(&mut self, data: Value) -> Result<(), String> {
        if data["ok"] != true {
            return Err(data["error"].as_str().unwrap_or("Cover refresh failed.").to_owned());
        }
        if let Some(initial) = data["baseline"].as_object() {
            for (name, key) in initial {
                if let Some(key) = key.as_str() {
                    self.baseline.insert(name.clone(), key.into());
                }
            }
        }
        if let (Some(file), Some(key), Some(jpeg)) = (data["file"].as_str(), data["key"].as_str(), data["cover"].as_str()) {
            let bytes = STANDARD.decode(jpeg).map_err(|e| e.to_string())?;
            let (bytes, w, h) = figcraft_format::prepare_image(bytes).map_err(|e| e.to_string())?;
            let cover = Cover {
                key: key.into(),
                hash: figcraft_format::image_hash(&bytes),
                bytes: bytes.len(),
                used: Instant::now(),
                image: ImageData::new(Arc::new(bytes), w, h),
            };
            let changed = self.covers.get(file).is_none_or(|previous| previous.hash != cover.hash);
            self.covers.insert(file.into(), cover);
            if self.trim_cache() || changed {
                self.rebuild();
            }
        }
        // A completed scan retires that batch. When the worker returns a changed
        // cover, retire just that board and check the remaining batch on a later tick.
        let more = data["more"] == true;
        self.pending.retain(|name| {
            if !self.sent_names.contains(name) {
                return true;
            }
            more && data["file"].as_str() != Some(name) && data["baseline"].get(name).is_none()
        });
        self.sent_names.clear();
        self.due = Instant::now()
            + if self.pending.is_empty() {
                INTERVAL
            } else if more && data["file"].is_null() {
                Duration::from_millis(200)
            } else {
                Duration::from_millis(25)
            };
        Ok(())
    }

    // Null lets the worker use the save time as a baseline. Only trust it for
    // frames with an actual embedded cover. An empty key forces a cache miss
    // for newly imported or reopened frames and after eviction.
    fn cover_revision(&self, name: &str) -> Option<&str> {
        if let Some(cover) = self.covers.get(name) {
            Some(&cover.key)
        } else if self.page.as_ref().is_some_and(|page| page.has_image(name)) {
            self.baseline.get(name).map(String::as_str)
        } else {
            Some("")
        }
    }

    fn tick(&mut self, ds: &DocState, ctx: &Context) -> Result<(), String> {
        self.bind(ds);
        self.prioritize(ds);
        if let (Some(start), Some(worker)) = (self.sent, &self.worker) {
            let frame = match worker.frames.try_recv() {
                Ok(result) => result?,
                Err(std::sync::mpsc::TryRecvError::Empty) if start.elapsed() < Duration::from_secs(30) => {
                    ctx.request_repaint_after(Duration::from_millis(200));
                    return Ok(());
                }
                _ => return Err("Cover renderer stopped responding.".to_owned()),
            };
            self.sent = None;
            if !verified(&self.folder, &self.source) {
                return Err("React project disconnected.".into());
            }
            self.accept(frame.data)?;
            self.error = None;
        }
        if self.visible.is_empty() {
            return Ok(());
        }
        let wait = self.due.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            if !verified(&self.folder, &self.source) {
                return Err("React project disconnected.".into());
            }
            if self.pending.is_empty() {
                self.pending.clone_from(&self.visible);
            }
            self.sent_names = self.pending.iter().take(BATCH).cloned().collect();
            if self.worker.is_none() {
                self.worker = Some(Worker::start(ctx)?);
            }
            let known: HashMap<_, _> = self.sent_names.iter().map(|name| (name, self.cover_revision(name))).collect();
            let req = json!({"op":"coverSync","root":self.folder,"sourceId":self.source,"saved":self.saved,"known":known});
            if let Some(worker) = &self.worker {
                worker.requests.try_send(req).map_err(|e| e.to_string())?;
                self.sent = Some(Instant::now());
            }
        }
        ctx.request_repaint_after(if wait.is_zero() { Duration::from_millis(200) } else { wait });
        Ok(())
    }

    pub(super) fn detail_key(&self, source: &str, name: &str) -> Option<&str> {
        if source != self.source {
            return None;
        }
        self.covers.get(name).map(|c| c.key.as_str()).or_else(|| self.baseline.get(name).map(String::as_str))
    }

    pub(super) fn detail_parts(&mut self) -> (&mut super::sharp::Renderer, &std::path::Path, &str) {
        (&mut self.detail, &self.folder, &self.source)
    }
    pub(super) fn status(&self) -> Value {
        json!({"detail":self.detail.status(),"baseline":self.baseline.len(),"covers":self.covers.iter().map(|(n,c)|(n,&c.hash)).collect::<HashMap<_,_>>(),"visible":self.visible.len(),"pending":self.pending.len(),"inFlight":self.sent_names.len(),"error":self.error})
    }
}

pub(crate) fn advance(app: &mut FigApp, ctx: &Context) {
    super::resume_design(app);
    let state = &mut app.ui.code_preview;
    if state.overviews.is_empty() {
        return;
    }
    let ds = app.session.ds().ok().filter(|ds| ds.preview.is_none() && !app.ui.home && app.ui.present.is_none());
    state.overviews.retain(|uid, watch| {
        if ds.is_none_or(|d| d.uid != *uid) {
            watch.worker = None;
            watch.sent = None;
            watch.detail = Default::default();
            watch.page = None;
            watch.view = None;
            watch.visible.clear();
            watch.pending.clear();
            watch.sent_names.clear();
        }
        app.session.docs.iter().any(|d| d.uid == *uid && state.sources.get(d, &watch.source) == Some(&watch.folder))
    });
    let Some(ds) = ds else { return };
    let Some(watch) = state.overviews.get_mut(&ds.uid) else { return };
    if let Err(err) = watch.tick(ds, ctx) {
        watch.sent = None;
        watch.sent_names.clear();
        watch.worker = None;
        watch.due = Instant::now() + Duration::from_secs(3);
        ctx.request_repaint_after(Duration::from_secs(3));
        if watch.error.as_ref() != Some(&err) {
            watch.error = Some(err.clone());
            app.toast(format!("{} · {err}", super::tr("Could not update the cover. The linked source is unchanged by this action.")));
        }
    }
}

pub(crate) fn canvas(app: &FigApp, ds: &DocState) -> Option<Arc<Document>> {
    let page = app.ui.code_preview.overviews.get(&ds.uid)?.page.as_ref()?;
    if ds.preview.is_some() || page.id != ds.page || !Arc::ptr_eq(&page.base, &ds.doc) {
        return None;
    }
    page.shown.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_frame_without_image_bytes_still_requests_its_first_cover() {
        let mut doc = Document::without_pages("Imported");
        let page = doc.add_page("Imported boards");
        let frame = doc.create(page, figcraft_doc::NodeKind::Frame, "Card", 0., 0., 100., 80.).unwrap();
        let node = doc.get_mut(frame).unwrap();
        node.plugin_data.insert("figcraft.codePreview".into(), json!({"file":"card.html","sourceId":"local"}).to_string());
        let mut watch = Overview::new("local".into(), PathBuf::new());
        watch.bind(&DocState::new(doc.clone(), None));
        assert_eq!(watch.page.as_ref().unwrap().targets.len(), 1);
        assert_eq!(watch.cover_revision("card.html"), Some(""));
        doc.get_mut(frame).unwrap().fills = vec![Paint::image("cover", ImageScaleMode::Fill)];
        watch.bind(&DocState::new(doc.clone(), None));
        assert_eq!(watch.cover_revision("card.html"), Some(""));
        doc.images.insert("cover".into(), ImageData::new(Arc::new(vec![1]), 1, 1));
        watch.bind(&DocState::new(doc, None));
        assert_eq!(watch.cover_revision("card.html"), None);
    }

    #[test]
    fn completed_old_view_batch_preserves_newly_visible_work() {
        let mut watch = Overview::new(String::new(), PathBuf::new());
        watch.pending = vec!["new".into(), "overlap".into()];
        watch.sent_names = vec!["old".into(), "overlap".into()];
        watch.accept(json!({"ok": true, "more": false})).unwrap();
        assert_eq!(watch.pending, ["new"]);
        assert!(watch.sent_names.is_empty());
    }

    #[test]
    fn baseline_response_keeps_unfinished_boards_queued() {
        let mut watch = Overview::new(String::new(), PathBuf::new());
        watch.pending = vec!["changed".into(), "baseline".into()];
        watch.sent_names = watch.pending.clone();
        watch.accept(json!({"ok": true, "more": true, "baseline": {"baseline": "key"}})).unwrap();
        assert_eq!(watch.pending, ["changed"]);
        assert_eq!(watch.baseline.get("baseline").map(String::as_str), Some("key"));
    }
}

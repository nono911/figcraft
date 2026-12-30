//! Only an explicit action in Present may run other boards to create covers.
//! Work on fresh contexts, one at a time. Never capture current form values.
use super::{Active, FigApp, PathBuf, Worker, verified};
use egui::Context;
use figcraft_doc::NodeId;
use figcraft_engine::cmd::image::top_image_fill;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

struct Target {
    id: NodeId,
    binding: String,
    file: String,
    dimensions: [u32; 2],
}

pub(super) struct Job {
    uid: u64,
    folder: PathBuf,
    source: String,
    queue: Vec<Target>,
    worker: Worker,
    started: Instant,
    pub done: usize,
    pub errors: usize,
    pub total: usize,
}

impl Job {
    pub fn begin(app: &FigApp, ctx: &Context) -> Result<Self, String> {
        let state = &app.ui.code_preview;
        let active = state.active.as_ref().ok_or("Open a code preview first.")?;
        let source = active.source.clone();
        let ds = app.session.ds().map_err(|e| e.to_string())?;
        let folder = state.sources.get(ds, &source).filter(|_| active.owner == Some(ds.uid)).ok_or("Reconnect the source folder.")?.clone();
        let mut queue = Vec::new();
        for page in ds.doc.pages.iter().rev() {
            for id in ds.doc.top_frames(*page).into_iter().rev() {
                let Some(node) = ds.doc.node(id) else { continue };
                let Some(binding) = node.plugin_data.get("figcraft.codePreview") else { continue };
                let p = Active::new(binding);
                if p.source == source && top_image_fill(node).is_none() {
                    queue.push(Target { id, binding: binding.clone(), file: p.file, dimensions: p.full_size });
                }
            }
        }
        if queue.is_empty() {
            return Err("All code frames already have covers.".into());
        }
        let mut job =
            Self { uid: ds.uid, folder, source, total: queue.len(), queue, worker: Worker::start(ctx)?, started: Instant::now(), done: 0, errors: 0 };
        job.next()?;
        Ok(job)
    }

    fn next(&mut self) -> Result<(), String> {
        let Some(item) = self.queue.last() else { return Ok(()) };
        if !verified(&self.folder, &self.source) {
            return Err("Source folder changed.".into());
        }
        self.started = Instant::now();
        let [width, height] = item.dimensions;
        self.worker
            .requests
            .try_send(json!({"op":"open","file":item.file,"root":self.folder,
            "width":width,"height":height,"full":true,"cover":true}))
            .map_err(|e| e.to_string())
    }

    pub fn status(&self) -> Value {
        json!({"done":self.done,"errors":self.errors,"total":self.total,"running":!self.queue.is_empty()})
    }

    pub fn tick(&mut self, app: &mut FigApp, ctx: &Context) -> Result<(), String> {
        let ds = app.session.ds().map_err(|e| e.to_string())?;
        if ds.uid != self.uid || app.preview_root(&self.source) != Some(&self.folder) {
            return Err("Preview document changed.".into());
        }
        let reply = match self.worker.frames.try_recv() {
            Ok(value) => value?.data,
            Err(std::sync::mpsc::TryRecvError::Empty) if self.started.elapsed() < Duration::from_secs(30) => {
                ctx.request_repaint_after(Duration::from_millis(120));
                return Ok(());
            }
            Err(_) => return Err("Cover renderer stopped responding.".into()),
        };
        let Some(item) = self.queue.pop() else { return Ok(()) };
        let matching = ds
            .doc
            .node(item.id)
            .is_some_and(|node| node.plugin_data.get("figcraft.codePreview") == Some(&item.binding) && top_image_fill(node).is_none());
        if matching && reply["ok"] == true && reply["file"] == item.file && reply["cover"].is_string() {
            let params = json!({"ids":[item.id.0],"index":0,"data":reply["cover"]});
            if app.run("image.replace", params).is_some() {
                self.done += 1;
            } else {
                self.errors += 1;
            }
        } else {
            self.errors += 1;
        }
        self.next()
    }
}

pub(super) fn advance(app: &mut FigApp, ctx: &Context) {
    let Some(mut job) = app.ui.code_preview.covers.take() else { return };
    let result = job.tick(app, ctx);
    let mut status = job.status();
    if let Err(why) = result {
        status["running"] = false.into();
        status["error"] = why.clone().into();
        app.show_error(why);
    } else if job.queue.is_empty() {
        app.toast(format!("{} {}  ·  {} {}", super::tr("Covers added"), job.done, super::tr("Skipped"), job.errors));
    } else {
        app.ui.code_preview.covers = Some(job);
    }
    app.ui.code_preview.cover_status = status;
}

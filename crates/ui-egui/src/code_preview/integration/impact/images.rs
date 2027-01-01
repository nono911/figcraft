//! Load read-only image pairs off the UI thread. Never run production code.
use super::{
    BTreeMap, Board, Context, Duration, Instant, NodeId, Path, Receiver, Rect, TextureHandle, TryRecvError, Value, json, mpsc, panel, pos2, run, tr,
    vec2, workspace,
};
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Default)]
pub(super) struct Images {
    pub(super) frames: BTreeMap<String, Pair>,
    job: Option<Receiver<Result<Batch, String>>>,
    pub(super) error: String,
    pub(super) draft_value: String,
    stamp: Option<(std::time::SystemTime, u64)>,
    checked: Option<Instant>,
}

pub(super) struct Pair {
    pub(super) changes: Vec<super::changes::Change>,
    pub(super) design: TextureHandle,
    pub(super) production: TextureHandle,
    pub(super) draft_boxes: Vec<Rect>,
    pub(super) live_boxes: Vec<Rect>,
}
type Batch = (BTreeMap<String, Pair>, String);

pub(super) fn rects(v: &Value) -> Result<Vec<Rect>, String> {
    let invalid = || tr("Invalid preview highlight.").to_owned();
    v.as_array()
        .ok_or_else(invalid)?
        .iter()
        .take(512)
        .map(|r| {
            let [x, y, w, h] = serde_json::from_value::<[f32; 4]>(r.clone()).map_err(|_| invalid())?;
            let rect = Rect::from_min_size(pos2(x, y), vec2(w, h));
            if !rect.is_finite() || !rect.is_positive() || x < 0. || y < 0. || rect.right() > 1.001 || rect.bottom() > 1.001 {
                return Err(invalid());
            }
            Ok(rect)
        })
        .collect()
}

fn load(ctx: &Context, root: &Path, row: &Value, files: &[String], hashes: &Value, side: u32) -> Result<Batch, String> {
    let reply = run(json!({"root":root,"op":"draft_preview","id":row["id"],"expected":row,"ready":row["ready"],"boards":files}))?;
    let source = workspace::read(root, "src/components/shared.tsx", 16 << 20)?;
    if reply["draftHash"] != figcraft_format::image_hash(&source) {
        return Err(tr("Design changed. Reopen the preview.").into());
    }
    let mut batch = BTreeMap::new();
    for file in files {
        let board = &reply["boards"][file];
        let data = STANDARD.decode(board["png"].as_str().ok_or(tr("Design preview unavailable."))?).map_err(|e| e.to_string())?;
        let hash = hashes[file]
            .as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(tr("Production preview unavailable."))?;
        let png = workspace::read(root, &format!(".figcraft-production/{hash}.png"), 16 << 20)?;
        if figcraft_format::image_hash(&png) != hash {
            return Err(tr("Production preview changed. Reopen the preview.").into());
        }
        let design = panel::preview_image(&data, side)?;
        let production = panel::preview_image(&png, side)?;
        let draft_boxes = rects(&board["rects"])?;
        let live_boxes = rects(&board["productionRects"])?;
        let changes = super::changes::detect(board, &design, &production, &draft_boxes, &live_boxes)?;
        let texture = |image: egui::ColorImage| ctx.load_texture("review", image, egui::TextureOptions::LINEAR);
        batch.insert(file.clone(), Pair { changes, design: texture(design), production: texture(production), draft_boxes, live_boxes });
    }
    Ok((batch, reply["draftValue"].as_str().ok_or(tr("Design preview unavailable."))?.to_owned()))
}

impl Images {
    pub(super) fn tick(&mut self, ctx: &Context, root: &Path, row: &Value, hashes: &Value, boards: &[Board], page: NodeId) {
        if !self.error.is_empty() {
            return;
        }
        if self.checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            self.checked = Some(Instant::now());
            let current = std::fs::symlink_metadata(root.join("src/components/shared.tsx")).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
            if self.stamp.is_some() && self.stamp != current {
                self.frames.clear();
                self.error = tr("Design changed. Reopen the preview.").into();
                return;
            }
            self.stamp = current;
        }
        if let Some(rx) = &self.job {
            match rx.try_recv() {
                Ok(Ok((data, value))) => {
                    self.frames.extend(data);
                    self.draft_value = value;
                }
                Ok(Err(e)) => self.error = e,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.error = tr("Preview stopped. Try again.").into(),
            }
            self.job = None;
            if !self.error.is_empty() {
                return;
            }
        }
        let mut files = vec![];
        for b in boards.iter().filter(|b| b.page == page).chain(boards) {
            if !self.frames.contains_key(&b.file) && !files.contains(&b.file) {
                files.push(b.file.clone());
            }
            if files.len() == 6 {
                break;
            }
        }
        if files.is_empty() {
            return;
        }
        let side = (32_000_000.0 / boards.len() as f64).sqrt().clamp(128., 2048.) as u32;
        let (tx, rx) = mpsc::channel();
        let (ctx, root, row, hashes) = (ctx.clone(), root.to_owned(), row.clone(), hashes.clone());
        std::thread::spawn(move || {
            let result = load(&ctx, &root, &row, &files, &hashes, side);
            if tx.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
        self.job = Some(rx);
    }
}

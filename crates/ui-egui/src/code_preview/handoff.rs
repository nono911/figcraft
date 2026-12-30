//! One handoff action for native and linked frames. The native comparison
//! baseline lives in the document. For linked designs, freeze the editable
//! board inputs too, before publishing the reference on the frame.
use super::{Active, FigApp, Path, Value, json, studio, tr, verified, workspace};
use figcraft_doc::NodeId;
use figcraft_engine::file_access as files;

const KEY: &str = "figcraft.readySource";

fn freeze(root: &Path, board: &Active) -> Result<String, String> {
    let file = &board.file;
    if !verified(root, &board.source) || file.contains(['/', '\\']) || file.starts_with('.') || !file.ends_with(".html") {
        return Err(tr("Reconnect the linked design before sharing it.").into());
    }
    let mut names = vec![file.clone()];
    if studio::react_project(root) {
        let stem = file.strip_suffix(".dc.html").ok_or("Missing page source")?;
        let page = format!("src/pages/{stem}");
        let ext = if root.join(format!("{page}.jsx")).exists() { "jsx" } else { "tsx" };
        names.extend([format!("{page}.{ext}"), "src/components/index.tsx".into(), "src/styles/tokens.css".into()]);
        if workspace::manifest(root, ".figcraft-react.json")?["unified"] == true {
            names.push("src/components/shared.tsx".into());
        }
    }
    let mut items = Vec::new();
    let mut hashes = std::collections::BTreeMap::new();
    for name in names {
        let data = workspace::read(root, &name, 16 << 20)?;
        hashes.insert(name.clone(), figcraft_format::image_hash(&data));
        items.push((name, data));
    }
    let index = serde_json::to_vec(&json!({"board":file,"files":hashes})).map_err(|e| e.to_string())?;
    let key = figcraft_format::image_hash(&index);
    let parent = root.join(".figcraft-ready");
    if parent.is_symlink() {
        return Err(tr("Invalid handoff folder.").into());
    }
    files::create_dir_all(&parent).map_err(|e| e.to_string())?;
    let target = parent.join(&key);
    if target.is_symlink() {
        return Err(tr("Invalid handoff folder.").into());
    }
    if target.is_dir() {
        if workspace::read(&target, "handoff.json", 1 << 20)? != index {
            return Err(tr("The approved source has been changed on disk.").into());
        }
        for (name, data) in items {
            if workspace::read(&target, &name, 16 << 20)? != data {
                return Err(tr("The approved source has been changed on disk.").into());
            }
        }
    } else {
        let tmp = parent.join(format!(".saving-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        workspace::create(&tmp)?;
        let result = (|| {
            for (name, data) in items {
                workspace::put(&tmp, &name, &data)?;
            }
            workspace::put(&tmp, "handoff.json", &index)?;
            files::rename(&tmp, &target).map_err(|e| e.to_string())
        })();
        if result.is_err() {
            let _ = files::remove_dir_all(&tmp);
        }
        result?;
    }
    Ok(key)
}

pub(super) fn apply(app: &mut FigApp, id: NodeId, ready: bool) -> Result<Value, String> {
    if let Some(why) = app.session.active_read_only() {
        return Err(tr(why).to_owned());
    }
    if app.ui.view_only.is_some() || app.session.ds().is_ok_and(|d| d.preview.is_some()) {
        return Err(tr("Open the editable design first.").into());
    }
    let doc = app.session.doc().map_err(|e| e.to_string())?;
    let frame = doc.node(id).ok_or("Missing frame")?;
    if !figcraft_engine::devinspect::has_status(doc, id) {
        return Err(tr("Select a top-level frame.").into());
    }
    let mut props = json!({"devStatus":if ready {"readyForDev"} else {"none"}});
    if ready && let Some(binding) = frame.plugin_data.get("figcraft.codePreview") {
        if app.ui.code_preview.editor.is_some() {
            return Err(tr("Finish editing the layer before sharing this frame.").into());
        }
        let board = Active::new(binding);
        let root = app.preview_root(&board.source).ok_or_else(|| tr("Reconnect this design before sharing it.").to_string())?;
        workspace::writable(app, root)?;
        props["pluginData"][KEY] = json!(freeze(root, &board)?);
    }
    app.try_run_user("node.set", json!({"id":id,"props":props})).map_err(|e| e.to_string())
}

pub(crate) fn set_handoff(app: &mut FigApp, id: NodeId, ready: bool) {
    match apply(app, id, ready) {
        Ok(_) => app.toast(tr(if ready { "Ready for Dev" } else { "Design" })),
        Err(e) => app.show_error(e),
    }
}

fn verified_handoff(dir: &Path, key: &str) -> bool {
    let Ok(bytes) = workspace::read(dir, "handoff.json", 1 << 20) else { return false };
    if figcraft_format::image_hash(&bytes) != key {
        return false;
    }
    let Ok(index) = serde_json::from_slice::<Value>(&bytes) else { return false };
    index["files"].as_object().is_some_and(|files| {
        !files.is_empty()
            && files.len() <= 5
            && files.iter().all(|(name, hash)| {
                workspace::read(dir, name, 16 << 20).is_ok_and(|b| hash.as_str() == Some(figcraft_format::image_hash(&b).as_str()))
            })
    })
}

pub(crate) fn handoff_files(app: &mut FigApp, ui: &mut egui::Ui, id: NodeId) {
    let Some(frame) = app.session.doc().ok().and_then(|d| d.node(id)) else { return };
    let Some(key) = frame.plugin_data.get(KEY).filter(|k| k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit())) else { return };
    let Some(binding) = frame.plugin_data.get("figcraft.codePreview") else { return };
    let board = Active::new(binding);
    let Some(root) = app.preview_root(&board.source) else {
        ui.small(tr("Reconnect the design to find the approved files."));
        return;
    };
    if ui.button(tr("Copy approved folder path")).clicked() {
        let parent = root.join(".figcraft-ready");
        let dir = parent.join(key);
        if parent.is_symlink() || dir.is_symlink() || !verified_handoff(&dir, key) {
            app.show_error(tr("Approved files are missing or changed.").to_owned());
        } else {
            app.clipboard_set_text(&dir.display().to_string());
            app.toast(tr("Approved folder path copied."));
        }
    }
}

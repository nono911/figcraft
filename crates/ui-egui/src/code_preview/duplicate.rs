//! A duplicated frame initially costs no extra files. Materialize its own
//! page before either sibling is edited. Shared components remain shared.
use super::{Active, FigApp, Path, Value, json, studio, tr, verified, workspace};
use figcraft_doc::NodeId;
use figcraft_engine::file_access as files;

const COPY: &str = "figcraft.designCopy";
const LINK: &str = "figcraft.codePreview";
const EXTRA: &str = ".figcraft-design-boards.json";

fn fork(root: &Path, file: &str, id: NodeId) -> Result<String, String> {
    if file.contains(['/', '\\']) || file.starts_with('.') || !file.ends_with(".html") {
        return Err(tr("Cannot duplicate this linked frame.").into());
    }
    let boards = workspace::manifest(root, workspace::BOARDS)?;
    let mut extra = if root.join(EXTRA).try_exists().map_err(|e| e.to_string())? { workspace::manifest(root, EXTRA)? } else { json!({}) };
    let dims = boards.get(file).or_else(|| extra.get(file)).filter(|v| v.is_array()).cloned().ok_or("Unknown design frame")?;
    if workspace::manifest(root, workspace::FILES)?.as_array().ok_or("Invalid project")?.len() + extra.as_object().ok_or("Invalid copies")?.len()
        >= 4096
    {
        return Err(tr("This design has reached the linked file limit.").into());
    }
    let stamp = chrono::Utc::now().timestamp_micros();
    let name = format!("DesignCopy{}_{stamp}", id.0);
    let html = format!("{name}.dc.html");
    let source = workspace::read(root, file, 16 << 20)?;
    let mut copies = vec![(html.clone(), source)];
    if studio::react_project(root) {
        let page = file.strip_suffix(".dc.html").ok_or("Missing React page")?;
        let ext = if root.join(format!("src/pages/{page}.jsx")).exists() { "jsx" } else { "tsx" };
        copies.push((format!("src/pages/{name}.{ext}"), workspace::read(root, &format!("src/pages/{page}.{ext}"), 16 << 20)?));
    }
    for (path, data) in copies {
        if root.join(&path).symlink_metadata().is_ok() {
            return Err(tr("Design copy already exists.").into());
        }
        workspace::put(root, &path, &data)?;
    }
    // Publish permissions last. A failed write leaves the original manifests
    // intact, so every previously linked board remains usable.
    extra[&html] = dims;
    files::write(root.join(EXTRA), &serde_json::to_vec(&extra).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(html)
}

pub(super) fn prepare(app: &mut FigApp, id: NodeId) -> Result<(), String> {
    let doc = app.session.doc().map_err(|e| e.to_string())?;
    let Some(link) = doc.node(id).and_then(|n| n.plugin_data.get(LINK)) else { return Ok(()) };
    let copies: Vec<_> = doc.nodes().filter(|n| n.plugin_data.contains_key(COPY) && n.plugin_data.get(LINK) == Some(link)).map(|n| n.id).collect();
    if copies.is_empty() {
        return Ok(());
    }
    let board = Active::new(link);
    let mut data: Value = serde_json::from_str(link).map_err(|e| e.to_string())?;
    let root = app.preview_root(&board.source).filter(|r| verified(r, &board.source)).ok_or("Reconnect the design first.")?.clone();
    workspace::writable(app, &root)?;
    for copy in copies {
        data["file"] = json!(fork(&root, &board.file, copy)?);
        app.try_run_user("node.set", json!({"id":copy,"props":{"pluginData":{(LINK):data.to_string(),(COPY):null}}})).map_err(|e| e.to_string())?;
    }
    Ok(())
}

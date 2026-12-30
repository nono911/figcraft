//! Only the app selects a writable design directory. Project markers identify
//! documents, never writable roots. Existing designs resume without refreshing
//! their files from an external tree.
use super::{FigApp, Path, PathBuf, Value, tr, verified};
use figcraft_engine::file_access::{self as files, Access};
use std::path::Component;

pub(super) const FILES: &str = ".figcraft-code-preview-files.json";
pub(super) const BOARDS: &str = ".figcraft-code-preview-boards.json";
const ID: &str = ".figcraft-code-preview-id";
const LIMIT: u64 = 512 * 1024 * 1024;

impl FigApp {
    /// Set by the desktop host, never by a document or an agent action.
    pub fn set_design_folder(&mut self, folder: PathBuf) {
        self.ui.code_preview.sources.designs = Some(folder);
    }
}

fn outside_repository(path: &Path) -> Result<(), String> {
    if path.ancestors().any(|p| p.join(".git").symlink_metadata().is_ok()) {
        return Err(tr("Choose a design folder outside a source repository.").into());
    }
    Ok(())
}

pub(super) fn base(app: &FigApp) -> Result<PathBuf, String> {
    let root = app.ui.code_preview.sources.designs.as_deref().ok_or_else(|| tr("A local design folder is required.").to_string())?;
    let resolved = files::resolved(root).map_err(|e| e.to_string())?;
    outside_repository(&resolved)?;
    if root.is_symlink() || !root.is_absolute() {
        return Err(tr("Choose a local design folder without links.").into());
    }
    files::create_dir_all(&resolved).map_err(|e| e.to_string())?;
    Ok(resolved)
}

pub(super) fn writable(app: &FigApp, folder: &Path) -> Result<(), String> {
    let path = files::resolved(folder).map_err(|e| e.to_string())?;
    if path.parent() != Some(base(app)?.as_path()) || folder.is_symlink() {
        return Err(tr("Reconnect this project as a design copy before editing.").into());
    }
    writable_existing(&path)
}

// The agent can be scoped to a single existing copy, without permission to create
// or enumerate anything else in the parent Designs directory.
pub(super) fn writable_existing(path: &Path) -> Result<(), String> {
    outside_repository(path)?;
    files::allow(path, Access::Write).map(|_| ()).map_err(|e| e.to_string())
}

pub(super) fn read(root: &Path, relative: &str, max: u64) -> Result<Vec<u8>, String> {
    let mut path = root.to_owned();
    for part in Path::new(relative).components() {
        let Component::Normal(name) = part else { return Err(tr("Invalid design file path.").into()) };
        path.push(name);
        if path.is_symlink() {
            return Err(tr("Design files cannot be symbolic links.").into());
        }
    }
    files::read_capped(path, max).map_err(|e| e.to_string())
}

pub(super) fn manifest(root: &Path, name: &str) -> Result<Value, String> {
    serde_json::from_slice(&read(root, name, 16 << 20)?).map_err(|e| e.to_string())
}

pub(super) fn create(folder: &Path) -> Result<(), String> {
    let dest = files::allow(folder, Access::Write).map_err(|e| e.to_string())?;
    let mut builder = std::fs::DirBuilder::new();
    use std::os::unix::fs::DirBuilderExt;
    builder.mode(0o700).create(dest).map_err(|e| e.to_string())
}

pub(super) fn put(folder: &Path, relative: &str, bytes: &[u8]) -> Result<(), String> {
    let target = folder.join(relative);
    if let Some(parent) = target.parent() {
        files::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    files::write(target, bytes).map_err(|e| e.to_string())
}

// Copy only files used by the preview or the converter. Never mirror the repo,
// environment, dependencies, caches or unrelated files from a picked folder.
fn seed(root: &Path, target: &Path) -> Result<(), String> {
    let list = manifest(root, FILES)?;
    let mut entries = list.as_array().ok_or("Invalid design file list")?.clone();
    let mut names = vec![ID.to_string(), FILES.to_string(), BOARDS.to_string()];
    let react = super::studio::react_project(root);
    let extra = ".figcraft-design-boards.json";
    if root.join(extra).try_exists().map_err(|e| e.to_string())? {
        names.push(extra.to_owned());
        let copies = manifest(root, extra)?;
        entries.extend(copies.as_object().ok_or("Invalid design copies")?.keys().cloned().map(Value::String));
    }
    if entries.is_empty() || entries.len() > 4096 {
        return Err(tr("Invalid design file list.").into());
    }
    for item in &entries {
        let name = item.as_str().ok_or("Invalid preview name")?;
        let permitted = (!name.contains('/') && name.ends_with(".html"))
            || matches!(name, "_runtime/react.js" | "_runtime/react-dom.js" | "_runtime/support.js")
            || (name.starts_with("assets/") && (name.ends_with(".svg") || name.ends_with(".webp")))
            || (name.starts_with("ds/") && (name.ends_with(".css") || name.ends_with(".json")));
        if !permitted
            || name.len() > 512
            || name.split('/').any(|part| part.is_empty() || part.starts_with('.') || part == "node_modules")
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b))
        {
            return Err(tr("This project references an unsupported design file.").into());
        }
        names.push(name.to_owned());
        if react && let Some(stem) = name.strip_suffix(".dc.html") {
            for ext in ["tsx", "jsx"] {
                let page = format!("src/pages/{stem}.{ext}");
                if root.join(&page).exists() {
                    names.push(page);
                }
            }
        }
    }
    for name in [
        "Project.figcraft",
        ".figcraft-react.json",
        ".figcraft/canvas.json",
        ".figcraft/components.json",
        ".figcraft/mapping.json",
        "src/components/index.tsx",
        "src/components/shared.tsx",
        "src/styles/tokens.css",
        "src/pageIndex.ts",
        "src/build.ts",
        "package.json",
        "package-lock.json",
        "tsconfig.json",
    ] {
        if root.join(name).exists() {
            names.push(name.to_owned());
        }
    }
    let mut remaining = LIMIT;
    for name in names {
        let bytes = read(root, &name, remaining.min(if name == "Project.figcraft" { LIMIT } else { 16 << 20 }))?;
        remaining -= bytes.len() as u64;
        put(target, &name, &bytes)?;
    }
    Ok(())
}

pub(super) fn design(app: &FigApp, root: &Path, source: &str) -> Result<PathBuf, String> {
    if !verified(root, source) {
        return Err(tr("Select the original project folder.").into());
    }
    let root = files::resolved(root).map_err(|e| e.to_string())?;
    let parent = base(app)?;
    if root.parent() == Some(parent.as_path()) {
        writable(app, &root)?;
        return Ok(root);
    }
    if parent.starts_with(&root) {
        return Err(tr("Choose a project outside the design folder.").into());
    }
    let key = figcraft_format::image_hash(root.as_os_str().as_encoded_bytes());
    let folder = parent.join(format!("Design-{source}-{}", &key[..16]));
    if !folder.try_exists().map_err(|e| e.to_string())? {
        let stage = parent.join(format!(".import-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        create(&stage)?;
        if let Err(e) = seed(&root, &stage).and_then(|()| files::rename(&stage, &folder).map_err(|e| e.to_string())) {
            let _ = files::remove_dir_all(&stage);
            return Err(e);
        }
    }
    writable(app, &folder)?;
    if !verified(&folder, source) {
        return Err(tr("The saved design copy is incomplete.").into());
    }
    Ok(folder)
}

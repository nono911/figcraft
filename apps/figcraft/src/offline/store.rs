//! Local content store. Only the project file and the preview's supported
//! design inputs can be replicated. Team credentials and local version
//! history are held outside the working tree.
use super::{Result, err};
use figcraft_doc::Document;
use figcraft_format::{image_hash, images_beside, write_file_atomic};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Cursor;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

pub(super) type Index = BTreeMap<String, String>;
pub(super) const DOCUMENT: &str = "@document";
pub(super) const MAX: usize = 240 * 1024 * 1024;
const MAX_ENTRIES: usize = 16384;
pub(super) const ENTRY: &str = "Project.figcraft";

pub(super) fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn leaf(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('.') && s.len() <= 255 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn design(name: &str) -> bool {
    if name.ends_with(".html") && leaf(name) {
        return true;
    }
    if let Some(page) = name.strip_prefix("src/pages/") {
        return leaf(page) && (page.ends_with(".tsx") || page.ends_with(".jsx"));
    }
    matches!(name, "src/components/index.tsx" | "src/components/shared.tsx" | "src/styles/tokens.css")
}

pub(super) const MIRROR: &str = ".figcraft-production/";
pub(super) const MANIFEST: &str = ".figcraft-production/manifest.json";

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    boards: BTreeMap<String, String>,
    #[serde(default)]
    updates: Vec<serde_json::Map<String, serde_json::Value>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ProductionUpdate {
    id: String,
    component: String,
    board: String,
    ready: String,
    field: (u32, String, String),
    label: String,
    design: String,
    code: String,
    reach: Vec<String>,
}

impl ProductionUpdate {
    fn valid(&self, boards: &Index) -> bool {
        let literal = |s: &str, max| !s.is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control);
        let (index, kind, prop) = &self.field;
        digest(&self.id)
            && digest(&self.ready)
            && self.component.len() <= 80
            && self.component.starts_with(|c: char| c.is_ascii_uppercase())
            && self.component.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && *index <= 1_000_000
            && !prop.is_empty()
            && prop.len() <= 80
            && match kind.as_str() {
                "text" => prop.bytes().all(|c| c.is_ascii_digit()),
                "style" => prop.bytes().all(|c| c.is_ascii_lowercase() || c == b'-'),
                _ => false,
            }
            && literal(&self.label, 160)
            && literal(&self.design, 500)
            && literal(&self.code, 500)
            && self.reach.len() <= boards.len()
            && self.reach.contains(&self.board)
            && self.reach.iter().all(|name| boards.contains_key(name))
            && self.reach.iter().collect::<BTreeSet<_>>().len() == self.reach.len()
    }
}

// Only publish the images referenced by this atomic manifest. In particular,
// never enumerate a developer's production directory or its staging files.
fn images(data: &[u8]) -> Result<Index> {
    let manifest: Manifest = serde_json::from_slice(data).map_err(|_| "Invalid production manifest.")?;
    if manifest.version != 1 || manifest.boards.len() > MAX_ENTRIES || manifest.updates.len() > 256 {
        return Err("Invalid production manifest.".into());
    }
    let mut ids = BTreeSet::new();
    for object in manifest.updates {
        let update: ProductionUpdate = serde_json::from_value(serde_json::Value::Object(object)).map_err(|_| "Invalid production update.")?;
        if !update.valid(&manifest.boards) || !ids.insert(update.id) {
            return Err("Invalid production update.".into());
        }
    }
    let mut images = Index::new();
    for (board, hash) in manifest.boards {
        if !leaf(&board) || !board.ends_with(".html") || !digest(&hash) {
            return Err("Invalid production board or image.".into());
        }
        images.insert(format!("{MIRROR}{hash}.png"), hash);
    }
    Ok(images)
}

pub(super) fn mirror(index: &Index) -> impl Iterator<Item = (&String, &String)> {
    index.iter().filter(|(name, _)| name.starts_with(MIRROR))
}

fn allowed(name: &str) -> bool {
    if name.len() > 512 {
        return false;
    }
    if let Some(file) = name.strip_prefix(MIRROR) {
        return name == MANIFEST || file.strip_suffix(".png").is_some_and(digest);
    }
    if let Some(hash) = name.strip_prefix("@image/") {
        return digest(hash);
    }
    if let Some(rest) = name.strip_prefix(".figcraft-ready/") {
        return rest.split_once('/').is_some_and(|(key, path)| digest(key) && (path == "handoff.json" || design(path)));
    }
    if design(name)
        || matches!(
            name,
            DOCUMENT
                | ".figcraft-code-preview-id"
                | ".figcraft-code-preview-boards.json"
                | ".figcraft-code-preview-files.json"
                | ".figcraft-design-boards.json"
                | ".figcraft-react.json"
                | ".figcraft/canvas.json"
                | ".figcraft/mapping.json"
                | ".figcraft/components.json"
                | "_runtime/support.js"
                | "_runtime/react.js"
                | "_runtime/react-dom.js"
        )
    {
        return true;
    }
    let asset = name.starts_with("assets/") && (name.ends_with(".svg") || name.ends_with(".webp"));
    let ds = name.starts_with("ds/") && (name.ends_with(".css") || name.ends_with(".json"));
    (asset || ds) && name.split('/').all(leaf)
}

pub(super) fn validate(index: &Index) -> Result<()> {
    let mut names = BTreeSet::new();
    if !index.contains_key(DOCUMENT)
        || index.len() > MAX_ENTRIES
        || index.iter().any(|(k, v)| {
            !allowed(k) || !digest(v) || !names.insert(k.to_ascii_lowercase()) || k.strip_prefix("@image/").is_some_and(|name| name != v)
        })
    {
        return Err("Invalid team file list.".into());
    }
    Ok(())
}

pub(super) fn directory(dir: &Path) -> Result<()> {
    if dir.is_symlink() || dir.ancestors().any(|p| p.join(".git").symlink_metadata().is_ok()) {
        return Err("Team copies must stay outside repositories and symbolic links.".into());
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir).map_err(err)?;
    let real = dir.canonicalize().map_err(err)?;
    if real.ancestors().any(|p| p.join(".git").symlink_metadata().is_ok()) {
        return Err("Invalid design workspace.".into());
    }
    Ok(())
}

pub(super) fn safe(root: &Path, name: &str) -> Result<PathBuf> {
    if root.is_symlink() || name.is_empty() {
        return Err("Invalid team directory.".into());
    }
    let mut path = root.to_owned();
    for part in Path::new(name).components() {
        let Component::Normal(part) = part else {
            return Err("Invalid team path.".into());
        };
        path.push(part);
        if path.is_symlink() || path.join(".git").symlink_metadata().is_ok() {
            return Err("Team files cannot point to links or repositories.".into());
        }
    }
    Ok(path)
}

pub(super) fn read(path: &Path, max: usize) -> Result<Vec<u8>> {
    figcraft_engine::file_access::read_capped(path, max as u64).map_err(err)
}
pub(super) fn write(path: &Path, data: &[u8]) -> Result<()> {
    if path.is_symlink() {
        return Err("Cannot replace a link.".into());
    }
    write_file_atomic(path, data).map_err(err)
}
#[derive(Clone)]
pub(super) struct Store(pub PathBuf);
impl Store {
    pub fn open(dir: PathBuf) -> Result<Self> {
        directory(&dir)?;
        directory(&dir.join("objects"))?;
        Ok(Self(dir))
    }
    fn object(&self, key: &str) -> Result<PathBuf> {
        if !digest(key) {
            return Err("Invalid object id.".into());
        }
        safe(&self.0, &format!("objects/{key}"))
    }
    pub fn has(&self, key: &str) -> bool {
        self.object(key).is_ok_and(|p| p.is_file())
    }
    pub fn get(&self, key: &str) -> Result<Vec<u8>> {
        let data = read(&self.object(key)?, MAX)?;
        if image_hash(&data) != key {
            return Err("Corrupt team file. Your working copy was kept.".into());
        }
        Ok(data)
    }
    pub fn put(&self, data: &[u8]) -> Result<String> {
        let key = image_hash(data);
        let path = self.object(&key)?;
        if !path.is_file() {
            write(&path, data)?;
        }
        Ok(key)
    }
    pub fn save<T: serde::Serialize>(&self, file: &str, data: &T) -> Result<()> {
        write(&safe(&self.0, file)?, &serde_json::to_vec(data).map_err(err)?)
    }
    pub fn load<T: serde::de::DeserializeOwned>(&self, file: &str) -> Result<T> {
        serde_json::from_slice(&read(&safe(&self.0, file)?, 16 << 20)?).map_err(err)
    }
    pub fn check(&self, index: &Index) -> Result<()> {
        validate(index)?;
        let mut expected = Index::new();
        if let Some(hash) = index.get(MANIFEST) {
            expected = images(&read(&self.object(hash)?, 1 << 20)?)?;
            expected.insert(MANIFEST.into(), hash.clone());
        }
        if mirror(index).ne(expected.iter()) {
            return Err("Production images do not match the manifest.".into());
        }
        let mut total = 0;
        for (name, hash) in index {
            let size = self.object(hash)?.metadata().map_err(err)?.len();
            if !name.starts_with('@') && size > 16 << 20 {
                return Err("A design file exceeds 16 MiB.".into());
            }
            if let Some(rest) = name.strip_prefix(".figcraft-ready/") {
                let (key, part) = rest.split_once('/').ok_or("Invalid handoff path.")?;
                let folder = format!(".figcraft-ready/{key}");
                if index.get(&format!("{folder}/handoff.json")).map(String::as_str) != Some(key) {
                    return Err("Missing or modified Ready for Dev handoff.".into());
                }
                if part == "handoff.json" {
                    if size > 1 << 20 {
                        return Err("Invalid handoff size.".into());
                    }
                    let data: serde_json::Value = serde_json::from_slice(&self.get(key)?).map_err(err)?;
                    let entries = data["files"].as_object().ok_or("Invalid Ready for Dev handoff.")?;
                    if entries.is_empty()
                        || entries.len() > 5
                        || entries
                            .iter()
                            .any(|(n, v)| !design(n) || !v.is_string() || index.get(&format!("{folder}/{n}")).map(String::as_str) != v.as_str())
                    {
                        return Err("Ready for Dev files do not match their approval.".into());
                    }
                }
            }
            total += size;
            if total > MAX as u64 {
                return Err("The offline project exceeds 240 MiB.".into());
            }
        }
        Ok(())
    }
    pub fn capture_doc(&self, doc: &Document, files: &mut Index) -> Result<()> {
        let data = images_beside::save_bytes_images_beside(doc, &[], &[]).map_err(err)?;
        files.retain(|k, _| !k.starts_with('@'));
        files.insert(DOCUMENT.into(), self.put(&data.archive)?);
        for (key, image) in data.images {
            if !self.has(&key) && self.put(&image.bytes().ok_or("Missing image in design.")?)? != key {
                return Err("The local image changed. Save a copy before syncing.".into());
            }
            files.insert(format!("@image/{key}"), key);
        }
        Ok(())
    }
    pub fn archive(&self, files: &Index) -> Result<Vec<u8>> {
        self.check(files)?;
        let data = self.get(&files[DOCUMENT])?;
        let mut out = Cursor::new(Vec::new());
        let missing = images_beside::join_images_beside(
            Cursor::new(&data),
            |key| files.get(&format!("@image/{key}")).and_then(|hash| self.get(hash).ok()),
            &mut out,
        )
        .map_err(err)?;
        match missing {
            None => Ok(data),
            Some(v) if v.is_empty() => Ok(out.into_inner()),
            _ => Err("Missing team images. Original files kept.".into()),
        }
    }
    pub fn document(&self, files: &Index) -> Result<Arc<Document>> {
        let (doc, issues) = figcraft_format::load_bytes(&self.archive(files)?).map_err(err)?;
        if !issues.is_empty() {
            return Err(format!("Team document needs repair. {}", issues[0]));
        }
        Ok(Arc::new(doc))
    }
}

#[derive(Clone, Default)]
pub(super) struct Scan {
    pub files: Index,
    stamps: BTreeMap<String, (u64, std::time::SystemTime)>,
}

fn collect(root: &Path, dir: &str, paths: &mut Vec<String>) -> Result<()> {
    let path = if dir.is_empty() { root.to_owned() } else { safe(root, dir)? };
    for item in fs::read_dir(path).map_err(err)? {
        let item = item.map_err(err)?;
        let file = item.file_name().to_string_lossy().to_string();
        let name = if dir.is_empty() { file } else { format!("{dir}/{file}") };
        let folder = matches!(
            name.as_str(),
            "src" | "src/pages" | "src/components" | "src/styles" | "ds" | "assets" | "_runtime" | ".figcraft" | ".figcraft-ready"
        ) || (name.starts_with("ds/") || name.starts_with("assets/")) && name.split('/').count() < 9 && name.split('/').all(leaf)
            || name.strip_prefix(".figcraft-ready/").is_some_and(|s| {
                let (hash, rest) = s.split_once('/').unwrap_or((s, ""));
                digest(hash) && matches!(rest, "" | "src" | "src/pages" | "src/components" | "src/styles")
            });
        let ty = item.file_type().map_err(err)?;
        if ty.is_symlink() && (allowed(&name) || folder) {
            return Err("Cannot sync linked files.".into());
        }
        if ty.is_dir() && folder {
            collect(root, &name, paths)?;
        }
        if ty.is_file() && !name.starts_with('@') && allowed(&name) {
            paths.push(name);
        }
        if paths.len() > MAX_ENTRIES {
            return Err("Too many offline files.".into());
        }
    }
    Ok(())
}

impl Scan {
    pub fn capture(store: &Store, root: &Path, doc: &Document, prior: Option<&Scan>, native_changed: bool) -> Result<Self> {
        directory(root)?;
        let mut next = Self::default();
        if let Some(old) = prior.filter(|_| !native_changed) {
            next.files.extend(old.files.iter().filter(|(k, _)| k.starts_with('@')).map(|(k, v)| (k.clone(), v.clone())));
        } else {
            store.capture_doc(doc, &mut next.files)?;
        }
        let mut paths = vec![];
        let marker = safe(root, ".figcraft-code-preview-id")?;
        if marker.try_exists().map_err(err)? {
            collect(root, "", &mut paths)?;
        }
        let manifest = safe(root, MANIFEST)?;
        if manifest.try_exists().map_err(err)? {
            let data = read(&manifest, 1 << 20)?;
            let referenced = images(&data)?;
            next.files.insert(MANIFEST.into(), store.put(&data)?);
            paths.extend(referenced.into_keys());
        }
        for name in paths {
            let path = safe(root, &name)?;
            let meta = path.metadata().map_err(err)?;
            let stamp = (meta.len(), meta.modified().map_err(err)?);
            let hash = match prior.filter(|s| s.stamps.get(&name) == Some(&stamp)).and_then(|s| s.files.get(&name)) {
                Some(hash) => hash.clone(),
                None => {
                    let data = read(&path, 16 << 20)?;
                    if name.starts_with(MIRROR) && !data.starts_with(b"\x89PNG\r\n\x1a\n") {
                        return Err("Invalid production PNG.".into());
                    }
                    store.put(&data)?
                }
            };
            if name.starts_with(MIRROR) && name != format!("{MIRROR}{hash}.png") {
                return Err("Invalid production PNG.".into());
            }
            next.stamps.insert(name.clone(), stamp);
            next.files.insert(name, hash);
        }
        if native_changed || prior.is_none_or(|scan| scan.files.get(".figcraft-code-preview-id") != next.files.get(".figcraft-code-preview-id")) {
            let id = next
                .files
                .get(".figcraft-code-preview-id")
                .map(|hash| store.get(hash))
                .transpose()?
                .map(String::from_utf8)
                .transpose()
                .map_err(err)?;
            if id.as_ref().is_some_and(|s| s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit())) {
                return Err("Invalid design identity.".into());
            }
            for binding in doc.nodes().filter_map(|n| n.plugin_data.get("figcraft.codePreview")) {
                let item: serde_json::Value = serde_json::from_str(binding).map_err(err)?;
                if id.is_none()
                    || item["sourceId"].as_str() != id.as_deref()
                    || item["file"].as_str().is_none_or(|file| !next.files.contains_key(file))
                {
                    return Err("Reconnect the original design files before syncing.".into());
                }
            }
        }
        validate(&next.files)?;
        Ok(next)
    }
}

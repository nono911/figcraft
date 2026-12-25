//! Validate a code preview archive as data and copy its manifest-listed HTML entry points and
//! approved shared resources. The editor never runs the scripts here.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::path::Path;

use figcraft_doc::{Document, NodeGuid, NodeKind};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::automation::file_access;
use crate::params::req_string;
use crate::{DocState, EngineError, Result, Session, bad};

const CMD: &str = "file.importCodePreview";
const MANIFEST: &str = "canvas.json";
const SOURCE_MARKER: &str = ".figcraft-code-preview-id";
const FILES_MARKER: &str = ".figcraft-code-preview-files.json";
const BOARDS_MARKER: &str = ".figcraft-code-preview-boards.json";
const FRAME_BINDING: &str = "figcraft.codePreview";
const PILOT_FILES: [&str; 2] = ["V2Home.dc.html", "V2Desktop.dc.html"];
const RESOURCE_FILES: [&str; 3] = ["_runtime/react.js", "_runtime/react-dom.js", "_runtime/support.js"];

// Bounds apply even to excluded entries. Every entry is streamed through a size bound and a CRC
// check before any disk writes. The renderer shares the viewport limits below.
const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 96 * 1024 * 1024;
const MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 1024;
const MAX_COORDINATE: f64 = 1_000_000.0;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_EDGE: f64 = 8192.0;
const MAX_PIXELS: f64 = 8_388_608.0;

#[derive(Deserialize)]
struct Manifest {
    artboards: Vec<Artboard>,
    #[serde(default)]
    pages: Vec<SourcePage>,
}

#[derive(Deserialize)]
struct SourcePage {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Artboard {
    file: String,
    title: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    #[serde(default)]
    page: String,
    #[serde(default)]
    is_interactive: Option<bool>,
}

struct PreviewArchive {
    artboards: usize,
    frames: Vec<Artboard>,
    pages: Vec<SourcePage>,
    files: BTreeMap<String, Vec<u8>>,
}

fn invalid(message: impl Into<String>) -> EngineError {
    bad(CMD, message)
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && name.trim_end_matches('/').split('/').all(|part| !matches!(part, "" | "." | ".."))
        && !name.starts_with('/')
        && !name.ends_with("//")
}

fn safe_source_name(name: &str) -> bool {
    safe_name(name) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b)) && !name.ends_with('/')
}

fn board_name(name: &str) -> bool {
    safe_source_name(name) && !name.contains('/') && name.ends_with(".html")
}

fn shared_resource(name: &str) -> bool {
    safe_source_name(name)
        && (RESOURCE_FILES.contains(&name)
            || (name.starts_with("assets/") && (name.ends_with(".svg") || name.ends_with(".webp")))
            || (name.starts_with("ds/") && (name.ends_with(".css") || name.ends_with(".json"))))
}

fn parse_archive(bytes: &[u8], pilot: bool) -> Result<PreviewArchive> {
    let archive_error = |err: zip::result::ZipError| invalid(format!("Invalid ZIP: {err}"));
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(archive_error)?;
    if archive.len() > MAX_ENTRIES || archive.has_duplicate_names() {
        return Err(invalid("Too many ZIP entries or duplicate ZIP names"));
    }
    archive.validate_header_consistency().map_err(archive_error)?;
    let mut names = BTreeSet::new();
    let mut folded_names = BTreeSet::new();
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(archive_error)?;
        let name = std::str::from_utf8(entry.name_raw()).map_err(|_| invalid("ZIP entry name must be UTF-8"))?.to_owned();
        if !safe_name(&name)
            || !folded_names.insert(name.trim_end_matches('/').to_ascii_lowercase())
            || entry.encrypted()
            || entry.is_symlink()
            || entry.unix_mode().is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000 | 0o040000))
        {
            return Err(invalid("ZIP contains an unsafe entry path or unsupported file type"));
        }
        let limit = if name == MANIFEST { MAX_MANIFEST_BYTES } else { MAX_ENTRY_BYTES };
        let size = entry.size();
        total = total.saturating_add(size);
        if size > limit {
            return Err(invalid(format!("ZIP entry {name} exceeds the {} MiB per-file limit", limit / (1024 * 1024))));
        }
        if total > MAX_TOTAL_BYTES {
            return Err(invalid(format!("Expanded ZIP exceeds the {} MiB project limit", MAX_TOTAL_BYTES / (1024 * 1024))));
        }
        let approved = name == MANIFEST || board_name(&name) || shared_resource(&name);
        let is_file = entry.is_file();
        if approved && (!is_file || entry.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o040000)) {
            return Err(invalid("Expected a regular file in ZIP"));
        }
        let mut bounded = (&mut entry).take(size + 1);
        let read_error = |e| invalid(format!("Invalid ZIP entry: {e}"));
        let read = if approved {
            let mut data = Vec::new();
            let read = bounded.read_to_end(&mut data).map_err(read_error)? as u64;
            files.insert(name.clone(), data);
            read
        } else {
            std::io::copy(&mut bounded, &mut std::io::sink()).map_err(read_error)?
        };
        if size != read {
            return Err(invalid("ZIP entry size differs from its declared size"));
        }
        if is_file {
            names.insert(name);
        }
    }

    let manifest = files.remove(MANIFEST).ok_or_else(|| invalid("ZIP has no canvas.json"))?;
    let manifest: Manifest = serde_json::from_slice(&manifest).map_err(|e| invalid(format!("Invalid canvas.json: {e}")))?;
    if manifest.artboards.len() > MAX_ENTRIES {
        return Err(invalid("Too many artboards in canvas.json"));
    }
    let mut page_ids = BTreeSet::new();
    if manifest.pages.len() > MAX_ENTRIES
        || manifest.pages.iter().any(|page| page.id.trim().is_empty() || page.name.trim().is_empty() || !page_ids.insert(page.id.clone()))
        || (!pilot && manifest.pages.is_empty())
    {
        return Err(invalid("canvas.json contains invalid or duplicate pages"));
    }
    let artboards = manifest.artboards.len();
    let mut seen = BTreeSet::new();
    let mut frames = Vec::new();
    for board in manifest.artboards {
        let coordinates = [board.x, board.y, board.w, board.h];
        if !board_name(&board.file)
            || !names.contains(&board.file)
            || !seen.insert(board.file.clone())
            || board.title.trim().is_empty()
            || (!manifest.pages.is_empty() && !page_ids.contains(&board.page))
            || coordinates.iter().any(|n| !n.is_finite() || n.abs() > MAX_COORDINATE)
            || board.w <= 0.0
            || board.h <= 0.0
            || board.w > MAX_EDGE
            || board.h > MAX_EDGE
            || board.w.fract() != 0.0
            || board.h.fract() != 0.0
            || board.w * board.h > MAX_PIXELS
        {
            return Err(invalid("canvas.json contains an invalid or duplicate artboard"));
        }
        if !pilot || PILOT_FILES.contains(&board.file.as_str()) {
            frames.push(board);
        }
    }
    if frames.is_empty() || (pilot && frames.len() != PILOT_FILES.len()) || RESOURCE_FILES.iter().any(|file| !files.contains_key(*file)) {
        return Err(invalid("ZIP is missing a requested artboard or runtime resource"));
    }
    let selected: BTreeSet<&str> = frames.iter().map(|board| board.file.as_str()).collect();
    files.retain(|name, _| selected.contains(name.as_str()) || if pilot { RESOURCE_FILES.contains(&name.as_str()) } else { shared_resource(name) });
    let pages = if pilot { vec![SourcePage { id: String::new(), name: "Page 1".into() }] } else { manifest.pages };
    Ok(PreviewArchive { artboards, frames, pages, files })
}

fn new_document(name: &str, archive: &PreviewArchive, source_id: &str) -> Result<(Document, Vec<Value>, Vec<Value>)> {
    let mut doc = Document::without_pages(name);
    let mut page_ids = BTreeMap::new();
    let mut pages = Vec::new();
    for page in &archive.pages {
        let id = doc.add_page(&page.name);
        page_ids.insert(page.id.as_str(), id);
        let count = archive.frames.iter().filter(|board| page.id.is_empty() || board.page == page.id).count();
        pages.push(json!({"id": id, "sourcePage": page.id, "name": page.name, "frames": count}));
    }
    doc.current_page = doc.first_page();
    let mut frames = Vec::new();
    for board in &archive.frames {
        let page = *page_ids.get("").or_else(|| page_ids.get(board.page.as_str())).ok_or_else(|| invalid("Cannot find artboard page"))?;
        let id = doc.create(page, NodeKind::Frame, &board.title, board.x, board.y, board.w, board.h)?;
        let frame = doc.get_mut(id)?;
        frame.plugin_data.insert(
            FRAME_BINDING.into(),
            json!({"file": board.file, "sourceId": source_id, "width": board.w as u32, "height": board.h as u32}).to_string(),
        );
        frames.push(json!({"id": id, "page": page, "sourcePage":board.page, "file": board.file, "name": board.title, "x": board.x, "y": board.y, "width": board.w, "height": board.h, "interactive": board.is_interactive}));
    }
    Ok((doc, frames, pages))
}

pub(super) fn import_code_preview(s: &mut Session, p: &Value) -> Result<Value> {
    let path = req_string(CMD, p, "path")?;
    let directory = req_string(CMD, p, "directory")?;
    let directory = Path::new(&directory);
    if !directory.is_absolute() {
        return Err(invalid("A new absolute source directory is required"));
    }
    let pilot = crate::params::boolean(p, "pilot").unwrap_or(false);
    let bytes = file_access::read_capped(&path, MAX_ARCHIVE_BYTES)?;
    let archive = parse_archive(&bytes, pilot)?;
    let source_id = NodeGuid::fresh().to_string();
    let (mut doc, frames, pages) = new_document(&super::load::file_stem(&path), &archive, &source_id)?;
    for page in doc.pages.clone() {
        if let Some(NodeKind::Page { background, .. }) = doc.node_mut(page).map(|node| &mut node.kind) {
            *background = s.new_page_background();
        }
    }
    let source_files: Vec<&str> = archive.files.keys().map(String::as_str).collect();
    let board_sizes: BTreeMap<&str, [u32; 2]> = archive.frames.iter().map(|board| (board.file.as_str(), [board.w as u32, board.h as u32])).collect();
    let files_marker = serde_json::to_vec(&source_files).map_err(|e| invalid(e.to_string()))?;
    let boards_marker = serde_json::to_vec(&board_sizes).map_err(|e| invalid(e.to_string()))?;
    let directory = file_access::create_private_dir(directory)?;
    let copy = || {
        let parents: BTreeSet<&Path> =
            source_files.iter().flat_map(|file| Path::new(file).ancestors().skip(1)).filter(|path| !path.as_os_str().is_empty()).collect();
        for path in parents {
            file_access::create_private_dir(&directory.join(path))?;
        }
        for (file, data) in &archive.files {
            file_access::write(directory.join(file), data)?;
        }
        file_access::write(directory.join(FILES_MARKER), &files_marker)?;
        file_access::write(directory.join(BOARDS_MARKER), &boards_marker)?;
        // Only a completed copy has a binding marker.
        file_access::write(directory.join(SOURCE_MARKER), source_id.as_bytes())
    };
    if let Err(err) = copy() {
        let _ = file_access::remove_dir_all(&directory);
        return Err(err);
    }

    s.docs.push(DocState::new(doc, None).unsaved());
    s.active = s.docs.len() - 1;
    Ok(
        json!({"index": s.active, "artboards": archive.artboards, "sourceId": source_id, "directory": directory, "frames": frames, "pages":pages, "files":source_files}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn synthetic_zip(extra: &[(&str, &[u8])], manifest: Value) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file(MANIFEST, options).unwrap();
        writer.write_all(manifest.to_string().as_bytes()).unwrap();
        for file in PILOT_FILES.iter().chain(&RESOURCE_FILES) {
            writer.start_file(*file, options).unwrap();
            writer.write_all(b"/* synthetic only */").unwrap();
        }
        for (file, data) in extra {
            writer.start_file(*file, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn synthetic_manifest() -> Value {
        json!({
            "pages":[{"id":"page-b", "name":"Second"}, {"id":"page-a", "name":"First"}],
            "artboards": [
            {"file": PILOT_FILES[0], "page":"page-a", "title":"Test phone", "x": 12.0, "y": 15.0, "w": 20.0, "h": 40.0},
            {"file": "Other.html", "page":"page-b", "title":"Other", "x": 60.0, "y": 12.0, "w": 61.0, "h": 80.0},
            {"file": PILOT_FILES[1], "page":"page-a", "title":"Test desktop", "x": 85.0, "y": 39.0, "w": 90.0, "h": 70.0}
        ]})
    }

    #[test]
    fn large_stored_export_imports_but_expanded_budget_still_applies() {
        let temp = std::env::temp_dir().join(format!("figcraft-large-{}", NodeGuid::fresh()));
        let temp = file_access::create_private_dir(&temp).unwrap();
        let path = temp.join("stored.zip");
        let block = vec![b' '; 3 * 1024 * 1024];
        let names: Vec<_> = (0..10).map(|i| format!("assets/card-{i}.svg")).collect();
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let base = synthetic_zip(&[("Other.html", b"other")], synthetic_manifest());
        writer.merge_archive(zip::ZipArchive::new(Cursor::new(base)).unwrap()).unwrap();
        let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for name in &names {
            writer.start_file(name.as_str(), stored).unwrap();
            writer.write_all(&block).unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        file_access::write(&path, &bytes).unwrap();
        drop(bytes);
        let mut session = Session::empty();
        let imported = session.execute(CMD, &json!({"path":path,"directory":temp.join("source")})).unwrap();
        assert_eq!(imported["artboards"], 3);
        assert_eq!(file_access::metadata(temp.join("source").join(&names[9])).unwrap().len(), block.len() as u64);
        file_access::remove_dir_all(&temp).unwrap();

        // Skipped files are also charged, even when they compress to a tiny ZIP.
        let names: Vec<_> = (0..=MAX_TOTAL_BYTES / block.len() as u64).map(|i| format!("{i}.bin")).collect();
        let extra: Vec<_> = names.iter().map(|name| (name.as_str(), block.as_slice())).collect();
        let bytes = synthetic_zip(&extra, synthetic_manifest());
        assert!(matches!(parse_archive(&bytes, true), Err(e) if e.to_string().contains("Expanded ZIP")));
    }

    #[test]
    fn imports_only_pilot_frames_and_preserves_binding() {
        let bytes = synthetic_zip(&[("Other.html", b"other"), ("assets/extra.png", b"extra")], synthetic_manifest());
        let archive = parse_archive(&bytes, true).unwrap();
        assert_eq!(archive.artboards, 3);
        assert_eq!(archive.files.len(), 5);
        assert!(!archive.files.contains_key("Other.html"));
        let source_id = NodeGuid::fresh().to_string();
        let (doc, frames, _) = new_document("Test", &archive, &source_id).unwrap();
        let page = doc.get(doc.first_page().unwrap()).unwrap();
        assert_eq!(page.children.len(), 2);
        for (id, board) in page.children.iter().zip(&archive.frames) {
            let frame = doc.get(*id).unwrap();
            assert!(matches!(frame.kind, NodeKind::Frame));
            assert_eq!(frame.width, board.w);
            assert_eq!(frame.height, board.h);
            let bounds = doc.world_bounds(*id).unwrap();
            assert_eq!(bounds.x0, board.x);
            assert_eq!(bounds.y0, board.y);
            let binding: Value = serde_json::from_str(&frame.plugin_data[FRAME_BINDING]).unwrap();
            assert_eq!(binding, json!({"file": board.file, "sourceId": source_id, "width": board.w as u32, "height":board.h as u32}));
        }
        assert_eq!(frames.len(), 2);
    }

    #[test]
    fn rejects_traversal_and_size_even_for_skipped_entries() {
        for name in ["../escape.txt", "/absolute.txt", "sub/../escape.txt", "other\\outside.txt"] {
            let bytes = synthetic_zip(&[("Other.html", b"other"), (name, b"bad")], synthetic_manifest());
            assert!(parse_archive(&bytes, false).is_err(), "accepted {name}");
        }
        let too_large = vec![0u8; MAX_ENTRY_BYTES as usize + 1];
        let bytes = synthetic_zip(&[("Other.html", b"other"), ("oversized.bin", &too_large)], synthetic_manifest());
        assert!(parse_archive(&bytes, false).is_err());
    }

    #[test]
    fn validates_nonpilot_artboards() {
        let mut manifest = synthetic_manifest();
        manifest["artboards"][1]["w"] = json!(-1.0);
        let bytes = synthetic_zip(&[("Other.html", b"other")], manifest);
        assert!(parse_archive(&bytes, true).is_err());
    }

    #[test]
    fn full_import_preserves_page_order_and_only_serves_listed_sources() {
        let bytes = synthetic_zip(
            &[
                ("Other.html", b"other"),
                (" Unlisted.html", b"unlisted"),
                ("Unlisted.html", b"unlisted"),
                ("assets/example.svg", b"asset"),
                ("ds/palette/token.json", b"{}"),
                ("ds/palette/stylesheet.css", b"/* style */"),
                ("README.md", b"ignored"),
                ("ds/script.js", b"ignored"),
            ],
            synthetic_manifest(),
        );
        let archive = parse_archive(&bytes, false).unwrap();
        assert_eq!(archive.artboards, archive.frames.len());
        for file in ["Other.html", "assets/example.svg", "ds/palette/token.json", "ds/palette/stylesheet.css"] {
            assert!(archive.files.contains_key(file));
        }
        for file in ["Unlisted.html", "README.md", "ds/script.js"] {
            assert!(!archive.files.contains_key(file));
        }
        let (doc, frames, pages) = new_document("Test", &archive, "sample-source-id").unwrap();
        let first = doc.get(doc.pages[0]).unwrap();
        let second = doc.get(doc.pages[1]).unwrap();
        assert_eq!(first.name, "Second");
        assert_eq!(second.name, "First");
        assert_eq!(first.children.len(), 1);
        assert_eq!(second.children.len(), 2);
        assert_eq!(frames[1]["page"], json!(first.id));
        assert_eq!(frames[0]["page"], json!(second.id));
        assert_eq!(frames[2]["page"], json!(second.id));
        assert_eq!(pages[0]["sourcePage"], "page-b");
        assert_eq!(pages[1]["sourcePage"], "page-a");
        assert_eq!(doc.get(first.children[0]).unwrap().name, "Other");
        assert_eq!(doc.get(second.children[0]).unwrap().name, "Test phone");
        assert_eq!(doc.get(second.children[1]).unwrap().name, "Test desktop");
    }

    #[test]
    fn command_reserves_private_sources_and_keeps_binding_on_reopen() {
        use std::os::unix::fs::PermissionsExt as _;
        use std::sync::Arc;

        let temp = std::env::temp_dir().join(format!("figcraft-preview-{}", NodeGuid::fresh()));
        let temp = file_access::create_private_dir(&temp).unwrap();
        let allowed = file_access::create_private_dir(&temp.join("allowed")).unwrap();
        let path = allowed.join("synthetic.zip");
        let directory = allowed.join("copy");
        let native = allowed.join("design.figcraft");
        let bytes = synthetic_zip(&[("Other.html", b"other"), ("ds/colors/palette.json", b"{}")], synthetic_manifest());
        file_access::write(&path, &bytes).unwrap();
        let roots = Arc::new(file_access::Roots::new(&[], &[allowed.to_string_lossy().to_string()]).unwrap());
        let mut session = Session::empty();
        let outside = temp.join("outside");
        let params = json!({"path": path, "directory": directory});
        let denied = file_access::confined(Some(&roots), || session.execute(CMD, &json!({"path": path, "directory": outside})));
        assert!(denied.is_err());
        assert!(!file_access::exists(&outside));
        assert!(session.docs.is_empty());
        let imported = file_access::confined(Some(&roots), || session.execute(CMD, &params)).unwrap();
        assert_eq!(file_access::metadata(&directory).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(file_access::read_capped(directory.join(SOURCE_MARKER), 128).unwrap(), imported["sourceId"].as_str().unwrap().as_bytes());
        let files: Value = serde_json::from_slice(&file_access::read_capped(directory.join(FILES_MARKER), 4096).unwrap()).unwrap();
        let boards: Value = serde_json::from_slice(&file_access::read_capped(directory.join(BOARDS_MARKER), 4096).unwrap()).unwrap();
        assert_eq!(files, imported["files"]);
        assert_eq!(boards["Other.html"], json!([61, 80]));
        assert_eq!(file_access::read_capped(directory.join("ds/colors/palette.json"), 32).unwrap(), b"{}");
        assert_eq!(session.doc().unwrap().pages.len(), 2);
        let retry = file_access::confined(Some(&roots), || session.execute(CMD, &params));
        assert!(retry.is_err());
        assert_eq!(session.docs.len(), 1);
        assert!(session.ds().unwrap().is_dirty());
        let frame_id = session.doc().unwrap().node(session.page().unwrap()).unwrap().children[0];
        // Editing the frame moves its native geometry without altering the source binding.
        let new_x = 125.0;
        session.doc_mut().unwrap().get_mut(frame_id).unwrap().transform = figcraft_geom::Affine::translate((new_x, 15.0));
        let binding = session.doc().unwrap().node(frame_id).unwrap().plugin_data[FRAME_BINDING].clone();
        session.execute("file.saveAs", &json!({"path": native})).unwrap();
        session.execute("file.close", &json!({})).unwrap();
        session.execute("file.open", &json!({"path": native})).unwrap();
        assert_eq!(session.doc().unwrap().node(frame_id).unwrap().plugin_data[FRAME_BINDING], binding);
        assert_eq!(session.doc().unwrap().world_bounds(frame_id).unwrap().x0, new_x);
        assert_eq!(session.doc().unwrap().pages.len(), 2);
        assert_eq!(file_access::read_capped(&path, MAX_ARCHIVE_BYTES).unwrap(), bytes);
        file_access::remove_dir_all(&temp).unwrap();
    }
}

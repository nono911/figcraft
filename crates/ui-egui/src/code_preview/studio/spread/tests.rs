//! Opt-in native pointer integration with the real linked React renderer.
use super::*;
use crate::{DialogFuture, Services, layers_drag_tests::Ui};
use egui::{Event, Key, Modifiers};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

struct LocalPicker(PathBuf);
impl Services for LocalPicker {
    fn pick_folder(&mut self, _: &str) -> DialogFuture {
        Box::pin(std::future::ready(Some(self.0.clone())))
    }
}

/// Snapshot project-owned source and project metadata without inspecting dependencies or caches.
fn project_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn collect(path: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let kind = fs::symlink_metadata(path).unwrap().file_type();
        if kind.is_dir() {
            for entry in fs::read_dir(path).unwrap() {
                collect(&entry.unwrap().path(), files);
            }
        } else if kind.is_file() {
            files.insert(path.to_owned(), fs::read(path).unwrap());
        }
    }
    let mut files = BTreeMap::new();
    for name in ["src", "public", "package.json", "package-lock.json", "Project.figcraft", ".figcraft-react.json", ".figcraft-code-preview-id"] {
        let path = root.join(name);
        if path.exists() {
            collect(&path, &mut files);
        }
    }
    files
}

#[test]
#[ignore = "requires an isolated local PREVIEW_TEST_PROJECT and the real preview worker"]
fn native_double_click_renders_every_linked_board() {
    let root = PathBuf::from(std::env::var_os("PREVIEW_TEST_PROJECT").unwrap()).canonicalize().unwrap();
    let original = project_files(&root);
    let mut ui = Ui::new(figcraft_engine::Session::empty());
    ui.ctx.enable_accesskit();
    ui.app.set_design_folder(root.parent().unwrap().to_owned());
    ui.app.services = Box::new(LocalPicker(root));
    crate::menus::invoke(&mut ui.app, "file.openReact");
    ui.app.poll_dialog(&ui.ctx);
    assert_eq!(ui.app.ui.code_preview.sources.roots.len(), 1, "{:?}", ui.app.ui.last_error);
    ui.frame_raw(egui::RawInput { max_texture_side: Some(8192), ..Default::default() });
    let boards: Vec<(NodeId, NodeId)> = {
        let doc = ui.app.session.doc().unwrap();
        doc.pages
            .iter()
            .flat_map(|&page| {
                doc.node(page)
                    .unwrap()
                    .children
                    .iter()
                    .filter_map(move |&id| doc.node(id).unwrap().plugin_data.contains_key(BINDING).then_some((page, id)))
            })
            .collect()
    };
    assert_eq!(boards.len(), 275);
    let text_shard = std::env::var("PREVIEW_TEST_TEXT_SHARD").ok().map(|arg| {
        let (which, count) = arg.split_once('/').unwrap();
        (which.parse::<usize>().unwrap(), count.parse::<usize>().unwrap())
    });
    for (index, (page, id)) in boards.iter().copied().enumerate() {
        if text_shard.is_some_and(|(which, count)| index % count != which) {
            continue;
        }
        let doc = ui.app.session.doc().unwrap();
        let name = doc.node(id).unwrap().name.clone();
        let rect = doc.world_bounds(id).unwrap();
        ui.app.run("page.select", json!({"id":page.0})).unwrap();
        ui.app.run("view.set", json!({"cx":(rect.x0+rect.x1)/2.0,"cy":(rect.y0+rect.y1)/2.0,"zoom":0.5})).unwrap();
        // Move the synthetic clock past the previous gesture's double-click interval.
        let now = ui.ctx.input(|input| input.time);
        ui.advance_clock(now + 1.0);
        ui.frame(vec![]);
        let point = screen(&ui.app, id).unwrap().center();
        ui.frame(vec![Event::PointerMoved(point)]);
        assert!(ui.app.canvas.rect.contains(point), "board {name} is offscreen");
        assert_eq!(locate(&ui.app, point).map(|(id, _)| id), Some(id), "board {name} is obscured");
        for _ in 0..2 {
            ui.button(point, true);
            ui.button(point, false);
        }
        let deadline = Instant::now() + Duration::from_secs(45);
        let mut accessible_canvas = false;
        loop {
            let frame = ui.frame_output(vec![]);
            if let Some(tree) = &frame.platform_output.accesskit_update {
                accessible_canvas |= tree.nodes.iter().any(|(_, n)| n.label() == Some(tr("Editable source canvas")));
            }
            let s = ui.app.ui.code_preview.editor.as_ref().unwrap_or_else(|| panic!("double-click did not open {name}"));
            assert_eq!(s.inline.as_ref().map(|board| (board.page, board.id)), Some((page, id)), "{name}");
            assert!(s.error.is_none(), "{name}: {:?}", s.error);
            if !s.pending && s.texture.is_some() && s.view.automation_geometry()["board"].is_array() {
                assert!(s.data["nodes"].as_array().is_some_and(|nodes| !nodes.is_empty()), "{name}: missing live layer tree");
                assert!(s.data["revision"].as_str().is_some_and(|rev| !rev.is_empty()), "{name}: missing source revision");
                assert!(!frame.shapes.is_empty(), "{name}: empty presented egui frame");
                if accessible_canvas {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "{name}: renderer or accessibility tree did not become ready");
            std::thread::sleep(Duration::from_millis(15));
        }
        // Selection can open an inline edit on text, even though this test has not changed its value.
        if ui.app.ui.code_preview.editor.as_ref().unwrap().view.dirty() {
            for pressed in [true, false] {
                ui.frame(vec![Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }]);
            }
        }
        if text_shard.is_some() {
            edit_visible_title(&mut ui, id);
        }
        let result = super::super::act(&mut ui.app, json!({"kind":"close"})).unwrap();
        assert_eq!(result["done"], true, "{name}");
        assert!(ui.app.ui.code_preview.editor.is_none(), "{name}: native canvas not restored");
        ui.frame(vec![Event::PointerGone]);
        println!("{}/{} native double-click, renderer and accessible canvas: {name}", index + 1, boards.len());
    }
    let root = ui.app.ui.code_preview.sources.roots.values().next().unwrap();
    assert!(project_files(root) == original, "selection changed project files");
}

/// Exercise a visible title on each disposable board via native pointer and
/// keyboard events. Prefer runtime values, then mixed and literal text.
fn edit_visible_title(ui: &mut Ui, id: NodeId) {
    let s = ui.app.ui.code_preview.editor.as_ref().unwrap();
    let mut targets = Vec::new();
    for n in s.data["nodes"].as_array().unwrap() {
        if let Some(runs) = n["textRuns"].as_array() {
            for run in runs {
                let rank = if run["bound"] == true { 0 } else { 1 };
                targets.push((rank, n["id"].clone(), run["rects"][0].clone()));
            }
        } else if n["canText"] == true && n["text"].as_str().is_some_and(|t| !t.trim().is_empty()) {
            let clipped = n["rect"][2].as_f64().unwrap() <= 1. || n["rect"][3].as_f64().unwrap() <= 1.;
            targets.push((if clipped { 3 } else { 2 }, n["id"].clone(), n["rect"].clone()));
        }
    }
    targets.sort_by_key(|(rank, _, _)| *rank);
    let board = ui.app.session.doc().unwrap().world_bounds(id).unwrap();
    let original = s.data["revision"].clone();
    for (rank, owner, r) in targets {
        let Some(x) = r[0].as_f64() else { continue };
        let y = r[1].as_f64().unwrap();
        let cx = x + r[2].as_f64().unwrap() / 2.;
        let cy = y + r[3].as_f64().unwrap() / 2.;
        if cx <= 0. || cy <= 0. || cx >= board.width() || cy >= board.height() {
            continue;
        }
        ui.app.run("view.set", json!({"cx":board.x0+cx,"cy":board.y0+cy,"zoom":2.})).unwrap();
        ui.advance_clock(ui.ctx.input(|i| i.time) + 1.);
        ui.frame(vec![]);
        let g = ui.app.ui.code_preview.editor.as_ref().unwrap().view.automation_geometry();
        let b = &g["board"];
        let scale = b[2].as_f64().unwrap() / board.width();
        let point = pos2((b[0].as_f64().unwrap() + cx * scale) as f32, (b[1].as_f64().unwrap() + cy * scale) as f32);
        ui.frame(vec![Event::PointerMoved(point)]);
        for _ in 0..2 {
            ui.button(point, true);
            ui.button(point, false);
        }
        ui.frame(vec![]);
        let s = ui.app.ui.code_preview.editor.as_ref().unwrap();
        if rank == 3 {
            assert!(!s.view.dirty() && !s.pending, "blank skeleton should not start a text edit");
            assert_eq!(s.data["revision"], original);
            println!("CLIPPED_ONLY board={} owner={owner}", id.0);
            return;
        }
        if !s.view.dirty() {
            assert!(!s.pending);
            continue;
        }
        assert_eq!(s.view.automation_geometry()["selected"], owner, "board {id:?}");
        let key = |key, modifiers| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        let mods = Modifiers::COMMAND | Modifiers::MAC_CMD;
        ui.frame_with(vec![key(Key::A, mods)], mods);
        let label = "แก้ไขข้อความบนแคนวาส";
        ui.frame(vec![Event::Text(label.to_string())]);
        for undo in [false, true] {
            let seq = ui.app.ui.code_preview.sequence;
            if undo {
                ui.frame_with(vec![key(Key::Z, mods)], mods);
                ui.frame(vec![Event::Key { key: Key::Z, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE }]);
            } else {
                ui.frame(vec![key(Key::Enter, Modifiers::NONE)]);
            }
            let limit = Instant::now() + Duration::from_secs(30);
            loop {
                ui.frame(vec![]);
                let s = ui.app.ui.code_preview.editor.as_ref().unwrap();
                assert!(s.error.is_none(), "{id:?} {:?}", s.error);
                if !s.pending && ui.app.ui.code_preview.sequence > seq {
                    if undo {
                        assert_eq!(s.data["revision"], original, "undo {id:?}");
                    } else {
                        assert_ne!(s.data["revision"], original, "edit {id:?}");
                        assert!(
                            s.data["nodes"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .any(|n| n["text"] == label || n["textRuns"].as_array().is_some_and(|runs| runs.iter().any(|r| r["text"] == label))),
                            "{id:?} text not displayed"
                        );
                    }
                    break;
                }
                assert!(Instant::now() < limit, "board={id:?} undo={undo} selection={owner}");
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        println!("TEXT_PASS board={} owner={owner} rank={rank}", id.0);
        return;
    }
    panic!("no editable label on {id:?}");
}

// Optional end-to-end replay. Positions are from the local isolated fixture,
// never stored inside a document or used by production editor actions.
#[test]
#[ignore = "requires a disposable linked project copy and local gesture coordinates"]
fn inline_edit_and_move_across_frames() {
    let root = PathBuf::from(std::env::var_os("PREVIEW_TEST_DISPOSABLE_COPY").unwrap());
    let steps: Value = serde_json::from_str(&std::env::var("PREVIEW_TEST_GESTURES").unwrap()).unwrap();
    let original = project_files(&root);
    let mut ui = Ui::new(figcraft_engine::Session::empty());
    ui.ctx.enable_accesskit();
    ui.app.set_design_folder(root.parent().unwrap().to_owned());
    ui.app.services = Box::new(LocalPicker(root.clone()));
    crate::menus::invoke(&mut ui.app, "file.openReact");
    ui.app.poll_dialog(&ui.ctx);
    ui.frame(vec![]);
    let current = |ui: &Ui| ui.app.ui.code_preview.sequence;
    for step in steps.as_array().unwrap() {
        let seq = current(&ui);
        let coord = |key: &str| pos2(step[key][0].as_f64().unwrap() as f32, step[key][1].as_f64().unwrap() as f32);
        ui.advance_clock(ui.ctx.input(|i| i.time) + 1.);
        ui.frame(vec![]);
        if step["view"].is_object() {
            ui.app.run("view.set", step["view"].clone()).unwrap();
            ui.frame(vec![]);
        }
        if step["click"].is_array() {
            let p = coord("click");
            ui.frame(vec![Event::PointerMoved(p)]);
            for _ in 0..if step["double"] == true { 2 } else { 1 } {
                ui.button(p, true);
                ui.button(p, false);
            }
        }
        if step["drag"].is_array() {
            let p = coord("drag");
            ui.frame(vec![Event::PointerMoved(p)]);
            ui.drag_to(p, coord("to"));
            ui.button(coord("to"), false);
        }
        if let Some(text) = step["text"].as_str() {
            let mods = Modifiers::COMMAND | Modifiers::MAC_CMD;
            let key = |key, modifiers| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            ui.frame_with(vec![key(Key::A, mods)], mods);
            ui.frame(vec![Event::Text(text.to_owned())]);
            ui.frame(vec![key(Key::Enter, Modifiers::NONE)]);
        }
        if let Some(key) = step["key"].as_str() {
            let modifiers = Modifiers::COMMAND | Modifiers::MAC_CMD | if step["shift"] == true { Modifiers::SHIFT } else { Modifiers::NONE };
            for pressed in [true, false] {
                ui.frame_with(
                    vec![Event::Key { key: Key::from_name(key).unwrap(), physical_key: None, pressed, repeat: false, modifiers }],
                    modifiers,
                );
            }
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            ui.frame(vec![]);
            let s = ui.app.ui.code_preview.editor.as_ref().unwrap_or_else(|| panic!("no designer for {step}"));
            assert!(s.error.is_none(), "{} {:?}", step, s.error);
            if !s.pending && (step["submit"] != true || seq < current(&ui)) {
                break;
            }
            assert!(Instant::now() < deadline, "no submission for {step} {:?}", s.view.automation_geometry());
            std::thread::sleep(Duration::from_millis(18));
        }
        let s = ui.app.ui.code_preview.editor.as_ref().unwrap();
        let g = s.view.automation_geometry();
        for key in ["mode", "selected", "developer"] {
            if step.get(key).is_some() {
                assert_eq!(g[key], step[key], "{step} {g}");
            }
        }
        if let Some(board) = step["board"].as_u64() {
            assert_eq!(s.inline.as_ref().unwrap().id.0, board);
        }
        if let Some(text) = step["text"].as_str() {
            assert!(s.data["nodes"].as_array().unwrap().iter().any(|n| n["text"] == text));
        }
        if let Some(count) = step["files"].as_u64() {
            let changed = project_files(&root).iter().filter(|(path, bytes)| original.get(*path) != Some(*bytes)).count();
            assert_eq!(changed as u64, count, "{step}");
        }
        println!("PASS {} board={:?} layer={} mode={} seq={}", step["name"], s.inline.as_ref().unwrap().id, g["selected"], g["mode"], current(&ui));
    }
    // Undo may finish while a cover from the last edit is still rendering.
    // Keep polling the UI until a complete post-Undo scan has also finished.
    let deadline = Instant::now() + Duration::from_secs(20);
    let uid = ui.app.session.ds().unwrap().uid;
    let mut refresh_seen = false;
    loop {
        ui.frame(vec![]);
        let state = ui.app.ui.code_preview.overviews.get(&uid).unwrap().status();
        assert!(state["error"].is_null(), "{state}");
        refresh_seen |= state["inFlight"] != 0;
        if refresh_seen && state["inFlight"] == 0 && state["pending"] == 0 {
            break;
        }
        assert!(Instant::now() < deadline, "cover refresh did not settle: {state}");
        std::thread::sleep(Duration::from_millis(18));
    }
    assert!(project_files(&root) == original, "Undo did not restore the linked project");
}

/// Exercise the standard page paint path with a high-density monitor. Verify
/// actual meshes in the presented egui frame, not merely worker acknowledgments.
#[test]
#[ignore = "requires a disposable linked project and the real Chromium renderer"]
fn sharp_project_zoom_matrix() {
    let root = PathBuf::from(std::env::var_os("PREVIEW_TEST_PROJECT").unwrap()).canonicalize().unwrap();
    let original = project_files(&root);
    let mut ui = Ui::new(figcraft_engine::Session::empty());
    ui.screen = vec2(1090., 700.);
    ui.app.set_design_folder(root.parent().unwrap().to_owned());
    ui.app.services = Box::new(LocalPicker(root.clone()));
    crate::menus::invoke(&mut ui.app, "file.openReact");
    ui.app.poll_dialog(&ui.ctx);
    let frame = |ui: &mut Ui| {
        let mut input = egui::RawInput { max_texture_side: Some(8192), ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(2.);
        ui.frame_raw(input)
    };
    frame(&mut ui);
    let ds = ui.app.session.ds().unwrap();
    let uid = ds.uid;
    let boards: Vec<_> = ds
        .doc
        .pages
        .iter()
        .flat_map(|&page| {
            ds.doc.node(page).unwrap().children.iter().filter_map(move |&id| {
                let node = ds.doc.node(id)?;
                let link = Active::new(node.plugin_data.get(BINDING)?);
                Some((page, id, link.file, ds.doc.world_bounds(id)?))
            })
        })
        .collect();
    assert_eq!(boards.len(), 275);
    let start = std::env::var("PREVIEW_TEST_START").ok().and_then(|n| n.parse().ok()).unwrap_or(0usize);
    let end = std::env::var("PREVIEW_TEST_END").ok().and_then(|n| n.parse().ok()).unwrap_or(boards.len());
    let inline = std::env::var_os("PREVIEW_TEST_INLINE").is_some();
    for (i, (page, id, file, bounds)) in boards.into_iter().enumerate().take(end).skip(start) {
        ui.app.run("page.select", json!({"id":page.0})).unwrap();
        frame(&mut ui);
        if inline {
            super::activate(&mut ui.app, &ui.ctx, id, None, false).unwrap();
            frame(&mut ui);
        }
        for zoom in [1u32, 2, 4] {
            let cx = bounds.x0 + 90f64.min(bounds.width() * 0.5);
            let cy = bounds.y0 + 64f64.min(bounds.height() * 0.5);
            ui.app.run("view.set", json!({"cx":cx,"cy":cy,"zoom":zoom})).unwrap();
            let now = Instant::now();
            loop {
                let output = frame(&mut ui);
                let ds = ui.app.session.ds().unwrap();
                let watch = &ui.app.ui.code_preview.overviews[&uid];
                let state = watch.status();
                assert!(state["error"].is_null() && state["detail"]["error"].is_null(), "{file} {state}");
                if let Some(s) = ui.app.ui.code_preview.editor.as_ref() {
                    assert!(s.error.is_none(), "{file} {:?}", s.error);
                }
                let visible = watch.detail.drawn.iter().find(|(board, scale, _, _)| *board == id && *scale == zoom * 2);
                if let Some((_, scale, texture, rect)) = visible {
                    assert_eq!(output.pixels_per_point, 2.);
                    assert!((ds.view.zoom - f64::from(zoom)).abs() < 0.001);
                    assert!(output.shapes.iter().any(|shape|matches!(&shape.shape,egui::Shape::Mesh(mesh) if mesh.texture_id==*texture && mesh.calc_bounds()==*rect && rect.intersect(shape.clip_rect).is_positive())), "missing texture for {file} {zoom}");
                    println!(
                        "DETAIL {}",
                        json!({"index":i,"id":id.0,"page":page.0,"file":file,"scale":scale,"zoom":zoom,"inline":inline,"width":rect.width()*2.,"height":rect.height()*2.,"bytes":state["detail"]["bytes"],"ms":now.elapsed().as_millis()})
                    );
                    break;
                }
                assert!(
                    now.elapsed() < Duration::from_secs(18),
                    "{i} {file}, {zoom}, ppp {} board {:?}, canvas {:?}, node {:?}, {state}",
                    output.pixels_per_point,
                    screen(&ui.app, id),
                    ui.app.canvas.rect,
                    ds.doc.node(id).map(|n| (n.children.len(), n.strokes.len(), n.corners, n.effects.len(), n.opacity))
                );
                std::thread::sleep(Duration::from_millis(18));
            }
        }
        if inline {
            super::super::act(&mut ui.app, json!({"kind":"close"})).unwrap();
            assert!(ui.app.ui.code_preview.editor.is_none());
        }
    }
    assert!(project_files(&root) == original, "Zooming changed the project");
}

#[test]
#[ignore = "requires the disposable project copy with its shared desktop panel"]
fn sharp_shared_definition_uses_its_own_tiles() {
    let root = PathBuf::from(std::env::var_os("PREVIEW_TEST_PROJECT").unwrap()).canonicalize().unwrap();
    let original = project_files(&root);
    let mut ui = Ui::new(figcraft_engine::Session::empty());
    ui.ctx.enable_accesskit();
    ui.app.set_design_folder(root.parent().unwrap().to_owned());
    ui.app.services = Box::new(LocalPicker(root.clone()));
    crate::menus::invoke(&mut ui.app, "file.openReact");
    ui.app.poll_dialog(&ui.ctx);
    let frame = |ui: &mut Ui, events: Vec<Event>| {
        let mut input = egui::RawInput { events, max_texture_side: Some(8192), ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(2.);
        ui.frame_raw(input)
    };
    frame(&mut ui, vec![]);
    let ds = ui.app.session.ds().unwrap();
    let uid = ds.uid;
    let id = ds
        .doc
        .top_frames(ds.page)
        .into_iter()
        .find(|&id| binding(&ui.app, id).is_some_and(|value| Active::new(value).file == "V2Desktop.dc.html"))
        .unwrap();
    super::activate(&mut ui.app, &ui.ctx, id, None, true).unwrap();
    let wait = |ui: &mut Ui, shared: bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            frame(ui, vec![]);
            let s = ui.app.ui.code_preview.editor.as_ref().unwrap();
            assert!(s.error.is_none(), "{:?}", s.error);
            if !s.pending && s.texture.is_some() && s.data["componentEditing"].is_string() == shared {
                break;
            }
            assert!(Instant::now() < deadline, "editor timed out");
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    wait(&mut ui, false);
    let data = &ui.app.ui.code_preview.editor.as_ref().unwrap().data;
    let node = data["nodes"].as_array().unwrap().iter().find(|n| n["component"] == "SharedPanel10").unwrap();
    let action = json!({"kind":"editShared","id":node["id"]});
    super::super::act(&mut ui.app, action).unwrap();
    wait(&mut ui, true);
    for zoom in [1., 2., 4.] {
        let g = ui.app.ui.code_preview.editor.as_ref().unwrap().view.automation_geometry();
        let pos = pos2(g["board"][0].as_f64().unwrap() as f32 + 40., g["board"][1].as_f64().unwrap() as f32 + 24.);
        let pointer = ui.app.ui.code_preview.editor.as_ref().unwrap().view.automation_geometry()["viewport"].clone();
        let pos = pos2(pos.x.max(pointer[0].as_f64().unwrap() as f32 + 20.), pos.y.max(pointer[1].as_f64().unwrap() as f32 + 20.));
        let factor = zoom / g["scale"].as_f64().unwrap() as f32;
        frame(&mut ui, vec![Event::PointerMoved(pos)]);
        frame(&mut ui, vec![Event::Zoom(factor)]);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let output = frame(&mut ui, vec![]);
            let watch = &ui.app.ui.code_preview.overviews[&uid];
            let detail = &watch.detail;
            let status = detail.status();
            assert!(status["error"].is_null(), "{status}");
            let scale = ui.app.ui.code_preview.editor.as_ref().unwrap().view.automation_geometry()["scale"].as_f64().unwrap();
            assert!((scale - f64::from(zoom)).abs() < 0.01, "wanted zoom {zoom}, have {scale}, pointer {pos:?}");
            if status["drawn"] == status["visible"] && !detail.drawn.is_empty() && status["inFlight"] == false {
                for (board, s, tex, _) in &detail.drawn {
                    assert_eq!((*board, *s), (id, zoom as u32 * 2));
                    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Mesh(m) if m.texture_id==*tex)));
                }
                println!("Shared definition zoom {zoom}: {status}");
                break;
            }
            assert!(Instant::now() < deadline, "detail timeout {status}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    super::super::act(&mut ui.app, json!({"kind":"backToBoard"})).unwrap();
    wait(&mut ui, false);
    assert!(original == project_files(&root));
}

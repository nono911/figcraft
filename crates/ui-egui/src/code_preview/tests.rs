//! Opt-in local integration test. No user archive or rendered data is part of the repository.
use super::*;
use crate::{DialogFuture, Services, layers_drag_tests::Ui};
use egui::{Event, ImeEvent, Key, Modifiers};

struct LocalPicker(PathBuf);
impl Services for LocalPicker {
    fn pick_folder(&mut self, _title: &str) -> DialogFuture {
        Box::pin(std::future::ready(Some(self.0.clone())))
    }
    fn pick_open(&mut self, _title: &str, exts: &[&str]) -> DialogFuture {
        assert!(exts.contains(&"zip"));
        Box::pin(std::future::ready(Some(self.0.clone())))
    }
}

fn reconnect(ui: &mut Ui, folder: PathBuf) {
    ui.app.services = Box::new(LocalPicker(folder));
    ui.frame(vec![]);
    let out = ui.frame_output(vec![]);
    let state = ui.app.ui.code_preview.active.as_ref().expect("preview");
    assert!(state.worker.is_none() && state.error.is_some(), "disconnected file must not run");
    let pointer = out
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text().contains(tr("Reconnect folder…")) => Some(t.pos + t.galley.size() / 2.0),
            _ => None,
        })
        .expect("reconnect action");
    ui.frame(vec![Event::PointerMoved(pointer)]);
    ui.button(pointer, true);
    ui.button(pointer, false);
    ui.app.poll_dialog(&ui.ctx);
}

fn settle(ui: &mut Ui) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        ui.frame(vec![]);
        if let Some(p) = &ui.app.ui.code_preview.active {
            assert!(p.error.is_none(), "{:?}", p.error);
            if p.pending == 0 && p.surface.is_some() {
                break;
            }
        }
        assert!(Instant::now() < deadline, "presenter did not become ready");
        std::thread::sleep(Duration::from_millis(15));
    }
}
fn observe(ui: &mut Ui) -> Value {
    ui.app.ui.code_preview.active.as_mut().unwrap().send(json!({"op":"observe"})).unwrap();
    settle(ui);
    ui.app.ui.code_preview.active.as_ref().unwrap().result["observation"].clone()
}
fn click(ui: &mut Ui, template: &str) {
    let o = observe(ui);
    let r = &o["controls"].as_array().unwrap().iter().find(|c| c["template"] == template && c["hit"] == true).expect("visible control")["rect"];
    let p = ui.app.ui.code_preview.active.as_ref().unwrap();
    let rect = p.surface.unwrap();
    let x = r["x"].as_f64().unwrap() + r["width"].as_f64().unwrap() / 2.0;
    let y = r["y"].as_f64().unwrap() + r["height"].as_f64().unwrap() / 2.0;
    let pointer = rect.min + egui::vec2(x as f32, y as f32) * (rect.width() / p.viewport[0] as f32);
    ui.frame(vec![Event::PointerMoved(pointer)]);
    ui.button(pointer, true);
    ui.button(pointer, false);
    settle(ui);
}
fn select_all(ui: &mut Ui) {
    let mods = Modifiers::MAC_CMD | Modifiers::COMMAND;
    let events = [true, false].map(|pressed| Event::Key { key: Key::A, pressed, modifiers: mods, physical_key: None, repeat: false });
    ui.frame_with(events.to_vec(), mods);
    settle(ui);
}

fn verify_typed_input(ui: &mut Ui, file: &str, controls: &Value) {
    if let Some(name) = controls["typed"].as_str() {
        select_all(ui);
        let mut prefix = String::new();
        for ch in name.chars() {
            prefix.push(ch);
            ui.frame(vec![Event::Text(ch.to_string())]);
            settle(ui);
            assert_eq!(observe(ui)["active"]["value"], prefix, "each layout character once");
        }
        for action in ["save", "cancel"] {
            if action == "cancel" {
                select_all(ui);
                ui.frame(vec![Event::Text("ลองยกเลิก".into())]);
                settle(ui);
                assert_eq!(observe(ui)["active"]["value"], "ลองยกเลิก");
            }
            click(ui, controls[action].as_str().unwrap());
            assert!(observe(ui)["dialogs"].as_array().unwrap().is_empty());
            click(ui, controls["profile"].as_str().unwrap());
            click(ui, controls["name"].as_str().unwrap());
            assert_eq!(observe(ui)["active"]["value"], name);
            println!("EGUI {file} verified {} characters, {action} and reopen = {name}", name.chars().count());
        }
    }
}

#[test]
#[ignore = "local project ZIP, isolated renderer and test control templates required"]
fn menu_to_present_keyboard_and_reload() {
    let zip = PathBuf::from(std::env::var_os("PREVIEW_TEST_ZIP").unwrap());
    let react = std::env::var_os("PREVIEW_TEST_REACT").is_some();
    let templates: Value = serde_json::from_str(&std::env::var("PREVIEW_TEST_CONTROLS").unwrap()).unwrap();
    let mut ui = Ui::new(figcraft_engine::Session::empty());
    ui.app.set_design_folder(zip.parent().unwrap().join("Designs"));
    ui.app.services = Box::new(LocalPicker(zip));
    crate::menus::invoke(&mut ui.app, if react { "file.convertReact" } else { "file.importCodePreview" });
    ui.app.poll_dialog(&ui.ctx);
    assert_eq!(ui.app.ui.code_preview.sources.roots.len(), 1, "{:?}", ui.app.ui.last_error);
    assert!(ui.app.ui.code_preview.active.is_none());
    let doc = ui.app.session.doc().unwrap();
    let mut frames = Vec::new();
    let mut count = 0;
    for node in doc.nodes() {
        if let Some(binding) = node.plugin_data.get("figcraft.codePreview") {
            let link: Value = serde_json::from_str(binding).unwrap();
            count += 1;
            if templates.get(link["file"].as_str().unwrap()).is_some() {
                frames.push(node.id);
            }
        }
    }
    assert_eq!(frames.len(), 2);
    assert_eq!(count, 275);
    assert_eq!(doc.pages.len(), 15);
    println!("Menu imported {count} code frames on 15 pages without opening a renderer");
    let source = ui.app.ui.code_preview.sources.roots.values().next().unwrap().clone();
    if std::env::var_os("PREVIEW_TEST_DRAG").is_some() {
        for &id in &frames {
            let node = ui.app.session.doc().unwrap().get(id).unwrap();
            let link: Value = serde_json::from_str(&node.plugin_data["figcraft.codePreview"]).unwrap();
            let board = link["file"].as_str().unwrap();
            let file =
                if react { source.join("src/pages").join(format!("{}.tsx", board.strip_suffix(".dc.html").unwrap())) } else { source.join(board) };
            studio::test_drag(&mut ui, id, &file, react);
        }
    }
    ui.app.ui.code_preview.sources.roots.clear();
    for id in frames {
        let node = ui.app.session.doc().unwrap().get(id).unwrap();
        let link: Value = serde_json::from_str(&node.plugin_data["figcraft.codePreview"]).unwrap();
        let file = link["file"].as_str().unwrap();
        let controls = &templates[file];
        ui.app.run("proto.present", json!({"start":id.0})).unwrap();
        if ui.app.ui.code_preview.sources.roots.is_empty() {
            reconnect(&mut ui, source.clone());
            assert_eq!(ui.app.ui.code_preview.sources.roots.len(), 1, "one reconnection for both frames");
            println!("EGUI checked disconnected Present and reconnected both frames using the folder picker");
        }
        settle(&mut ui);
        click(&mut ui, controls["profile"].as_str().unwrap());
        click(&mut ui, controls["name"].as_str().unwrap());
        assert!(ui.frame_output(vec![]).platform_output.ime.is_some(), "show keyboard");
        verify_typed_input(&mut ui, file, controls);
        select_all(&mut ui);
        let old = observe(&mut ui)["active"]["value"].clone();
        ui.frame(vec![Event::Ime(ImeEvent::Preedit { text: "ทดสอบ".into(), active_range_chars: None })]);
        assert_eq!(observe(&mut ui)["active"]["value"], old, "pre-edit kept outside input");
        ui.frame_raw_with_discard(egui::RawInput { events: vec![Event::Ime(ImeEvent::Commit("ทดสอบ".into()))], ..Default::default() });
        settle(&mut ui);
        assert_eq!(observe(&mut ui)["active"]["value"], "ทดสอบ", "one Thai commit");
        select_all(&mut ui);
        ui.frame(vec![Event::Paste("ชื่อทดสอบ".into())]);
        settle(&mut ui);
        assert_eq!(observe(&mut ui)["active"]["value"], "ชื่อทดสอบ");
        select_all(&mut ui);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut events = vec![Event::Copy];
        let mut copies = Vec::new();
        loop {
            let output = ui.frame_output(std::mem::take(&mut events));
            for cmd in output.platform_output.commands {
                if let egui::OutputCommand::CopyText(text) = cmd {
                    copies.push(text);
                }
            }
            if ui.app.ui.code_preview.active.as_ref().unwrap().pending == 0 {
                break;
            }
            assert!(Instant::now() < deadline, "copy timed out");
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(copies, ["ชื่อทดสอบ"], "one Thai platform clipboard write");
        select_all(&mut ui);
        ui.frame(vec![Event::Text("น้ำหนึ่ง".into())]);
        settle(&mut ui);
        assert_eq!(observe(&mut ui)["active"]["value"], "น้ำหนึ่ง");
        select_all(&mut ui);
        ui.frame(vec![Event::Paste(copies.pop().unwrap())]);
        settle(&mut ui);
        assert_eq!(observe(&mut ui)["active"]["value"], "ชื่อทดสอบ");
        println!("EGUI verified Thai composition across re-layout, CopyText platform output, replacement and paste-back on {file}");
        ui.frame_with(
            vec![Event::Key { key: Key::R, pressed: true, modifiers: Modifiers::COMMAND, physical_key: None, repeat: false }],
            Modifiers::COMMAND,
        );
        settle(&mut ui);
        assert!(observe(&mut ui)["dialogs"].as_array().unwrap().is_empty());
        stop(&mut ui.app);
        assert!(ui.app.ui.present.is_none());
        println!("EGUI verified menu -> {file} -> pointer -> IME preedit/commit -> paste/copy -> reload -> editor");
    }
}

#[test]
#[ignore = "local linked React project for the integration suite"]
fn open_linked_react_folder() {
    let root = PathBuf::from(std::env::var_os("PREVIEW_TEST_PROJECT").unwrap());
    let mut ui = Ui::new(figcraft_engine::Session::empty());
    ui.app.set_design_folder(root.parent().unwrap().to_owned());
    ui.app.services = Box::new(LocalPicker(root.clone()));
    crate::menus::invoke(&mut ui.app, "file.openReact");
    ui.app.poll_dialog(&ui.ctx);
    assert_eq!(ui.app.ui.code_preview.sources.roots.len(), 1, "{:?}", ui.app.ui.last_error);
    let doc = ui.app.session.doc().unwrap();
    let code: Vec<_> = doc.nodes().filter_map(|n| n.plugin_data.get("figcraft.codePreview")).collect();
    assert_eq!(code.len(), 275);
    assert_eq!(doc.pages.len(), 15);
    for info in code {
        let data: Value = serde_json::from_str(info).unwrap();
        let key = data["sourceId"].as_str().unwrap();
        assert_eq!(ui.app.preview_root(key), Some(&root));
        let stem = data["file"].as_str().unwrap().strip_suffix(".dc.html").unwrap();
        assert!(root.join("src/pages").join(format!("{stem}.tsx")).is_file());
    }
    assert!(ui.app.ui.code_preview.active.is_none());
    println!("Opened React project via native folder menu, 15 pages and all 275 TSX bindings verified.");
}

/// Reproducible display-independent gesture test. This only exists in the test
/// binary. Feed the same design requests over stdin when no window is drawing.
/// Each mouse event goes through an egui frame, including normal hit testing.
#[test]
#[ignore = "local archive and NDJSON pointer replay on stdin"]
fn egui_pointer_stream() {
    use std::io::{BufRead, Write};
    fn point(value: &Value) -> egui::Pos2 {
        egui::pos2(value[0].as_f64().unwrap() as f32, value[1].as_f64().unwrap() as f32)
    }
    fn dispatch(ui: &mut Ui, request: &Value) -> Result<Value, String> {
        let params = &request["params"];
        match request["method"].as_str() {
            Some("app.quit") => return Ok(json!({"ok":true})),
            Some("ui.input") => {
                for event in params["events"].as_array().unwrap() {
                    if let Some(p) = event.get("move") {
                        ui.frame(vec![Event::PointerMoved(point(p))]);
                    } else if let Some(p) = event.get("down") {
                        ui.button(point(p), true);
                    } else if let Some(p) = event.get("up") {
                        ui.button(point(p), false);
                    } else if let Some(p) = event.get("scroll") {
                        ui.frame(vec![Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            source: egui::MouseWheelSource::Unknown,
                            phase: egui::TouchPhase::Move,
                            delta: point(p).to_vec2(),
                            modifiers: Modifiers::NONE,
                        }]);
                    } else {
                        return Err("Unknown pointer event".into());
                    }
                }
                return Ok(json!({"ok":true}));
            }
            Some("ui.codePreview") => {}
            _ => return Err("Unsupported test operation".into()),
        }
        match params["op"].as_str().unwrap_or_default() {
            "importUnified" => {
                let path = PathBuf::from(std::env::var_os("FIGCRAFT_TEST_ZIP").unwrap());
                let doc = react::convert(&mut ui.app, &path)?;
                ui.frame(vec![]);
                Ok(doc)
            }
            "designDrag" => {
                let sequence = ui.app.ui.code_preview.sequence;
                let (start, end) = (point(&params["from"]), point(&params["to"]));
                let steps = params["steps"].as_u64().unwrap_or(12).clamp(2, 120);
                ui.frame(vec![Event::PointerMoved(start)]);
                ui.button(start, true);
                for i in 1..=steps {
                    ui.frame(vec![Event::PointerMoved(start.lerp(end, i as f32 / steps as f32))]);
                }
                ui.button(end, false);
                Ok(json!({"sequence":sequence,"queued":true}))
            }
            op @ ("designStatus" | "designResult" | "designOpen" | "design") => {
                if op == "designStatus" {
                    ui.frame(vec![]);
                }
                studio::control(&mut ui.app, &ui.ctx, op, params)
            }
            _ => Err("Unknown design request".into()),
        }
    }
    let mut ui = Ui::new(figcraft_engine::Session::empty());
    ui.ctx.enable_accesskit();
    // egui's default test limit is 2048. Match the desktop renderer for long artboards.
    ui.frame_raw(egui::RawInput { max_texture_side: Some(8192), ..Default::default() });
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let reply = match dispatch(&mut ui, &request) {
            Ok(value) => json!({"ok":true,"result":value}),
            Err(error) => json!({"ok":false,"error":error}),
        };
        println!("@reply {reply}");
        std::io::stdout().flush().unwrap();
        if request["method"] == "app.quit" {
            break;
        }
    }
}

#[test]
fn handoff_uses_a_persistent_design_copy_and_keeps_the_approved_source() {
    use std::fs;
    let sandbox = std::env::temp_dir().join(format!("figcraft-handoff-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
    let root = sandbox.join("checkout");
    fs::create_dir_all(root.join(".git")).unwrap();
    let source = "1234567890abcdef1234567890abcdef";
    let page = "Board.dc.html";
    for (name, bytes) in [
        (".figcraft-code-preview-id", source),
        (workspace::FILES, r#"["Board.dc.html"]"#),
        (workspace::BOARDS, r#"{"Board.dc.html":[100,100]}"#),
        (page, "Before"),
        (".env", "private"),
    ] {
        fs::write(root.join(name), bytes).unwrap();
    }
    let mut ui = Ui::new(figcraft_engine::Session::new());
    let app = &mut ui.app;
    app.set_design_folder(root.join("Drafts"));
    assert!(workspace::design(app, &root, source).is_err());
    assert!(!root.join("Drafts").exists());
    app.set_design_folder(sandbox.join("Designs"));
    let design = workspace::design(app, &root, source).unwrap();
    assert!(!design.join(".git").exists() && !design.join(".env").exists());
    let binding = json!({"sourceId":source,"file":page}).to_string();
    let node = app.try_run_user("frame.create", json!({"width":100,"height":100,"x":0,"y":0})).unwrap();
    let id = figcraft_doc::NodeId(node["id"].as_u64().unwrap());
    app.try_run_user("node.set", json!({"id":id,"props":{"pluginData":{"figcraft.codePreview":binding}}})).unwrap();
    assert!(handoff::apply(app, id, true).is_err());
    assert!(app.session.doc().unwrap().node(id).unwrap().dev_status.is_none());
    link(app, source.into(), root.clone());
    handoff::apply(app, id, true).unwrap();
    let approved = |app: &FigApp| {
        design.join(".figcraft-ready").join(&app.session.doc().unwrap().node(id).unwrap().plugin_data["figcraft.readySource"]).join(page)
    };
    let old = approved(app);
    fs::write(design.join(page), "Experiment").unwrap();
    assert_eq!(workspace::design(app, &root, source).unwrap(), design);
    assert_eq!(fs::read_to_string(&old).unwrap(), "Before");
    assert_eq!(fs::read_to_string(root.join(page)).unwrap(), "Before");
    handoff::apply(app, id, true).unwrap();
    assert_eq!(fs::read_to_string(approved(app)).unwrap(), "Experiment");
    assert_eq!(fs::read_to_string(&old).unwrap(), "Before");
    let copy = app.try_run_user("edit.duplicate", json!({"ids":[id]})).unwrap();
    let copy = figcraft_doc::NodeId(copy["ids"][0].as_u64().unwrap());
    duplicate::prepare(app, id).unwrap();
    let copy_link = &app.session.doc().unwrap().node(copy).unwrap().plugin_data["figcraft.codePreview"];
    let new = design.join(Active::new(copy_link).file);
    fs::write(new, "Another option").unwrap();
    assert_eq!(fs::read_to_string(design.join(page)).unwrap(), "Experiment");
    fs::remove_dir_all(sandbox).unwrap();
}

#[test]
fn managed_copies_with_identical_bindings_isolate_previews_duplicates_and_handoff() {
    use std::fs;
    let sandbox = std::env::temp_dir().join(format!("figcraft-team-copies-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
    fs::create_dir(&sandbox).unwrap();
    let designs = sandbox.canonicalize().unwrap();
    let original = designs.join("Original");
    let shared = designs.join("Team-copy");
    let source = "1234567890abcdef1234567890abcdef";
    let page = "Board.dc.html";
    let binding = json!({"sourceId":source,"file":page}).to_string();
    let mut ui = Ui::new(figcraft_engine::Session::new());
    let app = &mut ui.app;
    app.set_design_folder(designs);
    let mut frames = vec![];
    for (root, content) in [(&original, "Original"), (&shared, "Shared")] {
        fs::create_dir_all(root.join("src/pages")).unwrap();
        fs::create_dir_all(root.join("src/components")).unwrap();
        fs::create_dir_all(root.join("src/styles")).unwrap();
        for (name, bytes) in [
            (".figcraft-code-preview-id", source),
            (workspace::FILES, r#"["Board.dc.html"]"#),
            (workspace::BOARDS, r#"{"Board.dc.html":[100,100]}"#),
            (".figcraft-react.json", "{}"),
            ("src/pages/Board.tsx", content),
            ("src/components/index.tsx", ""),
            ("src/styles/tokens.css", ""),
            (page, content),
        ] {
            fs::write(root.join(name), bytes).unwrap();
        }
        if root == &shared {
            app.try_run_user("file.new", json!({})).unwrap();
        }
        let node = app.try_run_user("frame.create", json!({"width":100,"height":100,"x":0,"y":0})).unwrap();
        let id = figcraft_doc::NodeId(node["id"].as_u64().unwrap());
        app.try_run_user("node.set", json!({"id":id,"props":{"pluginData":{"figcraft.codePreview":binding}}})).unwrap();
        app.try_run_user("file.saveAs", json!({"path":root.join("Project.figcraft")})).unwrap();
        frames.push(id);
        assert!(app.preview_root(source).is_none());
        if root == &shared {
            let mut old = Active::new(&binding);
            old.owner = Some(app.session.docs[0].uid);
            old.result = json!({"file":"original contents"});
            app.ui.code_preview.active = Some(old);
            ensure_active(&mut app.ui.code_preview, app.session.ds().unwrap(), &ui.ctx, &binding);
            let current = app.ui.code_preview.active.as_ref().unwrap();
            assert!(current.result.is_null() && current.worker.is_none() && current.error.is_some());
        }
        resume_design(app);
        assert_eq!(app.preview_root(source), Some(root));
    }
    link(app, source.into(), original.clone());
    assert_eq!(app.preview_root(source), Some(&shared));
    let id = frames[1];
    handoff::apply(app, id, true).unwrap();
    let key = &app.session.doc().unwrap().node(id).unwrap().plugin_data["figcraft.readySource"];
    assert_eq!(fs::read_to_string(shared.join(".figcraft-ready").join(key).join(page)).unwrap(), "Shared");
    assert!(!original.join(".figcraft-ready").exists());
    let copy = app.try_run_user("edit.duplicate", json!({"ids":[id]})).unwrap();
    let copy = figcraft_doc::NodeId(copy["ids"][0].as_u64().unwrap());
    duplicate::prepare(app, id).unwrap();
    let file = Active::new(&app.session.doc().unwrap().node(copy).unwrap().plugin_data["figcraft.codePreview"]).file;
    assert_eq!(fs::read_to_string(shared.join(&file)).unwrap(), "Shared");
    assert!(!original.join(&file).exists());
    app.session.active = 0;
    assert_eq!(app.preview_root(source), Some(&original));
    app.session.ds_mut().unwrap().path = Some(shared.join("Project.figcraft").to_string_lossy().into_owned());
    assert!(app.preview_root(source).is_none());
    assert!(handoff::apply(app, frames[0], true).is_err());
    resume_design(app);
    assert_eq!(app.preview_root(source), Some(&shared));
    fs::remove_dir_all(sandbox).unwrap();
}

use super::*;
use crate::layers_drag_tests::Ui as Harness;
use egui::Event;
use figcraft_agent::{ApiKind, Provider, SUBSCRIPTIONS, config::Reasoning};
use figcraft_engine::Session;

fn key(ui: &mut Harness, key: Key, modifiers: Modifiers) {
    let ev = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    ui.frame_with(vec![ev(true), ev(false)], modifiers);
}
fn click(ui: &mut Harness, pos: Pos2) {
    ui.frame(vec![Event::PointerMoved(pos)]);
    ui.button(pos, true);
    ui.button(pos, false);
    ui.frame(vec![]);
}
fn button(ui: &mut Harness, label: &str) {
    for _ in 0..4 {
        ui.frame(vec![]);
    }
    let p = ui
        .frame_output(vec![])
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::epaint::Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {label}"));
    click(ui, p);
}
fn wait(ui: &mut Harness) {
    let start = std::time::Instant::now();
    while ui.app.ui.agent_comment.pending.is_some() {
        assert!(start.elapsed().as_secs() < 85);
        std::thread::sleep(std::time::Duration::from_millis(60));
        ui.frame(vec![]);
    }
    let s = &ui.app.ui.agent_comment;
    assert!(s.error.is_empty(), "{}", s.error);
}
#[test]
fn pointing_and_parent_selection_do_not_post_a_comment() {
    let mut s = Session::new();
    let parent = s.execute("frame.create", &json!({"x":100,"y":100,"width":300,"height":200})).unwrap();
    let child = s.execute("node.create", &json!({"type":"rectangle","x":20,"y":20,"parent":parent["id"],"width":120,"height":80})).unwrap();
    let mut u = Harness::new(s);
    u.app.run("view.set", json!({"cx":150,"cy":150,"zoom":1}));
    u.frame(vec![]);
    let pos = u.app.to_screen(150., 150.);
    let depth = u.app.session.undo_depth();
    u.frame(vec![Event::PointerMoved(pos)]);
    key(&mut u, Key::C, Modifiers::SHIFT);
    u.frame(vec![]);
    assert!(u.app.ui.agent_comment.active());
    assert_eq!(u.app.ui.agent_comment.hover[0]["id"], child["id"]);
    key(&mut u, Key::Tab, Modifiers::NONE);
    click(&mut u, pos);
    assert_eq!(u.app.ui.agent_comment.selected.as_ref().unwrap()["id"], parent["id"]);
    u.frame(vec![Event::Paste("ปรับความกว้างเป็น 360 px".into())]);
    assert!(u.app.ui.agent_comment.prompt.starts_with("ปรับ"));
    assert_eq!(u.app.session.undo_depth(), depth);
    u.app.ui.agent_comment.edits = json!({"width":"360px"});
    button(&mut u, "Apply");
    assert!(u.app.ui.agent_comment.receipt.is_some(), "{}", u.app.ui.agent_comment.error);
    button(&mut u, "Undo");
    assert!(!u.app.ui.agent_comment.active());
    assert_eq!(u.app.session.undo_depth().0, depth.0);
    key(&mut u, Key::C, Modifiers::NONE);
    assert_eq!(u.app.session.tool.tool, ToolId::Comment);
}

fn choose(u: &mut Harness, kind: ApiKind) {
    u.app.chat.ensure_loaded(None);
    let mut p = Provider::from_cli(SUBSCRIPTIONS.iter().find(|s| s.kind == kind).unwrap());
    if kind == ApiKind::Codex {
        p.model = "gpt-6.3-astra".into();
        p.reasoning = Reasoning::Low;
    } else {
        p.model = "sonnet".into();
    }
    u.app.chat.connect(p);
    assert_eq!(jobs::selected(&u.app).unwrap().kind, kind);
}

#[test]
fn disconnected_keeps_the_request_and_opens_settings() {
    let mut s = Session::new();
    s.execute("node.create", &json!({"type":"rectangle","x":80,"y":80,"width":180,"height":120})).unwrap();
    let mut u = Harness::new(s);
    let folder = std::env::temp_dir().join(format!("fc-comment-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
    std::fs::create_dir(&folder).unwrap();
    let config = folder.join("agents.json");
    // Harness::new already ran three frames with NoServices and no settings path.
    u.app.chat = Default::default();
    u.app.chat.ensure_loaded(Some(config.clone()));
    assert!(u.app.chat.agents.providers.is_empty());
    u.app.run("view.set", json!({"cx":150,"cy":150,"zoom":1}));
    u.frame(vec![]);
    let p = u.app.to_screen(150., 150.);
    u.frame(vec![Event::PointerMoved(p)]);
    key(&mut u, Key::C, Modifiers::SHIFT);
    click(&mut u, p);
    u.frame(vec![Event::Paste("เปลี่ยนสี".into())]);
    key(&mut u, Key::Enter, Modifiers::NONE);
    assert!(u.app.chat.settings_open);
    assert!(u.app.chat.error.is_some());
    assert!(matches!(u.app.ui.left_tab, crate::LeftTab::Agent));
    assert_eq!(u.app.ui.agent_comment.prompt, "เปลี่ยนสี");
    assert!(u.app.ui.agent_comment.pending.is_none());
    choose(&mut u, ApiKind::ClaudeCode);
    assert!(u.app.chat.error.is_none(), "{:?}", u.app.chat.error);
    let mut next = Harness::new(Session::new());
    next.app.chat = Default::default();
    next.app.chat.ensure_loaded(Some(config));
    assert_eq!(jobs::selected(&next.app).unwrap().kind, ApiKind::ClaudeCode);
    std::fs::remove_dir_all(folder).unwrap();
    assert!(jobs::label(jobs::selected(&u.app).unwrap()).contains("sonnet"));
    u.app.chat.agents.active = usize::MAX;
    assert!(jobs::selected(&u.app).is_none());
}

#[test]
#[ignore = "requires a disposable managed copy and a signed-in Codex CLI"]
fn shared_panel_canvas_round_trip() {
    shared_round_trip(PathBuf::from(std::env::var_os("FIGCRAFT_CODEX_TEST_COPY").unwrap()), ApiKind::Codex);
}
#[test]
#[ignore = "requires a disposable managed copy and a signed-in Claude Code CLI"]
fn claude_shared_panel_canvas_round_trip() {
    shared_round_trip(PathBuf::from(std::env::var_os("FIGCRAFT_CLAUDE_TEST_COPY").unwrap()), ApiKind::ClaudeCode);
}

fn shared_round_trip(root: PathBuf, kind: ApiKind) {
    let other = if kind == ApiKind::Codex { ApiKind::ClaudeCode } else { ApiKind::Codex };
    let shared = root.join("src/components/shared.tsx");
    let original = std::fs::read(&shared).unwrap();
    let mut u = Harness::new(Session::empty());
    choose(&mut u, other);
    u.app.set_design_folder(root.parent().unwrap().to_owned());
    u.app.session.execute("file.open", &json!({"path":root.join("Project.figcraft")})).unwrap();
    u.app.ui.home = false;
    for _ in 0..6 {
        u.frame(vec![]);
    }
    let ds = u.app.session.ds().unwrap();
    let boards: Vec<_> = ds.doc.nodes().filter(|n| n.plugin_data.contains_key("figcraft.codePreview")).collect();
    assert_eq!(boards.len(), 485);
    let id = boards
        .iter()
        .find(|n| serde_json::from_str::<Value>(&n.plugin_data["figcraft.codePreview"]).unwrap()["file"] == "V2Desktop.dc.html")
        .unwrap()
        .id;
    let b = ds.doc.world_bounds(id).unwrap();
    assert!(code_preview::comment_source(&u.app, id).is_some(), "unmanaged");
    u.app.run("view.set", json!({"zoom":1,"cx":b.x0+240.,"cy":b.y0+180.}));
    u.frame(vec![]);
    let pos = u.app.to_screen(b.x0 + 200., b.y0 + 150.);
    u.frame(vec![Event::PointerMoved(pos)]);
    key(&mut u, Key::C, Modifiers::SHIFT);
    u.frame(vec![]);
    assert!(u.app.ui.agent_comment.active(), "inactive, document={:?}", document(&u.app));
    wait(&mut u);
    let state = &u.app.ui.agent_comment;
    let heading = state.map["nodes"].as_array().expect("no DOM").iter().find(|n| n["id"] == 15 && n["component"] == "SharedPanel17").unwrap();
    assert_eq!(heading["count"], 6);
    let text = heading["text"].clone();
    let initial = heading["style"]["fontSize"].clone();
    assert_ne!(initial, "32px");
    let inspect = |size: &Value| {
        for stem in ["V2Desktop", "EditDesktop", "InterestDesktop", "V2CertsDesktop", "V2Empty", "V2HistoryDesktop"] {
            let result = jobs::run(false, json!({"op":"inspect","root":root,"file":format!("{stem}.dc.html")})).unwrap();
            let target = result["nodes"].as_array().unwrap().iter().find(|n| n["component"] == "SharedPanel17" && n["text"] == text).unwrap();
            assert_eq!(target["count"], 6);
            assert_eq!(&target["style"]["fontSize"], size, "{stem}");
            eprintln!("{kind:?} {stem} SharedPanel17 {size}");
        }
    };
    let p = state.bounds(&u.app, heading).center();
    assert!(u.app.canvas.rect.contains(p), "{p:?}");
    click(&mut u, p);
    assert_eq!(u.app.ui.agent_comment.selected.as_ref().unwrap()["id"], 15);
    u.frame(vec![Event::Paste("เปลี่ยนขนาดตัวอักษรเป็น 32 px".into())]);
    choose(&mut u, kind);
    eprintln!("Sending to {}", jobs::label(jobs::selected(&u.app).unwrap()));
    key(&mut u, Key::Enter, Modifiers::NONE);
    assert!(u.app.ui.agent_comment.pending.is_some());
    choose(&mut u, other);
    wait(&mut u);
    assert!(u.app.ui.agent_comment.ask_scope);
    assert!(std::fs::read(&shared).unwrap() == original);
    button(&mut u, "All 6");
    wait(&mut u);
    assert!(u.app.ui.agent_comment.all);
    assert!(u.app.ui.agent_comment.images.is_some());
    assert_eq!(u.app.ui.agent_comment.edits["fontSize"], "32px");
    assert!(std::fs::read(&shared).unwrap() == original);
    button(&mut u, "Apply");
    wait(&mut u);
    assert!(u.app.ui.agent_comment.receipt.is_some());
    assert!(std::fs::read(&shared).unwrap() != original);
    inspect(&json!("32px"));
    button(&mut u, "Undo");
    wait(&mut u);
    assert!(std::fs::read(&shared).unwrap() == original);
    inspect(&initial);
    assert!(!u.app.ui.agent_comment.active());
}

#[test]
#[ignore = "requires a signed-in Codex CLI"]
fn native_comment_enter_and_keep() {
    let mut s = Session::new();
    let node = s
        .execute("node.create", &json!({"type":"rectangle","name":"Card","x":100,"y":100,"width":150,"height":90,"props":{"fill":"#102040"}}))
        .unwrap();
    let id = NodeId(node["id"].as_u64().unwrap());
    let mut u = Harness::new(s);
    choose(&mut u, ApiKind::Codex);
    u.app.run("view.set", json!({"cx":150,"cy":150,"zoom":1}));
    u.frame(vec![]);
    let p = u.app.to_screen(150., 150.);
    u.frame(vec![Event::PointerMoved(p)]);
    key(&mut u, Key::C, Modifiers::SHIFT);
    click(&mut u, p);
    u.frame(vec![Event::Paste("ปรับความกว้างเป็น 210 px".into())]);
    key(&mut u, Key::Enter, Modifiers::NONE);
    wait(&mut u);
    assert!(u.app.ui.agent_comment.images.is_some());
    let width = |ui: &Harness| ui.app.session.doc().unwrap().node(id).unwrap().width;
    assert_eq!(width(&u), 150.);
    button(&mut u, "Apply");
    assert_eq!(width(&u), 210.);
    button(&mut u, "Keep");
    assert!(!u.app.ui.agent_comment.active());
    assert_eq!(width(&u), 210.);
}

/// Run on the local profile fixture without embedding its contents in this repository.
#[test]
#[ignore = "requires a disposable managed copy of the 485-board fixture"]
fn point_on_all_six_artboards() {
    let root = PathBuf::from(std::env::var_os("FIGCRAFT_POINT_TEST_COPY").unwrap());
    let mut u = Harness::new(Session::empty());
    u.app.set_design_folder(root.parent().unwrap().to_owned());
    u.app.session.execute("file.open", &json!({"path":root.join("Project.figcraft")})).unwrap();
    u.app.ui.home = false;
    for _ in 0..6 {
        u.frame(vec![]);
    }
    let ds = u.app.session.ds().unwrap();
    let boards: Vec<_> = ds
        .doc
        .nodes()
        .filter_map(|n| {
            let raw = n.plugin_data.get("figcraft.codePreview")?;
            let file = serde_json::from_str::<Value>(raw).ok()?["file"].as_str()?.to_owned();
            Some((file, n.id, n.parent?))
        })
        .collect();
    assert_eq!(boards.len(), 485);
    let mut heading = None;
    for stem in ["V2Desktop", "EditDesktop", "InterestDesktop", "V2CertsDesktop", "V2Empty", "V2HistoryDesktop"] {
        let (_, id, page) = boards.iter().find(|(name, _, _)| *name == format!("{stem}.dc.html")).unwrap();
        u.app.session.execute("page.select", &json!({"id":page})).unwrap();
        let b = u.app.session.doc().unwrap().world_bounds(*id).unwrap();
        u.app.run("view.set", json!({"zoom":1,"cx":b.x0+240.,"cy":b.y0+180.}));
        for _ in 0..3 {
            u.frame(vec![]);
        }
        let pos = u.app.to_screen(b.x0 + 200., b.y0 + 150.);
        u.frame(vec![Event::PointerMoved(pos)]);
        key(&mut u, Key::C, Modifiers::SHIFT);
        u.frame(vec![]);
        wait(&mut u);
        let state = &u.app.ui.agent_comment;
        let rows = state.map["nodes"].as_array().unwrap_or_else(|| panic!("no nodes {stem}"));
        let target =
            rows.iter().find(|n| n["component"] == "SharedPanel17" && heading.as_ref().map_or(n["id"] == 15, |h: &Value| h == &n["text"])).unwrap();
        heading = Some(target["text"].clone());
        assert_eq!(target["count"], 6);
        let point = state.bounds(&u.app, target).center();
        let target_id = target["id"].clone();
        assert!(u.app.canvas.rect.contains(point), "{stem} {point:?}");
        click(&mut u, point);
        let state = &u.app.ui.agent_comment;
        assert_eq!(state.selected.as_ref().unwrap()["id"], target_id, "{stem}");
        assert!(!state.all);
        assert!(state.selected.as_ref().unwrap()["detaches"] == true);
        let before = u.frame_output(vec![]);
        let has = |label: &str| before.shapes.iter().any(|s| matches!(&s.shape,egui::epaint::Shape::Text(t) if t.galley.text()==label));
        assert!(has("@Agents") && has("Send to Agents"));
        for label in ["SharedPanel17", "Only here", "All 6", "Detach and apply", "Agent Comment"] {
            assert!(!has(label));
        }
        let page = root.join(format!("src/pages/{stem}.tsx"));
        let shared = root.join("src/components/shared.tsx");
        let original = std::fs::read(&page).unwrap();
        let master = std::fs::read(&shared).unwrap();
        let mut s = std::mem::take(&mut u.app.ui.agent_comment);
        s.proposal(&u.app, &u.ctx, &json!({"scope":"ask","edits":{"fontSize":"32px"}})).unwrap();
        assert!(s.ask_scope);
        u.app.ui.agent_comment = s;
        button(&mut u, "All 6");
        wait(&mut u);
        assert!(u.app.ui.agent_comment.all && u.app.ui.agent_comment.images.is_some());
        button(&mut u, "Change scope");
        button(&mut u, "Only here");
        wait(&mut u);
        assert!(!u.app.ui.agent_comment.all && u.app.ui.agent_comment.images.is_some());
        assert!(std::fs::read(&page).unwrap() == original);
        button(&mut u, "Detach and apply");
        wait(&mut u);
        assert!(u.app.ui.agent_comment.receipt.is_some());
        assert!(std::fs::read(&page).unwrap() != original && std::fs::read(&shared).unwrap() == master);
        button(&mut u, "Undo");
        wait(&mut u);
        assert!(std::fs::read(&page).unwrap() == original && std::fs::read(&shared).unwrap() == master);
        assert!(!u.app.ui.agent_comment.active());
        eprintln!("{stem}: minimal UI, both previews, explicit detach, apply, undo passed");
    }
}

#[test]
fn switch_recipient_preserves_the_draft_without_sending() {
    let mut s = Session::new();
    s.execute("node.create", &json!({"type":"rectangle","x":80,"y":80,"width":180,"height":120})).unwrap();
    let mut u = Harness::new(s);
    u.app.run("view.set", json!({"cx":150,"cy":150,"zoom":1}));
    u.frame(vec![]);
    let p = u.app.to_screen(150., 150.);
    key(&mut u, Key::C, Modifiers::NONE);
    click(&mut u, p);
    u.frame(vec![Event::Paste("เปลี่ยนสี".into())]);
    let draft = u.app.ui.comments.draft.clone().unwrap();
    assert_eq!(draft.2, "เปลี่ยนสี");
    button(&mut u, "Send to Agents");
    assert!(u.app.ui.agent_comment.selected.is_some());
    assert_eq!(u.app.ui.agent_comment.prompt, draft.2);
    assert!(u.app.ui.comments.draft.is_none());
    assert!(u.app.ui.agent_comment.pending.is_none());
    button(&mut u, "Send to Agents");
    assert!(!u.app.ui.agent_comment.active());
    assert_eq!(u.app.ui.comments.draft, Some(draft));
    assert!(u.app.session.doc().unwrap().comments.is_empty());
    key(&mut u, Key::Escape, Modifiers::NONE);
    crate::comments::start_draft_on(&mut u.app, 360., 330., Some([12., 18.]));
    u.app.ui.comments.draft.as_mut().unwrap().2 = "test".to_owned();
    button(&mut u, "Send to Agents");
    u.frame(vec![]);
    assert_eq!(u.app.ui.comments.draft, Some((360., 330., "test".to_owned())));
    assert_eq!(u.app.ui.comments.draft_area, Some([12., 18.]));
    assert!(u.app.session.doc().unwrap().comments.is_empty());
}

#[test]
fn explicit_scope_skips_the_question_and_ambiguous_edits_cannot_apply() {
    let mut u = Harness::new(Session::new());
    let mut s = State { document: document(&u.app), selected: Some(json!({"count":6})), ..State::default() };
    for scope in ["one", "all", "ask"] {
        s.proposal(&u.app, &u.ctx, &json!({"scope":scope,"edits":{"width":"360px"}})).unwrap();
        assert_eq!(s.ask_scope, scope == "ask");
        if s.ask_scope {
            assert!(s.apply(&mut u.app, &u.ctx).is_err());
        } else {
            assert_eq!(s.all, scope == "all");
        }
    }
}

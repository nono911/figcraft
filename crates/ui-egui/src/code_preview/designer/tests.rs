use super::{
    Designer,
    canvas::{Canvas, CanvasEvent, CanvasMode},
    model::Node,
};
use egui::{Color32, ColorImage, Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, TextureHandle, TextureOptions, vec2};
use serde_json::{Value, json};

struct Harness {
    ctx: Context,
    canvas: Canvas,
    data: Value,
    nodes: Vec<Node>,
    selected: Option<u64>,
    selection: Vec<u64>,
    mode: CanvasMode,
    texture: TextureHandle,
    time: f64,
}

impl Harness {
    fn new() -> Self {
        let ctx = Context::default();
        let texture = ctx.load_texture("designer_test", ColorImage::filled([400, 300], Color32::WHITE), TextureOptions::NEAREST);
        let data = json!({
            "width":400,"height":300,"revision":"a",
            "nodes":[
                {"id":1,"tag":"body","rect":[0,0,400,300],"canStyle":false},
                {"id":2,"tag":"div","parent":1,"rect":[10,10,120,50],"canMove":true,"canStyle":true,"computed":{"width":"120px","height":"50px"}},
                {"id":3,"tag":"p","parent":1,"text":"Target","rect":[10,80,120,50],"canMove":true},
                {"id":4,"tag":"section","parent":1,"rect":[150,20,220,180],"canMove":true},
                {"id":5,"tag":"div","parent":1,"rect":[10,200,50,35],"canMove":true,"canStyle":true,"computed":{"position":"absolute","left":"10px","top":"200px"}}
            ]
        });
        let nodes = Node::parse(&data);
        Self { ctx, canvas: Default::default(), data, nodes, selected: None, selection: Vec::new(), mode: CanvasMode::Responsive, texture, time: 0.0 }
    }

    fn frame(&mut self, events: Vec<Event>) -> CanvasEvent {
        self.frame_modifiers(events, Modifiers::NONE)
    }

    fn frame_modifiers(&mut self, mut events: Vec<Event>, modifiers: Modifiers) -> CanvasEvent {
        self.time += 0.02;
        events.insert(0, Event::ModifiersChanged(modifiers));
        let input =
            RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(self.time), events, ..Default::default() };
        let mut event = CanvasEvent::default();
        let mut output = self.ctx.run_ui(input, |ui| {
            event = self.canvas.draw(ui, Some(&self.texture), &self.data, &self.nodes, &self.selection, self.mode, true, None);
        });
        output.textures_delta.clear();
        if event.clear_selection {
            self.selection.clear();
        }
        if let Some(id) = event.selected {
            if event.extend_selection && self.selection.contains(&id) {
                self.selection.retain(|selected| *selected != id);
            } else {
                if !event.extend_selection {
                    self.selection.clear();
                }
                self.selection.push(id);
            }
        }
        self.selected = self.selection.last().copied();
        event
    }

    fn screen(&self, x: f32, y: f32) -> Pos2 {
        let board = self.canvas.board.expect("board drawn");
        board.min + vec2(x, y) * (board.width() / 400.0)
    }

    fn press(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    fn click(&mut self, x: f32, y: f32) {
        let pos = self.screen(x, y);
        self.frame(vec![Event::PointerMoved(pos), Self::press(pos, true)]);
        self.frame(vec![Self::press(pos, false)]);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) -> Value {
        self.frame(vec![Event::PointerMoved(from), Self::press(from, true)]);
        let during = self.frame(vec![Event::PointerMoved(to)]);
        assert!(during.action.is_none(), "a drag prematurely edited the source");
        assert!(self.canvas.dragging(), "interactive drag did not start");
        self.frame(vec![Self::press(to, false)]).action.expect("release submitted an edit")
    }
}

#[test]
fn designer_pointer_resize_updates_css_on_release() {
    let mut h = Harness::new();
    h.frame(vec![]);
    h.click(50.0, 35.0);
    assert_eq!(h.selected, Some(2));
    let from = h.screen(130.0, 60.0);
    let to = h.screen(170.0, 85.0);
    let action = h.drag(from, to);
    assert_eq!(action["kind"], "style");
    assert_eq!(action["id"], 2);
    let value = |key: &str| action["values"][key].as_str().unwrap().trim_end_matches("px").parse::<f32>().unwrap();
    assert!(value("width") > 120.0);
    assert!(value("height") > 50.0);
}

#[test]
fn designer_pointer_drop_reorders_and_reparents() {
    let mut h = Harness::new();
    h.frame(vec![]);
    let from = h.screen(50.0, 30.0);
    let after = h.screen(50.0, 125.0);
    let action = h.drag(from, after);
    assert_eq!(action, json!({"kind":"move","id":2,"target":3,"position":"after"}));

    let inside = h.screen(200.0, 100.0);
    let action = h.drag(from, inside);
    assert_eq!(action, json!({"kind":"move","id":2,"target":4,"position":"inside"}));
}

#[test]
fn designer_pointer_moves_absolute_element_with_css_offsets() {
    let mut h = Harness::new();
    h.frame(vec![]);
    let from = h.screen(35.0, 215.0);
    let to = h.screen(75.0, 250.0);
    let action = h.drag(from, to);
    assert_eq!(action["kind"], "style");
    assert_eq!(action["id"], 5);
    assert_eq!(action["values"]["left"], "50.0px");
    assert_eq!(action["values"]["top"], "235.0px");
}

fn react_result() -> Value {
    json!({
        "react":true, "source":"src/pages/Example.tsx", "file":"Example.dc.html",
        "revision":"a", "selected":7, "width":400, "height":300,
        "tokens":{"--primary":"#0150a0"},
        "shared":{"Button":{"border-radius":"4px"}},
        "nodes":[{"id":7,"tag":"button","component":"Button","line":42,"rect":[10,10,120,40],
            "props":{"title":"","variant":"original","size":"original","default variant":"original","default size":"original"},"text":"Buy","style":{"width":"120px"}},
            {"id":8,"tag":"div","rect":[10,80,60,40]}]
    })
}

#[test]
fn designer_react_independent_drafts_survive_submitting_a_prop() {
    let mut designer = Designer::default();
    let mut data = react_result();
    designer.sync(&Node::parse(&data), &data);
    // Empty strings are valid editable props. Scope-specific changes all coexist.
    designer.draft.props.values.insert("title".into(), "Buy now".into());
    designer.draft.props.values.insert("variant".into(), "primary".into());
    designer.draft.props.values.insert("default variant".into(), "secondary".into());
    designer.draft.style.values.insert("width".into(), "150px".into());
    designer.draft.shared.values.insert("border-radius".into(), "8px".into());
    designer.draft.tokens.values.insert("--primary".into(), "#ffffff".into());
    designer.draft.text = Some("Order".into());
    let edit = designer.draft.property_action("variant").unwrap();
    assert_eq!(edit, json!({"kind":"prop","id":7,"name":"variant","value":"primary"}));
    designer.submitted = Some(edit);
    designer.complete_submission(true);
    data["nodes"][0]["props"]["variant"] = json!("primary");
    data["revision"] = json!("b");
    designer.sync(&Node::parse(&data), &data);
    assert!(designer.draft.property_action("variant").is_none());
    assert_eq!(designer.draft.property_action("title").unwrap()["value"], "Buy now");
    assert_eq!(
        designer.draft.property_action("default variant").unwrap(),
        json!({"kind":"prop","id":7,"name":"default variant","value":"secondary"})
    );
    assert_eq!(designer.draft.style_action().unwrap()["values"]["width"], "150px");
    assert_eq!(designer.draft.shared_action().unwrap(), json!({"kind":"shared","id":7,"values":{"border-radius":"8px"}}));
    assert_eq!(designer.draft.token_action("--primary").unwrap(), json!({"kind":"token","id":7,"name":"--primary","value":"#ffffff"}));
    assert_eq!(designer.draft.text_action().unwrap()["value"], "Order");
    assert!(designer.dirty());
}

#[test]
fn designer_react_failed_submission_keeps_draft_and_blocks_selection() {
    let mut designer = Designer::default();
    let data = react_result();
    let nodes = Node::parse(&data);
    designer.sync(&nodes, &data);
    designer.draft.props.values.insert("size".into(), "large".into());
    designer.submitted = designer.draft.property_action("size");
    designer.complete_submission(false);
    designer.sync(&nodes, &data);
    assert!(!designer.select(&nodes, Some(8)));
    assert_eq!(designer.selected, Some(7));
    assert_eq!(designer.draft.property_action("size").unwrap()["value"], "large");
    designer.draft = super::Draft::from_node(Some(&nodes[0]), &designer.react);
    assert!(designer.select(&nodes, Some(8)));
}

#[test]
fn repository_class_and_module_drafts_are_independent() {
    let mut data = react_result();
    data["repository"] = json!(true);
    data["nodes"][0]["className"] = json!("px-4");
    data["nodes"][0]["module"] = json!({"source":"Button.module.css","selector":".button","values":{"color":"red"}});
    data["nodes"][0]["scope"] = json!("shared");
    let nodes = Node::parse(&data);
    let mut designer = Designer::default();
    designer.sync(&nodes, &data);
    designer.draft.class_name = Some("px-8".into());
    designer.draft.module.values.insert("color".into(), "blue".into());
    designer.submitted = designer.draft.class_action();
    designer.complete_submission(true);
    data["nodes"][0]["className"] = json!("px-8");
    data["revision"] = json!("b");
    designer.sync(&Node::parse(&data), &data);
    assert!(!designer.draft.class_changed());
    assert_eq!(designer.draft.module_action(), Some(json!({"kind":"module","id":7,"values":{"color":"blue"}})));
    assert!(designer.dirty());
    assert!(!designer.select(&nodes, Some(8)));
    designer.discard_draft();
    assert!(!designer.dirty());
}

#[test]
fn repository_interact_click_uses_viewport_coordinates_without_selecting() {
    let mut h = Harness::new();
    h.canvas.interactive(true);
    h.frame(vec![]);
    let at = h.screen(50.0, 35.0);
    h.frame(vec![Event::PointerMoved(at), Harness::press(at, true)]);
    let event = h.frame(vec![Harness::press(at, false)]);
    assert_eq!(event.selected, None);
    let action = event.action.expect("interaction click");
    assert_eq!(action["kind"], "click");
    assert!((action["x"].as_f64().unwrap() - 50.0).abs() < 0.1);
    assert!((action["y"].as_f64().unwrap() - 35.0).abs() < 0.1);
}

#[test]
fn repository_library_drop_uses_canvas_target() {
    use super::model::LibraryItem;
    let mut h = Harness::new();
    h.frame(vec![]);
    let from = Pos2::new(1.0, 1.0);
    let to = h.screen(200.0, 100.0);
    h.frame(vec![Event::PointerMoved(from), Harness::press(from, true)]);
    egui::DragAndDrop::set_payload(&h.ctx, LibraryItem { name: "Badge".into(), source: "src/Badge.tsx".into() });
    let preview = h.frame(vec![Event::PointerMoved(to)]);
    assert!(preview.action.is_none(), "hover must not edit source");
    let result = h.frame(vec![Harness::press(to, false)]);
    assert_eq!(result.action, Some(json!({"kind":"insert","id":4,"name":"Badge","source":"src/Badge.tsx","position":"inside"})));
}

#[test]
fn advanced_canvas_drag_from_library_widget_to_unselected_container() {
    // Drive the entire Designer over several egui frames. A drop must hit the destination
    // even when the library's click-to-insert selection points elsewhere.
    for unified in [false, true] {
        let mut h = Harness::new();
        advanced_mode(&mut h.data, unified);
        h.data["react"] = json!(true);
        h.data["file"] = json!("src/App.tsx");
        if !unified {
            h.data["route"] = json!("/");
        }
        h.data["library"] = json!([{"name":"Badge","source":"src/Badge.tsx"}]);
        let mut designer = Designer { show_library: true, ..Default::default() };
        let mut tick = 0;
        let mut frame = |designer: &mut Designer, events: Vec<Event>| {
            tick += 1;
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0))),
                time: Some(tick as f64 / 60.0),
                events,
                ..Default::default()
            };
            let mut action = None;
            let mut output = h.ctx.run_ui(raw, |ui| {
                action = designer.draw(ui, Some(&h.texture), &h.data, false, None);
            });
            output.textures_delta.clear();
            let badge = output.shapes.iter().find_map(|item| match &item.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == "Badge" => Some(text.pos + vec2(9.0, 7.0)),
                _ => None,
            });
            (action, badge)
        };
        frame(&mut designer, vec![]);
        let from = frame(&mut designer, vec![]).1.expect("library button");
        let board = designer.canvas.board.unwrap();
        let to = board.min + vec2(220.0, 100.0) * (board.width() / 400.0);
        assert_eq!(designer.selected, Some(1));
        for events in [
            vec![Event::PointerMoved(from)],
            vec![Harness::press(from, true)],
            vec![Event::PointerMoved(from + vec2(14.0, 2.0))],
            vec![Event::PointerMoved(to)],
        ] {
            assert_eq!(frame(&mut designer, events).0, None);
        }
        let action = frame(&mut designer, vec![Harness::press(to, false)]).0.unwrap();
        assert_eq!(action["kind"], "insert");
        assert_eq!(action["name"], "Badge");
        assert_eq!(action["position"], "inside");
        assert_eq!(action["id"], 4);
    }
}

#[test]
fn overview_zoom_preserves_drag_space_in_small_selections() {
    use super::geometry::Handle;
    for (width, height, handles) in [(41., 6., 2), (9., 38., 2), (7., 7., 0), (120., 50., 8)] {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(width, height));
        assert_eq!(Handle::visible(rect).count(), handles);
        assert_eq!(Handle::at(rect, rect.center()), None);
        for handle in Handle::visible(rect) {
            assert_eq!(Handle::at(rect, handle.point(rect)), Some(handle));
        }
    }
}

#[test]
fn advanced_canvas_handles_resize_all_eight_directions_on_release() {
    use super::geometry::Handle;
    let original = Rect::from_min_size(Pos2::new(10.0, 10.0), vec2(120.0, 50.0));
    for unified in [false, true] {
        for handle in Handle::ALL {
            let mut h = Harness::new();
            advanced_mode(&mut h.data, unified);
            h.mode = CanvasMode::Freeform;
            h.frame(vec![]);
            h.click(50.0, 35.0);
            let at = handle.point(original);
            let outward = vec2(f32::from(handle.0) * 24.0, f32::from(handle.1) * 24.0);
            let target = at + outward;
            let action = h.drag(h.screen(at.x, at.y), h.screen(target.x, target.y));
            assert_eq!(action["kind"], "styles");
            let values = &action["edits"][0]["values"];
            let read = |key: &str| values[key].as_str().and_then(|v| v.strip_suffix("px")).and_then(|v| v.parse::<f32>().ok());
            if handle.0 != 0 {
                assert!(read("width").unwrap() > original.width(), "{handle:?}: {values}");
            } else {
                assert!(values.get("width").is_none(), "{handle:?}: {values}");
            }
            if handle.1 != 0 {
                assert!(read("height").unwrap() > original.height(), "{handle:?}: {values}");
            } else {
                assert!(values.get("height").is_none(), "{handle:?}: {values}");
            }
            if handle.0 < 0 {
                assert!(read("left").unwrap() < 0.0, "{handle:?}: {values}");
            }
            if handle.1 < 0 {
                assert!(read("top").unwrap() < 0.0, "{handle:?}: {values}");
            }
        }
    }
}

#[test]
fn advanced_canvas_multi_selection_drag_is_atomic_and_snaps() {
    for unified in [false, true] {
        let mut h = Harness::new();
        advanced_mode(&mut h.data, unified);
        h.mode = CanvasMode::Freeform;
        h.frame(vec![]);
        h.click(50.0, 35.0);
        let p = h.screen(50.0, 100.0);
        let modifier = Modifiers::SHIFT;
        for pressed in [true, false] {
            h.frame_modifiers(
                vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: modifier }],
                modifier,
            );
        }
        assert_eq!(h.selection, [2, 3]);
        // The pointer approaches the next sibling's left edge closely; the
        // selected group's right edge aligns exactly at that edge.
        let from = h.screen(50.0, 35.0);
        let to = h.screen(68.0, 35.0);
        let action = h.drag(from, to);
        assert_eq!(action["kind"], "styles");
        let edits = action["edits"].as_array().unwrap();
        assert_eq!(edits.len(), 2);
        for edit in edits {
            assert_eq!(edit["values"]["position"], "relative");
            assert_eq!(edit["values"]["left"], "20.0px");
        }
    }
}

#[test]
fn repository_selection_toggles_and_tracks_remapped_primary() {
    let mut data = react_result();
    data["repository"] = json!(true);
    let nodes = Node::parse(&data);
    let mut designer = Designer::default();
    designer.sync(&nodes, &data);
    assert!(designer.select_with(&nodes, Some(8), true));
    assert_eq!(designer.selection, [7, 8]);
    assert_eq!(designer.selected, Some(8));
    assert!(designer.select_with(&nodes, Some(8), true));
    assert_eq!(designer.selection, [7]);
    assert_eq!(designer.selected, Some(7));
    data["revision"] = json!("b");
    data["selection"] = json!([7, 8]);
    data["selected"] = json!(8);
    designer.sync(&nodes, &data);
    assert_eq!(designer.selection, [7, 8]);
    assert_eq!(designer.selected, Some(8));
}

#[test]
fn repository_layout_guard_blocks_unsafe_direct_geometry() {
    let mut h = Harness::new();
    h.data["repository"] = json!(true);
    h.mode = CanvasMode::Freeform;
    h.nodes[1].can_layout = false;
    h.frame(vec![]);
    h.click(50.0, 35.0);
    let from = h.screen(50.0, 35.0);
    let to = h.screen(75.0, 50.0);
    h.frame(vec![Event::PointerMoved(from), Harness::press(from, true)]);
    let during = h.frame(vec![Event::PointerMoved(to)]);
    assert!(!h.canvas.dragging());
    assert!(during.action.is_none());
    assert!(h.frame(vec![Harness::press(to, false)]).action.is_none());
}

#[test]
fn repository_batch_style_submission_retains_different_unsaved_fields() {
    let mut data = react_result();
    data["repository"] = json!(true);
    let nodes = Node::parse(&data);
    let mut designer = Designer::default();
    designer.sync(&nodes, &data);
    designer.draft.style.values.insert("width".into(), "150px".into());
    designer.draft.style.values.insert("color".into(), "red".into());
    designer.submitted = Some(json!({"kind":"styles","id":7,"ids":[7,8],"edits":[
        {"id":8,"values":{"color":"red"}}, {"id":7,"values":{"width":"150px"}}
    ]}));
    designer.complete_submission(true);
    data["revision"] = json!("b");
    data["nodes"][0]["style"]["width"] = json!("150px");
    designer.sync(&Node::parse(&data), &data);
    assert_eq!(designer.draft.style_action().unwrap()["values"], json!({"color":"red"}));
}

#[test]
fn repository_freeform_drag_picks_child_from_initial_root_selection() {
    let mut h = Harness::new();
    h.data["repository"] = json!(true);
    h.mode = CanvasMode::Freeform;
    h.nodes[0].can_layout = true;
    h.selection = vec![1];
    h.selected = Some(1);
    h.frame(vec![]);
    let action = h.drag(h.screen(50.0, 35.0), h.screen(90.0, 45.0));
    assert_eq!(action["id"], 2);
    assert_eq!(action["edits"][0]["values"]["position"], "relative");
}

fn advanced_mode(data: &mut Value, unified: bool) {
    data["react"] = json!(true);
    if unified {
        data["unified"] = json!(true);
    } else {
        data["repository"] = json!(true);
    }
}

#[test]
fn unified_responsive_pointer_drop_preserves_board_source_actions() {
    let mut h = Harness::new();
    advanced_mode(&mut h.data, true);
    h.frame(vec![]);
    let from = h.screen(50.0, 30.0);
    let inside = h.screen(200.0, 100.0);
    assert_eq!(h.drag(from, inside), json!({"kind":"move","id":2,"ids":[2],"target":4,"position":"inside"}));
}

#[test]
fn unified_canvas_keeps_adapted_props_and_token_drafts() {
    let mut data = react_result();
    advanced_mode(&mut data, true);
    data["tokenNames"] = json!(["--primary", "--shape"]);
    let mut designer = Designer::default();
    designer.sync(&Node::parse(&data), &data);
    assert!(designer.react.canvas_tools());
    assert!(!designer.react.repository);
    assert_eq!(designer.react.token_names, ["--primary", "--shape"]);
    designer.draft.props.values.insert("default variant".into(), "primary".into());
    designer.draft.shared.values.insert("border-radius".into(), "12px".into());
    designer.draft.tokens.values.insert("--primary".into(), "#000000".into());
    let action = designer.draft.shared_action().unwrap();
    designer.track_submission(&action);
    designer.complete_submission(true);
    data["shared"]["Button"]["border-radius"] = json!("12px");
    data["revision"] = json!("b");
    designer.sync(&Node::parse(&data), &data);
    assert!(designer.draft.shared_action().is_none());
    assert_eq!(designer.draft.property_action("default variant").unwrap()["value"], "primary");
    assert_eq!(designer.draft.token_action("--primary").unwrap()["value"], "#000000");
}

#[test]
fn unified_board_controls_and_shared_definition_navigation() {
    let mut h = Harness::new();
    advanced_mode(&mut h.data, true);
    h.data["file"] = json!("example.dc.html");
    h.data["nodes"][0]["component"] = json!("Card");
    h.data["nodes"][0]["canEditShared"] = json!(true);
    h.data["nodes"][0]["canSharedStyle"] = json!(false);
    h.data["nodes"][0]["scope"] = json!("instance");
    let mut designer = Designer::default();
    h.ctx.enable_accesskit();
    let mut tick = 0;
    let mut frame = |designer: &mut Designer, data: &Value, events: Vec<Event>| {
        tick += 1;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0))),
            time: Some(tick as f64 / 60.0),
            events,
            ..Default::default()
        };
        let mut action = None;
        let mut output = h.ctx.run_ui(raw, |ui| {
            action = designer.draw(ui, Some(&h.texture), data, false, None);
        });
        output.textures_delta.clear();
        let mut labels: std::collections::HashMap<String, Pos2> = output
            .shapes
            .iter()
            .filter_map(|item| match &item.shape {
                egui::epaint::Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos + vec2(6.0, 5.0))),
                _ => None,
            })
            .collect();
        for (_, node) in output.platform_output.accesskit_update.unwrap().nodes {
            if let (Some(label), Some(b)) = (node.label(), node.bounds()) {
                labels.insert(label.to_owned(), Pos2::new((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0));
            }
        }
        (action, labels)
    };
    let data = &mut h.data;
    frame(&mut designer, data, vec![]);
    let (_, labels) = frame(&mut designer, data, vec![]);
    for label in ["Freeform", "Responsive", "Layer actions", "Library", "Present", "More actions", "Close designer", "Edit shared", "Auto layout"] {
        assert!(labels.contains_key(label), "expected {label}");
    }
    for label in ["Interact", "Route", "Mobile", "Close repository", "Shared component styles", "Back to board"] {
        assert!(!labels.contains_key(label), "unexpected {label}");
    }
    assert!(designer.automation_geometry()["viewport"].is_array());

    for (menu, item) in [("More actions", "Update cover"), ("Layer actions", "Group")] {
        assert!(!labels.contains_key(item));
        let at = labels[menu];
        frame(&mut designer, data, vec![Event::PointerMoved(at), Harness::press(at, true)]);
        frame(&mut designer, data, vec![Harness::press(at, false)]);
        let (_, open) = frame(&mut designer, data, vec![]);
        assert!(open.contains_key(item), "missing {item} in {menu}");
        frame(&mut designer, data, vec![Harness::press(at, true)]);
        frame(&mut designer, data, vec![Harness::press(at, false)]);
        frame(&mut designer, data, vec![]);
    }
    let freeform = labels["Freeform"];
    frame(&mut designer, data, vec![Event::PointerMoved(freeform), Harness::press(freeform, true)]);
    frame(&mut designer, data, vec![Harness::press(freeform, false)]);
    assert_eq!(designer.canvas_mode, CanvasMode::Freeform);

    let (_, labels) = frame(&mut designer, data, vec![]);
    let at = labels["Edit shared"];
    frame(&mut designer, data, vec![Event::PointerMoved(at), Harness::press(at, true)]);
    let (action, _) = frame(&mut designer, data, vec![Harness::press(at, false)]);
    assert_eq!(action, Some(json!({"kind":"editShared","id":1,"revision":"a"})));

    data["componentEditing"] = json!("Card");
    data["selected"] = json!(2);
    designer.complete_submission(true);
    frame(&mut designer, data, vec![]);
    let (_, labels) = frame(&mut designer, data, vec![]);
    assert_eq!(designer.selected, Some(2));
    assert!(labels.contains_key("Back to board"));
    assert!(!labels.contains_key("Present"));
    assert!(!labels.contains_key("Update cover"));
    let at = labels["Back to board"];
    frame(&mut designer, data, vec![Event::PointerMoved(at), Harness::press(at, true)]);
    let (action, _) = frame(&mut designer, data, vec![Harness::press(at, false)]);
    assert_eq!(action, Some(json!({"kind":"backToBoard","revision":"a"})));
}

#[test]
fn legacy_react_without_unified_flag_uses_legacy_canvas() {
    let mut data = react_result();
    data["unified"] = json!(false);
    let mut designer = Designer::default();
    designer.sync(&Node::parse(&data), &data);
    assert!(!designer.react.canvas_tools());
    data["unified"] = json!(true);
    designer.sync(&Node::parse(&data), &data);
    assert!(designer.react.canvas_tools());
    data["react"] = json!(false);
    designer.sync(&Node::parse(&data), &data);
    assert!(!designer.react.canvas_tools());
}

#[test]
fn unified_focused_canvas_nudges_in_freeform_mode() {
    let mut h = Harness::new();
    advanced_mode(&mut h.data, true);
    h.mode = CanvasMode::Freeform;
    h.frame(vec![]);
    h.click(50.0, 35.0);
    let modifiers = Modifiers::SHIFT;
    let event =
        h.frame_modifiers(vec![Event::Key { key: egui::Key::ArrowRight, physical_key: None, pressed: true, repeat: false, modifiers }], modifiers);
    let action = event.action.expect("keyboard nudge submitted geometry");
    assert_eq!(action["kind"], "styles");
    assert_eq!(action["edits"][0]["id"], 2);
    assert_eq!(action["edits"][0]["values"]["left"], "10.0px");
}

#[test]
fn source_toolbar_keeps_named_controls_on_one_row_at_each_breakpoint() {
    for unified in [true, false] {
        let mut h = Harness::new();
        h.ctx.enable_accesskit();
        advanced_mode(&mut h.data, unified);
        h.data["file"] = json!("long-file-name".repeat(30));
        h.data["route"] = json!("/a/very/long/route".repeat(20));
        let mut designer = Designer::default();
        designer.sync(&Node::parse(&h.data), &h.data);
        for width in [320, 420, 509, 510, 703, 704, 999, 1000, 1440] {
            let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width as f32, 640.0))), ..Default::default() };
            let mut output = h.ctx.run_ui(raw, |ui| {
                designer.toolbar(ui, &h.data, true, false, true);
            });
            output.textures_delta.clear();
            let mut buttons: Vec<_> = output
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .into_iter()
                .filter(|(_, n)| n.role() == egui::accesskit::Role::Button)
                .map(|(_, n)| (n.label().unwrap().to_owned(), n.bounds().unwrap()))
                .collect();
            buttons.sort_by(|a, b| a.1.x0.total_cmp(&b.1.x0));
            let has = |label: &str| buttons.iter().any(|(name, _)| name == label);
            for name in ["More actions", "Freeform", "Responsive", "Developer Mode", if unified { "Present" } else { "Interact" }] {
                assert!(has(name), "missing {name} at {width}");
            }
            assert_eq!(has("Zoom in"), width >= 704);
            assert_eq!(has("Undo"), width >= 510);
            let mut end = 0.0;
            for (name, rect) in &buttons {
                assert!(rect.x0 >= end && rect.x1 <= f64::from(width) && rect.y1 <= 36.0, "bad position for {name} at {width}: {buttons:?}");
                end = rect.x1;
            }
        }
    }
}

#[test]
fn mixed_text_run_edit_selects_owner_and_submits_only_that_run() {
    let mut h = Harness::new();
    h.data["nodes"] = json!([
        {"id":1,"tag":"body","rect":[0,0,400,300]},
        {"id":2,"parent":1,"tag":"p","rect":[20,20,250,50],"canText":false,"textRuns":[
            {"index":0,"text":"Hello","rects":[[20,20,55,20]],"bound":false},
            {"index":1,"text":"วันที่","rects":[[110,20,55,20]],"bound":true},
            {"index":2,"text":"world","rects":[[20,45,50,20]],"bound":false}
        ]},
        {"id":3,"parent":2,"tag":"span","rect":[75,20,35,20]}
    ]);
    h.nodes = Node::parse(&h.data);
    h.frame(vec![]);
    h.click(30.0, 55.0);
    assert_eq!(h.selected, Some(2));
    assert!(!h.canvas.editing_text());
    h.click(30.0, 55.0);
    assert!(h.canvas.editing_text());
    h.frame(vec![]);
    let key = |key, modifiers| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
    // Native text edit handles selecting an individual character and replacing it.
    h.frame(vec![key(egui::Key::Home, Modifiers::NONE)]);
    h.frame_modifiers(vec![key(egui::Key::ArrowRight, Modifiers::SHIFT)], Modifiers::SHIFT);
    h.frame(vec![Event::Text("ช".into())]);
    let action = h.frame(vec![key(egui::Key::Enter, Modifiers::NONE)]).action;
    assert_eq!(action, Some(json!({"kind":"text","id":2,"run":2,"value":"ชorld","revision":"a"})));
    assert!(!h.canvas.editing_text());
}

#[test]
fn native_text_run_mouse_drag_selects_part_of_bound_value() {
    let mut h = Harness::new();
    h.data["nodes"] = json!([
        {"id":1,"tag":"body","rect":[0,0,400,300]},
        {"id":2,"parent":1,"tag":"p","rect":[20,20,250,50],"canText":false,"computed":{"font-size":"20px"},"textRuns":[
            {"index":4,"text":"WWWW","rects":[[20,20,100,26]],"bound":true}
        ]}
    ]);
    h.nodes = Node::parse(&h.data);
    h.frame(vec![]);
    h.click(28.0, 32.0);
    h.click(28.0, 32.0);
    h.frame(vec![]);
    assert!(h.canvas.editing_text());
    h.time += 0.6;
    let from = h.screen(22.0, 30.0);
    let to = h.screen(40.0, 30.0);
    h.frame(vec![Event::PointerMoved(from), Harness::press(from, true)]);
    h.frame(vec![Event::PointerMoved(to)]);
    h.frame(vec![Harness::press(to, false)]);
    h.frame(vec![Event::Text("a".into())]);
    let enter = Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    assert_eq!(h.frame(vec![enter]).action, Some(json!({"kind":"text","id":2,"run":4,"value":"aWWW","revision":"a"})));
}

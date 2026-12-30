//! Drive the real sidebars with pointer events. Imported fixture data is
//! supplied by the local QA run and is never compiled into the application.
use super::{Designer, Node};
use egui::{Color32, ColorImage, Context, Event, PointerButton, Pos2, RawInput, Rect, TextureHandle, TextureOptions, vec2};
use serde_json::{Value, json};
use std::collections::HashMap;

struct Surface {
    ctx: Context,
    texture: TextureHandle,
    designer: Designer,
    tick: usize,
    labels: HashMap<String, Pos2>,
}
impl Surface {
    fn new() -> Self {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let texture = ctx.load_texture("source", ColorImage::filled([32, 32], Color32::WHITE), TextureOptions::NEAREST);
        Self { ctx, texture, designer: Designer::default(), tick: 0, labels: HashMap::new() }
    }

    fn draw(&mut self, data: &Value, events: Vec<Event>) -> Option<Value> {
        self.tick += 1;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            time: Some(self.tick as f64 / 30.),
            events,
            ..Default::default()
        };
        let mut action = None;
        let mut out = self.ctx.run_ui(raw, |ui| {
            let edit = self.designer.draw(ui, Some(&self.texture), data, false, None);
            if edit.is_some() {
                action = edit;
            }
        });
        out.textures_delta.clear();
        self.labels = out
            .shapes
            .iter()
            .filter_map(|item| match &item.shape {
                egui::epaint::Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos + vec2(5., 5.))),
                _ => None,
            })
            .collect();
        for (_, node) in out.platform_output.accesskit_update.unwrap().nodes {
            if let (Some(name), Some(b)) = (node.label(), node.bounds()) {
                self.labels.insert(name.to_owned(), Pos2::new((b.x0 + b.x1) as f32 / 2., (b.y0 + b.y1) as f32 / 2.));
            }
        }
        action
    }

    fn click(&mut self, data: &Value, name: &str) -> Option<Value> {
        let p = *self.labels.get(name).unwrap_or_else(|| panic!("Missing control {name}"));
        let press = |pressed| Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        let first = self.draw(data, vec![Event::PointerMoved(p), press(true)]);
        let second = self.draw(data, vec![press(false)]);
        let last = self.draw(data, vec![]);
        first.or(second).or(last)
    }

    fn check_design(&mut self, data: &Value) {
        for _ in 0..2 {
            assert!(self.draw(data, vec![]).is_none());
        }
        assert!(!self.designer.dirty());
        for name in ["Design", "Layers", "Library", "Prototype", "Developer Mode", "Layer actions"] {
            assert!(self.labels.contains_key(name), "missing {name} in {}", data["file"]);
        }
        for label in self.labels.keys() {
            assert!(
                // A design-system board deliberately includes paths inside
                // its text. Only authored text may display those paths.
                (!label.contains(".tsx")
                    || self.designer.nodes.iter().any(|n| n.text.as_deref().is_some_and(|text| text
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .contains(label.trim_end_matches('…')))))
                    && !label.contains("<Div>")
                    && !label.contains("<Span>")
                    && !label.contains("Enter a CSS")
                    && !label.contains("runtime bindings")
                    && !label.contains("Apply instance styles")
                    && !label.contains("Element source")
                    && !label.contains("aria-label")
                    && !label.contains("Component props"),
                "implementation details leaked in {}",
                data["file"]
            );
        }
        assert!(self.designer.canvas.board.is_some());
    }
}

#[test]
fn developer_tools_are_separate_and_preserve_selection() {
    let mut ui = Surface::new();
    let data = json!({"unified":true,"react":true,"file":"Card.dc.html","source":"src/pages/Card.tsx","revision":"a","width":400,"height":300,"nodes":[
      {"id":1,"component":"Div","tag":"div","rect":[0,0,400,300],"source":"src/pages/Card.tsx","line":9,"canStyle":true,"canLayout":true},
      {"id":2,"component":"Span","tag":"span","rect":[10,10,100,20],"text":"Welcome","canText":true,"parent":1}
    ]});
    ui.check_design(&data);
    let selected = ui.designer.selected;
    assert!(ui.click(&data, "Prototype").is_none());
    assert!(ui.designer.prototype_tab);
    assert!(ui.labels.contains_key("Starting frame"));
    assert!(ui.click(&data, "Design").is_none());
    assert!(ui.click(&data, "Developer Mode").is_none());
    assert!(ui.designer.dev_mode);
    assert!(ui.labels.contains_key("src/pages/Card.tsx:9"));
    assert!(ui.click(&data, "Source diff").is_none());
    assert!(ui.designer.show_diff);
    assert!(ui.labels.contains_key("Last source diff"));
    assert!(ui.click(&data, "Developer Mode").is_none());
    assert!(!ui.designer.show_diff);
    assert_eq!(ui.designer.selected, selected);
    ui.check_design(&data);
}

#[test]
#[ignore = "requires a local baseline generated by the linked project QA run"]
fn imported_project_sidebars() {
    let dir = std::path::PathBuf::from(std::env::var_os("FIGCRAFT_PANEL_FIXTURES").unwrap());
    let index: Value = serde_json::from_slice(&std::fs::read(dir.join("baseline.json")).unwrap()).unwrap();
    let boards = index["boards"].as_array().unwrap();
    assert!(!boards.is_empty());
    let mut layers = 0;
    let mut text = 0;
    let mut component = 0;
    for item in boards {
        let data: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("fixtures/{}.json", item["id"]))).unwrap()).unwrap();
        let mut ui = Surface::new();
        ui.check_design(&data);
        let nodes = &Node::parse(&data);
        assert_eq!(nodes.len() as u64, item["nodeCount"].as_u64().unwrap());
        for node in nodes {
            assert!(!node.design_name().is_empty());
            let _ = node.design_icon();
            layers += 1;
        }
        if let Some(n) = nodes.iter().find(|n| n.can_text && n.text.is_some() && n.rect.is_some()) {
            assert!(ui.designer.select(nodes, Some(n.id)));
            ui.check_design(&data);
            text += 1;
        }
        if let Some(n) = nodes.iter().find(|n| n.can_edit_shared && n.rect.is_some()) {
            assert!(ui.designer.select(nodes, Some(n.id)));
            ui.check_design(&data);
            component += 1;
        }
        let selection = ui.designer.selected;
        assert!(ui.click(&data, "Developer Mode").is_none());
        assert!(ui.designer.dev_mode && ui.labels.contains_key("Source diff"));
        assert!(ui.click(&data, "Developer Mode").is_none());
        assert!(!ui.designer.dev_mode && ui.designer.selected == selection);
        assert!(!ui.designer.dirty());
        println!("OK {} layers={} text={} component={}", item["id"], nodes.len(), text, component);
    }
    println!("PASS {} boards {layers} layers {text} text panels {component} instance panels", boards.len());
}

#[test]
fn clicking_layout_applies_immediately_and_undo_is_available_after_sync() {
    let mut ui = Surface::new();
    let mut data = json!({"unified":true,"react":true,"file":"Card.dc.html","source":"src/pages/Card.tsx","revision":"a","width":400,"height":300,"nodes":[
        {"id":1,"component":"Div","tag":"div","rect":[0,0,400,300],"source":"src/pages/Card.tsx","canStyle":true,"canLayout":true,"computed":{"display":"block"}},
        {"id":2,"component":"Span","tag":"span","rect":[20,25,60,16],"text":"Example","canText":true,"parent":1}
    ]});
    ui.check_design(&data);
    let action = ui.click(&data, "Vertical layout").expect("click submits without an Apply step");
    assert_eq!(action["kind"], "style");
    assert_eq!(action["id"], 1);
    assert_eq!(action["revision"], "a");
    assert_eq!(action["values"]["display"], "flex");
    assert_eq!(action["values"]["flex-direction"], "column");
    data["revision"] = json!("b");
    data["nodes"][0]["style"] = action["values"].clone();
    data["nodes"][0]["computed"] = action["values"].clone();
    data["undo"] = json!(true);
    ui.designer.complete_submission(true);
    ui.check_design(&data);
    let undo = ui.click(&data, "Undo").expect("previous design can be restored");
    assert_eq!(undo, json!({"kind":"undo","revision":"b"}));
}

#[test]
fn font_search_stays_open_until_a_family_is_selected() {
    let mut ui = Surface::new();
    let data = json!({"unified":true,"react":true,"file":"Label.dc.html","source":"src/pages/Label.tsx","revision":"a","width":400,"height":300,"nodes":[
        {"id":1,"component":"Span","tag":"span","rect":[10,10,100,22],"text":"Welcome","canText":true,"canStyle":true,"computed":{"display":"inline","font-family":"IBM Plex Sans Thai"}}
    ]});
    ui.check_design(&data);
    assert!(ui.click(&data, "IBM Plex Sans Thai").is_none());
    assert!(ui.click(&data, "Search fonts").is_none());
    assert!(ui.draw(&data, vec![Event::Text("Thonburi".into())]).is_none());
    ui.draw(&data, vec![]);
    assert!(!ui.labels.contains_key("Arial"));
    let action = ui.click(&data, "Thonburi").expect("selecting a font commits a single style change");
    assert_eq!(action["values"]["font-family"], "Thonburi");
}

#[test]
fn live_repository_stays_in_developer_mode() {
    let mut ui = Surface::new();
    ui.designer = Designer::live_repository();
    let data = json!({"repository":true,"react":true,"route":"/","revision":"a","width":400,"height":300,"nodes":[]});
    ui.draw(&data, vec![]);
    ui.draw(&data, vec![]);
    assert!(ui.labels.keys().any(|label| label.starts_with("Live source")));
    assert!(ui.click(&data, "Developer Mode").is_none());
    assert!(ui.designer.dev_mode);
    assert!(ui.labels.contains_key("Close repository"));
}

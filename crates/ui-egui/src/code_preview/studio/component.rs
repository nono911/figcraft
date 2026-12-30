//! Narrow attached-agent API. Paths and worker commands are never supplied by
//! clients. The test control channel and the live-repository editor stay separate.
use super::{Active, Context, FigApp, NodeId, Owner, Session, Value, act, begin_board, binding, json, verified};
use crate::code_preview::workspace;
use figcraft_engine::file_access::{self, Access};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    Open {},
    Status {},
    EditShared { revision: String, component: String, node: u64 },
    SetText { revision: String, component: String, node: u64, text: String },
    SetStyle { revision: String, component: String, node: u64, property: String, value: String },
    Undo { revision: String, component: String },
    Close { revision: String },
}

fn authorize(app: &FigApp, document: &Value, frame: NodeId) -> Result<(), String> {
    let ds = app.session.ds().map_err(|e| e.to_string())?;
    if document.as_u64() != Some(ds.uid)
        || app.ui.home
        || app.ui.present.is_some()
        || app.ui.view_only.is_some()
        || app.session.active_read_only().is_some()
    {
        return Err("Select the requested writable document in the active window.".into());
    }
    let sources = &app.ui.code_preview.sources;
    let root = sources.managed(ds).ok_or("Open a managed Design copy first.")?;
    let roots = file_access::current().ok_or("Agent folders are required.")?;
    if roots.check(root, Access::Write).as_deref() != Ok(root) || !sources.accepts(ds, root) {
        return Err("The Design copy must be inside the agent's writable folders.".into());
    }
    workspace::writable_existing(root)?;
    let node = ds.doc.node(frame).ok_or("Missing frame.")?;
    if node.locked || !node.visible || node.parent != Some(ds.page) || node.plugin_data.contains_key("figcraft.designCopy") {
        return Err("Select a visible, unlocked source frame on the current page.".into());
    }
    let board = Active::new(binding(app, frame).ok_or("Not a linked frame.")?);
    if app.preview_root(&board.source).map(|p| p.as_path()) != Some(root) || !verified(root, &board.source) {
        return Err("Reconnect the managed Design copy in Studio.".into());
    }
    Ok(())
}

fn status(s: &Session) -> Value {
    let data = &s.data;
    let error = if !s.pending && s.error.is_none() && !s.canvas_tools() {
        Some("This board does not support shared component editing.")
    } else {
        s.error.as_deref()
    };
    let mut reply = json!({"busy":s.pending, "error":error, "dirty":s.view.dirty(), "conflict":data["conflict"]==true,
        "revision": data["revision"].as_str().unwrap_or("unavailable"), "component":data["componentEditing"],
        "canUndo":!s.pending && data["undo"]==true, "written":!s.pending && error.is_none() && data["written"]==true});
    if !s.pending && error.is_none() {
        let focused = data["componentEditing"].is_string();
        reply["nodes"] = Value::Array(
            data["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(
                    |n| if focused { (n["canText"] == true || n["canStyle"] == true) && n["scope"] == "shared" } else { n["canEditShared"] == true },
                )
                .map(|n| {
                    json!({"id":n["id"],"component":n["component"],"tag":n["tag"],
                        "label":n["label"].as_str().or_else(||n["component"].as_str()),"text":n["text"],
                        "canText":n["canText"],"canStyle":n["canStyle"],"style":n["style"]})
                })
                .collect(),
        );
    }
    reply
}

fn edit(data: &Value, request: Request) -> Result<Value, String> {
    let check = |revision: &str, component: &str| -> Result<(), String> {
        if revision.is_empty() || data["revision"] != revision {
            return Err("Stale revision. Read status before editing.".into());
        }
        if component.is_empty() || data["componentEditing"] != component || data["source"] != "src/components/shared.tsx" {
            return Err("Select the matching shared component first.".into());
        }
        Ok(())
    };
    let lookup = |id: u64| data["nodes"].as_array().and_then(|nodes| nodes.iter().find(|n| n["id"] == id)).ok_or("Unknown component node.");
    match request {
        Request::EditShared { revision, component, node } => {
            let n = lookup(node)?;
            if revision.is_empty()
                || data["revision"] != revision
                || data["componentEditing"].is_string()
                || component.is_empty()
                || n["canEditShared"] != true
                || n["component"] != component
            {
                return Err("Stale revision or mismatched shared instance.".into());
            }
            Ok(json!({"kind":"editShared","id":node,"revision":revision}))
        }
        Request::SetText { revision, component, node, text } => {
            check(&revision, &component)?;
            let n = lookup(node)?;
            if n["scope"] != "shared" || n["canText"] != true || !n["text"].is_string() || text.is_empty() || text.len() > 8192 || text.contains('\0')
            {
                return Err("Choose an editable literal and provide 1–8192 UTF-8 bytes.".into());
            }
            Ok(json!({"kind":"text","id":node,"value":text,"revision":revision}))
        }
        Request::SetStyle { revision, component, node, property, value } => {
            check(&revision, &component)?;
            let n = lookup(node)?;
            if n["scope"] != "shared"
                || n["canStyle"] != true
                || !matches!(property.as_str(), "opacity" | "color" | "background-color" | "font-size" | "font-weight" | "border-radius" | "gap")
                || value.trim().is_empty()
                || value.len() > 256
                || value.contains([';', '{', '}', '<', '>', '\0'])
            {
                return Err("Choose an editable shared layer and a supported literal CSS property.".into());
            }
            Ok(json!({"kind":"style","id":node,"values":{(property):value},"revision":revision}))
        }
        Request::Undo { revision, component } => {
            check(&revision, &component)?;
            if data["undo"] != true {
                return Err("No component edit to undo.".into());
            }
            Ok(json!({"kind":"undo","revision":revision}))
        }
        _ => Err("Expected a component edit.".into()),
    }
}

pub(crate) fn component_request(app: &mut FigApp, ctx: &Context, envelope: &Value, params: &Value) -> Result<Value, String> {
    let mut fields = params.as_object().cloned().ok_or("Expected component parameters.")?;
    let frame = NodeId(fields.remove("frame").and_then(|n| n.as_u64()).filter(|n| *n > 0).ok_or("A frame id is required.")?);
    let request: Request = serde_json::from_value(Value::Object(fields)).map_err(|_| "Invalid component request.")?;
    // Keep normal clients from inadvertently taking over one another's Undo.
    // The client-provided name is attribution only. Authorization is checked on every call.
    let actor = envelope["agent"].as_str().unwrap_or_default();
    authorize(app, &envelope["document"], frame)?;
    if matches!(request, Request::Open {}) {
        if app.ui.code_preview.editor.is_some() {
            return Err("Close the current editor before starting a component session.".into());
        }
        let ds = app.session.ds().map_err(|e| e.to_string())?;
        let root = app.ui.code_preview.sources.managed(ds).ok_or("Open a Design copy.")?;
        if workspace::manifest(root, ".figcraft-react.json")?["unified"] != true {
            return Err("Open a linked React design with shared components.".into());
        }
        begin_board(app, ctx, frame, Some(actor))?;
        return Ok(json!({"queued":true,"busy":true}));
    }
    let s = app.ui.code_preview.editor.as_ref().ok_or("Start with open.")?;
    if s.component_agent.as_deref() != Some(actor) || !s.valid(app) || !matches!(&s.owner,Owner::Board{frame:id,..} if *id==frame) {
        return Err("The requested component session is no longer active.".into());
    }
    let state = &mut app.ui.code_preview;
    let s = state.editor.as_mut().ok_or("Missing editor.")?;
    s.poll(ctx, &mut state.sequence);
    if matches!(request, Request::Status {}) {
        return Ok(status(s));
    }
    if s.pending || s.view.dirty() {
        return Err("Wait for pending edits or resolve the draft in Studio.".into());
    }
    if let Request::Close { revision } = request {
        if s.data["revision"].as_str().unwrap_or("unavailable") != revision {
            return Err("Stale revision.".into());
        }
        state.editor = None;
        ctx.request_repaint();
        return Ok(json!({"closed":true}));
    }
    if s.error.is_some() || s.stalled || s.data["conflict"] == true || !s.canvas_tools() {
        return Err("Resolve the editor error before editing.".into());
    }
    let action = edit(&s.data, request)?;
    act(app, action)?;
    ctx.request_repaint();
    Ok(json!({"queued":true,"busy":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit_label(data: &Value, id: u64, revision: &str, value: &str) -> Result<Value, String> {
        edit(data, Request::SetText { revision: revision.into(), component: "Title".into(), node: id, text: value.into() })
    }

    #[test]
    fn write_is_bound_to_the_selected_definition_and_its_literal() {
        let mut data = json!({"source":"src/components/shared.tsx","revision":"current","componentEditing":"Title",
            "nodes":[{"id":1,"canText":true,"text":"First","scope":"shared"},
                     {"id":2,"canText":false,"text":null,"scope":"shared"},
                     {"id":3,"canText":true,"text":"Nested","scope":"instance"}]});
        let action = edit_label(&data, 1, "current", "หัวข้อ").unwrap();
        assert_eq!(action, json!({"kind":"text","id":1,"value":"หัวข้อ","revision":"current"}));
        assert!(edit_label(&data, 1, "old", "Other").is_err());
        for id in [2, 3, 4] {
            assert!(edit_label(&data, id, "current", "Other").is_err());
        }
        assert!(edit_label(&data, 1, "current", &"ก".repeat(3000)).is_err());
        data["componentEditing"] = json!("Subtitle");
        assert!(edit_label(&data, 1, "current", "Other").is_err());
        data["componentEditing"] = json!("Title");
        data["source"] = json!("src/pages/Example.tsx");
        assert!(edit_label(&data, 1, "current", "Other").is_err());
    }

    #[test]
    fn style_edits_are_scoped_to_one_visual_property() {
        let data = json!({"source":"src/components/shared.tsx","revision":"r","componentEditing":"Card",
                         "nodes":[{"id":1,"canStyle":true,"scope":"shared"}]});
        let style = |property: &str, value: &str| {
            edit(&data, Request::SetStyle { revision: "r".into(), component: "Card".into(), node: 1, property: property.into(), value: value.into() })
        };
        assert_eq!(style("opacity", "0.85").unwrap()["values"], json!({"opacity":"0.85"}));
        assert!(style("background-image", "url(logo)").is_err());
        assert!(style("gap", "10px; color: blue").is_err());
    }

    #[test]
    fn edit_shared_requires_an_instance_and_undo_requires_history() {
        let mut data = json!({"revision":"r","nodes":[{"id":9,"component":"Banner","canEditShared":true}]});
        let open = || Request::EditShared { revision: "r".into(), node: 9, component: "Banner".into() };
        assert!(edit(&data, open()).is_ok());
        data["nodes"][0]["canEditShared"] = json!(false);
        assert!(edit(&data, open()).is_err());
        data["componentEditing"] = json!("Banner");
        data["source"] = json!("src/components/shared.tsx");
        let undo = |r: &str| Request::Undo { revision: r.into(), component: "Banner".into() };
        assert!(edit(&data, undo("r")).is_err());
        data["undo"] = json!(true);
        assert!(edit(&data, undo("r")).is_ok());
        assert!(edit(&data, undo("older")).is_err());
    }

    #[test]
    fn raw_command_cannot_supply_a_path_or_forward_a_worker_action() {
        for value in [
            json!({"op":"open","root":"/tmp"}),
            json!({"op":"status","file":"test"}),
            json!({"op":"design","action":{"kind":"undo"}}),
            json!({"op":"setText","node":1,"revision":"r","component":"Hero","text":"x","path":"x"}),
        ] {
            assert!(serde_json::from_value::<Request>(value).is_err());
        }
    }

    #[test]
    fn component_access_needs_the_active_managed_copy_and_its_own_write_root() {
        use crate::layers_drag_tests::Ui;
        use std::{fs, sync::Arc};
        let base = std::env::temp_dir().join(format!("fc-component-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        fs::create_dir(&base).unwrap();
        let designs = base.canonicalize().unwrap();
        let folder = designs.join("Design");
        let other = designs.join("Other");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&other).unwrap();
        let source = "1234567890abcdef1234567890abcdef";
        fs::write(folder.join(".figcraft-code-preview-id"), source).unwrap();
        let mut ui = Ui::new(figcraft_engine::Session::new());
        let app = &mut ui.app;
        app.set_design_folder(designs);
        let frame = app.try_run_user("frame.create", json!({"width":50,"height":40,"x":0,"y":0})).unwrap();
        let id = NodeId(frame["id"].as_u64().unwrap());
        let link = json!({"sourceId":source,"file":"Card.dc.html"}).to_string();
        app.try_run_user("node.set", json!({"id":id.0,"props":{"pluginData":{"figcraft.codePreview":link}}})).unwrap();
        app.try_run_user("file.saveAs", json!({"path":folder.join("Project.figcraft")})).unwrap();
        let uid = app.session.ds().unwrap().uid;
        app.ui.code_preview.sources.roots.insert((uid, source.to_owned()), folder.clone());
        let folders =
            |write: &std::path::Path| Arc::new(file_access::Roots::new(&[folder.display().to_string()], &[write.display().to_string()]).unwrap());
        assert!(authorize(app, &json!(uid), id).is_err());
        file_access::confined(Some(&folders(&other)), || assert!(authorize(app, &json!(uid), id).is_err()));
        file_access::confined(Some(&folders(&folder)), || {
            authorize(app, &json!(uid), id).unwrap();
            assert!(authorize(app, &json!(uid + 1), id).is_err());
            app.ui.code_preview.sources.roots.insert((uid, source.to_owned()), other.clone());
            assert!(authorize(app, &json!(uid), id).is_err());
        });
        fs::remove_dir_all(base).unwrap();
    }
}

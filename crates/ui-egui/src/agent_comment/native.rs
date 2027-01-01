//! Native comment targets use the canvas picker and a single undoable property edit.
use crate::{FigApp, i18n::tr};
use figcraft_doc::{Document, Node, NodeId, NodeKind, style_weight};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(super) struct Receipt {
    uid: u64,
    revision: u64,
    depth: usize,
    after: Arc<Document>,
}

fn editable(app: &FigApp) -> bool {
    app.ui.view_only.is_none()
        && app.ui.right_tab != crate::RightTab::Inspect
        && app.session.active_read_only().is_none()
        && app.session.ds().is_ok_and(|ds| ds.preview.is_none() && ds.interaction.is_none() && ds.text_edit.is_none() && ds.text_preview.is_none())
}

fn available(doc: &Document, id: NodeId) -> bool {
    std::iter::once(id).chain(doc.ancestors(id)).all(|id| {
        doc.node(id).is_some_and(|n| {
            n.visible && !n.locked && !n.plugin_data.contains_key("figcraft.codePreview")
                // A main component edit would silently propagate beyond the chosen scope.
                && !matches!(n.kind, NodeKind::Component { .. } | NodeKind::ComponentSet { .. })
        })
    })
}

fn source(n: &Node) -> Option<NodeId> {
    match n.kind {
        NodeKind::Instance { component, .. } => Some(component),
        _ => n.source,
    }
}

fn instances(doc: &Document, key: NodeId) -> Vec<NodeId> {
    doc.nodes().filter(|n| source(n) == Some(key)).map(|n| n.id).collect()
}

fn properties(n: &Node) -> Value {
    let mut style = json!({"opacity":n.opacity.to_string()});
    let mut text = None;
    let (paint, simple) = if let NodeKind::Text(t) = &n.kind {
        text = Some(&t.characters);
        style["fontSize"] = json!(format!("{}px", t.style.font_size));
        style["fontWeight"] = json!(style_weight(&t.style.font_style).to_string());
        ("color", t.style.fills.is_none() && t.runs.iter().all(|r| r.style.fills.is_none()))
    } else {
        style["width"] = json!(format!("{}px", n.width));
        style["height"] = json!(format!("{}px", n.height));
        if n.kind.has_corner_radius() {
            style["borderRadius"] = json!(format!("{}px", n.corners.radii[0]));
        }
        ("backgroundColor", n.kind.is_frame_like() || matches!(n.kind, NodeKind::Rectangle | NodeKind::Ellipse { .. }))
    };
    if simple {
        match n.fills.as_slice() {
            [] => style[paint] = json!("transparent"),
            [fill] if fill.visible => {
                if let Some(color) = fill.solid_color() {
                    style[paint] = json!(color.to_css_hex());
                }
            }
            _ => {}
        }
    }
    let mut allowed: Vec<_> = style.as_object().into_iter().flat_map(|o| o.keys().map(String::as_str)).collect();
    if text.is_some() {
        allowed.push("text");
    }
    json!({"id":n.id,"label":n.name,"style":style,"text":text,"allowed":allowed})
}

pub(super) fn hit(app: &FigApp, pos: egui::Pos2) -> Vec<Value> {
    let Ok(ds) = app.session.ds() else { return vec![] };
    if !editable(app) || !app.canvas.rect.contains(pos) {
        return vec![];
    }
    let doc = &ds.doc;
    let Some(leaf) = app.session.hit_pick(doc, ds.page, app.to_page(pos), 2.0 / ds.view.zoom.max(1e-6), true) else { return vec![] };
    if !available(doc, leaf) {
        return vec![];
    }
    let stop = ds.focused().and_then(|id| doc.node(id)?.parent).unwrap_or(ds.page);
    std::iter::once(leaf)
        .chain(doc.ancestors(leaf))
        .take_while(|id| *id != stop)
        .filter_map(|id| {
            let n = doc.node(id)?;
            let b = doc.world_bounds(id)?;
            let a = app.to_screen(b.x0, b.y0);
            let size = app.to_screen(b.x1, b.y1) - a;
            let mut target = properties(n);
            target["rect"] = json!([a.x, a.y, size.x, size.y]);
            target["uid"] = json!(ds.uid);
            target["revision"] = json!(ds.revision);
            if let Some(key) = source(n)
                && let Some(main) = doc.node(key)
            {
                target["component"] = json!(main.name);
                target["count"] = json!(instances(doc, key).len());
            }
            Some(target)
        })
        .collect()
}

fn props(target: &Value, edits: &Value) -> Result<Value, String> {
    let invalid = tr("Unsupported layer edit.");
    let edits = edits.as_object().filter(|m| !m.is_empty()).ok_or(invalid)?;
    let mut out = json!({});
    for (key, value) in edits {
        if !target["allowed"].as_array().is_some_and(|keys| keys.iter().any(|k| k == key.as_str())) {
            return Err(invalid.into());
        }
        let s = value.as_str().ok_or(invalid)?;
        match key.as_str() {
            "text" if s.len() <= 16384 => out["characters"] = value.clone(),
            "color" | "backgroundColor" if s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit()) => {
                out["fill"] = value.clone()
            }
            "fontWeight" => out["fontWeight"] = json!(s.parse::<u16>().ok().filter(|v| (1..=1000).contains(v)).ok_or(invalid)?),
            "opacity" => out["opacity"] = json!(s.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)).ok_or(invalid)?),
            "fontSize" | "borderRadius" | "width" | "height" => {
                let px = s.strip_suffix("px").and_then(|s| s.parse::<f64>().ok()).ok_or(invalid)?;
                let min = if key == "borderRadius" { 0.0 } else { 1.0 };
                if !(min..=10000.0).contains(&px) {
                    return Err(invalid.into());
                }
                out[if key == "borderRadius" { "cornerRadius" } else { key.as_str() }] = json!(px);
            }
            _ => return Err(invalid.into()),
        }
    }
    Ok(out)
}

/// Render against a scratch session so no preview enters document history.
pub(super) fn preview(app: &FigApp, ctx: &egui::Context, target: &Value, edits: &Value) -> Option<[egui::TextureHandle; 2]> {
    let ds = app.session.ds().ok()?;
    let id = NodeId(target["id"].as_u64()?);
    if target["uid"] != ds.uid || target["revision"] != ds.revision || !available(&ds.doc, id) {
        return None;
    }
    let mut scratch = figcraft_engine::Session::with_document((*ds.doc).clone());
    scratch.ds_mut().ok()?.page = ds.page;
    scratch.execute("node.set", &json!({"id":id,"props":props(target,edits).ok()?})).ok()?;
    let after = scratch.doc().ok()?;
    let extent = |doc: &Document| {
        let r = doc.world_bounds(id)?;
        Some(r.width().max(r.height()))
    };
    let scale = (480. / extent(after)?.max(extent(&ds.doc)?).max(1.)).min(2.);
    let image = |doc: &Document| {
        let pix = figcraft_render::render_node(doc, id, scale)?;
        let size = [pix.width() as usize, pix.height() as usize];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &figcraft_render::to_rgba8(&pix));
        Some(ctx.load_texture("agent preview", image, egui::TextureOptions::LINEAR))
    };
    Some([image(&ds.doc)?, image(after)?])
}

pub(super) fn apply(app: &mut FigApp, target: &Value, edits: &Value, all: bool) -> Result<Receipt, String> {
    let stale = tr("The layer changed or is read-only. Pick it again.");
    let ds = app.session.ds().map_err(|e| e.to_string())?;
    let id = NodeId(target["id"].as_u64().ok_or(stale)?);
    if !editable(app) || target["uid"] != ds.uid || target["revision"] != ds.revision || ds.doc.page_of(id) != Some(ds.page) {
        return Err(stale.into());
    }
    let n = ds.doc.node(id).ok_or(stale)?;
    let ids = if all {
        let ids = instances(&ds.doc, source(n).ok_or(stale)?);
        if target["count"].as_u64() != Some(ids.len() as u64) {
            return Err(stale.into());
        }
        ids
    } else {
        vec![id]
    };
    let changes = props(&properties(n), edits)?;
    for &id in &ids {
        if !available(&ds.doc, id) || props(&properties(ds.doc.node(id).ok_or(stale)?), edits)? != changes {
            return Err(stale.into());
        }
    }
    let before = ds.doc.clone();
    app.try_run_user("node.set", json!({"ids":ids,"props":changes})).map_err(|e| e.to_string())?;
    let ds = app.session.ds().map_err(|e| e.to_string())?;
    if Arc::ptr_eq(&before, &ds.doc) || before == ds.doc {
        return Err(tr("The layer is already up to date.").into());
    }
    Ok(Receipt { uid: ds.uid, revision: ds.revision, depth: app.session.undo_depth().0, after: ds.doc.clone() })
}

pub(super) fn undo(app: &mut FigApp, receipt: &Receipt) -> Result<(), String> {
    let ds = app.session.ds().map_err(|e| e.to_string())?;
    if !editable(app)
        || ds.uid != receipt.uid
        || ds.revision != receipt.revision
        || app.session.undo_depth().0 != receipt.depth
        || !Arc::ptr_eq(&ds.doc, &receipt.after)
    {
        return Err(tr("The design changed. Use Edit > Undo to review later changes first.").into());
    }
    let result = app.try_run_user("edit.undo", json!({"scope":"file"})).map_err(|e| e.to_string())?;
    if result["undone"] != true {
        return Err(tr("The edit could not be undone.").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers_drag_tests::Ui;
    use figcraft_engine::Session;

    #[test]
    fn picks_inside_out_and_never_undoes_a_later_edit() {
        let mut s = Session::new();
        let frame = s.execute("frame.create", &json!({"x":100,"y":100,"width":300,"height":200})).unwrap();
        let child = s
            .execute(
                "node.create",
                &json!({"type":"rectangle","parent":frame["id"],"x":20,"y":20,"width":120,"height":80,"props":{"fill":"#123456"}}),
            )
            .unwrap();
        let mut u = Ui::new(s);
        let app = &mut u.app;
        let pos = app.to_screen(150.0, 150.0);
        let targets = hit(app, pos);
        assert_eq!(targets[0]["id"], child["id"]);
        assert_eq!(targets[1]["id"], frame["id"]);
        let depth = app.session.undo_depth().0;
        let changes = json!({"width":"145px","opacity":"0.5"});
        assert!(apply(app, &targets[0], &json!({"width":"145px","locked":"true"}), false).is_err());
        assert_eq!(app.session.undo_depth().0, depth);
        let receipt = apply(app, &targets[0], &changes, false).unwrap();
        assert_eq!(app.session.undo_depth().0, depth + 1);
        let after = hit(app, pos);
        assert_ne!(after[0]["style"], targets[0]["style"]);
        assert_eq!(after[1]["style"], targets[1]["style"]);
        undo(app, &receipt).unwrap();
        let restored = hit(app, pos);
        assert_eq!(restored[0]["style"], targets[0]["style"]);
        let receipt = apply(app, &restored[0], &changes, false).unwrap();
        app.try_run_user("node.set", json!({"id":frame["id"],"props":{"locked":true}})).unwrap();
        assert!(undo(app, &receipt).is_err());
        assert!(apply(app, &restored[0], &changes, false).is_err());
        assert!(hit(app, pos).is_empty());
    }

    #[test]
    fn instance_scope_uses_component_identity_and_preflights_every_copy() {
        let mut s = Session::new();
        let frame = s.execute("frame.create", &json!({"x":0,"y":100,"width":100,"height":80,"props":{"fill":"#123456"}})).unwrap();
        let main = s.execute("component.create", &json!({"ids":[frame["id"]]})).unwrap();
        let first = s.execute("instance.create", &json!({"component":main["id"],"x":200,"y":100})).unwrap();
        let second = s.execute("instance.create", &json!({"component":main["id"],"x":400,"y":100})).unwrap();
        let mut u = Ui::new(s);
        let app = &mut u.app;
        let pos = app.to_screen(250.0, 140.0);
        let pick = |app: &FigApp| hit(app, pos).into_iter().find(|v| v["id"] == first["id"]).unwrap();
        let opacity = |app: &FigApp, v: &Value| app.session.doc().unwrap().node(NodeId(v["id"].as_u64().unwrap())).unwrap().opacity;
        let before = opacity(app, &second);
        let changes = json!({"opacity":"0.5"});
        let target = pick(app);
        apply(app, &target, &changes, false).unwrap();
        assert_ne!(opacity(app, &first), before);
        assert_eq!(opacity(app, &second), before);
        let target = pick(app);
        let receipt = apply(app, &target, &changes, true).unwrap();
        assert_eq!(opacity(app, &second), opacity(app, &first));
        assert_eq!(opacity(app, &main), before);
        undo(app, &receipt).unwrap();
        assert_eq!(opacity(app, &second), before);
        app.try_run_user("node.set", json!({"id":second["id"],"props":{"locked":true}})).unwrap();
        let target = pick(app);
        let old = opacity(app, &first);
        assert!(apply(app, &target, &json!({"opacity":"0.75"}), true).is_err());
        assert_eq!(opacity(app, &first), old);
    }
}

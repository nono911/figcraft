//! A read-only inventory of repeated, compact icon controls in the initial screens.
use std::collections::{BTreeMap, BTreeSet};

use figcraft_mcp::Backend;
use serde_json::{Value, json};

const FIELDS: &[&str] = &["id", "name", "type", "visible", "width", "height", "absoluteBounds", "characters", "interactions", "mainComponent"];

fn children(node: &Value) -> impl Iterator<Item = &Value> {
    node["children"].as_array().into_iter().flatten().filter(|n| n["visible"] != false)
}

fn name(node: &Value) -> &str {
    node["name"].as_str().unwrap_or_default()
}

fn labels(node: &Value, result: &mut Vec<String>) {
    if let Some(text) = node["characters"].as_str().filter(|s| !s.trim().is_empty()) {
        result.push(text.chars().take(120).collect());
    }
    for child in children(node) {
        labels(child, result);
    }
}

fn icon_name(node: &Value) -> Option<&str> {
    if matches!(node["type"].as_str(), Some("VECTOR" | "BOOLEAN_OPERATION" | "LINE")) {
        return Some(name(node));
    }
    children(node).find_map(icon_name)
}

fn compact_control(node: &Value) -> bool {
    let w = node["width"].as_f64().or_else(|| node["absoluteBounds"]["width"].as_f64()).unwrap_or_default();
    let h = node["height"].as_f64().or_else(|| node["absoluteBounds"]["height"].as_f64()).unwrap_or_default();
    let mut text = Vec::new();
    labels(node, &mut text);
    matches!(node["type"].as_str(), Some("FRAME" | "GROUP" | "INSTANCE" | "VECTOR" | "BOOLEAN_OPERATION"))
        && (12.0..=72.0).contains(&w)
        && (12.0..=72.0).contains(&h)
        && w <= h * 1.8
        && h <= w * 1.8
        && text.is_empty()
        && icon_name(node).is_some()
}

fn trailing(control: &Value, row: &Value) -> bool {
    let bounds = &row["absoluteBounds"];
    let rb = bounds["x"].as_f64().zip(bounds["width"].as_f64());
    let x = control["absoluteBounds"]["x"].as_f64();
    matches!((rb, x), (Some((left, width)), Some(x)) if x >= left + width * 0.55)
}

fn click_actions(node: &Value) -> Vec<Value> {
    node["interactions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| matches!(i["trigger"]["type"].as_str(), Some("onClick" | "onPress" | "mouseUp" | "mouseDown")))
        .flat_map(|i| i["actions"].as_array().into_iter().flatten().cloned())
        .collect()
}

fn effective_actions(backend: &mut dyn Backend, node: &Value, masters: &mut BTreeMap<u64, Vec<Value>>) -> Result<Vec<Value>, String> {
    let mut actions = click_actions(node);
    if actions.is_empty()
        && let Some(id) = node["mainComponent"].as_u64()
    {
        // The prototype player inherits root interactions from the current component variant.
        // Child-layer interactions are copied into the instance and inspected below.
        if let std::collections::btree_map::Entry::Vacant(entry) = masters.entry(id) {
            let master = backend.call("node.get", json!({"id":id,"depth":0,"fields":["id","interactions"]}))?;
            entry.insert(click_actions(&master));
        }
        actions.extend(masters[&id].iter().cloned());
    }
    for child in children(node) {
        actions.extend(effective_actions(backend, child, masters)?);
    }
    Ok(actions)
}

fn component(node: &Value) -> Option<(u64, u64)> {
    node["mainComponent"].as_u64().zip(node["id"].as_u64()).or_else(|| children(node).find_map(component))
}

fn collect<'a>(
    backend: &mut dyn Backend,
    screen: &'a Value,
    node: &'a Value,
    ancestors: &mut Vec<&'a Value>,
    masters: &mut BTreeMap<u64, Vec<Value>>,
    groups: &mut BTreeMap<String, Vec<Value>>,
) -> Result<(), String> {
    if compact_control(node) {
        // A compact wrapper and its icon-instance child form one hit area. Use the outer id,
        // and find the nearest containing row with text identifying its subject.
        if let Some((row, text)) = ancestors
            .iter()
            .rev()
            .find_map(|&ancestor| {
                let mut text = Vec::new();
                labels(ancestor, &mut text);
                (text.len() >= 2).then_some((ancestor, text))
            })
            .filter(|(row, _)| trailing(node, row))
        {
            let master = component(node);
            let glyph = icon_name(node).unwrap_or_default();
            let key = format!("{} / {}", name(node), glyph);
            let actions = effective_actions(backend, node, masters)?;
            groups.entry(key).or_default().push(json!({
                "id":node["id"],"name":name(node),"icon":glyph,"component":master.map(|(id, _)| id),"instanceId":master.map(|(_, id)| id),
                "screen":screen["name"],"screenId":screen["id"],"rowId":row["id"],"rowName":row["name"],
                "rowText":text.into_iter().take(6).collect::<Vec<_>>(),"actions":actions,
            }));
        }
        return Ok(());
    }
    ancestors.push(node);
    for child in children(node) {
        collect(backend, screen, child, ancestors, masters, groups)?;
    }
    ancestors.pop();
    Ok(())
}

fn repeated(groups: BTreeMap<String, Vec<Value>>) -> Value {
    let mut candidates = Vec::new();
    let mut linked_peers = Vec::new();
    for (group, members) in groups {
        let mut rows_by_screen = BTreeMap::<u64, BTreeSet<u64>>::new();
        for member in &members {
            if let Some((screen, row)) = member["screenId"].as_u64().zip(member["rowId"].as_u64()) {
                rows_by_screen.entry(screen).or_default().insert(row);
            }
        }
        if !rows_by_screen.values().any(|rows| rows.len() >= 2) || !members.iter().any(|m| m["actions"].as_array().is_some_and(Vec::is_empty)) {
            continue;
        }
        for mut member in members {
            member["group"] = json!(group);
            if member["actions"].as_array().is_some_and(Vec::is_empty) {
                candidates.push(member);
            } else {
                linked_peers.push(member);
            }
        }
    }
    json!({"count":candidates.len(),"candidates":candidates,"linkedPeers":linked_peers})
}

// Prototype states often reuse the device prefix and grow taller than the initial
// frame. Prefer an explicit device name, then the first generated matching screen.
// Keep height as the fallback for unlabeled content such as dialog-only frames.
pub(super) fn entry_frame<'a>(page: &'a Value, device: &str, wide: bool) -> Option<&'a Value> {
    children(page)
        .filter(|n| {
            let width = n["width"].as_f64().unwrap_or_default();
            n["type"] == "FRAME" && if wide { width >= 800.0 } else { (300.0..600.0).contains(&width) }
        })
        .max_by_key(|n| {
            let title = name(n).trim();
            let named = title.starts_with(device);
            let height = n["height"].as_f64().unwrap_or_default() as u64;
            (title == device, named, if named { 0 } else { height }, std::cmp::Reverse(n["id"].as_u64().unwrap_or(u64::MAX)))
        })
}

pub(super) fn audit(backend: &mut dyn Backend, page: u64) -> Result<Value, String> {
    let doc = backend.call("document.inspect", json!({"depth":1,"allPages":true,"fields":["id","name","type","width","height","visible"]}))?;
    let page = doc["pages"].as_array().into_iter().flatten().find(|p| p["id"] == page).ok_or("Missing canvas page for action audit")?;
    let mut masters = BTreeMap::new();
    let mut groups = BTreeMap::new();
    let mut screens = 0;
    for (name, wide) in [("Desktop", true), ("Mobile", false)] {
        let found = entry_frame(page, name, wide);
        if let Some(screen) = found {
            screens += 1;
            let tree = backend.call("node.get", json!({"id":screen["id"],"depth":24,"fields":FIELDS}))?;
            collect(backend, &tree, &tree, &mut Vec::new(), &mut masters, &mut groups)?;
        }
    }
    if screens == 0 {
        return Err("No initial screen found for action audit".into());
    }
    Ok(repeated(groups))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taller_states_do_not_replace_the_visible_start_screen_in_audits() {
        let page = json!({"children":[
            {"id":7,"type":"FRAME","name":"Mobile · Filter","width":390,"height":1160},
            {"id":3,"type":"FRAME","name":"Mobile · List","width":390,"height":860},
            {"id":1,"type":"FRAME","name":"Mobile","width":390,"height":900,"visible":false},
            {"id":2,"type":"FRAME","name":"Desktop · List","width":1440,"height":900},
            {"id":6,"type":"FRAME","name":"Desktop · Edit","width":1440,"height":980}
        ]});
        assert_eq!(entry_frame(&page, "Desktop", true).unwrap()["id"], 2);
        assert_eq!(entry_frame(&page, "Mobile", false).unwrap()["id"], 3);
    }

    struct Mock {
        tree: Value,
        inherited: bool,
    }
    impl Backend for Mock {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            match method {
                "document.inspect" => Ok(json!({"pages":[{"id":1,"children":[{"id":2,"name":"Desktop","type":"FRAME","width":1440}]}]})),
                "node.get" if params["id"] == 2 => Ok(self.tree.clone()),
                "node.get" if params["id"] == 99 => Ok(json!({"id":99,"interactions":if self.inherited { click() } else { json!([]) }})),
                _ => Err(format!("Unexpected call {method} {params}")),
            }
        }
        fn has_ui(&self) -> bool {
            false
        }
        fn describe(&self) -> String {
            "fixture".into()
        }
    }

    fn click() -> Value {
        json!([{"trigger":{"type":"onClick"},"actions":[{"type":"openOverlay","dest":90}]}])
    }

    fn row(id: u64, linked: bool) -> Value {
        json!({"id":id,"name":format!("Member {id}"),"type":"FRAME","width":300,"height":55,"absoluteBounds":{"x":0,"width":300},"children":[
            {"id":id+1,"type":"TEXT","characters":format!("Member {id}")},
            {"id":id+2,"type":"TEXT","characters":"Editor"},
            {"id":id+3,"name":"Edit role","type":"FRAME","width":44,"height":44,"absoluteBounds":{"x":250,"width":44},"children":[
                {"id":id+4,"name":"Pencil","type":"INSTANCE","mainComponent":99,"width":44,"height":44,"interactions":if linked { click() } else { json!([]) },"children":[{"type":"VECTOR","name":"Pencil"}]}
            ]}
        ]})
    }

    #[test]
    fn reports_each_inert_row_wrapper_once_and_keeps_peer_evidence() {
        let mut mock =
            Mock { tree: json!({"id":2,"type":"FRAME","name":"Desktop","children":[row(10,false),row(20,true),row(30,false)]}), inherited: false };
        let report = audit(&mut mock, 1).unwrap();
        assert_eq!(report["count"], 2);
        assert_eq!(report["candidates"][0]["id"], 13);
        assert_eq!(report["candidates"][1]["rowText"][0], "Member 30");
        assert_eq!(report["linkedPeers"][0]["actions"][0]["dest"], 90);
    }

    #[test]
    fn inherited_clicks_are_not_missing_and_singletons_are_not_repeated() {
        let mut mock = Mock { tree: json!({"id":2,"type":"FRAME","name":"Desktop","children":[row(10,false),row(20,false)]}), inherited: true };
        assert_eq!(audit(&mut mock, 1).unwrap()["count"], 0);
        mock.inherited = false;
        mock.tree["children"] = json!([row(10, false)]);
        assert_eq!(audit(&mut mock, 1).unwrap()["count"], 0);
    }
}

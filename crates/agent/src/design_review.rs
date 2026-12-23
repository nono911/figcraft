//! Scope local-agent review to newly drawn screens. A whole-page thumbnail can
//! make mobile text unreadable when a flow has many overlays or distant frames.
use std::collections::HashSet;

use figcraft_mcp::Backend;
use serde_json::{Value, json};

#[derive(Default, Debug, PartialEq)]
struct Structure {
    stacks: usize,
    instances: usize,
    bound: usize,
    actions: usize,
}

impl Structure {
    fn count(&mut self, node: &Value) {
        self.stacks += usize::from(!node["layout"].is_null());
        self.instances += usize::from(node["type"] == "INSTANCE");
        self.bound += usize::from(node["boundVariables"].as_object().is_some_and(|v| !v.is_empty()));
        self.actions += usize::from(node["interactions"].as_array().is_some_and(|v| !v.is_empty()));
        for child in node["children"].as_array().into_iter().flatten() {
            self.count(child);
        }
    }
}

pub(crate) fn roots(backend: &mut dyn Backend, all_pages: bool) -> Option<Value> {
    backend.call("document.inspect", json!({"depth":1,"allPages":all_pages,"fields":["id","type","width","height"]})).ok()
}

fn targets(before: &Value, after: &Value) -> Vec<u64> {
    let pages = |v: &Value| v.get("pages").and_then(Value::as_array).is_some();
    if !pages(before) || !pages(after) || before["id"] != after["id"] {
        return vec![];
    }
    let known: HashSet<_> = before["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|p| p["children"].as_array().into_iter().flatten())
        .filter_map(|n| n["id"].as_u64())
        .collect();
    let mut frames: Vec<_> = after["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["id"] == after["currentPage"])
        .flat_map(|p| p["children"].as_array().into_iter().flatten())
        .filter(|n| n["type"] == "FRAME")
        .filter_map(|n| {
            let id = n["id"].as_u64()?;
            let width = n["width"].as_f64()?;
            let area = width * n["height"].as_f64()?;
            (area > 0.0 && !known.contains(&id)).then_some((id, area, width))
        })
        .collect();
    // Prefer large screen frames over small dialogs. Bound image and inference costs.
    frames.sort_by(|a, b| b.1.total_cmp(&a.1));
    // For multiple states at the same size, also look at the other viewport.
    if let Some(&(_, _, width)) = frames.first()
        && let Some(i) = frames.iter().position(|(_, _, w)| (*w - width).abs() >= 1.0)
    {
        frames.swap(1, i);
    }
    frames.into_iter().take(2).map(|(id, _, _)| id).collect()
}

pub(crate) fn screens(backend: &mut dyn Backend, before: &Value) -> Vec<u64> {
    roots(backend, false).map(|after| targets(before, &after)).unwrap_or_default()
}

pub(crate) fn describe(backend: &mut dyn Backend, id: u64) -> Option<String> {
    let node = backend.call("node.get", json!({"id":id,"depth":24,"fields":["type","layout","boundVariables","interactions"]})).ok()?;
    let mut s = Structure::default();
    s.count(&node);
    Some(format!(
        "Frame {id} (up to depth 24): {} auto layouts, {} shared instances, {} token-bound layers, {} interactive layers.",
        s.stacks, s.instances, s.bound, s.actions
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_only_new_current_frames_largest_first() {
        let before = json!({"id":1,"pages":[{"id":1,"children":[{"id":5}]}]});
        let frame = |id, w| json!({"type":"FRAME","id":id,"width":w,"height":900});
        let after = json!({"id":1,"currentPage":2,"pages":[{"id":1,"children":[frame(1,2600)]},{"id":2,"children":[
            frame(5,2000),frame(7,220),frame(8,390),frame(9,1440),frame(11,1440),{"type":"COMPONENT","id":10,"width":1600,"height":1500}]}]});
        assert_eq!(targets(&before, &after), [9, 8]);
        assert!(targets(&after, &after).is_empty());
        assert!(targets(&json!({"id":4,"pages":[]}), &after).is_empty());
        assert!(targets(&Value::Null, &after).is_empty());
    }

    #[test]
    fn counts_actual_links_not_copies() {
        let mut s = Structure::default();
        s.count(&json!({"type":"FRAME","layout":{"direction":"horizontal"},"children":[
            {"type":"INSTANCE","interactions":[{}]}, {"type":"TEXT","boundVariables":{"fill":"v"}},
            {"type":"FRAME","boundVariables":{},"interactions":[]}]}));
        assert_eq!(s, Structure { stacks: 1, instances: 1, bound: 1, actions: 1 });
    }
}

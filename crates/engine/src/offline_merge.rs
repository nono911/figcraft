//! Reconcile a local document with a newer team copy using their last shared revision.
use std::collections::BTreeMap;

use figcraft_collab::Change;
use figcraft_collab::merge::{self, Key, Plan, Side};
use figcraft_doc::Document;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Conflict {
    pub key: String,
    pub label: String,
    pub mine: String,
    pub team: String,
}

fn collision(base: &Document, mine: &Document, team: &Document) -> bool {
    mine.ids().any(|id| !base.contains(id) && team.contains(id))
        || mine.styles.iter().any(|s| base.style(&s.id).is_none() && team.style(&s.id).is_some())
        || mine.variables.variables.iter().any(|v| base.variables.get_by_id(&v.id).is_none() && team.variables.get_by_id(&v.id).is_some())
        || mine
            .variables
            .collections
            .iter()
            .any(|c| base.variables.collection_by_id(&c.id).is_none() && team.variables.collection_by_id(&c.id).is_some())
        || mine.comments.iter().any(|c| !base.comments.iter().any(|b| b.id == c.id) && team.comments.iter().any(|t| t.id == c.id))
}

fn preview(value: &Value) -> String {
    let text = match value {
        Value::String(s) => s.clone(),
        _ => value.to_string(),
    };
    let mut chars = text.chars();
    let mut short: String = chars.by_ref().take(140).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}

fn describe(plan: &Plan, c: &merge::Conflict, base: &Document) -> Conflict {
    let key = c.key.to_string();
    let label = match &c.key {
        Key::Node(id, _) | Key::Field(id, ..) | Key::Layer(id) => {
            let name = base.node(*id).map_or("Layer", |n| n.name.as_str());
            format!("{name} · {key}")
        }
        _ => key.clone(),
    };
    let side = |side| {
        if let Some(by) = c.deleted_by {
            return if by == side { "Deleted" } else { "Edited" }.to_string();
        }
        if let Some((mine, team)) = plan.field_values(&c.key) {
            return preview(if side == Side::Branch { mine } else { team });
        }
        match c.changes(side).first().and_then(|i| plan.changes(side).get(*i)) {
            Some(Change::Set { value, .. } | Change::SetDoc { value, .. } | Change::Put { value, .. }) => preview(&value.0),
            Some(Change::Remove { .. } | Change::Delete { .. }) => "Deleted".into(),
            Some(Change::Create { .. }) => "Added".into(),
            None => "Unchanged".into(),
        }
    };
    Conflict { key, label, mine: side(Side::Branch), team: side(Side::Main) }
}

/// Unresolved properties retain the team value in the preview. Only install a candidate
/// once the returned list is empty. For "both" the caller keeps the original local document
/// as a separate native version and this candidate takes the team value.
pub fn merge(base: &Document, mine: &Document, team: &Document, picks: &BTreeMap<String, String>) -> Result<(Document, Vec<Conflict>), String> {
    if mine == team {
        return Ok((team.clone(), Vec::new()));
    }
    // Offline copies can share an allocator. Reuse branch rekeying so nested references,
    // variable bindings, comment pins and handoff snapshots follow their original owners.
    let renamed = if collision(base, mine, team) {
        crate::sharing::branch_ids::added(base, mine, team, team.client_id(), false, Some(team.next_id()))?
    } else {
        None
    };
    let mine = renamed.as_ref().map_or(mine, |r| &r.doc);
    let plan = merge::plan(base, mine, team).map_err(|e| e.to_string())?;
    let pick = |key: &Key| match picks.get(&key.to_string()).map(String::as_str) {
        Some("mine") => Some(Side::Branch),
        Some("team" | "both") => Some(Side::Main),
        _ => None,
    };
    let open = plan.unresolved(&pick).into_iter().map(|c| describe(&plan, c, base)).collect();
    let (mut doc, touched) = plan.merge(team, Side::Branch, &|key| pick(key).or(Some(Side::Main))).map_err(|e| e.to_string())?;
    if let Some(r) = &renamed {
        doc.reserve_ids(r.last);
    }
    // A side can stop using an image the other side still references.
    for (key, data) in &mine.images {
        doc.images.entry(key.clone()).or_insert_with(|| data.clone());
    }
    doc.mark_dirty(touched);
    crate::normalize(&mut doc, team);
    Ok((doc, open))
}

#[cfg(test)]
mod tests {
    use super::*;
    use figcraft_doc::NodeKind;

    #[test]
    fn local_edit_keeps_the_team_handoff_baseline_and_image() {
        let mut base = Document::new("File");
        let id = base.create(base.first_page().unwrap(), NodeKind::Frame, "Card", 0., 0., 10., 10.).unwrap();
        let mut mine = base.clone();
        let mut team = base.clone();
        team.get_mut(id).unwrap().dev_status = figcraft_doc::DevStatus::ReadyForDev;
        let bytes = b"local payload".to_vec();
        let hash = figcraft_format::image_hash(&bytes);
        mine.images.insert(hash.clone(), figcraft_doc::ImageData::new(bytes.into(), 1, 1));
        mine.get_mut(id).unwrap().name = "Updated".into();
        let (doc, open) = merge(&base, &mine, &team, &BTreeMap::new()).unwrap();
        assert!(open.is_empty());
        assert!(doc.get(id).unwrap().has_dev_change());
        assert_eq!(doc.dev_snapshots.get(&id).map(AsRef::as_ref), team.snapshot_subtree(id).as_ref());
        assert_eq!(doc.images.get(&hash), mine.images.get(&hash));
    }

    #[test]
    fn independent_additions_with_same_ids_keep_their_children() {
        let base = Document::new("File");
        let page = base.first_page().unwrap();
        let add = |name: &str| {
            let mut doc = base.clone();
            let frame = doc.create(page, NodeKind::Frame, name, 0., 0., 100., 100.).unwrap();
            doc.create(frame, NodeKind::Rectangle, name, 0., 0., 10., 10.).unwrap();
            doc
        };
        let (doc, open) = merge(&base, &add("Local"), &add("Remote"), &BTreeMap::new()).unwrap();
        assert!(open.is_empty());
        let frames = &doc.get(page).unwrap().children;
        assert_eq!(frames.len(), 2);
        for id in frames {
            let frame = doc.get(*id).unwrap();
            assert_eq!(frame.children.len(), 1);
            assert_eq!(doc.get(frame.children[0]).unwrap().name, frame.name);
        }
        assert!(doc.validate().is_empty());
    }

    #[test]
    fn resolve_only_the_contested_property() {
        let mut base = Document::new("File");
        let id = base.create(base.first_page().unwrap(), NodeKind::Rectangle, "Card", 0., 0., 10., 10.).unwrap();
        let mut mine = base.clone();
        let mut team = base.clone();
        mine.get_mut(id).unwrap().name = "Local".into();
        mine.get_mut(id).unwrap().visible = false;
        team.get_mut(id).unwrap().name = "Remote".into();
        team.get_mut(id).unwrap().locked = true;
        let (_, open) = merge(&base, &mine, &team, &BTreeMap::new()).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].mine, "Local");
        assert_eq!(open[0].team, "Remote");
        for (choice, expected) in [("mine", "Local"), ("team", "Remote"), ("both", "Remote")] {
            let picks = BTreeMap::from([(open[0].key.clone(), choice.into())]);
            let (doc, unresolved) = merge(&base, &mine, &team, &picks).unwrap();
            assert!(unresolved.is_empty());
            let node = doc.get(id).unwrap();
            assert_eq!(node.name, expected);
            assert!(node.locked && !node.visible);
        }
    }
}

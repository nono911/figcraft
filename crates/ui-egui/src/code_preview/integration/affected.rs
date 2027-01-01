//! Resolve an update against live canvas frames, including repeated placements.
use super::{Active, DevStatus, NodeId, Value, tr};
use figcraft_doc::{Document, NodeKind};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Board {
    pub(super) file: String,
    pub(super) name: String,
    pub(super) page: NodeId,
    pub(super) page_name: String,
    pub(super) id: NodeId,
    pub(super) rect: egui::Rect,
}

pub(super) fn collect(doc: &Document, row: &Value) -> Result<Vec<Board>, String> {
    let missing = || tr("Some affected artboards are missing or hidden.").to_owned();
    let anchor = row["board"].as_str().ok_or_else(missing)?;
    let ready = row["ready"].as_str().filter(|s| !s.is_empty()).ok_or_else(missing)?;
    let files: BTreeSet<_> = row["reach"]
        .as_array()
        .ok_or_else(missing)?
        .iter()
        .map(|file| file.as_str().filter(|s| !s.is_empty()).ok_or_else(missing))
        .collect::<Result<_, _>>()?;
    if !files.contains(anchor) {
        return Err(missing());
    }

    // File names can coincide across imports. Only the submitted frame identifies the source.
    let mut links = Vec::new();
    let mut sources = BTreeSet::new();
    for node in doc.nodes().filter(|node| matches!(node.kind, NodeKind::Frame)) {
        let Some(binding) = node.plugin_data.get("figcraft.codePreview") else { continue };
        let link = Active::new(binding);
        if link.source.is_empty() || !files.contains(link.file.as_str()) {
            continue;
        }
        if link.file == anchor
            && node.dev_status == DevStatus::ReadyForDev
            && node.plugin_data.get("figcraft.readySource").is_some_and(|key| key == ready)
        {
            sources.insert(link.source.clone());
        }
        links.push((node, link.source, link.file));
    }
    if sources.len() != 1 {
        return Err(tr("Could not identify the source of this update.").to_owned());
    }

    let pages: BTreeMap<_, _> = doc.pages.iter().copied().enumerate().map(|(i, page)| (page, i)).collect();
    let mut boards = Vec::new();
    let mut unresolved = files;
    for (node, source, file) in links {
        if !sources.contains(&source) || !node.visible || doc.ancestors(node.id).iter().any(|&id| doc.node(id).is_none_or(|n| !n.visible)) {
            continue;
        }
        let Some(page) = doc.page_of(node.id).filter(|p| pages.contains_key(p)) else { continue };
        let Some(b) = doc.world_bounds(node.id) else { continue };
        let rect = egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
        if !rect.is_finite() || !rect.is_positive() {
            continue;
        }
        unresolved.remove(file.as_str());
        boards.push(Board { file, name: node.name.clone(), page, page_name: doc.node(page).ok_or_else(missing)?.name.clone(), id: node.id, rect });
    }
    if !unresolved.is_empty() {
        return Err(missing());
    }
    boards.sort_by(|a, b| {
        pages
            .get(&a.page)
            .cmp(&pages.get(&b.page))
            .then_with(|| a.rect.top().total_cmp(&b.rect.top()))
            .then_with(|| a.rect.left().total_cmp(&b.rect.left()))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(boards)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn link(doc: &mut Document, parent: NodeId, file: &str, source: &str, x: f64, y: f64) -> NodeId {
        let id = doc.create(parent, NodeKind::Frame, file, x, y, 100., 80.).unwrap();
        let node = doc.get_mut(id).unwrap();
        node.plugin_data.insert("figcraft.codePreview".into(), json!({"file":file,"sourceId":source}).to_string());
        if file == "Home" {
            node.dev_status = DevStatus::ReadyForDev;
            node.plugin_data.insert("figcraft.readySource".into(), "submitted".into());
        }
        id
    }

    fn row() -> Value {
        json!({"board":"Home","ready":"submitted","reach":["Home","Detail"]})
    }

    #[test]
    fn repeated_placements_follow_page_order_and_world_coordinates() {
        let mut doc = Document::without_pages("Design");
        let last = doc.add_page("A");
        let first = doc.add_page("Z");
        doc.pages.reverse();
        let home = link(&mut doc, last, "Home", "local", 0., 0.);
        let parent = doc.create(first, NodeKind::Frame, "Container", 300., 50., 500., 500.).unwrap();
        let right = link(&mut doc, parent, "Detail", "local", 0., 0.);
        let left = link(&mut doc, first, "Detail", "local", 100., 50.);
        let above = link(&mut doc, first, "Detail", "local", 400., 10.);
        link(&mut doc, first, "Detail", "other", 0., 0.);
        let boards = collect(&doc, &row()).unwrap();
        assert_eq!(boards.iter().map(|b| b.id).collect::<Vec<_>>(), [above, left, right, home]);
        assert_eq!(boards[2].page_name, "Z");
        assert!(boards[2].rect.left() > boards[1].rect.right());
    }

    #[test]
    fn missing_hidden_or_ambiguous_links_never_fall_back_to_another_import() {
        let mut doc = Document::without_pages("Design");
        let page = doc.add_page("Pages");
        link(&mut doc, page, "Home", "local", 0., 0.);
        link(&mut doc, page, "Detail", "other", 0., 0.);
        assert!(collect(&doc, &row()).is_err());
        let parent = doc.create(page, NodeKind::Frame, "Container", 0., 0., 500., 500.).unwrap();
        link(&mut doc, parent, "Detail", "local", 0., 0.);
        doc.get_mut(parent).unwrap().visible = false;
        assert!(collect(&doc, &row()).is_err());
        doc.get_mut(parent).unwrap().visible = true;
        assert!(collect(&doc, &row()).is_ok());
        link(&mut doc, page, "Home", "other", 0., 0.);
        assert!(collect(&doc, &row()).is_err());
    }
}

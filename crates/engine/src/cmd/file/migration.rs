//! An explicit import always creates a separate, unsaved native document. Never use a
//! byte upload's suggested filename to discover resources on the host.
use super::*;

pub(super) fn open_copy(s: &mut Session, p: &Value, mut variables: Option<Value>) -> Result<Value> {
    const CMD: &str = "file.open";
    let path = string(p, "path");
    let name = match &path {
        Some(path) => path.clone(),
        None => req_string(CMD, p, "name")?,
    };
    let ext = load::ext(&name);
    if !matches!(ext.as_str(), "fig" | "json") {
        return Err(bad(CMD, "choose a .fig archive or REST file JSON"));
    }
    let bytes = if let Some(path) = &path {
        let bytes = load::read(path)?;
        if variables.is_none() {
            let sidecar = std::path::Path::new(path).with_extension("variables.json");
            variables = if crate::file_access::exists(&sidecar) {
                load::variables_param(CMD, &json!({"variables":sidecar}), false)?
            } else {
                load::sibling_variables(path)
            };
        }
        bytes
    } else {
        let data = req_string(CMD, p, "data")?;
        let data = data.split_once(',').map_or(data.as_str(), |(_, b)| b);
        base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|e| bad(CMD, e.to_string()))?
    };
    let adjacent = load::rest_images(&name);
    let images: figcraft_format::rest::ImageResolver = if path.is_some() { &adjacent } else { &figcraft_format::rest::no_images };
    let (mut loaded, retry) = if ext == "fig" {
        let higher = boolean(p, "higherFigLimits").unwrap_or(false);
        load::load_fig_with_budget(&bytes, &load::file_stem(&name), higher, variables.as_ref(), images)
            .ok_or_else(|| bad(CMD, "expected a .fig design archive"))??
    } else {
        let loaded =
            load::load_rest(&bytes, variables.as_ref(), images).ok_or_else(|| bad(CMD, "expected REST file JSON with a document and pages"))??;
        (loaded, false)
    };
    loaded.issues.extend(crate::components::break_component_cycles(&mut loaded.doc));
    let mut result = json!({"index":s.docs.len(), "summary":load::import_summary(&loaded.doc),
        "migration":inventory(&loaded.doc,&ext,Some(variables.is_some())), "warnings":loaded.issues});
    if retry {
        result["retryWithHigherFigLimits"] = json!(true);
    }
    s.docs.push(DocState::imported_design(loaded.doc).unsaved());
    s.active = s.docs.len() - 1;
    Ok(result)
}

/// Counts describe the editable result. Bound the lists copied into the inspector.
pub(super) fn inventory(doc: &Document, ext: &str, supplement: Option<bool>) -> Value {
    let (mut frames, mut texts, mut components, mut sets, mut instances) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut layouts, mut bindings, mut interactions) = (0usize, 0usize, 0usize);
    for n in doc.nodes() {
        match &n.kind {
            NodeKind::Frame => frames += 1,
            NodeKind::Text(_) => texts += 1,
            NodeKind::Component { .. } => components += 1,
            NodeKind::ComponentSet { .. } => sets += 1,
            NodeKind::Instance { .. } => instances += 1,
            _ => {}
        }
        layouts += usize::from(n.layout.is_some());
        bindings += n.bound.len();
        interactions += n.interactions.len();
    }
    let pages: Vec<_> = doc
        .pages
        .iter()
        .take(100)
        .filter_map(|&id| {
            let page = doc.node(id)?;
            Some(json!({"name":page.name.chars().take(160).collect::<String>(),"layers":doc.subtree(id).len().saturating_sub(1)}))
        })
        .collect();
    // The library lives below a private root that isn't one of the user pages.
    let library_layers = doc.libraries.store.map_or(0, |root| doc.subtree(root).len().saturating_sub(1));
    let fonts = load::font_report(doc);
    let missing: Vec<_> = fonts["fonts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["available"] == false)
        .filter_map(|f| f["family"].as_str())
        .take(32)
        .map(|s| s.chars().take(120).collect::<String>())
        .collect();
    json!({"format":ext,"supplementalVariables":supplement,"pages":pages,"libraryLayers":library_layers,"frames":frames,"text":texts,
        "components":components,"componentSets":sets,"instances":instances,"autoLayout":layouts,
        "variables":doc.variables.variables.len(),"collections":doc.variables.collections.len(),"bindings":bindings,
        "styles":doc.styles.len(),"interactions":interactions,"missingFonts":missing,"missingFontCount":fonts["missing"]})
}

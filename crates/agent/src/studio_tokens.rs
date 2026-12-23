//! Preserve the generated design while converting repeated paints and design metrics to native variables.
use std::collections::{BTreeMap, BTreeSet};

use figcraft_color::{Color, Paint, PaintKind};
use figcraft_mcp::Backend;
use serde_json::{Value, json};

fn execute(backend: &mut dyn Backend, command: &str, params: Value) -> Result<Value, String> {
    backend.call("engine.execute", json!({"command": command, "params": params}))
}

fn rows(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn editable(node: &Value, ids: &mut BTreeSet<u64>, instances: &mut BTreeMap<u64, u64>) {
    // A prototype can reveal its feedback through a visibility variable.
    // Include its recurring colours without changing visibility or touching static hidden layers.
    if node["locked"] == true || (node["visible"] == false && !node["boundVariables"]["visible"].is_string()) {
        return;
    }
    if node["type"] == "INSTANCE" {
        if let Some((id, master)) = node["id"].as_u64().zip(node["mainComponent"].as_u64()) {
            instances.insert(id, master);
        }
        return;
    }
    if let Some(id) = node["id"].as_u64() {
        ids.insert(id);
    }
    for child in rows(&node["children"]) {
        editable(child, ids, instances);
    }
}

fn target_key(target: &Value) -> Option<(u64, String)> {
    // A character-range fill cannot persist a variable binding in the document.
    if !target["range"].is_null() {
        return None;
    }
    let list = if target["fills"].as_bool()? { "fills" } else { "strokes" };
    Some((target["id"].as_u64()?, format!("{list}/{}/color", target["index"].as_u64()?)))
}

fn exact_matches(suggestions: &Value) -> BTreeMap<(u64, String), String> {
    rows(&suggestions["suggestions"])
        .filter_map(|row| {
            let key = (row["node"].as_u64()?, row["property"].as_str()?.to_owned());
            let matched = rows(&row["matches"]).find(|m| m["type"] == "variable" && m["exact"] == true && m["library"].is_null())?;
            Some((key, matched["id"].as_str()?.to_owned()))
        })
        .collect()
}

fn paint_color(group: &Value) -> Option<Color> {
    let paint: Paint = serde_json::from_value(group["paint"].clone()).ok()?;
    match paint.kind {
        PaintKind::Solid { color } => Some(color.with_alpha(color.a * paint.color_alpha)),
        _ => None,
    }
}

fn coverage(groups: &Value) -> Value {
    let mut total = 0;
    let mut bound = 0;
    let mut styled = 0;
    for group in rows(&groups["colors"]).filter(|g| paint_color(g).is_some()) {
        let count = rows(&group["targets"]).count();
        total += count;
        if !group["variable"].is_null() {
            bound += count;
        } else if !group["style"].is_null() {
            styled += count;
        }
    }
    json!({"solidPaintSlots":total,"variableBoundSlots":bound,"styleLinkedSlots":styled})
}

#[path = "studio_numbers.rs"]
mod numbers;

pub(super) fn bind_page(backend: &mut dyn Backend, page: u64) -> Result<Value, String> {
    let tree = backend
        .call("node.get", json!({"id":page,"depth":64,"fields":["id","type","mainComponent","locked","visible","layout","boundVariables","cornerRadius","fontSize","opacity","styles","textStyleRanges","styledRuns"]}))?;
    if tree["type"] != "PAGE" {
        return Err("Design token pass requires a page".into());
    }
    let mut ids = BTreeSet::new();
    let mut instances = BTreeMap::new();
    editable(&tree, &mut ids, &mut instances);
    let colors = execute(backend, "selection.colors", json!({"ids":[page]}))?;
    let before = coverage(&colors);
    let suggestions = execute(backend, "variable.suggest", json!({"ids":[page]}))?;
    let exact = exact_matches(&suggestions);
    let mut existing: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut recurring: BTreeMap<[u32; 4], (Color, Vec<Value>)> = BTreeMap::new();
    let mut inherited = BTreeSet::new();
    for group in rows(&colors["colors"]) {
        let Some(color) = paint_color(group) else { continue };
        if !group["variable"].is_null() || !group["style"].is_null() {
            continue;
        }
        // Inherited copies are evidence of reuse, never separate write targets. Only count
        // a copy at the same paint slot and with the same value as its local master.
        for (id, slot) in rows(&group["targets"]).filter_map(target_key) {
            if let Some(&master) = instances.get(&id) {
                inherited.insert((master, slot, color.to_css_hex()));
            }
        }
        for target in rows(&group["targets"]) {
            let Some(key) = target_key(target).filter(|k| ids.contains(&k.0)) else { continue };
            if let Some(variable) = exact.get(&key) {
                existing.entry(variable.clone()).or_default().push(target.clone());
            } else {
                let rgba = [color.r.to_bits(), color.g.to_bits(), color.b.to_bits(), color.a.to_bits()];
                recurring.entry(rgba).or_insert_with(|| (color, Vec::new())).1.push(target.clone());
            }
        }
    }
    let mut commands = Vec::new();
    let mut reused = 0;
    for (variable, targets) in existing {
        reused += targets.len();
        commands.push(json!({"command":"selection.bindColorVariable","params":{"targets":targets,"variable":variable}}));
    }
    recurring.retain(|_, (color, targets)| {
        targets.iter().filter_map(|t| t["id"].as_u64()).collect::<BTreeSet<_>>().len() >= 2
            || targets.iter().filter_map(target_key).any(|(id, slot)| inherited.contains(&(id, slot, color.to_css_hex())))
    });
    let mut created = 0;
    let mut new_bound = 0;
    let variables = execute(backend, "variable.list", json!({}))?;
    let metrics = numbers::append(&tree, &ids, &variables, &mut commands);
    if !recurring.is_empty() {
        let names: BTreeSet<&str> = rows(&variables["collections"]).filter_map(|c| c["name"].as_str()).collect();
        let base = "Studio recurring colors";
        let collection = (1..)
            .map(|i| if i == 1 { base.to_owned() } else { format!("{base} {i}") })
            .find(|name| !names.contains(name.as_str()))
            .ok_or("Cannot name the color collection")?;
        let collection_step = commands.len();
        commands.push(json!({"command":"variable.createCollection","params":{"name":collection,"modes":["Default"]}}));
        for (_, (color, targets)) in recurring {
            let variable_step = commands.len();
            // RGBA in the variable matches the actual typed paint, preserving independent opacity.
            let name = format!("color/{}", color.to_css_hex().trim_start_matches("#").to_lowercase());
            commands.push(json!({"command":"variable.create","params":{
                "collection":{"$step":collection_step,"field":"id"}, "name":name, "type":"color",
                "value":color, "description":"Repeated color from the generated design."
            }}));
            new_bound += targets.len();
            created += 1;
            commands
                .push(json!({"command":"selection.bindColorVariable","params":{"targets":targets,"variable":{"$step":variable_step,"field":"id"}}}));
        }
    }
    if !commands.is_empty() {
        // A single transaction prevents partially-created or unused palette variables on failure.
        execute(backend, "command.batch", json!({"label":"Bind Studio design tokens","commands":commands}))?;
    }
    let after = coverage(&execute(backend, "selection.colors", json!({"ids":[page]}))?);
    Ok(
        json!({"spacingBindings":metrics["GAP"].as_u64().unwrap_or(0),"numericBindings":metrics,"before":before,"after":after,"existingVariableSlots":reused,"createdVariables":created,"newVariableSlots":new_bound}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_feedback_paints_without_exposing_static_hidden_layers() {
        let tree = json!({"id":1,"children":[
            {"id":2,"visible":false,"boundVariables":{"visible":"flag"}},
            {"id":3,"visible":false,"children":[{"id":4,"visible":false,"boundVariables":{"visible":"flag"}}]},
            {"id":5,"visible":false,"locked":true,"boundVariables":{"visible":"flag"}}
        ]});
        let mut ids = BTreeSet::new();
        editable(&tree, &mut ids, &mut BTreeMap::new());
        assert_eq!(ids, BTreeSet::from([1, 2]));
    }

    #[test]
    fn equal_metrics_remain_independently_editable() {
        let mut b = figcraft_mcp::Headless::new();
        let page = b.session.page().unwrap().0;
        let frame = execute(
            &mut b,
            "node.create",
            json!({"type":"frame","width":240,"height":80,"props":{"layout":"horizontal","gap":12,"cornerRadius":12}}),
        )
        .unwrap()["id"]
            .clone();
        let text =
            execute(&mut b, "node.create", json!({"type":"text","text":"Token","parent":frame,"props":{"fontSize":12}})).unwrap()["id"].clone();
        let stats = bind_page(&mut b, page).unwrap();
        assert_eq!(stats["numericBindings"], json!({"GAP":1,"CORNER_RADIUS":1,"FONT_SIZE":1}));
        let get = |b: &mut dyn Backend, id: &Value| b.call("node.get", json!({"id":id})).unwrap();
        let vars = get(&mut b, &frame)["boundVariables"].clone();
        let size = get(&mut b, &text)["boundVariables"]["fontSize"].clone();
        for (variable, value) in [(&vars["gap"], 8), (&size, 16), (&vars["cornerRadius"], 6)] {
            execute(&mut b, "variable.set", json!({"variable":variable,"value":value})).unwrap();
        }
        let updated = get(&mut b, &frame);
        assert_eq!(updated["layout"]["gap"], 8.0);
        assert_eq!(updated["cornerRadius"], 6.0);
        assert_eq!(get(&mut b, &text)["fontSize"], 16.0);
        assert_eq!(bind_page(&mut b, page).unwrap()["numericBindings"], json!({}));
    }

    #[test]
    fn local_instance_inherits_numeric_tokens_without_overrides() {
        let mut b = figcraft_mcp::Headless::new();
        let page = b.session.page().unwrap().0;
        let frame = execute(&mut b, "node.create", json!({"type":"frame","width":64,"height":64,"props":{"cornerRadius":8}})).unwrap();
        let master = execute(&mut b, "component.create", json!({"ids":[frame["id"]]})).unwrap();
        let inst = execute(&mut b, "instance.create", json!({"component":master["id"],"x":100,"y":1})).unwrap();
        let get = |b: &mut dyn Backend, id: &Value| b.call("node.get", json!({"id":id})).unwrap();
        let before = get(&mut b, &inst["id"]);
        bind_page(&mut b, page).unwrap();
        let var = get(&mut b, &master["id"])["boundVariables"]["cornerRadius"].clone();
        assert!(var.is_string());
        execute(&mut b, "variable.set", json!({"variable":var,"value":14})).unwrap();
        let after = get(&mut b, &inst["id"]);
        assert_eq!(after["overrides"], before["overrides"]);
        assert_eq!(after["boundVariables"]["cornerRadius"], var);
        assert_eq!(after["cornerRadius"], 14.0);
    }

    #[test]
    fn scoped_bindings_preserve_existing_styles_aliases_and_mixed_corners() {
        let page = json!({"type":"PAGE","id":1,"children":[
            {"id":2,"type":"TEXT","fontSize":16,"styles":{"text":"linked"}},
            {"id":3,"type":"TEXT","fontSize":16,"styledRuns":[{"style":{"fontSize":21}}]},
            {"id":4,"type":"FRAME","cornerRadius":[2.5,0,2.5,10],"layout":{"padding":[12,12,12,12]},"boundVariables":{"padding":"old","bottomLeftRadius":"existing"}},
            {"id":5,"locked":true,"children":[{"id":6,"type":"TEXT","fontSize":24}]},
            {"id":7,"visible":false,"opacity":0.5},
            {"id":8,"type":"TEXT","fontSize":16}
        ]});
        let variables = json!({"variables":[
            {"id":"other","name":"font/size/16","resolvedType":"number","scopes":["GAP"],"values":{"1":{"type":"number","value":16}}},
            {"id":"adaptive","name":"font/size/16","resolvedType":"number","scopes":["FONT_SIZE"],"values":{"1":{"type":"number","value":16},"2":{"type":"number","value":12}}},
            {"id":"safe","name":"radius/2.5","resolvedType":"number","scopes":["CORNER_RADIUS"],"values":{"1":{"type":"number","value":2.5}}}
        ]});
        let mut commands = vec![];
        let counts = numbers::append(&page, &BTreeSet::new(), &variables, &mut commands);
        assert_eq!(counts, json!({"FONT_SIZE":1,"CORNER_RADIUS":2}));
        let calls: Vec<_> = commands.iter().filter(|x| x["command"] == "variable.bind").map(|c| &c["params"]).collect();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0]["field"], "bottomRightRadius");
        assert_eq!(calls[1]["field"], "topLeftRadius");
        assert!(calls[..2].iter().all(|c| c["variable"] == "safe"));
        assert_eq!(calls[2]["ids"], json!([8]));
        assert!(calls[2]["variable"]["$step"].is_number());
    }

    #[test]
    fn spacing_reuses_positive_layout_values_without_touching_distributed_gaps() {
        let mut b = figcraft_mcp::Headless::new();
        let page = b.session.page().unwrap().0;
        for _ in 0..2 {
            let f =
                execute(&mut b, "node.create", json!({"type":"frame","width":180,"height":60,"props":{"layout":"horizontal","gap":12,"padding":8}}))
                    .unwrap();
            for _ in 0..2 {
                execute(&mut b, "node.create", json!({"type":"rectangle","parent":f["id"],"width":20,"height":20})).unwrap();
            }
        }
        let report = bind_page(&mut b, page).unwrap();
        assert_eq!(report["spacingBindings"], 10);
        assert_eq!(bind_page(&mut b, page).unwrap()["spacingBindings"], 0);
        let mut gaps = Vec::new();
        numbers::append(
            &json!({"id":1,"layout":{"mainAlign":"spaceBetween","gap":12,"padding":[0,0,0,0]},"children":[{},{}]}),
            &BTreeSet::from([1]),
            &json!({}),
            &mut gaps,
        );
        assert!(gaps.is_empty());
    }

    #[test]
    fn exact_candidates_exclude_near_values_and_libraries() {
        let result = json!({"suggestions":[
            {"node":12,"property":"fills/0/color","matches":[
                {"type":"variable","id":"near","exact":false},
                {"type":"variable","id":"external","exact":true,"library":"lib"},
                {"type":"style","id":"style","exact":true},
                {"type":"variable","id":"local","exact":true}
            ]}
        ]});
        assert_eq!(exact_matches(&result).get(&(12, "fills/0/color".into())).map(String::as_str), Some("local"));
    }

    #[test]
    fn master_paint_reused_by_instances_is_bound_without_instance_overrides() {
        let mut b = figcraft_mcp::Headless::new();
        let page = b.session.page().unwrap().0;
        let frame = execute(&mut b, "node.create", json!({"type":"frame","width":44,"height":44,"props":{"fill":"#E6EEFA"}})).unwrap();
        let c = execute(&mut b, "component.create", json!({"ids":[frame["id"]]})).unwrap();
        let i = execute(&mut b, "instance.create", json!({"component":c["id"],"x":50,"y":1})).unwrap();
        let get = |b: &mut dyn Backend| b.call("node.get", json!({"id":i["id"]})).unwrap();
        let before = get(&mut b);
        let stats = bind_page(&mut b, page).unwrap();
        assert_eq!(stats["createdVariables"], 1);
        let after = get(&mut b);
        assert_eq!(after["overrides"], before["overrides"]);
        assert_eq!(after["fills"], before["fills"]);
        assert!(after["boundVariables"].is_object());
        assert_eq!(bind_page(&mut b, page).unwrap()["createdVariables"], 0);
    }

    #[test]
    fn native_binding_reuses_an_exact_document_token_and_leaves_nearby_colors_intact() {
        let mut b = figcraft_mcp::Headless::new();
        let page = b.session.page().unwrap().0;
        execute(&mut b, "variable.createCollection", json!({"name":"Brand"})).unwrap();
        execute(&mut b, "variable.create", json!({"name":"Ink","collection":"Brand","type":"color","value":"#112233"})).unwrap();
        let layer = |b: &mut dyn Backend, color: &str| {
            execute(b, "shape.rectangle", json!({"width":32,"height":32,"props":{"fill":color}})).unwrap()["id"].as_u64().unwrap()
        };
        let matching = layer(&mut b, "#112233");
        let near = layer(&mut b, "#112234");
        let stats = bind_page(&mut b, page).unwrap();
        assert_eq!(stats["existingVariableSlots"], 1);
        assert_eq!(stats["createdVariables"], 0);
        let linked = b.call("node.get", json!({"id":matching})).unwrap();
        assert!(linked["boundVariables"].is_object());
        let unchanged = b.call("node.get", json!({"id":near})).unwrap();
        assert!(unchanged["boundVariables"].is_null());
        assert_eq!(unchanged["fills"][0]["color"], "#112234");
    }

    #[test]
    fn recurring_palette_keeps_singletons_untouched_and_is_idempotent() {
        let mut backend = figcraft_mcp::Headless::new();
        let page = backend.session.page().unwrap().0;
        let create = |b: &mut dyn Backend, color: &str| {
            execute(b, "node.create", json!({"type":"rectangle","width":30,"height":30,"props":{"fill":color}})).unwrap()["id"].as_u64().unwrap()
        };
        let a = create(&mut backend, "#112233");
        let b = create(&mut backend, "#112233");
        let singleton = create(&mut backend, "#445566");
        let report = bind_page(&mut backend, page).unwrap();
        assert_eq!(report["createdVariables"], 1);
        for id in [a, b] {
            let node = backend.call("node.get", json!({"id":id})).unwrap();
            assert!(node["boundVariables"].is_object());
            assert_eq!(node["fills"][0]["color"], "#112233");
        }
        let other = backend.call("node.get", json!({"id":singleton})).unwrap();
        assert!(other["boundVariables"].is_null());
        assert_eq!(bind_page(&mut backend, page).unwrap()["createdVariables"], 0);
    }
}

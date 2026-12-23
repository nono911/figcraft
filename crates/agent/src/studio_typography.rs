//! Keep each generated artboard on a compact, editable type scale. Never
//! mutate a shared variable's value to correct a single heading.
use figcraft_mcp::Backend;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn rows(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn collect<'a>(n: &'a Value, protected: bool, out: &mut Vec<(&'a Value, bool)>) {
    if n["visible"] == false {
        return;
    }
    let fixed = protected || n["locked"] == true || n["type"] == "INSTANCE";
    if n["type"] == "TEXT" {
        let styled = !n["styles"]["text"].is_null() || rows(&n["textStyleRanges"]).next().is_some() || rows(&n["styledRuns"]).next().is_some();
        out.push((n, fixed || styled));
    }
    for child in rows(&n["children"]) {
        collect(child, fixed, out);
    }
}

// Only reuse the generated size scale, and only for literal single-mode
// values. A responsive, aliased or brand-owned scale is not ours to retarget.
fn studio_sizes(vars: &Value) -> BTreeMap<String, BTreeMap<u32, String>> {
    let mut groups: BTreeMap<String, BTreeMap<u32, String>> = BTreeMap::new();
    for c in rows(&vars["collections"]) {
        if c["name"].as_str().is_some_and(|s| s == "Studio metrics" || s.strip_prefix("Studio metrics ").is_some_and(|v| v.parse::<u32>().is_ok()))
            && let Some(id) = c["id"].as_str()
            && rows(&c["modes"]).count() == 1
        {
            groups.entry(id.to_owned()).or_default();
        }
    }
    for v in rows(&vars["variables"]) {
        if v["resolvedType"] == "number"
            && v["scopes"] == json!(["FONT_SIZE"])
            && let Some(group) = v["collection"].as_str().and_then(|key| groups.get_mut(key))
            && let Some(id) = v["id"].as_str()
            && let Some(value) = v["values"].as_object().filter(|m| m.len() == 1).and_then(|m| m.values().next())
            && value["type"] == "number"
            && let Some(px) = pixels(&value["value"])
            && v["name"] == format!("font/size/{px}")
        {
            group.insert(px, id.to_owned());
        }
    }
    groups
}

fn pixels(v: &Value) -> Option<u32> {
    v.as_f64().filter(|p| p.fract() == 0.0 && (1.0..=4096.0).contains(p)).map(|p| p as u32)
}

// Merge the least disruptive adjacent pair first, never enlarging text or
// shrinking an outlying display size by more than a quarter.
fn scale(mut counts: BTreeMap<u32, usize>, fixed: &BTreeSet<u32>) -> BTreeMap<u32, u32> {
    let mut targets: BTreeMap<_, _> = counts.keys().map(|&k| (k, k)).collect();
    while counts.len() > 5 {
        let candidate = counts
            .iter()
            .zip(counts.iter().skip(1))
            .filter(|((lo, _), (hi, _))| !fixed.contains(hi) && targets.iter().all(|(&src, cur)| cur != *hi || **lo * 4 >= src * 3))
            .min_by_key(|((lo, _), (hi, num))| u64::from(**hi - **lo) * **num as u64 * 10_000 / u64::from(**hi))
            .map(|((&lo, _), (&hi, &n))| (lo, hi, n));
        let Some((lo, hi, n)) = candidate else { break };
        counts.remove(&hi);
        *counts.entry(lo).or_default() += n;
        for target in targets.values_mut().filter(|x| **x == hi) {
            *target = lo;
        }
    }
    targets
}

#[derive(Default)]
struct Changes {
    weights: Vec<u64>,
    sizes: BTreeMap<u32, Vec<u64>>,
    bindings: BTreeMap<String, Vec<u64>>,
}

impl Changes {
    fn frame(&mut self, frame: &Value, groups: &BTreeMap<String, BTreeMap<u32, String>>) {
        let mut texts = Vec::new();
        collect(frame, false, &mut texts);
        let mut counts = BTreeMap::new();
        let mut fixed = BTreeSet::new();
        let mut editable = Vec::new();
        for (n, protected) in texts {
            let Some(id) = n["id"].as_u64() else { continue };
            let bound = &n["boundVariables"];
            if !protected
                && n["fontSize"].as_f64().is_some_and(|px| px >= 20.0)
                && n["fontWeight"].as_u64().is_some_and(|w| w > 600)
                && bound["fontWeight"].is_null()
                && bound["fontStyle"].is_null()
            {
                self.weights.push(id);
            }
            let Some(px) = pixels(&n["fontSize"]) else { continue };
            *counts.entry(px).or_default() += 1;
            let owner = groups.values().find(|vars| vars.get(&px).is_some_and(|v| bound["fontSize"] == *v));
            if protected || (!bound["fontSize"].is_null() && owner.is_none()) {
                fixed.insert(px);
            } else {
                editable.push((id, px, owner));
            }
        }
        let targets = scale(counts, &fixed);
        for (id, px, owner) in editable {
            let Some(&target) = targets.get(&px).filter(|&&v| v != px) else { continue };
            if let Some(vars) = owner {
                if let Some(v) = vars.get(&target) {
                    self.bindings.entry(v.clone()).or_default().push(id);
                }
            } else {
                self.sizes.entry(target).or_default().push(id);
            }
        }
    }
}

pub(super) fn prepare(backend: &mut dyn Backend, page: u64) -> Result<Value, String> {
    let tree=backend.call("node.get",json!({"id":page,"depth":64,"fields":["type","id","fontSize","fontWeight","visible","locked","boundVariables","styles","textStyleRanges","styledRuns"]}))?;
    if tree["type"] != "PAGE" {
        return Err("Studio typography requires a page".into());
    }
    let variables = backend.call("engine.execute", json!({"command":"variable.list","params":{}}))?;
    let groups = studio_sizes(&variables);
    let mut plan = Changes::default();
    if tree["locked"] != true {
        for frame in rows(&tree["children"]) {
            plan.frame(frame, &groups);
        }
    }
    let mut commands = Vec::new();
    let weights = plan.weights.len();
    if weights > 0 {
        commands.push(json!({"command":"node.set","params":{"ids":plan.weights,"props":{"fontWeight":600}}}));
    }
    let mut sizes = 0;
    for (px, ids) in plan.sizes {
        sizes += ids.len();
        commands.push(json!({"command":"node.set","params":{"ids":ids,"props":{"fontSize":px}}}));
    }
    for (var, ids) in plan.bindings {
        sizes += ids.len();
        commands.push(json!({"command":"variable.bind","params":{"ids":ids,"field":"fontSize","variable":var}}));
    }
    if !commands.is_empty() {
        backend.call("engine.execute", json!({"command":"command.batch","params":{"label":"Refine Studio typography","commands":commands}}))?;
    }
    Ok(json!({"weights":weights,"sizes":sizes}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keep_five_levels_without_enlarging_or_flattening_display_text() {
        let counts = BTreeMap::from([(12, 12), (14, 12), (16, 7), (20, 3), (24, 2), (32, 1), (36, 1)]);
        let result = scale(counts, &BTreeSet::new());
        assert_eq!(result.values().copied().collect::<BTreeSet<_>>(), BTreeSet::from([12, 14, 16, 20, 32]));
        assert_eq!(result.get(&24), Some(&20));
        assert_eq!(result.get(&36), Some(&32));
    }
    #[test]
    fn protect_locked_styled_and_instance_content() {
        let mut plan = Changes::default();
        let tree = json!({"children":[
            {"type":"TEXT","id":1,"fontSize":20,"fontWeight":700,"boundVariables":{"fontSize":"brand"}},
            {"type":"TEXT","id":2,"fontSize":20,"fontWeight":700,"boundVariables":{"fontWeight":"bold"}},
            {"type":"TEXT","id":3,"fontSize":20,"fontWeight":700,"styles":{"text":"heading"}},
            {"type":"INSTANCE","children":[{"type":"TEXT","id":4,"fontSize":20,"fontWeight":700}]},
            {"locked":true,"children":[{"type":"TEXT","id":5,"fontSize":20,"fontWeight":700}]}
        ]});
        plan.frame(&tree, &BTreeMap::new());
        assert_eq!(plan.weights, vec![1]);
        assert!(plan.bindings.is_empty());
    }
    #[test]
    fn compacting_a_linked_heading_keeps_its_token_and_other_artboards_intact() {
        let mut backend = figcraft_mcp::Headless::new();
        let page = backend.session.page().unwrap().0;
        let mut execute = |name: &str, params: Value| backend.call("engine.execute", json!({"command":name,"params":params})).unwrap();
        let a = execute("node.create", json!({"type":"frame","width":600,"height":600}));
        let b = execute("node.create", json!({"type":"frame","width":300,"height":600}));
        let mut last = Value::Null;
        for px in [12, 14, 16, 20, 24, 32, 36] {
            last = execute("node.create", json!({"parent":a["id"],"type":"text","text":"Heading","props":{"fontSize":px,"fontWeight":700}}));
        }
        let outside = execute("node.create", json!({"parent":b["id"],"type":"text","text":"Other","props":{"fontSize":36,"fontWeight":600}}));
        super::super::tokens::bind_page(&mut backend, page).unwrap();
        let get = |backend: &mut dyn Backend, id: &Value| backend.call("node.get", json!({"id":id})).unwrap();
        let before = get(&mut backend, &outside["id"]);
        let stats = prepare(&mut backend, page).unwrap();
        assert_eq!(stats["weights"], 4);
        let heading = get(&mut backend, &last["id"]);
        assert_eq!(heading["fontSize"], 32.0);
        assert_eq!(heading["fontWeight"], 600);
        assert!(heading["boundVariables"]["fontSize"].is_string());
        assert_ne!(heading["boundVariables"]["fontSize"], before["boundVariables"]["fontSize"]);
        assert_eq!(get(&mut backend, &outside["id"]), before);
        assert_eq!(prepare(&mut backend, page).unwrap(), json!({"weights":0,"sizes":0}));
    }
}

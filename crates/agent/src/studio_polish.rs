//! Before binding recurring metrics use the document's own audit for the
//! target nodes, configured grid and proposed distances.
use figcraft_mcp::Backend;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[path = "studio_gradients.rs"]
mod gradients;

fn rows(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn owned_spaces(vars: &Value) -> BTreeMap<&str, f64> {
    let collections: BTreeSet<_> = rows(&vars["collections"])
        .filter(|c| {
            c["library"].is_null()
                && rows(&c["modes"]).count() == 1
                && c["name"]
                    .as_str()
                    .is_some_and(|n| n == "Studio metrics" || n.strip_prefix("Studio metrics ").is_some_and(|i| i.parse::<u32>().is_ok()))
        })
        .filter_map(|c| c["id"].as_str())
        .collect();
    rows(&vars["variables"])
        .filter_map(|v| {
            let values = v["values"].as_object()?;
            let x = values.values().next()?;
            let px = x["value"].as_f64()?;
            (collections.contains(v["collection"].as_str()?)
                && v["library"].is_null()
                && v["resolvedType"] == "number"
                && v["scopes"] == json!(["GAP"])
                && values.len() == 1
                && x["type"] == "number"
                && v["name"] == format!("space/{px}"))
            .then_some((v["id"].as_str()?, px))
        })
        .collect()
}

// Distributed alignment keeps both plot labels at their original edges,
// even when the interval between them encodes a subpixel measurement.
fn measured_axis(n: &Value) -> Option<(&'static str, f64)> {
    let l = &n["layout"];
    let axis = l["mode"].as_str()?;
    let (pos, dim) = match axis {
        "horizontal" => ("x", "width"),
        "vertical" => ("y", "height"),
        _ => return None,
    };
    let size = n[dim].as_f64()?;
    let gap = l["gap"].as_f64()?;
    let [a, b] = n["children"].as_array()?.as_slice() else { return None };
    let unrotated = |v: &Value| v["rotation"].as_f64().unwrap_or_default() == 0.;
    let label = |c: &Value| c["type"] == "TEXT" && c["visible"] != false && c["absolute"] != true && c["sizing"][axis] != "fill" && unrotated(c);
    (n["type"] == "FRAME"
        && n["sizing"][axis] == "fixed"
        && n["boundVariables"][dim].is_null()
        && unrotated(n)
        && gap > 0.
        && l["wrap"] != true
        && l["mainAlign"] == "min"
        && rows(&l["padding"]).all(|p| p.as_f64() == Some(0.))
        && label(a)
        && label(b)
        && a[pos].as_f64()?.abs() < 0.001
        && (a[dim].as_f64()? + gap - b[pos].as_f64()?).abs() < 0.001
        && (b[pos].as_f64()? + b[dim].as_f64()? - size).abs() < 0.001)
        .then_some((dim, size))
}

#[derive(Default)]
struct Spacing<'a> {
    findings: BTreeMap<u64, &'a Value>,
    owned: BTreeMap<&'a str, f64>,
    dimensions: BTreeMap<String, (&'static str, f64, Vec<u64>)>,
    changed: Vec<u64>,
}
impl Spacing<'_> {
    fn visit(&mut self, n: &Value, cmd: &mut Vec<Value>) {
        if n["locked"] == true || n["visible"] == false || n["type"] == "INSTANCE" || !n["mainComponent"].is_null() {
            return;
        }
        if let Some(id) = n["id"].as_u64()
            && let Some(&s) = self.findings.get(&id)
        {
            self.adjust(n, id, s, cmd);
        }
        for c in rows(&n["children"]) {
            self.visit(c, cmd);
        }
    }
    fn adjust(&mut self, n: &Value, id: u64, s: &Value, cmd: &mut Vec<Value>) {
        let layout = &n["layout"];
        let bound = &n["boundVariables"];
        let mut props = json!({});
        let mut set = |field: &str, aliases: &[&str], old: &Value, target: &Value| {
            if !target.is_number() || old == target || aliases.iter().any(|&a| !bound[a].is_null()) {
                return;
            }
            if !bound[field].is_null() {
                let Some(v) = bound[field].as_str().and_then(|key| self.owned.get(key)) else { return };
                if Some(*v) != old.as_f64() {
                    return;
                }
                cmd.push(json!({"command":"variable.bind","params":{"ids":[id],"field":field,"variable":null}}));
            }
            props[field] = target.clone();
        };
        set("gap", &["columnGap", "itemSpacing"], &layout["gap"], &s["gap"]);
        set("crossGap", &["rowGap", "counterAxisSpacing"], &layout["crossGap"], &s["crossGap"]);
        for (i, field) in ["paddingTop", "paddingRight", "paddingBottom", "paddingLeft"].iter().enumerate() {
            set(field, &["padding", if i % 2 == 0 { "paddingVertical" } else { "paddingHorizontal" }], &layout["padding"][i], &s["padding"][i]);
        }
        if props["gap"].is_number()
            && let Some((dim, value)) = measured_axis(n)
        {
            props["gap"] = json!(0);
            props["mainAlign"] = json!("spaceBetween");
            self.dimensions.entry(format!("plot/{dim}/{value}")).or_insert_with(|| (dim, value, Vec::new())).2.push(id);
        }
        if props.as_object().is_some_and(|p| !p.is_empty()) {
            cmd.push(json!({"command":"node.set","params":{"ids":[id],"props":props}}));
            self.changed.push(id);
        }
    }
    fn bind(&self, vars: &Value, cmd: &mut Vec<Value>) {
        if self.dimensions.is_empty() {
            return;
        }
        let base = "Studio plot dimensions";
        let mut collection = base.to_owned();
        let mut suffix = 2;
        while rows(&vars["collections"]).any(|c| c["name"] == collection) {
            collection = format!("{base} {suffix}");
            suffix += 1;
        }
        let index = cmd.len();
        cmd.push(json!({"command":"variable.createCollection","params":{"name":collection}}));
        for (name, (field, value, ids)) in &self.dimensions {
            let var = json!({"$step":cmd.len(),"field":"id"});
            cmd.push(
                json!({"command":"variable.create","params":{"collection":{"$step":index,"field":"id"},"name":name,"type":"number","value":value}}),
            );
            cmd.push(json!({"command":"variable.update","params":{"variable":var,"scopes":["WIDTH_HEIGHT"]}}));
            cmd.push(json!({"command":"variable.bind","params":{"variable":var,"ids":ids,"field":field}}));
        }
    }
}

fn audit(b: &mut dyn Backend, page: u64) -> Result<Value, String> {
    b.call(
        "engine.execute",
        json!({"command":"design.audit","params":{"ids":[page],"rules":["spacing.off-grid","color.gradient","color.gradient-text"]}}),
    )
}
pub(super) fn prepare(b: &mut dyn Backend, page: u64) -> Result<Value, String> {
    let before = audit(b, page)?;
    let mut commands = Vec::new();
    let mut spacing = Vec::new();
    let mut paints = 0;
    if rows(&before["findings"]).next().is_some() {
        let tree=b.call("node.get",json!({"id":page,"depth":64,"fields":["id","name","type","visible","locked","layout","boundVariables","styles","fills","strokes","styledRuns","textStyleRanges","sizing","absolute","x","y","width","height","rotation","mainComponent"]}))?;
        if tree["type"] != "PAGE" {
            return Err("Studio polish requires a page".into());
        }
        let vars = b.call("engine.execute", json!({"command":"variable.list","params":{}}))?;
        let mut plan = Spacing {
            owned: owned_spaces(&vars),
            findings: rows(&before["findings"])
                .filter(|f| f["rule"] == "spacing.off-grid")
                .filter_map(|f| Some((f["node"].as_u64()?, &f["suggestion"])))
                .collect(),
            ..Spacing::default()
        };
        plan.visit(&tree, &mut commands);
        plan.bind(&vars, &mut commands);
        spacing = plan.changed;
        paints = gradients::append(&tree, &before, &vars, &mut commands);
    }
    let after = if commands.is_empty() {
        None
    } else {
        b.call("engine.execute", json!({"command":"command.batch","params":{"label":"Refine Studio spacing and gradients","commands":commands}}))?;
        Some(audit(b, page)?)
    };
    let result = after.as_ref().unwrap_or(&before);
    Ok(
        json!({"before":before["byRule"],"after":result["byRule"],"truncated":result["truncated"],"remaining":result["findings"],"spacing":spacing,"gradients":paints,"commands":commands.len()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_pass_uses_the_document_grid_and_respects_protected_frames() {
        let mut backend = figcraft_mcp::Headless::new();
        let page = backend.session.page().unwrap().0;
        let mut execute = |name: &str, params: Value| backend.call("engine.execute", json!({"command":name,"params":params})).unwrap();
        execute("design.configure", json!({"grid":8}));
        let f = execute(
            "node.create",
            json!({"type":"frame","width":220,"height":100,"props":{"layout":"horizontal","wrap":true,"gap":6,"crossGap":13,"padding":[0,12,16,19]}}),
        );
        let locked = execute("node.create", json!({"type":"frame","width":60,"height":20,"props":{"layout":"vertical","gap":6,"locked":true}}));
        let first = prepare(&mut backend, page).unwrap();
        assert_eq!(first["spacing"], json!([f["id"]]));
        assert_eq!(first["remaining"], json!([]));
        let protected = backend.call("node.get", json!({"id":locked["id"]})).unwrap();
        assert_eq!(protected["locked"], true);
        assert_eq!(protected["layout"]["gap"], 6.0);
        let n = backend.call("node.get", json!({"id":f["id"]})).unwrap();
        assert_eq!(n["layout"]["gap"], 8.0);
        assert_eq!(n["layout"]["crossGap"], 16.0);
        assert_eq!(n["layout"]["padding"], json!([0., 16., 16., 16.]));
        assert_eq!(prepare(&mut backend, page).unwrap()["commands"], 0);
    }

    #[test]
    fn only_reassign_generated_literal_spacing() {
        let mut v = json!({"collections":[{"name":"Studio metrics","id":"c","modes":["default"]}],"variables":[
            {"name":"space/6","id":"generated","collection":"c","resolvedType":"number","scopes":["GAP"],"values":{"default":{"type":"number","value":6}}}
        ]});
        let frame = json!({"id":7,"layout":{"gap":6,"padding":[5,6,0,0]},"boundVariables":{"gap":"generated","paddingTop":"brand","paddingHorizontal":"alias"}});
        let suggestion = json!({"gap":8,"padding":[4,8,0,0]});
        let mut plan = Spacing { owned: owned_spaces(&v), findings: BTreeMap::from([(7, &suggestion)]), ..Spacing::default() };
        let mut cmd = Vec::new();
        plan.visit(&frame, &mut cmd);
        assert_eq!(cmd.len(), 2);
        assert_eq!(cmd[0]["params"]["field"], "gap");
        assert_eq!(cmd[1]["params"]["props"], json!({"gap":8}));
        v["collections"][0]["modes"] = json!(["default", "compact"]);
        assert!(owned_spaces(&v).is_empty());
        v["collections"][0] = json!({"name":"Brand","id":"c","modes":["default"]});
        assert!(owned_spaces(&v).is_empty());
    }

    #[test]
    fn preserve_measured_label_positions_only_when_flush_and_fixed() {
        let mut frame = json!({"type":"FRAME","sizing":{"horizontal":"fixed"},"width":58.25,
            "layout":{"mode":"horizontal","gap":18.25,"mainAlign":"min","padding":[0,0,0,0]},
            "children":[{"type":"TEXT","x":0,"width":20},{"type":"TEXT","x":38.25,"width":20}]});
        assert_eq!(measured_axis(&frame), Some(("width", 58.25)));
        let mut integral = frame.clone();
        integral["width"] = json!(58);
        integral["layout"]["gap"] = json!(18);
        integral["children"][1]["x"] = json!(38);
        assert_eq!(measured_axis(&integral), Some(("width", 58.0)));
        frame["width"] = json!(59);
        assert!(measured_axis(&frame).is_none());
        frame["width"] = json!(58.25);
        frame["sizing"]["horizontal"] = json!("fill");
        assert!(measured_axis(&frame).is_none());
    }
}

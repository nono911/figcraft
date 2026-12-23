//! Recover editable stacks in the newly generated canvas without redistributing its content.
//! Only consecutive siblings with an exact common alignment and gap can join a stack.
use figcraft_mcp::Backend;
use serde_json::{Value, json};

const FIELDS: &[&str] = &[
    "id",
    "type",
    "visible",
    "locked",
    "opacity",
    "rotation",
    "isMask",
    "layout",
    "sizing",
    "absolute",
    "x",
    "y",
    "width",
    "height",
    "boundVariables",
    "interactions",
    "propertyReferences",
    "absoluteBounds",
];

fn children(node: &Value) -> &[Value] {
    node["children"].as_array().map_or(&[], Vec::as_slice)
}

fn shown(n: &Value) -> bool {
    n["visible"] != false && n["opacity"].as_f64() != Some(0.0)
}

fn editable(n: &Value) -> bool {
    shown(n) && n["locked"] != true && n["isMask"] != true && n["rotation"].as_f64().unwrap_or_default() == 0.0
}

#[derive(Clone, Copy)]
struct Bounds {
    start: [f64; 2],
    end: [f64; 2],
}

impl Bounds {
    fn read(n: &Value) -> Option<Self> {
        let (x, y) = (n["x"].as_f64()?, n["y"].as_f64()?);
        let (w, h) = (n["width"].as_f64()?, n["height"].as_f64()?);
        (w > 0.0 && h > 0.0).then_some(Self { start: [x, y], end: [x + w, y + h] })
    }
    fn union(self, other: Self) -> Self {
        Self { start: std::array::from_fn(|i| self.start[i].min(other.start[i])), end: std::array::from_fn(|i| self.end[i].max(other.end[i])) }
    }
    fn overlaps(self, other: Self) -> bool {
        (0..2).all(|i| self.start[i] < other.end[i] && self.end[i] > other.start[i])
    }
}

struct Item {
    id: Value,
    bounds: Bounds,
    content: bool,
}

impl Item {
    fn read(n: &Value) -> Option<Self> {
        let stable = |key: &str| n["sizing"][key].is_null() || n["sizing"][key] == "fixed" || (n["type"] == "TEXT" && n["sizing"][key] == "hug");
        if !editable(n) || n["absolute"] == true || !stable("horizontal") || !stable("vertical") {
            return None;
        }
        let content = matches!(n["type"].as_str(), Some("TEXT" | "FRAME" | "INSTANCE"));
        Some(Self { id: n["id"].clone(), bounds: Bounds::read(n)?, content })
    }
}

struct Run {
    start: usize,
    len: usize,
    axis: usize,
    gap: f64,
    align: &'static str,
    bounds: Bounds,
}

// Keep the original paint order. Never sort children, infer through an overlap,
// or use an average gap that would move later siblings.
fn aligned(items: &[Item], start: usize, axis: usize) -> Option<Run> {
    let rest = items.get(start..)?;
    let first = rest.first()?;
    let gap = rest.get(1)?.bounds.start[axis] - first.bounds.end[axis];
    if gap < 0.0 {
        return None;
    }
    let cross = 1 - axis;
    let anchor = |b: Bounds| [b.start[cross], (b.start[cross] + b.end[cross]) * 0.5, b.end[cross]];
    let base = anchor(first.bounds);
    let mut candidates = [true; 3];
    let mut bounds = first.bounds;
    let mut len = 1;
    let mut align = "min";
    for item in rest.iter().skip(1) {
        if (item.bounds.start[axis] - bounds.end[axis] - gap).abs() > 1e-6 {
            break;
        }
        for ((same, lo), hi) in candidates.iter_mut().zip(base).zip(anchor(item.bounds)) {
            *same &= (lo - hi).abs() < 1e-6;
        }
        let Some((name, _)) = ["min", "center", "max"].into_iter().zip(candidates).find(|(_, same)| *same) else { break };
        align = name;
        bounds = bounds.union(item.bounds);
        len += 1;
    }
    (len >= 2 && rest.iter().take(len).any(|i| i.content)).then_some(Run { start, len, axis, gap, align, bounds })
}

fn best_run(items: &[Item]) -> Option<Run> {
    (0..items.len())
        .flat_map(|i| [0, 1].into_iter().filter_map(move |axis| aligned(items, i, axis)))
        .max_by_key(|r| (r.len, std::cmp::Reverse(r.start)))
}

fn padding(frame: &Value, b: Bounds) -> Option<[f64; 4]> {
    let values = [b.start[1], frame["width"].as_f64()? - b.end[0], frame["height"].as_f64()? - b.end[1], b.start[0]];
    values.iter().all(|v| *v >= 0.0).then_some(values)
}

fn layout_props(run: &Run, pad: [f64; 4]) -> Value {
    let direction = if run.axis == 0 { "horizontal" } else { "vertical" };
    json!({"layout":direction,"padding":pad,"gap":run.gap,"crossAlign":run.align,"strokesIncluded":false})
}

#[derive(Default)]
struct Plan {
    commands: Vec<Value>,
    converted: usize,
    wrapped: usize,
    retired: Vec<u64>,
}

impl Plan {
    fn arrange(&mut self, frame: &Value, mut items: Vec<Item>) {
        // Keep plots and long, irregular lists freeform unless an entire run fits.
        let mut wraps = 0;
        while let Some(run) = best_run(&items) {
            if run.len == items.len() {
                if let Some(pad) = padding(frame, run.bounds) {
                    self.commands.push(json!({"command":"node.set","params":{"id":frame["id"],"props":layout_props(&run,pad)}}));
                    self.converted += 1;
                }
                break;
            }
            if wraps >= 12 || items.len() > 64 {
                break;
            }
            let end = run.start + run.len;
            let ids: Vec<_> = items.iter().skip(run.start).take(run.len).map(|i| &i.id).collect();
            let name = if run.axis == 0 { "Row" } else { "Column" };
            let id = json!({"$step":self.commands.len(),"field":"id"});
            self.commands.push(json!({"command":"object.frameSelection","params":{"ids":ids,"name":name}}));
            let mut props = layout_props(&run, [0.0; 4]);
            props["clip"] = json!(false);
            self.commands.push(json!({"command":"node.set","params":{"id":id,"props":props}}));
            items.splice(run.start..end, [Item { id, bounds: run.bounds, content: true }]);
            self.wrapped += 1;
            wraps += 1;
        }
    }

    fn visit(&mut self, frame: &Value) {
        if frame["type"] != "FRAME" || !editable(frame) {
            return;
        }
        let kids = children(frame);
        for child in kids {
            self.visit(child);
            if redundant_link(child, kids)
                && let Some(id) = child["id"].as_u64()
            {
                self.retired.push(id);
            }
        }
        if !frame["layout"].is_null() || !(2..=128).contains(&kids.len()) || spacing_bound(frame) {
            return;
        }
        if let Some(items) = kids.iter().map(Item::read).collect::<Option<Vec<_>>>() {
            self.arrange(frame, items);
        }
    }

    fn page(page: &Value) -> Self {
        let mut plan = Self::default();
        for frame in children(page) {
            plan.visit(frame);
        }
        if !plan.retired.is_empty() {
            plan.commands.push(json!({"command":"proto.interaction.clear","params":{"ids":plan.retired}}));
        }

        plan
    }
}

fn spacing_bound(n: &Value) -> bool {
    n["boundVariables"]
        .as_object()
        .is_some_and(|vars| vars.keys().any(|k| k.starts_with("padding") || matches!(k.as_str(), "gap" | "columnGap" | "itemSpacing" | "visible")))
}

// A hidden caption replaced by real menu links may retain its original click.
// Retire only an unbound, single navigation with an identical, visible replacement
// in an overlapping sibling. Preserve dynamic controls and all unique destinations.
fn redundant_link(n: &Value, siblings: &[Value]) -> bool {
    if n["visible"] != false || n["type"] != "TEXT" || n["locked"] == true || spacing_bound(n) || !n["propertyReferences"].is_null() {
        return false;
    }
    let Some([link]) = n["interactions"].as_array().map(Vec::as_slice) else { return false };
    let Some([action]) = link["actions"].as_array().map(Vec::as_slice) else { return false };
    let Some(bounds) = Bounds::read(&n["absoluteBounds"]) else { return false };
    link["trigger"]["type"] == "onClick"
        && action["type"] == "navigate"
        && action["dest"].is_u64()
        && siblings.iter().any(|s| visible_link(s, link, bounds))
}

fn visible_link(n: &Value, link: &Value, bounds: Bounds) -> bool {
    if !shown(n) || !Bounds::read(&n["absoluteBounds"]).is_some_and(|other| bounds.overlaps(other)) {
        return false;
    }
    n["interactions"].as_array().is_some_and(|links| links.contains(link))
        || (n["type"] == "FRAME" && children(n).iter().any(|c| visible_link(c, link, bounds)))
}

pub(super) fn prepare(backend: &mut dyn Backend, page: u64) -> Result<Value, String> {
    let tree = backend.call("node.get", json!({"id":page,"depth":64,"fields":FIELDS}))?;
    if tree["type"] != "PAGE" || tree["id"] != page {
        return Err("Expected the generated Studio page".into());
    }
    let mut plan = Plan::page(&tree);
    if plan.wrapped > 0 {
        // Frame selection changes the active selection. Restore it inside the same undo step.
        let doc = backend.call("document.inspect", json!({"depth":0,"fields":["id"]}))?;
        let selection = doc["selection"].as_array().ok_or("Missing selection before layout")?;
        plan.commands.push(json!({"command":"select.set","params":{"ids":selection}}));
    }
    if !plan.commands.is_empty() {
        backend.call(
            "engine.execute",
            json!({"command":"command.batch","params":{"label":"Organize Studio layout and links","commands":plan.commands}}),
        )?;
    }
    Ok(json!({"converted":plan.converted,"wrapped":plan.wrapped,"retiredDuplicateLinks":plan.retired}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(b: &mut dyn Backend, name: &str, params: Value) -> Value {
        b.call("engine.execute", json!({"command":name,"params":params})).unwrap()
    }

    #[test]
    fn real_layout_reflows_preserves_geometry_and_is_idempotent() {
        let mut b = figcraft_mcp::Headless::new();
        let page = b.session.page().unwrap().0;
        let frame = command(&mut b, "node.create", json!({"type":"frame","width":300,"height":120}))["id"].clone();
        let add = |b: &mut dyn Backend, x, y, w, h| {
            command(b, "node.create", json!({"type":"frame","parent":frame,"x":x,"y":y,"width":w,"height":h}))["id"].clone()
        };
        let left = add(&mut b, 12, 8, 80, 40);
        let right = add(&mut b, 108, 8, 70, 40);
        let bottom = add(&mut b, 12, 68, 166, 36);
        let get = |b: &mut dyn Backend, id: &Value| b.call("node.get", json!({"id":id,"depth":0,"fields":["absoluteBounds","layout"]})).unwrap();
        let bounds = |b: &mut dyn Backend| [&left, &right, &bottom].map(|id| get(b, id)["absoluteBounds"].clone());
        let before = bounds(&mut b);
        command(&mut b, "select.set", json!({"ids":[left]}));
        prepare(&mut b, page).unwrap();
        assert_eq!(before, bounds(&mut b));
        assert_eq!(get(&mut b, &frame)["layout"]["mode"], "vertical");
        assert_eq!(b.call("document.inspect", json!({"depth":0})).unwrap()["selection"], json!([left]));
        let again = prepare(&mut b, page).unwrap();
        assert_eq!(again["wrapped"], 0);
        assert_eq!(again["converted"], 0);
        command(&mut b, "node.set", json!({"id":left,"props":{"width":96}}));
        assert!(get(&mut b, &right)["absoluteBounds"]["x"].as_f64().unwrap() > before[1]["x"].as_f64().unwrap());
    }

    #[test]
    fn hidden_label_requires_the_same_visible_local_navigation() {
        let link = json!([{"trigger":{"type":"onClick"},"actions":[{"type":"navigate","dest":91}]}]);
        let old = json!({"id":7,"type":"TEXT","visible":false,"interactions":link,
            "absoluteBounds":{"x":12,"y":10,"width":160,"height":40}});
        let replacement = json!({"id":8,"type":"TEXT","interactions":link,
            "absoluteBounds":{"x":16,"y":14,"width":68,"height":32}});
        let menu = json!({"type":"FRAME","absoluteBounds":old["absoluteBounds"],"children":[replacement]});
        let retired = |label: &Value, menu: &Value| Plan::page(&json!({"children":[{"type":"FRAME","children":[label,menu]}]})).retired;
        assert_eq!(retired(&old, &menu), vec![7]);
        for key in ["visible", "locked", "boundVariables", "propertyReferences"] {
            let mut keep = old.clone();
            keep[key] = match key {
                "boundVariables" => json!({"visible":"VariableID:1"}),
                "propertyReferences" => json!({"visible":"open"}),
                _ => json!(true),
            };
            assert!(retired(&keep, &menu).is_empty());
        }
        let mut different = menu.clone();
        different["children"][0]["interactions"][0]["actions"][0]["dest"] = json!(92);
        assert!(retired(&old, &different).is_empty());
        let mut hidden = menu.clone();
        hidden["visible"] = json!(false);
        assert!(retired(&old, &hidden).is_empty());
        let mut distant = menu.clone();
        distant["children"][0]["absoluteBounds"]["x"] = json!(500);
        assert!(retired(&old, &distant).is_empty());
    }

    #[test]
    fn overlaps_and_protected_content_stay_freeform() {
        let frame = json!({"type":"FRAME","width":100,"height":50,"children":[
            {"type":"TEXT","id":5,"x":0,"y":0,"width":50,"height":24},
            {"type":"TEXT","id":6,"x":40,"y":0,"width":50,"height":24}]});
        let skip = |n: &Value| Plan::page(&json!({"children":[n]})).commands.is_empty();
        assert!(skip(&frame));
        let mut row = frame;
        row["children"][1]["x"] = json!(50);
        assert!(!skip(&row));
        for (key, value) in [("locked", json!(true)), ("absolute", json!(true)), ("isMask", json!(true)), ("sizing", json!({"horizontal":"fill"}))] {
            let mut protected = row.clone();
            protected["children"][1][key] = value;
            assert!(skip(&protected));
        }
        row["type"] = json!("INSTANCE");
        assert!(skip(&row));
    }
}

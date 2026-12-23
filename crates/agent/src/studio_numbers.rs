//! Plan scoped numeric bindings for one generated page. Numeric equality alone is
//! not evidence that two properties should change together.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn rows(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Space,
    Radius,
    Size,
    Opacity,
}
impl Kind {
    fn scope(self) -> &'static str {
        match self {
            Self::Space => "GAP",
            Self::Radius => "CORNER_RADIUS",
            Self::Size => "FONT_SIZE",
            Self::Opacity => "OPACITY",
        }
    }
    fn name(self, value: f64) -> String {
        let group = match self {
            Self::Space => "space",
            Self::Radius => "radius",
            Self::Size => "font/size",
            Self::Opacity => "opacity",
        };
        format!("{group}/{value}")
    }
}

type Fields = BTreeMap<&'static str, Vec<u64>>;
#[derive(Default)]
struct Plan {
    groups: BTreeMap<(Kind, String), (f64, Fields)>,
    dormant: Vec<(u64, f64)>,
}
impl Plan {
    fn add(&mut self, id: u64, kind: Kind, field: &'static str, value: f64) {
        self.groups.entry((kind, kind.name(value))).or_insert_with(|| (value, Fields::new())).1.entry(field).or_default().push(id);
    }

    fn visit(&mut self, n: &Value, local: &BTreeSet<u64>) {
        let Some(id) = n["id"].as_u64() else { return };
        if n["locked"] == true || n["visible"] == false {
            return;
        }
        // Local instances inherit from their master. A kit master can be on a
        // different page: bind only the generated root, never edit the kit.
        let instance = n["type"] == "INSTANCE";
        if instance && n["mainComponent"].as_u64().is_some_and(|m| local.contains(&m)) {
            return;
        }
        if n["type"] != "PAGE" {
            self.layout(n, id);
            self.appearance(n, id);
        }
        if !instance {
            for child in rows(&n["children"]) {
                self.visit(child, local);
            }
        }
    }

    fn layout(&mut self, n: &Value, id: u64) {
        let layout = &n["layout"];
        let bound = &n["boundVariables"];
        let free = |names: &[&str]| names.iter().all(|key| bound.get(*key).is_none());
        if layout["mode"] != "grid"
            && free(&["gap", "columnGap", "itemSpacing"])
            && let Some(v) = positive(&layout["gap"])
        {
            if matches!(layout["mainAlign"].as_str(), Some("spaceBetween" | "spaceAround" | "spaceEvenly"))
                || rows(&n["children"]).filter(|c| c["visible"] != false).take(2).count() < 2
            {
                self.dormant.push((id, v));
            } else {
                self.add(id, Kind::Space, "gap", v);
            }
        }
        if layout["wrap"] == true
            && free(&["crossGap", "rowGap", "counterAxisSpacing"])
            && let Some(v) = positive(&layout["crossGap"])
        {
            self.add(id, Kind::Space, "crossGap", v);
        }
        for ((field, axis), value) in [
            ("paddingTop", "paddingVertical"),
            ("paddingRight", "paddingHorizontal"),
            ("paddingBottom", "paddingVertical"),
            ("paddingLeft", "paddingHorizontal"),
        ]
        .into_iter()
        .zip(rows(&layout["padding"]))
        {
            if free(&[field, axis, "padding"])
                && let Some(v) = positive(value)
            {
                self.add(id, Kind::Space, field, v);
            }
        }
    }

    fn appearance(&mut self, n: &Value, id: u64) {
        let bound = &n["boundVariables"];
        let corners = ["topLeftRadius", "topRightRadius", "bottomRightRadius", "bottomLeftRadius"];
        if bound.get("cornerRadius").is_none() {
            let radius = &n["cornerRadius"];
            if let Some(v) = positive(radius)
                && corners.iter().all(|key| bound.get(*key).is_none())
            {
                self.add(id, Kind::Radius, "cornerRadius", v);
            } else {
                for (field, r) in corners.into_iter().zip(rows(radius)) {
                    if bound.get(field).is_none()
                        && let Some(v) = positive(r)
                    {
                        self.add(id, Kind::Radius, field, v);
                    }
                }
            }
        }
        if n["type"] == "TEXT"
            && bound.get("fontSize").is_none()
            && n["styles"]["text"].is_null()
            && rows(&n["textStyleRanges"]).next().is_none()
            && rows(&n["styledRuns"]).next().is_none()
            && let Some(v) = positive(&n["fontSize"])
        {
            self.add(id, Kind::Size, "fontSize", v);
        }
        if bound.get("opacity").is_none()
            && let Some(v) = positive(&n["opacity"]).filter(|v| *v < 0.99)
        {
            self.add(id, Kind::Opacity, "opacity", v);
        }
    }
}

fn positive(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| *x > 0.01 && x.is_finite())
}
fn exact(v: &Value, name: &str, kind: Kind, value: f64) -> bool {
    v["name"] == name
        && v["resolvedType"] == "number"
        && v["library"].is_null()
        && v["scopes"] == json!([kind.scope()])
        && v["values"].as_object().is_some_and(|m| !m.is_empty() && m.values().all(|x| x["type"] == "number" && x["value"].as_f64() == Some(value)))
}

pub(super) fn append(tree: &Value, local: &BTreeSet<u64>, vars: &Value, commands: &mut Vec<Value>) -> Value {
    let mut plan = Plan::default();
    plan.visit(tree, local);
    // An inactive gap does not define a new scale. Bind it only if its
    // number is already present (including tokens planned in this batch).
    let mut known: BTreeSet<_> = plan.groups.values().map(|(v, _)| v.to_bits()).collect();
    for var in rows(&vars["variables"]).filter(|v| v["resolvedType"] == "number") {
        if let Some(m) = var["values"].as_object() {
            known.extend(m.values().filter_map(|x| positive(&x["value"])).map(f64::to_bits));
        }
    }
    for (id, v) in std::mem::take(&mut plan.dormant) {
        if known.contains(&v.to_bits()) {
            plan.add(id, Kind::Space, "gap", v);
        }
    }
    let mut counts = BTreeMap::<_, usize>::new();
    let mut collection = None;
    for ((kind, name), (value, fields)) in plan.groups {
        let reference = if let Some(v) = rows(&vars["variables"]).find(|v| exact(v, &name, kind, value)) {
            v["id"].clone()
        } else {
            let owner = collection.get_or_insert_with(|| {
                let mut label = "Studio metrics".to_owned();
                let mut suffix = 2;
                while rows(&vars["collections"]).any(|c| c["name"] == label) {
                    label = format!("Studio metrics {suffix}");
                    suffix += 1;
                }
                let step = commands.len();
                commands.push(json!({"command":"variable.createCollection","params":{"name":label,"modes":["Default"]}}));
                step
            });
            let step = commands.len();
            commands.push(
                json!({"command":"variable.create","params":{"collection":{"$step":*owner,"field":"id"},"name":name,"type":"number","value":value}}),
            );
            commands.push(json!({"command":"variable.update","params":{"variable":{"$step":step,"field":"id"},"scopes":[kind.scope()]}}));
            json!({"$step":step,"field":"id"})
        };
        for (field, ids) in fields {
            *counts.entry(kind.scope()).or_default() += ids.len();
            commands.push(json!({"command":"variable.bind","params":{"ids":ids,"field":field,"variable":reference}}));
        }
    }
    json!(counts)
}

//! Turn audited hue washes into editable, single-hue shading without replacing the gradient.
use std::collections::{BTreeMap, BTreeSet};

use figcraft_color::{Color, Gradient, Hsb, Hsl, Paint, PaintKind};
use serde_json::{Value, json};

fn rows(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

// Use the same chroma and hue tolerances as the design audit to distinguish shading from a wash.
// The audit reports layers, so we still need to identify which of their individual paints changes hue.
fn chroma(color: Color) -> f32 {
    let [r, g, b, _] = color.to_rgba8();
    f32::from(r.max(g).max(b) - r.min(g).min(b)) / 255.0
}

fn changes_hue(gradient: &Gradient) -> bool {
    let mut hues: Vec<_> = gradient.stops.iter().filter(|s| chroma(s.color) >= 0.06).map(|s| Hsb::from_color(s.color).h).collect();
    hues.sort_by(f32::total_cmp);
    let (Some(first), Some(last)) = (hues.first(), hues.last()) else { return false };
    let widest_gap = hues.windows(2).map(|w| w[1] - w[0]).fold(first + 360.0 - last, f32::max);
    360.0 - widest_gap > 30.0
}

/// Keep the stop's original luminance, saturation and alpha while moving its hue. Using the
/// lightness of an HSL coordinate alone would dramatically change the tone of greens and blues.
fn shade(color: Color, hue: f32) -> Color {
    if chroma(color) < 0.06 {
        return color;
    }
    let original = Hsl::from_color(color);
    let luminance = color.luminance();
    let (mut low, mut high) = (0.0, 1.0);
    let at = |l| Hsl { h: hue, s: original.s, l }.to_color();
    for _ in 0..24 {
        let mid = (low + high) / 2.0;
        if at(mid).luminance() < luminance {
            low = mid;
        } else {
            high = mid;
        }
    }
    at((low + high) / 2.0).with_alpha(color.a)
}

fn shading(gradient: &Gradient) -> Option<Vec<Color>> {
    if !changes_hue(gradient) {
        return None;
    }
    // Anchor to an actual stop: the most visible chromatic colour, with ties favouring the first.
    let anchor = gradient
        .stops
        .iter()
        .filter(|s| chroma(s.color) >= 0.06)
        .max_by(|a, b| (chroma(a.color) * a.color.a).total_cmp(&(chroma(b.color) * b.color.a)).then_with(|| b.position.total_cmp(&a.position)))?;
    let hue = Hsb::from_color(anchor.color).h;
    Some(gradient.stops.iter().map(|s| shade(s.color, hue)).collect())
}

fn paint_is_linked(node: &Value, list: &str, index: usize) -> bool {
    let first = if list == "fills" { "fill" } else { "stroke" };
    if !node["styles"][first].is_null() {
        return true;
    }
    let prefix = format!("{list}/{index}/");
    node["boundVariables"].as_object().is_some_and(|bindings| {
        bindings
            .keys()
            .any(|k| (index == 0 && k == first) || k.strip_prefix(&prefix).is_some_and(|field| field == "color" || field.starts_with("stops/")))
    })
}

/// Take a real colour from the text gradient near its middle tone when its alpha is uniform.
/// A fade or a styled range may be intentional, so leave those to the designer.
fn text_color(gradient: &Gradient) -> Option<Color> {
    let first = gradient.stops.first()?.color;
    if first.a == 0.0 || gradient.stops.iter().any(|s| (s.color.a - first.a).abs() > 0.0001) {
        return None;
    }
    let middle = gradient.sample(0.5).luminance();
    gradient.stops.iter().min_by(|a, b| (a.color.luminance() - middle).abs().total_cmp(&(b.color.luminance() - middle).abs())).map(|s| s.color)
}

type PaintTargets = BTreeMap<String, Vec<u64>>;

#[derive(Default)]
struct Edits {
    // Identical colours and slot paths across repeated views share an editable variable.
    colors: BTreeMap<[u32; 4], (Color, PaintTargets)>,
    replacements: Vec<Value>,
    count: usize,
}

impl Edits {
    fn bind(&mut self, id: u64, field: String, color: Color) {
        let key = [color.r.to_bits(), color.g.to_bits(), color.b.to_bits(), color.a.to_bits()];
        self.colors.entry(key).or_insert_with(|| (color, BTreeMap::new())).1.entry(field).or_default().push(id);
    }

    fn collect(&mut self, node: &Value, findings: &BTreeSet<u64>) {
        if node["locked"] == true || node["visible"] == false || node["type"] == "INSTANCE" {
            return;
        }
        if let Some(id) = node["id"].as_u64().filter(|id| findings.contains(id)) {
            let text = node["type"] == "TEXT";
            let mixed_text = text
                && (rows(&node["styledRuns"]).next().is_some()
                    || rows(&node["textStyleRanges"]).next().is_some()
                    || !node["styles"]["text"].is_null());
            if !mixed_text && node["type"] != "PAGE" {
                for list in ["fills", "strokes"] {
                    for (index, value) in rows(&node[list]).enumerate() {
                        if paint_is_linked(node, list, index) {
                            continue;
                        }
                        let Ok(mut paint) = serde_json::from_value::<Paint>(value.clone()) else { continue };
                        if !paint.visible || paint.opacity <= 0.0 {
                            continue;
                        }
                        let PaintKind::Gradient(gradient) = &paint.kind else { continue };
                        if text {
                            let Some(color) = text_color(gradient) else { continue };
                            paint.kind = PaintKind::Solid { color: color.with_alpha(1.0) };
                            // Keep paint opacity independent of the new variable's alpha.
                            paint.color_alpha = 1.0;
                            self.replacements.push(json!({
                                "command": if list == "fills" { "fill.set" } else { "stroke.set" },
                                "params": {"ids":[id],"index":index,"paint":paint}
                            }));
                            self.bind(id, format!("{list}/{index}/color"), color);
                        } else {
                            let Some(colors) = shading(gradient) else { continue };
                            // Binding gradient-stop colors directly keeps all stop positions, handles,
                            // opacity, visibility, blending and other entries of the paint stack intact.
                            for (stop, color) in colors.into_iter().enumerate() {
                                self.bind(id, format!("{list}/{index}/stops/{stop}/color"), color);
                            }
                        }
                        self.count += 1;
                    }
                }
            }
        }
        for child in rows(&node["children"]) {
            self.collect(child, findings);
        }
    }
}

pub(super) fn append(tree: &Value, audit: &Value, variables: &Value, commands: &mut Vec<Value>) -> usize {
    let findings = rows(&audit["findings"])
        .filter(|f| matches!(f["rule"].as_str(), Some("color.gradient" | "color.gradient-text")))
        .filter_map(|f| f["node"].as_u64())
        .collect();
    let mut edits = Edits::default();
    edits.collect(tree, &findings);
    if edits.count == 0 {
        return 0;
    }
    let names: BTreeSet<_> = rows(&variables["collections"]).filter_map(|c| c["name"].as_str()).collect();
    let base = "Studio gradient colors";
    let Some(collection) = (1..).map(|i| if i == 1 { base.to_owned() } else { format!("{base} {i}") }).find(|name| !names.contains(name.as_str()))
    else {
        return 0;
    };
    commands.extend(edits.replacements);
    let collection_step = commands.len();
    commands.push(json!({"command":"variable.createCollection","params":{"name":collection,"modes":["Default"]}}));
    let mut used_names = BTreeSet::new();
    for (_, (color, bindings)) in edits.colors {
        let base = format!("gradient/{}", color.to_css_hex().trim_start_matches('#').to_lowercase());
        let Some(name) = (1..).map(|i| if i == 1 { base.clone() } else { format!("{base}-{i}") }).find(|name| used_names.insert(name.clone())) else {
            continue;
        };
        let variable_step = commands.len();
        commands.push(json!({"command":"variable.create","params":{
            "collection":{"$step":collection_step,"field":"id"},"name":name,"type":"color",
            "value":color,"description":"Editable colour refined from an audited gradient."
        }}));
        for (field, ids) in bindings {
            commands.push(json!({"command":"variable.bind","params":{"ids":ids,"field":field,"variable":{"$step":variable_step,"field":"id"}}}));
        }
    }
    edits.count
}

#[cfg(test)]
mod tests {
    use super::*;
    use figcraft_mcp::{Backend, Headless};

    fn run(b: &mut Headless, command: &str, params: Value) -> Value {
        b.call("engine.execute", json!({"command":command,"params":params})).unwrap()
    }

    fn inspect(b: &mut Headless, id: &Value, depth: usize) -> Value {
        b.call("node.get", json!({"id":id,"depth":depth})).unwrap()
    }

    fn audit(b: &mut Headless) -> Value {
        run(b, "design.audit", json!({"scope":"page","rules":["color.gradient","color.gradient-text"]}))
    }

    #[test]
    fn native_stop_tokens_keep_geometry_alpha_and_tone() {
        let mut b = Headless::new();
        let page = json!(b.session.page().unwrap().0);
        let wash = json!({"type":"radialGradient","stops":[
            {"position":0.0,"color":"#9D64DDAA"},
            {"position":0.3,"color":"#D7D7D7"},
            {"position":1.0,"color":"#188C80"}
        ],"from":[0.2,0.4],"to":[0.8,1.0],"width":[0.65,0.1],"opacity":0.7});
        let ramp = json!({"type":"linearGradient","stops":["#DFE8FE","#235AB0"]});
        let id = run(
            &mut b,
            "node.create",
            json!({"type":"rectangle","width":100,"height":100,
            "props":{"fills":[wash,ramp]}}),
        )["id"]
            .clone();
        let text = run(
            &mut b,
            "node.create",
            json!({"type":"text","text":"Headline","x":140,"props":{
            "fills":[{"type":"linearGradient","stops":["#6C3158","#294E67"]}]}}),
        )["id"]
            .clone();
        let before = inspect(&mut b, &id, 0);
        let variables = run(&mut b, "variable.list", json!({}));
        let tree = inspect(&mut b, &page, 64);
        let findings = audit(&mut b);
        // Existing commands must not shift the batch-local collection and variable references.
        let mut commands = vec![json!({"command":"node.set","params":{"id":id,"props":{"name":"Hero"}}})];
        assert_eq!(append(&tree, &findings, &variables, &mut commands), 2);
        run(&mut b, "command.batch", json!({"commands":commands}));
        let after = inspect(&mut b, &id, 0);
        assert_eq!(before["fills"][1], after["fills"][1], "one-hue paint stays intact");
        let old: Paint = serde_json::from_value(before["fills"][0].clone()).unwrap();
        let new: Paint = serde_json::from_value(after["fills"][0].clone()).unwrap();
        assert_eq!(old.opacity, new.opacity);
        let (PaintKind::Gradient(old), PaintKind::Gradient(new)) = (&old.kind, &new.kind) else { panic!("gradient disappeared") };
        assert_eq!((old.kind, old.from, old.to, old.width), (new.kind, new.from, new.to, new.width));
        assert_eq!(old.stops.len(), new.stops.len());
        for (a, b) in old.stops.iter().zip(&new.stops) {
            assert_eq!(a.position, b.position);
            assert_eq!(a.color.a, b.color.a);
            assert!((a.color.luminance() - b.color.luminance()).abs() < 0.001);
        }
        assert_eq!(inspect(&mut b, &text, 0)["fills"][0]["type"], "solid");
        assert!(rows(&audit(&mut b)["findings"]).next().is_none());
        let binding = &after["boundVariables"]["fills/0/stops/0/color"];
        assert!(binding.is_string());
        run(&mut b, "variable.set", json!({"variable":binding,"value":"#123456"}));
        let updated = inspect(&mut b, &id, 0);
        let color: Color = serde_json::from_value(updated["fills"][0]["stops"][0]["color"].clone()).unwrap();
        assert_eq!(color.to_css_hex(), "#123456");
    }

    #[test]
    fn preserves_locked_instances_explicit_bindings_and_unreported_layers() {
        let gradient = Paint::gradient(Gradient {
            stops: vec![
                figcraft_color::ColorStop { position: 0.0, color: Color::from_rgb8_const(255, 0, 0) },
                figcraft_color::ColorStop { position: 1.0, color: Color::from_rgb8_const(0, 0, 255) },
            ],
            ..Gradient::default_for(figcraft_color::GradientKind::Linear, Color::WHITE)
        });
        let tree = json!({"id":1,"type":"PAGE","children":[
            {"id":2,"type":"RECTANGLE","fills":[gradient]},
            {"id":3,"type":"FRAME","locked":true,"children":[{"id":4,"type":"RECTANGLE","fills":[gradient]}]},
            {"id":5,"type":"INSTANCE","children":[{"id":6,"type":"RECTANGLE","fills":[gradient]}]},
            {"id":7,"type":"RECTANGLE","fills":[gradient],"styles":{"fill":"linked"}},
            {"id":8,"type":"RECTANGLE","fills":[gradient],"boundVariables":{"fills/0/stops/1/color":"explicit"}},
            {"id":9,"type":"TEXT","fills":[gradient],"styledRuns":[{"style":{"fills":[gradient]}}]}
        ]});
        let findings = json!({"findings":([4,6,7,8,9].map(|id| json!({"node":id,"rule":"color.gradient"})))});
        let mut commands = vec![];
        assert_eq!(append(&tree, &findings, &Value::Null, &mut commands), 0);
        assert!(commands.is_empty());
    }
}

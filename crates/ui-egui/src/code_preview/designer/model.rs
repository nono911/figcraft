use egui::{Rect, pos2, vec2};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Default)]
pub(super) struct Node {
    pub id: u64,
    pub tag: String,
    pub live_label: String,
    pub component: String,
    pub source: String,
    pub source_line: Option<u64>,
    pub scope: String,
    pub class_name: Option<String>,
    pub module: Option<CssModule>,
    pub props: BTreeMap<String, String>,
    pub prop_options: BTreeMap<String, Vec<String>>,
    pub parent: Option<u64>,
    pub source_parent: Option<u64>,
    pub text: Option<String>,
    pub text_runs: Vec<TextRun>,
    pub style: BTreeMap<String, String>,
    pub computed: BTreeMap<String, String>,
    pub rect: Option<Rect>,
    pub rects: Vec<Rect>,
    pub containing_block: Option<Rect>,
    pub containing_block_border: [f32; 4],
    pub containing_block_scroll: [f32; 2],
    pub offset_parent: Option<Rect>,
    pub offset_parent_border: [f32; 4],
    pub offset_parent_scroll: [f32; 2],
    pub axis_aligned_pixels: Option<bool>,
    pub can_layout: bool,
    pub can_extract: bool,
    pub can_swap: bool,
    pub can_edit_shared: bool,
    pub can_shared_style: Option<bool>,
    pub can_group: bool,
    pub can_ungroup: bool,
    pub can_copy: bool,
    pub can_insert: Option<bool>,
    pub can_place_sibling: Option<bool>,
    pub can_move: bool,
    pub can_duplicate: bool,
    pub can_delete: bool,
    pub can_text: bool,
    pub can_style: bool,
    pub reason: String,
}

#[derive(Clone)]
pub(super) struct TextRun {
    pub index: usize,
    pub text: String,
    pub rects: Vec<Rect>,
}

#[derive(Clone, Default)]
pub(super) struct CssModule {
    pub source: String,
    pub selector: String,
    pub values: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LibraryItem {
    pub name: String,
    pub source: String,
}

impl LibraryItem {
    pub fn insert(&self, id: u64, position: &str) -> Value {
        json!({"kind":"insert","id":id,"name":self.name,"source":self.source,"position":position})
    }
}

fn style_map(value: &Value) -> BTreeMap<String, String> {
    value.as_object().into_iter().flatten().filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned()))).collect()
}

fn numeric_array<const N: usize>(value: &Value) -> [f32; N] {
    std::array::from_fn(|i| value[i].as_f64().map(|n| n as f32).filter(|n| n.is_finite()).unwrap_or_default())
}

impl Node {
    pub fn parse(data: &Value) -> Vec<Self> {
        data["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|node| {
                let text = node["text"].as_str().map(str::to_owned);
                let parse_rect = |r: &Value| {
                    let mut values = r.as_array()?.iter().map(Value::as_f64);
                    let rect = Rect::from_min_size(
                        pos2(values.next()?? as f32, values.next()?? as f32),
                        vec2(values.next()?? as f32, values.next()?? as f32),
                    );
                    (rect.is_finite() && rect.width() > 0.0 && rect.height() > 0.0).then_some(rect)
                };
                let rect = parse_rect(&node["rect"]);
                let mut rects: Vec<Rect> = node["rects"].as_array().into_iter().flatten().filter_map(parse_rect).collect();
                if rects.is_empty()
                    && let Some(rect) = rect
                {
                    rects.push(rect);
                }
                let mut prop_options: BTreeMap<String, Vec<String>> = node["propOptions"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(key, values)| {
                        (key.clone(), values.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect())
                    })
                    .collect();
                if data["unified"] == true && node["component"] == "Button" {
                    for (key, values) in [("variant", super::properties::BUTTON_VARIANTS), ("size", super::properties::BUTTON_SIZES)] {
                        if node["props"][key].is_string() {
                            prop_options
                                .entry(key.to_owned())
                                .or_insert_with(|| std::iter::once("inherit").chain(values.iter().copied()).map(str::to_owned).collect());
                        }
                    }
                }
                Some(Self {
                    containing_block: parse_rect(&node["geometry"]["containingBlock"]),
                    containing_block_border: numeric_array(&node["geometry"]["containingBlockBorder"]),
                    containing_block_scroll: numeric_array(&node["geometry"]["containingBlockScroll"]),
                    offset_parent: parse_rect(&node["geometry"]["offsetParent"]),
                    offset_parent_border: numeric_array(&node["geometry"]["offsetParentBorder"]),
                    offset_parent_scroll: numeric_array(&node["geometry"]["offsetParentScroll"]),
                    axis_aligned_pixels: node["geometry"]["axisAlignedPixels"].as_bool(),
                    can_layout: node["canLayout"].as_bool().unwrap_or(node["canStyle"].as_bool().unwrap_or(true)),
                    can_extract: node["canExtract"] == true,
                    can_swap: node["canSwap"] == true,
                    can_edit_shared: node["canEditShared"] == true,
                    can_shared_style: node["canSharedStyle"].as_bool(),
                    can_group: node["canGroup"].as_bool().unwrap_or(node["canMove"] == true),
                    can_ungroup: node["canUngroup"] == true,
                    can_insert: node["canInsert"].as_bool(),
                    can_place_sibling: node["canPlaceSibling"].as_bool(),
                    can_copy: node["canCopy"].as_bool().unwrap_or(node["canDuplicate"] == true),
                    id: node["id"].as_u64()?,
                    tag: node["tag"].as_str()?.to_owned(),
                    live_label: node["label"].as_str().unwrap_or_default().to_owned(),
                    component: node["component"].as_str().unwrap_or_default().to_owned(),
                    source: node["source"].as_str().unwrap_or_default().to_owned(),
                    source_line: node["line"].as_u64(),
                    scope: node["scope"].as_str().unwrap_or_default().to_owned(),
                    class_name: node["className"].as_str().map(str::to_owned),
                    module: node["module"].as_object().map(|_| CssModule {
                        source: node["module"]["source"].as_str().unwrap_or_default().to_owned(),
                        selector: node["module"]["selector"].as_str().unwrap_or_default().to_owned(),
                        values: style_map(&node["module"]["values"]),
                    }),
                    props: style_map(&node["props"]),
                    prop_options,
                    parent: node["parent"].as_u64(),
                    source_parent: node["sourceParent"].as_u64().or(node["parent"].as_u64()),
                    can_text: node["canText"].as_bool().unwrap_or(text.is_some()) && text.is_some(),
                    text,
                    text_runs: node["textRuns"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|run| {
                            Some(TextRun {
                                index: usize::try_from(run["index"].as_u64()?).ok()?,
                                text: run["text"].as_str()?.to_owned(),
                                rects: run["rects"].as_array()?.iter().filter_map(parse_rect).collect(),
                            })
                        })
                        .collect(),
                    style: style_map(&node["style"]),
                    computed: style_map(&node["computed"]),
                    rect,
                    rects,
                    can_move: node["canMove"] == true,
                    can_duplicate: node["canDuplicate"] == true,
                    can_delete: node["canDelete"] == true,
                    can_style: node["canStyle"].as_bool().unwrap_or(true),
                    reason: node["reason"].as_str().unwrap_or_default().to_owned(),
                })
            })
            .collect()
    }

    pub fn label(&self) -> String {
        let tag = format!("<{}>", if self.component.is_empty() { &self.tag } else { &self.component });
        let text: String = self
            .text
            .as_deref()
            .filter(|text| !text.is_empty())
            .unwrap_or(&self.live_label)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(44)
            .collect();
        if text.is_empty() { tag } else { format!("{tag}  {text}") }
    }

    pub fn css(&self, key: &str) -> &str {
        self.computed.get(key).or_else(|| self.style.get(key)).map_or("", String::as_str)
    }

    pub fn length(&self, key: &str) -> Option<f32> {
        self.css(key).strip_suffix("px")?.trim().parse::<f32>().ok().filter(|v| v.is_finite())
    }

    pub fn absolute(&self) -> bool {
        matches!(self.css("position"), "absolute" | "fixed")
    }

    pub fn component_target(&self, repository: bool, unified: bool) -> bool {
        if unified {
            self.can_edit_shared || (self.can_swap && (!self.can_text || self.can_shared_style == Some(false)))
        } else {
            repository && !self.component.is_empty()
        }
    }

    pub fn sibling_target(&self) -> bool {
        self.can_place_sibling.unwrap_or(self.parent.is_some())
    }

    pub fn container(&self) -> bool {
        if let Some(can_insert) = self.can_insert {
            return can_insert;
        }
        self.text.as_deref().is_none_or(str::is_empty)
            && matches!(
                self.tag.as_str(),
                "body"
                    | "div"
                    | "section"
                    | "article"
                    | "main"
                    | "aside"
                    | "header"
                    | "footer"
                    | "nav"
                    | "form"
                    | "span"
                    | "li"
                    | "ul"
                    | "ol"
                    | "figure"
                    | "figcaption"
            )
    }
}

pub(super) fn lookup(nodes: &[Node], id: u64) -> Option<&Node> {
    nodes.iter().find(|node| node.id == id)
}

pub(super) fn ancestors(nodes: &[Node], id: u64) -> HashSet<u64> {
    let mut ancestors = HashSet::new();
    let mut parent = lookup(nodes, id).and_then(|node| node.parent);
    while let Some(id) = parent {
        if !ancestors.insert(id) {
            break;
        }
        parent = lookup(nodes, id).and_then(|node| node.parent);
    }
    ancestors
}

#[derive(Default)]
pub(super) struct ReactData {
    pub enabled: bool,
    pub source: String,
    pub repository: bool,
    pub unified: bool,
    pub library: Vec<LibraryItem>,
    pub swap_library: Vec<LibraryItem>,
    pub token_names: Vec<String>,
    pub tokens: BTreeMap<String, String>,
    shared: BTreeMap<String, BTreeMap<String, String>>,
}

impl ReactData {
    pub fn is_unified(data: &Value) -> bool {
        data["react"] == true && data["unified"] == true && data["repository"] != true
    }

    pub fn has_canvas_tools(data: &Value) -> bool {
        data["repository"] == true || Self::is_unified(data)
    }

    pub fn canvas_tools(&self) -> bool {
        self.repository || self.unified
    }

    pub fn parse(data: &Value) -> Self {
        let unified = Self::is_unified(data);
        let tokens = style_map(&data["tokens"]);
        let mut token_names: Vec<String> = data["tokens"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(data["tokenNames"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if unified {
            token_names.extend(tokens.keys().cloned());
            token_names.sort();
            token_names.dedup();
        }
        Self {
            enabled: data["react"] == true,
            source: data["source"].as_str().unwrap_or_default().to_owned(),
            repository: data["repository"] == true,
            unified,
            library: data["library"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| Some(LibraryItem { name: item["name"].as_str()?.to_owned(), source: item["source"].as_str()?.to_owned() }))
                .collect(),
            swap_library: data["swapLibrary"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| Some(LibraryItem { name: item["name"].as_str()?.to_owned(), source: item["source"].as_str()?.to_owned() }))
                .collect(),
            token_names,
            tokens,
            shared: data["shared"].as_object().into_iter().flatten().map(|(key, values)| (key.clone(), style_map(values))).collect(),
        }
    }
}

#[derive(Default)]
pub(super) struct FieldDraft {
    originals: BTreeMap<String, String>,
    pub values: BTreeMap<String, String>,
}

impl FieldDraft {
    fn new(originals: BTreeMap<String, String>) -> Self {
        Self { values: originals.clone(), originals }
    }

    pub fn original(&self, key: &str) -> &str {
        self.originals.get(key).map_or("", String::as_str)
    }

    pub fn changed(&self, key: &str) -> bool {
        self.values.get(key).is_some_and(|value| value != self.original(key))
    }

    pub fn changes(&self) -> BTreeMap<String, String> {
        self.values.iter().filter(|(key, _)| self.changed(key)).map(|(key, value)| (key.clone(), value.clone())).collect()
    }

    pub fn dirty(&self) -> bool {
        self.values.keys().any(|key| self.changed(key))
    }

    fn retain_unsubmitted(&mut self, old: Self, action: &Value, kind: &str) {
        let submitted = action["kind"] == kind;
        self.values.extend(old.changes().into_iter().filter(|(name, value)| {
            let submitted_value = action["values"][name].as_str() == Some(value.as_str());
            let submitted_name = action["name"] == name.as_str() && action["value"].as_str() == Some(value.as_str());
            !submitted || !(submitted_value || submitted_name)
        }));
    }
}

#[derive(Default)]
pub(super) struct Draft {
    id: Option<u64>,
    pub style: FieldDraft,
    pub props: FieldDraft,
    pub shared: FieldDraft,
    pub tokens: FieldDraft,
    pub module: FieldDraft,
    initial_class: Option<String>,
    pub class_name: Option<String>,
    initial_text: Option<String>,
    pub text: Option<String>,
}

impl Draft {
    pub fn from_node(node: Option<&Node>, react: &ReactData) -> Self {
        let Some(node) = node else { return Self::default() };
        Self {
            id: Some(node.id),
            style: FieldDraft::new(node.style.clone()),
            props: FieldDraft::new(node.props.clone()),
            shared: FieldDraft::new(react.shared.get(&node.component).cloned().unwrap_or_default()),
            tokens: FieldDraft::new(react.tokens.clone()),
            module: FieldDraft::new(node.module.as_ref().map(|module| module.values.clone()).unwrap_or_default()),
            initial_class: node.class_name.clone(),
            class_name: node.class_name.clone(),
            initial_text: node.text.clone(),
            text: node.text.clone(),
        }
    }

    pub fn dirty(&self) -> bool {
        self.text_changed()
            || self.style.dirty()
            || self.props.dirty()
            || self.shared.dirty()
            || self.tokens.dirty()
            || self.module.dirty()
            || self.class_changed()
    }

    pub fn text_changed(&self) -> bool {
        self.text != self.initial_text
    }

    pub fn text_action(&self) -> Option<Value> {
        if self.text_changed() { Some(json!({"kind":"text","id":self.id?,"value":self.text.as_ref()?})) } else { None }
    }

    pub fn style_action(&self) -> Option<Value> {
        let values = self.style.changes();
        (!values.is_empty()).then(|| json!({"kind":"style","id":self.id,"values":values}))
    }

    pub fn class_changed(&self) -> bool {
        self.class_name != self.initial_class
    }

    pub fn class_action(&self) -> Option<Value> {
        if self.class_changed() { Some(json!({"kind":"class","id":self.id?,"value":self.class_name.as_ref()?})) } else { None }
    }

    pub fn module_action(&self) -> Option<Value> {
        let values = self.module.changes();
        (!values.is_empty()).then(|| json!({"kind":"module","id":self.id,"values":values}))
    }

    pub fn shared_action(&self) -> Option<Value> {
        let values = self.shared.changes();
        (!values.is_empty()).then(|| json!({"kind":"shared","id":self.id,"values":values}))
    }

    pub fn property_action(&self, name: &str) -> Option<Value> {
        self.named_action(&self.props, "prop", name)
    }

    pub fn token_action(&self, name: &str) -> Option<Value> {
        self.named_action(&self.tokens, "token", name)
    }

    fn named_action(&self, draft: &FieldDraft, kind: &str, name: &str) -> Option<Value> {
        if !draft.changed(name) {
            return None;
        }
        Some(json!({"kind":kind,"id":self.id?,"name":name,"value":draft.values.get(name)?}))
    }

    pub fn retain_unsubmitted(&mut self, old: Self, action: &Value) {
        if old.text_changed() && (action["kind"] != "text" || action["value"].as_str() != old.text.as_deref()) {
            self.text = old.text;
        }
        if old.class_name != old.initial_class && (action["kind"] != "class" || action["value"].as_str() != old.class_name.as_deref()) {
            self.class_name = old.class_name;
        }
        self.module.retain_unsubmitted(old.module, action, "module");
        let batch_style = (action["kind"] == "styles")
            .then(|| {
                action["edits"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|edit| edit["id"].as_u64() == old.id)
                    .map(|edit| json!({"kind":"style","values":edit["values"]}))
            })
            .flatten();
        self.style.retain_unsubmitted(old.style, batch_style.as_ref().unwrap_or(action), "style");
        self.props.retain_unsubmitted(old.props, action, "prop");
        self.shared.retain_unsubmitted(old.shared, action, "shared");
        self.tokens.retain_unsubmitted(old.tokens, action, "token");
    }
}

pub(super) fn px(v: f32) -> String {
    format!("{:.1}px", v)
}

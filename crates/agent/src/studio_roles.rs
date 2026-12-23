//! Turn generated, linked role editor snapshots into a stateful native prototype.
use std::collections::{BTreeMap, BTreeSet};

use figcraft_mcp::Backend;
use serde_json::{Value, json};

const FIELDS: &[&str] = &["id", "name", "type", "characters", "visible", "interactions", "boundVariables", "fills", "strokes"];

fn children(node: &Value) -> impl Iterator<Item = &Value> {
    node["children"].as_array().into_iter().flatten().filter(|n| n["visible"] != false)
}

fn flatten<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    out.push(node);
    for child in children(node) {
        flatten(child, out);
    }
}

fn nodes(node: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    flatten(node, &mut out);
    out
}

fn id(node: &Value) -> u64 {
    node["id"].as_u64().unwrap_or_default()
}

fn name(node: &Value) -> &str {
    node["name"].as_str().unwrap_or_default()
}

fn named_suffix<'a>(node: &'a Value, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|prefix| name(node).strip_prefix(prefix)).filter(|v| !v.is_empty())
}

fn member(node: &Value) -> Option<&str> {
    named_suffix(node, &["แถว / ", "Row / "])
}

fn editor(node: &Value) -> Option<&str> {
    named_suffix(node, &["แก้ไขบทบาท / ", "Edit role / ", "Edit Role / "])
}

fn choice(node: &Value) -> Option<&str> {
    (node["type"] != "TEXT").then(|| named_suffix(node, &["เลือก ", "Select "])).flatten()
}

fn text(node: &Value) -> Option<&str> {
    (node["type"] == "TEXT").then(|| node["characters"].as_str()).flatten()
}

fn find_control<'a>(root: &'a Value, names: &[&str]) -> Option<&'a Value> {
    nodes(root).into_iter().find(|n| n["type"] != "TEXT" && names.contains(&name(n)))
}

#[derive(Clone, Copy)]
struct Link<'a> {
    node: &'a Value,
    index: usize,
    action: &'a Value,
    dest: u64,
}

fn link(node: &Value) -> Option<Link<'_>> {
    node["interactions"].as_array()?.iter().enumerate().find_map(|(index, i)| {
        let [action] = i["actions"].as_array()?.as_slice() else { return None };
        if action["type"] != "navigate" {
            return None;
        }
        Some(Link { node, index, action, dest: action["dest"].as_u64()? })
    })
}

fn panel<'a>(screen: &'a Value, identity: &str) -> Option<&'a Value> {
    nodes(screen).into_iter().find(|n| editor(n) == Some(identity) && find_control(n, &["บันทึกบทบาท", "Save role", "Save Role"]).is_some())
}

struct Pair<'a> {
    original: u64,
    alternate: u64,
    initial: &'a str,
    changed: &'a str,
    original_panel: &'a Value,
    alternate_panel: &'a Value,
    original_save: &'a Value,
    alternate_save: Link<'a>,
    success_edge: Link<'a>,
}

fn row_has_role(screen: &Value, identity: &str, role: &str) -> bool {
    nodes(screen).into_iter().filter(|n| member(n) == Some(identity)).any(|n| nodes(n).into_iter().any(|t| text(t) == Some(role)))
}

fn pair<'a>(frames: &BTreeMap<u64, &'a Value>, identity: &'a str, original: u64) -> Option<Pair<'a>> {
    let original_panel = panel(frames.get(&original)?, identity)?;
    let choices: Vec<_> = nodes(original_panel).into_iter().filter_map(|n| choice(n).map(|role| (role, n))).collect();
    let [(a, an), (b, bn)] = choices.as_slice() else { return None };
    // The generated snapshots differ by the selected role. The unselected option leads to
    // the other snapshot and that snapshot offers a reciprocal choice back to this one.
    let (initial, changed, alternate) = match (link(an), link(bn)) {
        (Some(next), None) if next.dest != original => (*b, *a, next.dest),
        (None, Some(next)) if next.dest != original => (*a, *b, next.dest),
        _ => return None,
    };
    let alternate_panel = panel(frames.get(&alternate)?, identity)?;
    if !nodes(alternate_panel).into_iter().any(|n| choice(n) == Some(initial) && link(n).is_some_and(|l| l.dest == original)) {
        return None;
    }
    let original_save = find_control(original_panel, &["บันทึกบทบาท", "Save role", "Save Role"])?;
    let alternate_save = link(find_control(alternate_panel, &["บันทึกบทบาท", "Save role", "Save Role"])?)?;
    if original_save["interactions"].as_array().is_some_and(|v| !v.is_empty()) {
        return None;
    }
    // Follow the actual saved path, retaining an intervening timer and optional retry.
    let mut success_edge = alternate_save;
    let mut visited = BTreeSet::new();
    loop {
        if !visited.insert(success_edge.dest) || visited.len() > 8 {
            return None;
        }
        let frame = frames.get(&success_edge.dest)?;
        if row_has_role(frame, identity, changed) {
            break;
        }
        success_edge = link(frame)
            .filter(|l| frame["interactions"][l.index]["trigger"]["type"] == "afterDelay")
            .or_else(|| find_control(frame, &["ลองอีกครั้ง", "Retry", "Try again"]).and_then(link))?;
    }
    Some(Pair { original, alternate, initial, changed, original_panel, alternate_panel, original_save, alternate_save, success_edge })
}

fn command(commands: &mut Vec<Value>, name: &str, params: Value) {
    commands.push(json!({"command":name,"params":params}));
}

fn replace(commands: &mut Vec<Value>, link: Link<'_>, actions: Value) {
    command(commands, "proto.interaction.set", json!({"id":id(link.node),"index":link.index,"actions":actions}));
}

fn nav(dest: u64) -> Value {
    json!({"type":"navigate","dest":dest})
}

fn literal(value: &str) -> Value {
    json!({"value":{"type":"string","value":value}})
}

fn reference(variable: &str) -> Value {
    json!({"value":{"type":"alias","value":variable}})
}

fn operation(op: &str, args: Vec<Value>) -> Value {
    json!({"op":{"op":op,"args":args}})
}

fn select(variable: &str, pair: &Pair<'_>) -> Value {
    json!({"type":"conditional","blocks":[
        {"condition":operation("equals",vec![reference(variable),literal(pair.changed)]),"actions":[nav(pair.alternate)]},
        {"actions":[nav(pair.original)]}
    ]})
}

fn set(variable: &str, value: &str) -> Value {
    json!({"type":"setVariable","variable":variable,"value":value})
}

fn computed(variable: &str, expr: Value) -> Value {
    json!({"type":"setVariable","variable":variable,"value":"","expr":expr})
}

fn bind(commands: &mut Vec<Value>, variable: &str, ids: &BTreeSet<u64>) {
    if !ids.is_empty() {
        command(commands, "variable.bind", json!({"ids":ids,"field":"characters","variable":variable}));
    }
}

fn active_button(commands: &mut Vec<Value>, before: &Value, after: &Value) {
    for (a, b) in std::iter::once((before, after)).chain(children(before).zip(children(after))) {
        for (field, property) in [("fill", "fills"), ("stroke", "strokes")] {
            if let Some(variable) = b["boundVariables"][field].as_str() {
                command(commands, "variable.bind", json!({"ids":[id(a)],"field":field,"variable":variable}));
            } else if b[property].is_array() && a[property] != b[property] {
                command(commands, "node.set", json!({"id":id(a),"props":{(property):b[property]}}));
            }
        }
    }
}

fn state_names(page: u64, identity: &str) -> [String; 3] {
    ["Prototype role", "Prototype current role label", "Prototype pending role"].map(|prefix| format!("{prefix} / {page} / {identity}"))
}

fn collect_openers<'a>(all: &[&'a Value]) -> BTreeMap<&'a str, Vec<Link<'a>>> {
    let mut openers = BTreeMap::<&str, Vec<Link<'_>>>::new();
    for row in all {
        let Some(identity) = member(row) else { continue };
        for opener in nodes(row).into_iter().filter(|n| editor(n) == Some(identity)) {
            if let Some(l) = link(opener) {
                openers.entry(identity).or_default().push(l);
            }
        }
    }
    openers
}

fn row_labels(all: &[&Value], identity: &str, pair: &Pair<'_>) -> Option<BTreeSet<u64>> {
    let mut ids = BTreeSet::new();
    for row in all.iter().filter(|n| member(n) == Some(identity)) {
        let descendants = nodes(row);
        if !descendants.iter().any(|n| text(n) == Some(identity)) {
            return None;
        }
        let mut candidates = descendants.into_iter().filter(|n| matches!(text(n), Some(s) if s == pair.initial || s == pair.changed));
        let node = candidates.next()?;
        if candidates.next().is_some() || !node["boundVariables"]["characters"].is_null() {
            return None;
        }
        ids.insert(id(node));
    }
    (!ids.is_empty()).then_some(ids)
}

fn current_role_prefix<'a>(node: &'a Value, role: &str) -> Option<&'a str> {
    let suffix = text(node)?.strip_suffix(role)?;
    ["บทบาทปัจจุบัน", "Current role", "Current Role"].iter().any(|p| suffix.starts_with(p)).then_some(suffix)
}

fn subtitles<'a>(pairs: &[Pair<'a>]) -> Option<(&'a str, BTreeSet<u64>)> {
    let mut ids = BTreeSet::new();
    let mut prefixes = BTreeSet::new();
    for pair in pairs {
        for panel in [pair.original_panel, pair.alternate_panel] {
            let mut captions = nodes(panel).into_iter().filter_map(|n| current_role_prefix(n, pair.initial).map(|v| (n, v)));
            let (node, prefix) = captions.next()?;
            if captions.next().is_some() || !node["boundVariables"]["characters"].is_null() {
                return None;
            }
            ids.insert(id(node));
            prefixes.insert(prefix);
        }
    }
    let prefix = prefixes.first().copied()?;
    (prefixes.len() == 1).then_some((prefix, ids))
}

struct Labels<'a> {
    role: &'a str,
    caption: &'a str,
    pending: &'a str,
    prefix: &'a str,
}

fn repair_pair(commands: &mut Vec<Value>, p: &Pair<'_>, controls: &[Link<'_>], all: &[&Value], labels: &Labels<'_>) {
    let commit = vec![
        computed(labels.role, reference(labels.pending)),
        computed(labels.caption, operation("add", vec![literal(labels.prefix), reference(labels.pending)])),
        p.success_edge.action.clone(),
    ];
    let save_actions = |role: &str| {
        let mut actions = vec![set(labels.pending, role)];
        if id(p.success_edge.node) == id(p.alternate_save.node) {
            actions.extend(commit.iter().cloned());
        } else {
            actions.push(p.alternate_save.action.clone());
        }
        json!(actions)
    };
    replace(commands, p.alternate_save, save_actions(p.changed));
    active_button(commands, p.original_save, p.alternate_save.node);
    command(commands, "proto.interaction.add", json!({"id":id(p.original_save),"actions":save_actions(p.initial)}));
    if id(p.success_edge.node) != id(p.alternate_save.node) {
        replace(commands, p.success_edge, json!(commit));
    }
    // The pencil always opens the choice which equals the committed role. The
    // reciprocal choice links themselves remain untouched and represent a draft.
    for opener in controls.iter().filter(|l| l.dest == p.original) {
        replace(commands, *opener, json!([select(labels.role, p)]));
    }
    // Some designs (notably desktop) embed the first editor in their list frame.
    // Returning to that list must render its committed selection as well. Exclude
    // draft radio choices, whose explicit destinations are already correct.
    for n in all {
        if choice(n).is_some() || editor(n).is_some() {
            continue;
        }
        if let Some(l) = link(n).filter(|l| l.dest == p.original) {
            replace(commands, l, json!([select(labels.role, p)]));
        }
    }
}

fn plan(tree: &Value, page: u64, variables: &Value) -> (Vec<Value>, Value) {
    let frames: BTreeMap<_, _> = children(tree).filter(|n| n["type"] == "FRAME").map(|n| (id(n), n)).collect();
    let all = nodes(tree);
    let openers = collect_openers(&all);
    let mut commands = Vec::new();
    let mut report = Vec::new();
    let collection = format!("Prototype role state / {page}");
    let exists = variables["collections"].as_array().into_iter().flatten().any(|c| c["name"] == collection);
    for (identity, controls) in &openers {
        let destinations: BTreeSet<_> = controls.iter().map(|l| l.dest).collect();
        let pairs: Vec<_> = destinations.iter().filter_map(|&dest| pair(&frames, identity, dest)).collect();
        let Some(first) = pairs.first() else { continue };
        if pairs.len() != destinations.len() || !pairs.iter().all(|p| p.initial == first.initial && p.changed == first.changed) {
            continue;
        }
        let names = state_names(page, identity);
        if names.iter().any(|name| variables["variables"].as_array().into_iter().flatten().any(|v| v["name"] == *name)) {
            continue;
        }
        let [committed, label, pending] = names;
        let Some(row_labels) = row_labels(&all, identity, first) else { continue };
        let Some((prefix, subtitles)) = subtitles(&pairs) else { continue };
        if commands.is_empty() && !exists {
            command(&mut commands, "variable.createCollection", json!({"name":collection}));
        }
        for (variable, value) in
            [(&committed, first.initial.to_owned()), (&label, format!("{prefix}{}", first.initial)), (&pending, first.initial.to_owned())]
        {
            command(&mut commands, "variable.create", json!({"collection":collection,"name":variable,"type":"string","value":value}));
        }
        bind(&mut commands, &committed, &row_labels);
        bind(&mut commands, &label, &subtitles);
        let labels = Labels { role: &committed, caption: &label, pending: &pending, prefix };
        for p in &pairs {
            repair_pair(&mut commands, p, controls, &all, &labels);
        }
        report.push(json!({"member":identity,"initialRole":first.initial,"alternativeRole":first.changed,"variables":{"committed":committed,"label":label,"pending":pending},"editorPairs":pairs.iter().map(|p| json!({"initial":p.original,"alternative":p.alternate,"success":p.success_edge.dest})).collect::<Vec<_>>(),"rowBindings":row_labels.len(),"editorBindings":subtitles.len(),"openerLinks":controls.len()}));
    }
    (commands, json!({"members":report,"repaired":report.len()}))
}

pub(super) fn prepare(backend: &mut dyn Backend, page: u64) -> Result<Value, String> {
    let tree = backend.call("node.get", json!({"id":page,"depth":64,"fields":FIELDS}))?;
    let variables = backend.call("engine.execute", json!({"command":"variable.list","params":{}}))?;
    let (commands, report) = plan(&tree, page, &variables);
    if !commands.is_empty() {
        backend.call(
            "engine.execute",
            json!({"command":"command.batch","params":{"label":"Make role changes persist in the prototype","commands":commands}}),
        )?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use figcraft_doc::{NodeId, proto::Action};
    use figcraft_engine::proto_run;
    use figcraft_mcp::Headless;

    fn execute(b: &mut Headless, command: &str, params: Value) -> Value {
        b.call("engine.execute", json!({"command":command,"params":params})).unwrap()
    }

    fn frame(b: &mut Headless, parent: u64, name: &str) -> u64 {
        id(&execute(b, "node.create", json!({"type":"frame","parent":parent,"name":name,"width":200,"height":100})))
    }

    fn write(b: &mut Headless, parent: u64, value: &str) -> u64 {
        id(&execute(b, "node.create", json!({"type":"text","parent":parent,"name":value,"text":value})))
    }

    fn navigate(b: &mut Headless, source: u64, dest: u64, timed: bool) {
        let trigger = if timed { json!({"type":"afterDelay","ms":600}) } else { json!({"type":"onClick"}) };
        execute(b, "proto.interaction.add", json!({"id":source,"dest":dest,"trigger":trigger}));
    }

    fn row(b: &mut Headless, parent: u64, identity: &str, role: &str, editor: u64) -> (u64, u64) {
        let r = frame(b, parent, &format!("Row / {identity}"));
        write(b, r, identity);
        let label = write(b, r, role);
        let pencil = frame(b, r, &format!("Edit role / {identity}"));
        navigate(b, pencil, editor, false);
        (pencil, label)
    }

    struct Editor {
        caption: u64,
        option: u64,
        save: u64,
        cancel: u64,
    }

    fn edit(b: &mut Headless, parent: u64, identity: &str, other: u64, selected: &str, unselected: &str, list: u64) -> Editor {
        let p = frame(b, parent, &format!("Edit role / {identity}"));
        write(b, p, identity);
        let caption = write(b, p, "Current role · Reader");
        frame(b, p, &format!("Select {selected}"));
        let option = frame(b, p, &format!("Select {unselected}"));
        navigate(b, option, other, false);
        let save = frame(b, p, "Save role");
        let cancel = frame(b, p, "Cancel");
        navigate(b, cancel, list, false);
        Editor { caption, option, save, cancel }
    }

    fn run_actions(b: &mut Headless, node: NodeId, actions: &[Action]) -> Option<u64> {
        let mut dest = None;
        for action in actions {
            match action {
                Action::Navigate { dest: next, .. } => dest = Some(next.0),
                Action::SetVariable { variable, value, expr } => {
                    assert!(proto_run::set_variable(b.session.doc_mut().unwrap(), node, variable, value, expr.as_ref()));
                }
                Action::Conditional { blocks } => {
                    let branch = proto_run::branch(b.session.doc().unwrap(), node, blocks);
                    dest = run_actions(b, node, &branch).or(dest);
                }
                _ => panic!("unexpected action"),
            }
        }
        dest
    }

    fn run(b: &mut Headless, node: u64) -> u64 {
        let node = NodeId(node);
        let actions = b.session.doc().unwrap().get(node).unwrap().interactions[0].actions.clone();
        run_actions(b, node, &actions).unwrap()
    }

    fn characters(b: &mut Headless, id: u64) -> Value {
        b.call("node.get", json!({"id":id,"fields":["characters"],"depth":0})).unwrap()["characters"].clone()
    }

    #[test]
    fn role_changes_commit_only_on_success_and_reopen_the_committed_choice() {
        let mut b = Headless::new();
        let page = b.session.page().unwrap().0;
        let list = frame(&mut b, page, "List");
        let initial = frame(&mut b, page, "Reader selected");
        let changed = frame(&mut b, page, "Editor selected");
        let pending = frame(&mut b, page, "Saving");
        let error = frame(&mut b, page, "Failed");
        let saved = frame(&mut b, page, "Saved");
        let (opener, list_role) = row(&mut b, list, "Taylor", "Reader", initial);
        let (reopen, saved_role) = row(&mut b, saved, "Taylor", "Editor", initial);
        let (_, other_role) = row(&mut b, list, "Morgan", "Reader", initial);
        // The unrelated member's opener has a different identity and no matching editor.
        let a = edit(&mut b, initial, "Taylor", changed, "Reader", "Editor", list);
        let z = edit(&mut b, changed, "Taylor", initial, "Editor", "Reader", list);
        navigate(&mut b, z.save, pending, false);
        navigate(&mut b, pending, error, true);
        let retry = frame(&mut b, error, "Retry");
        navigate(&mut b, retry, saved, false);
        let abandon = frame(&mut b, error, "Cancel");
        navigate(&mut b, abandon, list, false);
        assert_eq!(prepare(&mut b, page).unwrap()["repaired"], 1);
        assert_eq!(prepare(&mut b, page).unwrap()["repaired"], 0);
        assert_eq!(run(&mut b, opener), initial);
        assert_eq!(run(&mut b, a.option), changed);
        assert_eq!(run(&mut b, z.cancel), list);
        assert_eq!(run(&mut b, opener), initial);
        assert_eq!(run(&mut b, a.option), changed);
        assert_eq!(run(&mut b, z.save), pending);
        assert_eq!(run(&mut b, pending), error);
        assert_eq!(characters(&mut b, list_role), "Reader");
        assert_eq!(run(&mut b, abandon), list);
        assert_eq!(run(&mut b, opener), initial);
        assert_eq!(run(&mut b, a.option), changed);
        assert_eq!(run(&mut b, z.save), pending);
        assert_eq!(run(&mut b, pending), error);
        assert_eq!(run(&mut b, retry), saved);
        assert_eq!(characters(&mut b, saved_role), "Editor");
        assert_eq!(characters(&mut b, list_role), "Editor");
        assert_eq!(characters(&mut b, other_role), "Reader");
        assert_eq!(run(&mut b, reopen), changed);
        assert_eq!(characters(&mut b, z.caption), "Current role · Editor");
        assert_eq!(run(&mut b, z.option), initial);
        assert_eq!(run(&mut b, a.save), pending);
        assert_eq!(run(&mut b, pending), error);
        assert_eq!(run(&mut b, retry), saved);
        assert_eq!(characters(&mut b, saved_role), "Reader");
        assert_eq!(run(&mut b, reopen), initial);
        assert_eq!(characters(&mut b, a.caption), "Current role · Reader");
    }
}

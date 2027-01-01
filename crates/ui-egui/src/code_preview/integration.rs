//! Integration is bound to a private profile and an active managed design.
//! Neither a document nor the control channel can select or approve a repository.
mod affected;
mod buttons;
pub(crate) use buttons::Action;
mod impact;
mod panel;
pub(crate) use impact::show_preview;
mod updates;
use super::{Active, Context, Duration, FigApp, Instant, Path, PathBuf, TextureHandle, Value, json, studio, tr, worker, workspace};
use figcraft_doc::{DevStatus, NodeId};
use std::collections::{BTreeMap, BTreeSet};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
pub(crate) use updates::{open_updates, show_updates_link};

#[derive(Default)]
pub(super) struct State {
    uid: Option<u64>,
    root: PathBuf,
    next: Option<Instant>,
    ready: BTreeMap<String, String>,
    production: Value,
    conflicts: Value,
    watching: BTreeMap<String, String>,
    job: Option<Receiver<Result<Value, String>>>,
    polling: bool,
    reviewed: Option<String>,
    revision: Option<u64>,
    linked: bool,
    error: String,
    sheet: Sheet,
    inbox: updates::Inbox,
    preview: Option<impact::Preview>,
}

#[derive(Default)]
struct Sheet {
    show: bool,
    viewer: bool,
    frame: Option<NodeId>,
    board: String,
    repo: Option<PathBuf>,
    component: String,
    path: String,
    checked: BTreeSet<String>,
    data: Value,
    message: String,
    manual: Option<String>,
    value: String,
    decision: Value,
    confirm: bool,
    textures: Vec<TextureHandle>,
    png: Vec<u8>,
}

fn owner(app: &FigApp) -> bool {
    let team = &app.ui.offline;
    !app.offline_restricted()
        && (team.host || (team.status == "off" && team.member_id.is_empty()))
        && app.session.active_read_only().is_none()
        && app.ui.view_only.is_none()
}

fn board(app: &FigApp, id: NodeId) -> Option<Active> {
    let ds = app.session.ds().ok()?;
    let tag = ds.doc.node(id)?.plugin_data.get("figcraft.codePreview")?;
    let active = Active::new(tag);
    let state = &app.ui.code_preview;
    (state.integration.uid == Some(ds.uid) && state.sources.get(ds, &active.source) == Some(&state.integration.root)).then_some(active)
}

pub(crate) fn entry(app: &mut FigApp, ui: &mut egui::Ui, id: NodeId) {
    if let Some(active) = board(app, id) {
        if owner(app) && studio::repository_allowed(app) {
            let state = &mut app.ui.code_preview.integration;
            let mut target = None;
            if let Some(alerts) = state.conflicts.as_array() {
                for alert in alerts {
                    if !alert["reach"].as_array().is_some_and(|v| v.contains(&json!(active.file))) {
                        continue;
                    }
                    let name = alert["component"].as_str().unwrap_or_default();
                    if alert["draft"] == true {
                        ui.strong(format!("{} · {name}", tr("Draft conflict")));
                        ui.small(tr("Mark the updated draft Ready for Dev to review the overlap."));
                    } else if let Some(board) = alert["board"].as_str() {
                        let label = format!("{} · {name} · {board}", tr("Review conflict"));
                        if Action::Secondary.enabled(ui, &label, state.job.is_none()).clicked() {
                            target = Some((board.to_owned(), name.to_owned()));
                        }
                    }
                }
            }
            if let Some((board, component)) = target {
                let frame = app.session.doc().ok().and_then(|doc| {
                    doc.nodes()
                        .find(|node| {
                            node.plugin_data.get("figcraft.codePreview").is_some_and(|tag| Active::new(tag).file == board)
                                && node.plugin_data.get("figcraft.readySource") == state.ready.get(&board)
                        })
                        .map(|node| node.id)
                });
                state.sheet = Sheet { show: true, board, frame, component, path: "src/components/shared.tsx".into(), ..Default::default() };
                state.action(ui.ctx(), "review");
            } else if Action::Primary.enabled(ui, tr("Review design changes"), state.job.is_none()).clicked() {
                state.sheet =
                    Sheet { show: true, frame: Some(id), board: active.file, path: "src/components/shared.tsx".into(), ..Default::default() };
                state.action(ui.ctx(), "status");
            }
        }
        production_entry(app, ui, id);
    }
}

pub(crate) fn production_entry(app: &mut FigApp, ui: &mut egui::Ui, id: NodeId) {
    let Some(active) = board(app, id) else { return };
    updates::entry(app, ui, &active.file);
    let state = &mut app.ui.code_preview.integration;
    if state.production[&active.file].is_string() && Action::Secondary.wide(ui, tr("View production")).clicked() {
        state.sheet = Sheet { show: true, viewer: true, frame: Some(id), board: active.file, ..Default::default() };
        ui.close();
    }
}

fn run(request: Value) -> Result<Value, String> {
    let helper = worker::helper()?.with_file_name("integration.py");
    let mut cmd = Command::new(worker::python());
    cmd.arg("-I").arg(helper).current_dir("/").env_clear();
    let mut paths = vec!["/usr/bin".into(), "/bin".into(), "/usr/sbin".into(), "/sbin".into(), "/opt/homebrew/bin".into(), "/usr/local/bin".into()];
    if let Some(home) = std::env::var_os("HOME") {
        paths.push(PathBuf::from(home).join(".local/bin"));
    }
    cmd.env("PATH", std::env::join_paths(paths).map_err(|e| e.to_string())?);
    for key in ["HOME", "TMPDIR", "LANG", "PLAYWRIGHT_BROWSERS_PATH", "SSH_AUTH_SOCK"] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let input = child.stdin.take().ok_or("Review service unavailable")?;
    serde_json::to_writer(input, &request).map_err(|e| e.to_string())?;
    let reply = child.wait_with_output().map_err(|e| e.to_string())?;
    if !reply.status.success() || reply.stdout.len() > 24 << 20 {
        return Err(tr("Review unavailable. Check the local preview runtime and repository.").into());
    }
    let mut value: Value = serde_json::from_slice(&reply.stdout).map_err(|e| e.to_string())?;
    if let Some(msg) = value["error"].as_str() {
        return Err(msg.to_owned());
    }
    if let Some(visual) = value.pointer_mut("/prepared/visual") {
        difference(visual)?;
    }
    Ok(value)
}

fn difference(visual: &mut Value) -> Result<(), String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let read = |v: &Value| -> Result<image::RgbImage, String> {
        let bytes = STANDARD.decode(v.as_str().ok_or("Missing PNG")?).map_err(|e| e.to_string())?;
        let fmt = image::ImageFormat::Png;
        let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(&bytes), fmt).into_dimensions().map_err(|e| e.to_string())?;
        if u64::from(w) * u64::from(h) > 24_000_000 {
            return Err("Preview too large".to_owned());
        }
        Ok(image::load_from_memory_with_format(&bytes, fmt).map_err(|e| e.to_string())?.into_rgb8())
    };
    let before = read(&visual["images"][0])?;
    let after = read(&visual["images"][1])?;
    if before.dimensions() != after.dimensions() {
        return Err("Review viewport changed".to_owned());
    }
    let mut count = 0_u64;
    let mut delta = before.clone();
    for (old, new) in delta.pixels_mut().zip(after.pixels()) {
        count += u64::from(*old != *new);
        for (a, b) in old.0.iter_mut().zip(new.0) {
            *a = a.abs_diff(b);
        }
    }
    let mut output = Vec::new();
    for rgb in [before, after, delta] {
        let img = image::DynamicImage::ImageRgb8(rgb).thumbnail(760, 900);
        let mut bytes = std::io::Cursor::new(Vec::new());
        img.write_to(&mut bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        output.push(STANDARD.encode(bytes.into_inner()));
    }
    visual["changedPixels"] = json!(count);
    visual["images"] = json!(output);
    Ok(())
}

impl State {
    fn action(&mut self, ctx: &Context, op: &str) {
        if self.job.is_some() {
            return;
        }
        self.watching.clone_from(&self.ready);
        let s = &self.sheet;
        let branch = &s.data["prepared"]["branch"];
        let request = json!({"op":op,"root":self.root,"board":s.board,"repo":s.repo,"component":s.component,"path":s.path,
            "watch":self.watching,"decision":s.decision,"ready":self.ready.get(&s.board),"ids":s.checked,"token":s.data["token"],"branch":branch,
            "confirm":if op=="publish" {branch} else {&Value::Null}});
        self.reviewed = self.ready.get(&s.board).cloned();
        self.polling = op == "poll";
        if !self.polling {
            self.error.clear();
        }
        if !self.polling {
            self.sheet.confirm = false;
        }
        self.start(ctx, request);
    }

    pub(super) fn editing_draft(&self) -> bool {
        self.inbox.busy
    }

    fn start(&mut self, ctx: &Context, request: Value) {
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let result = run(request);
            let _ = tx.send(result);
            wake.request_repaint();
        });
        self.job = Some(rx);
    }

    fn accept(&mut self, reply: Value) {
        self.linked = reply["linked"] == true;
        self.conflicts = reply["conflicts"].clone();
        if self.polling && self.sheet.data["sha"] == reply["sha"] && self.sheet.data["mappings"] == reply["mappings"] {
            return;
        }
        let s = &mut self.sheet;
        if s.data["token"] != reply["token"] || reply["token"].is_null() {
            s.manual = None;
            s.value.clear();
            let decision = s.decision.take();
            if !self.polling
                && decision["id"].is_string()
                && reply["rows"].as_array().is_some_and(|rows| rows.iter().any(|r| r["id"] == decision["id"] && r["resolution"].is_string()))
            {
                if let Some(rows) = reply["rows"].as_array() {
                    s.checked.retain(|id| rows.iter().any(|r| r["id"] == *id && r["safe"] == true));
                    if let Some(id) = rows.iter().find(|r| r["id"] == decision["id"] && r["safe"] == true).and_then(|r| r["id"].as_str()) {
                        s.checked.insert(id.to_owned());
                    }
                }
            } else {
                s.checked.clear();
            }
            if let Some(ids) = reply["prepared"]["ids"].as_array() {
                s.checked.extend(ids.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            s.confirm = false;
        }
        if reply["prepared"]["visual"] != s.data["prepared"]["visual"] && !s.viewer {
            s.textures.clear();
        }
        if reply["components"].as_array().is_none_or(|items| !items.contains(&json!(s.component))) {
            s.component = reply["components"]
                .as_array()
                .and_then(|items| items.iter().find(|n| reply["mappings"][n.as_str().unwrap_or_default()].is_string()).or(items.first()))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
        }
        if reply["advice"].is_null() && s.data["token"] == reply["token"] {
            let advice = s.data["advice"].clone();
            s.data = reply;
            s.data["advice"] = advice;
        } else {
            s.data = reply;
        }
    }

    fn poll(&mut self, ctx: &Context, root: &Path, host: bool) -> Option<String> {
        let mut notice = None;
        let mut conflict_notice = None;
        if let Some(rx) = &self.job {
            let result = match rx.try_recv() {
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => Err("Review service stopped".to_owned()),
                Ok(v) => v,
            };
            self.job = None;
            self.next = None;
            if self.inbox.busy {
                conflict_notice = Some(self.inbox.finish(result));
            } else {
                match result {
                    Ok(reply) => {
                        if self.sheet.data["sha"].is_string() && self.sheet.data["sha"] != reply["sha"] && reply["linked"] == true {
                            notice = Some("Main changed. Review the latest version.");
                        }
                        if host
                            && self.watching == self.ready
                            && (reply["token"].is_null() || self.reviewed.as_ref() == self.ready.get(&self.sheet.board))
                        {
                            conflict_notice = new_conflict(&self.conflicts, &reply["conflicts"]);
                            self.accept(reply);
                            if self.polling {
                                self.error.clear();
                            }
                        }
                    }
                    Err(e) => {
                        if self.polling && self.error != e {
                            notice = Some("Production update paused. Check the linked component in Developer Mode.");
                        }
                        self.sheet.decision = Value::Null;
                        self.error = e;
                        self.sheet.confirm = false;
                    }
                }
            }
        }
        let now = Instant::now();
        let interval = Duration::from_secs(10);
        if self.next.is_none_or(|at| now >= at) {
            let initial = self.next.is_none();
            self.next = Some(now + interval);
            let next = workspace::manifest(root, ".figcraft-production/manifest.json").unwrap_or_default();
            self.inbox.refresh(root, &next, &self.ready);
            if next["boards"] != self.production {
                if self.production.is_object() || self.uid.is_some() && next["boards"].is_object() {
                    notice = Some("Production preview updated. Your draft is unchanged.");
                }
                self.production = next["boards"].clone();
                if self.sheet.viewer {
                    self.sheet.textures.clear();
                    self.sheet.png.clear();
                }
            }
            let path = root
                .parent()
                .and_then(Path::parent)
                .map(|p| p.join("Integrations").join(figcraft_format::image_hash(root.as_os_str().as_encoded_bytes())).join("link.json"));
            let exists = path.is_some_and(|p| p.is_file());
            if host && exists && (!initial || !self.linked && self.error.is_empty()) {
                self.linked = true;
                self.action(ctx, "poll");
            }
        }
        if let Some(next) = self.next {
            ctx.request_repaint_after(next.saturating_duration_since(now));
        }
        conflict_notice.or_else(|| notice.map(|text| tr(text).to_owned()))
    }
}

fn new_conflict(previous: &Value, current: &Value) -> Option<String> {
    let alerts = current.as_array()?;
    let alert = alerts.iter().find(|alert| !previous.as_array().is_some_and(|v| v.contains(alert)))?;
    let name = alert["component"].as_str()?;
    let count = alert["reach"].as_array()?.len();
    let kind = if alert["draft"] == true { "Draft conflict" } else { "Conflict" };
    Some(format!("{} · {name} · {} {count} · {}", tr(kind), tr("Affected artboards"), tr("Review in Developer Mode. Draft unchanged.")))
}

pub(crate) fn advance(app: &mut FigApp, ctx: &Context) {
    let current = app.session.ds().ok().and_then(|ds| {
        let root = app.ui.code_preview.sources.managed(ds)?;
        (ds.preview.is_none() && !app.ui.home && !root.is_symlink() && app.ui.code_preview.overviews.contains_key(&ds.uid))
            .then(|| (ds.uid, root.to_path_buf()))
    });
    let Some((uid, root)) = current.filter(|_| !app.offline_restricted()) else {
        app.ui.code_preview.integration = State::default();
        return;
    };
    let host = owner(app);
    let dev = host && studio::repository_allowed(app);
    let mut state = std::mem::take(&mut app.ui.code_preview.integration);
    if state.uid != Some(uid) || state.root != root {
        state = State { uid: Some(uid), root: root.clone(), ..Default::default() };
    }
    if !dev && !state.sheet.viewer && state.sheet.show {
        state.sheet = Sheet::default();
    }
    if let Ok(ds) = app.session.ds()
        && state.revision != Some(ds.revision)
    {
        state.revision = Some(ds.revision);
        let ready: BTreeMap<_, _> = ds
            .doc
            .nodes()
            .filter(|n| n.dev_status == DevStatus::ReadyForDev)
            .filter_map(|node| {
                let key = node.plugin_data.get("figcraft.readySource")?;
                let file = Active::new(node.plugin_data.get("figcraft.codePreview")?).file;
                Some((file, key.clone()))
            })
            .collect();
        if ready != state.ready {
            let incoming = ready.iter().any(|(name, key)| state.ready.get(name) != Some(key));
            if ready.get(&state.sheet.board) != state.ready.get(&state.sheet.board) {
                state.sheet.manual = None;
                state.sheet.decision = Value::Null;
                state.sheet.data["token"] = Value::Null;
                state.sheet.data["rows"] = Value::Null;
                state.sheet.data["prepared"] = Value::Null;
                state.sheet.checked.clear();
                state.sheet.confirm = false;
            }
            state.ready = ready;
            state.next = Some(Instant::now());
            if incoming && host && (dev || state.linked || state.next.is_none()) {
                app.toast(tr("Ready for Dev · New design changes to review"));
            }
        }
    }
    if let Some(notice) = state.poll(ctx, &root, host) {
        app.toast(notice);
    }
    updates::advance(app, ctx, &mut state);
    if state.sheet.show && app.ui.present.is_none() {
        panel::window(app, ctx, &mut state);
    }
    app.ui.code_preview.integration = state;
}

pub(crate) fn comment_image(ctx: &Context, bytes: &[u8]) -> Result<TextureHandle, String> {
    panel::preview_texture(ctx, bytes, 1600)
}

pub(crate) fn comment_allowed(app: &FigApp) -> bool {
    let state = &app.ui.code_preview.integration;
    updates::editable(app)
        && !state.sheet.show
        && !state.inbox.open
        && !state.inbox.busy
        && state.preview.is_none()
        && !app.ui.code_preview.editing_team_source()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers_drag_tests::Ui;
    use figcraft_engine::Session;
    #[test]
    fn team_edit_permission_does_not_grant_repository_access() {
        let mut ui = Ui::new(Session::new());
        let app = &mut ui.app;
        assert!(owner(app));
        app.ui.offline.member_id = "participant".to_owned();
        app.ui.offline.role = "editor".to_owned();
        for status in ["off", "paused", "synced", "removed", "offline"] {
            app.ui.offline.status = status.to_owned();
            assert!(!owner(app));
        }
        app.ui.offline.host = true;
        assert!(owner(app));
        app.control_synthetic = true;
        assert!(!owner(app));
    }

    #[test]
    fn diff_counts_changed_pixels_before_resizing() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let png = |color| {
            let mut bytes = std::io::Cursor::new(Vec::new());
            let mut img = image::RgbImage::new(2, 2);
            img.put_pixel(1, 0, image::Rgb(color));
            img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            STANDARD.encode(bytes.into_inner())
        };
        let mut pair = json!({"images":[png([10,20,30]),png([10,30,50])]});
        difference(&mut pair).unwrap();
        assert_eq!(pair["changedPixels"], 1);
        assert_eq!(pair["images"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn conflict_notice_wins_over_preview_and_does_not_repeat() {
        let dir = std::env::temp_dir().join("figcraft-test-missing-design");
        let ctx = Context::default();
        let mut state = State { production: json!({"old":true}), polling: true, ..Default::default() };
        let alerts = json!([{"component":"Heading","reach":["One","Two"],"ids":["overlap"],"draft":false}]);
        let (tx, rx) = mpsc::channel();
        state.job = Some(rx);
        tx.send(Ok(json!({"linked":true,"conflicts":alerts,"sha":"abc","mappings":{}}))).unwrap();
        let notice = state.poll(&ctx, &dir, true).unwrap();
        assert!(notice.contains("Conflict") && notice.contains("Heading") && notice.contains('2'));
        assert!(new_conflict(&state.conflicts, &alerts).is_none());
        assert!(new_conflict(&alerts, &json!([])).is_none());
        assert!(new_conflict(&json!([]), &alerts).is_some());
    }

    #[test]
    fn only_a_resolved_proposal_is_selected_for_separate_approval() {
        let mut state = State::default();
        state.sheet.decision = json!({"id":"copy","choice":"manual"});
        state.accept(json!({"token":"manual","rows":[{"id":"copy","safe":true,"resolution":"manual"},{"id":"gap","safe":true}]}));
        assert_eq!(state.sheet.checked, BTreeSet::from(["copy".to_owned()]));
        assert!(!state.sheet.confirm);
        state.sheet.decision = json!({"id":"copy","choice":"reopen"});
        state.accept(json!({"token":"open","rows":[{"id":"copy","safe":false,"resolution":""}]}));
        assert!(state.sheet.checked.is_empty());
        state.sheet.decision = json!({"id":"copy","choice":"code"});
        state.accept(json!({"token":"code","rows":[{"id":"copy","safe":false,"resolution":"code"}]}));
        assert!(state.sheet.checked.is_empty());
    }

    #[test]
    fn polling_preserves_selection_until_main_moves() {
        let mut state = State::default();
        state.accept(json!({"linked":true,"sha":"original","token":"reviewed","mappings":{},"rows":[{"safe":true}]}));
        state.sheet.checked.insert("selected".into());
        state.sheet.confirm = true;
        state.polling = true;
        state.accept(json!({"linked":true,"sha":"original","mappings":{}}));
        assert!(state.sheet.confirm && state.sheet.checked.contains("selected"));
        state.accept(json!({"linked":true,"sha":"updated","mappings":{}}));
        assert!(!state.sheet.confirm && state.sheet.checked.is_empty() && state.sheet.data["token"].is_null());
    }

    fn verify_designer_choices(app: &mut FigApp, root: &Path, click: &mut impl FnMut(&mut FigApp, &str)) {
        let path = root.join("src/components/shared.tsx");
        let old = std::fs::read(&path).unwrap();
        let original = app.ui.code_preview.integration.sheet.data["rows"][0].clone();
        app.ui.offline.member_id = "designer".into();
        app.ui.offline.role = "editor".into();
        app.ui.offline.status = "synced".into();
        app.session.tool.dev_mode = false;
        app.ui.right_tab = crate::RightTab::Design;
        click(app, "");
        assert!(app.ui.code_preview.integration.inbox.open);
        for (action, changed) in [("Keep Draft", false), ("Undo", false), ("Update Design", true), ("Undo", false)] {
            click(app, action);
            click(app, "");
            let inbox = &app.ui.code_preview.integration.inbox;
            assert!(inbox.error.is_empty(), "{}", inbox.error);
            let file = std::fs::read(&path).unwrap();
            if changed {
                let actual = String::from_utf8(file).unwrap();
                let before = String::from_utf8(old.clone()).unwrap();
                assert!(actual == before.replacen(original["design"].as_str().unwrap(), original["code"].as_str().unwrap(), 1));
            } else {
                assert!(file == old);
            }
            let id = inbox.rows[0]["id"].as_str().unwrap();
            assert_eq!(
                inbox.receipts[id].as_str(),
                match action {
                    "Keep Draft" => Some("kept"),
                    "Update Design" => Some("updated"),
                    _ => None,
                }
            );
        }
        eprintln!("Verified designer notification, Keep Draft, Update Design and both Undo paths");
        click(app, "Keep Draft");
        click(app, "");
        // Discard in-memory decisions, as on reopening the design, and clear ordinary notices.
        let state = &mut app.ui.code_preview.integration;
        state.inbox = updates::Inbox::default();
        state.next = None;
        app.ui.notices.clear();
        click(app, "");
        assert!(!app.ui.code_preview.integration.inbox.open);
        assert!(show_updates_link(app));
        open_updates(app);
        click(app, "Update Design");
        click(app, "");
        let inbox = &app.ui.code_preview.integration.inbox;
        let id = inbox.rows[0]["id"].as_str().unwrap();
        assert_eq!(inbox.receipts[id], "updated", "{}", inbox.error);
        assert_eq!(inbox.receipts["_history"].as_array().unwrap().len(), 6);
        assert_ne!(std::fs::read(&path).unwrap(), old);
        click(app, "Undo");
        click(app, "");
        let inbox = &app.ui.code_preview.integration.inbox;
        assert_eq!(inbox.receipts[inbox.rows[0]["id"].as_str().unwrap()], "kept");
        assert_eq!(std::fs::read(&path).unwrap(), old);
        eprintln!("Verified reopened kept draft, direct Update Design and Undo to kept");
        app.ui.code_preview.integration.inbox.open = false;
        app.session.tool.dev_mode = true;
        app.ui.right_tab = crate::RightTab::Inspect;
    }

    #[test]
    fn local_design_opens_host_review_and_guest_preview() {
        let Some(fixture) = std::env::var_os("FIGCRAFT_GOAL28_UI_COPY") else { return };
        let root = PathBuf::from(fixture);
        let mut ui = Ui::new(Session::empty());
        let app = &mut ui.app;
        app.set_design_folder(root.parent().unwrap().to_owned());
        app.session.execute("file.open", &json!({"path":root.join("Project.figcraft")})).unwrap();
        app.ui.home = false;
        super::super::resume_design(app);
        let id = app
            .session
            .doc()
            .unwrap()
            .nodes()
            .find(|n| n.plugin_data.get("figcraft.codePreview").is_some_and(|s| s.contains("V2Desktop.dc.html")))
            .unwrap()
            .id;
        let key = std::env::var("FIGCRAFT_GOAL28_READY").unwrap();
        app.try_run_user("node.set", json!({"id":id,"props":{"devStatus":"readyForDev","pluginData":{"figcraft.readySource":key}}})).unwrap();
        app.ui.right_tab = crate::RightTab::Inspect;
        app.session.tool.dev_mode = true;
        let ctx = &ui.ctx;
        let mut tick = 0;
        let mut draw = |app: &mut FigApp, events| {
            tick += 1;
            let input = egui::RawInput {
                time: Some(f64::from(tick) / 60.),
                events,
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440., 980.))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                advance(app, ctx);
                entry(app, ui, id);
            });
            out.textures_delta.clear();
            out.shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::epaint::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos + egui::vec2(4., 4.))),
                    _ => None,
                })
                .collect::<BTreeMap<_, _>>()
        };
        let case = std::env::var("FIGCRAFT_GOAL281_CASE").ok();
        let mut click = |app: &mut FigApp, label: &str| {
            for _ in 0..700 {
                draw(app, vec![]);
                if app.ui.code_preview.integration.job.is_none() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            draw(app, vec![]);
            let labels = draw(app, vec![]);
            if label.is_empty() {
                return;
            }
            let p =
                *labels.get(label).unwrap_or_else(|| panic!("Missing {label} in {:?} · {}", labels.keys(), app.ui.code_preview.integration.error));
            for pressed in [true, false] {
                draw(
                    app,
                    vec![
                        egui::Event::PointerMoved(p),
                        egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() },
                    ],
                );
            }
            if label == "Resolve manually" {
                let value = std::env::var("FIGCRAFT_GOAL281_VALUE").unwrap();
                draw(app, vec![]);
                draw(
                    app,
                    vec![
                        egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND },
                        egui::Event::Paste(value.clone()),
                    ],
                );
                assert_eq!(app.ui.code_preview.integration.sheet.value, value);
            }
        };
        if let Some(choice) = case.as_deref() {
            click(app, "Review conflict · SharedPanel17 · V2Desktop.dc.html");
            click(
                app,
                match choice {
                    "design" => "Keep Design",
                    "code" => "Keep Code",
                    "manual" => "Resolve manually",
                    _ => panic!("Unexpected test case"),
                },
            );
            if choice == "manual" {
                click(app, "Apply resolution");
            }
            click(app, "");
            let state = &app.ui.code_preview.integration;
            assert_eq!(state.sheet.component, "SharedPanel17", "{}", state.error);
            assert_eq!(state.sheet.data["reach"].as_array().map(Vec::len), Some(6), "{}", state.error);
            assert_eq!(state.sheet.data["rows"][0]["resolution"], choice, "{}", state.error);
            assert_eq!(state.conflicts, json!([]));
            assert!(state.sheet.data["prepared"].is_null());
            assert_eq!(state.sheet.checked.len(), usize::from(choice != "code"));
            if choice == "code" && std::env::var_os("FIGCRAFT_GOAL282_UI").is_some() {
                verify_designer_choices(app, &root, &mut click);
            }
            if choice != "code" {
                click(app, "Approve selection and prepare worktree");
                click(app, "");
                let state = &app.ui.code_preview.integration;
                assert!(state.sheet.data["prepared"]["visual"]["changedPixels"].as_u64().unwrap_or_default() > 0, "{}", state.error);
                assert_eq!(state.sheet.textures.len(), 3);
            }
        } else {
            click(app, "Review design changes");
            click(app, "Compare approved design with main");
        }
        for _ in 0..700 {
            draw(app, vec![]);
            if app.ui.code_preview.integration.job.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let state = &app.ui.code_preview.integration;
        if case.is_none() {
            assert_eq!(state.sheet.component, "SharedPanel17", "{}", state.error);
            assert_eq!(state.sheet.data["reach"].as_array().map(Vec::len), Some(6), "{}", state.error);
            assert!(state.sheet.data["rows"].as_array().unwrap().iter().any(|r| r["conflict"] == true));
        }
        if std::env::var_os("FIGCRAFT_GOAL28_STAGED").is_some() {
            assert_eq!(state.sheet.checked.len(), 1);
            assert_eq!(state.sheet.textures.len(), 3);
            assert!(state.sheet.data["prepared"]["visual"]["changedPixels"].as_u64().unwrap() > 0);
        }
        app.ui.offline.member_id = "guest".to_owned();
        app.ui.offline.status = "synced".to_owned();
        draw(app, vec![]);
        let labels = draw(app, vec![]);
        assert!(labels.contains_key("View production") && !labels.contains_key("Review design changes"));
        let pos = labels["View production"];
        for pressed in [true, false] {
            draw(
                app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() },
                ],
            );
        }
        draw(app, vec![]);
        assert_eq!(app.ui.code_preview.integration.sheet.textures.len(), 1);
    }
}

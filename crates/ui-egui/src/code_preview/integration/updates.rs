//! A designer reviews a single visual value. Receipts stay outside the shared project.
use super::{Action, BTreeMap, BTreeSet, Context, FigApp, Instant, Path, State, Value, json, owner, tr, workspace};

#[derive(Default)]
pub(super) struct Inbox {
    pub(super) rows: Vec<Value>,
    pub(super) receipts: Value,
    announced: BTreeSet<String>,
    pub(super) open: bool,
    from_bell: bool,
    pub(super) busy: bool,
    pub(super) error: String,
}

pub(super) fn editable(app: &FigApp) -> bool {
    let team = &app.ui.offline;
    !app.offline_restricted()
        && app.session.active_read_only().is_none()
        && app.ui.view_only.is_none()
        && (owner(app)
            || (team.role == "editor" && !team.member_id.is_empty() && matches!(team.status.as_str(), "synced" | "offline" | "paused" | "syncing")))
}

impl Inbox {
    pub(super) fn refresh(&mut self, root: &Path, manifest: &Value, ready: &BTreeMap<String, String>) {
        self.rows = manifest["updates"]
            .as_array()
            .into_iter()
            .flatten()
            .take(256)
            .filter(|row| {
                let Some(board) = row["board"].as_str() else { return false };
                row["id"].as_str().is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
                    && ready.get(board).is_some_and(|key| row["ready"] == *key)
                    && manifest["boards"][board].is_string()
            })
            .cloned()
            .collect();
        if self.rows.is_empty() {
            self.error.clear();
            self.announced.clear();
        }
        self.announced.retain(|id| self.rows.iter().any(|row| row["id"] == *id));
        let key = figcraft_format::image_hash(root.as_os_str().as_encoded_bytes());
        self.receipts = root
            .parent()
            .and_then(Path::parent)
            .and_then(|config| workspace::manifest(config, &format!("Integrations/{key}/draft.json")).ok())
            .unwrap_or_default();
    }

    pub(super) fn finish(&mut self, result: Result<Value, String>) -> String {
        self.busy = false;
        match result {
            Ok(reply) => {
                self.error.clear();
                match reply["status"].as_str() {
                    Some("updated") => tr("Design updated. Ready for Dev is unchanged."),
                    Some("kept") if reply["changed"] == true => tr("Design update undone. Draft kept."),
                    Some("kept") => tr("Draft kept on this device."),
                    _ if reply["changed"] == true => tr("Design update undone."),
                    _ => tr("Production update reopened."),
                }
                .to_owned()
            }
            Err(message) => {
                self.error = message;
                tr("Could not apply this decision. Review the current draft.").to_owned()
            }
        }
    }
}

/// Only the active design can contribute to the bell. Session toasts are
/// shared across tabs, while decisions belong to a single local project.
pub(crate) fn show_updates_link(app: &FigApp) -> bool {
    let state = &app.ui.code_preview.integration;
    !app.ui.home
        && !app.session.tool.dev_mode
        && app.ui.present.is_none()
        && app.ui.code_preview.editor.is_none()
        && !state.sheet.show
        && app.session.ds().is_ok_and(|ds| state.uid == Some(ds.uid) && app.ui.code_preview.sources.managed(ds) == Some(&state.root))
        && editable(app)
}

pub(crate) fn open_updates(app: &mut FigApp) {
    if show_updates_link(app) {
        let state = &mut app.ui.code_preview.integration;
        state.inbox.open = true;
        state.inbox.from_bell = true;
        state.next = Some(Instant::now());
    }
}

pub(super) fn entry(app: &mut FigApp, ui: &mut egui::Ui, file: &str) {
    if app.session.tool.dev_mode || !editable(app) {
        return;
    }
    let inbox = &mut app.ui.code_preview.integration.inbox;
    if inbox.rows.iter().any(|row| row["reach"].as_array().is_some_and(|v| v.iter().any(|name| name == file)))
        && Action::Secondary.wide(ui, tr("Review production updates")).clicked()
    {
        inbox.open = true;
        ui.close();
    }
}

fn decisions(ui: &mut egui::Ui, status: &str) -> Option<&'static str> {
    let (label, action) = if status == "pending" { (tr("Keep Draft"), "keep") } else { (tr("Undo"), "undo") };
    let secondary = |ui: &mut egui::Ui| Action::Secondary.wide(ui, label).clicked().then_some(action);
    let primary = |ui: &mut egui::Ui| Action::Primary.wide(ui, tr("Update Design")).clicked().then_some("update");
    ui.add_space(8.);
    if status == "updated" {
        return secondary(ui);
    }
    if ui.available_width() < 240. {
        let left = secondary(ui);
        ui.add_space(4.);
        return left.or(primary(ui));
    }
    ui.columns(2, |cols| secondary(&mut cols[0]).or(primary(&mut cols[1])))
}

fn choice(ui: &mut egui::Ui, row: &Value, status: &str) -> Option<&'static str> {
    let t = crate::theme::Tokens::get(ui.ctx());
    let count = row["reach"].as_array().map_or(0, Vec::len);
    if ui
        .link(egui::RichText::new(row["component"].as_str().unwrap_or_default()).font(crate::theme::semibold(13.)).color(t.accent_text).underline())
        .on_hover_text(tr("Preview affected artboards on the canvas"))
        .clicked()
    {
        return Some("preview");
    }
    ui.small(format!("{} · {} {count}", row["label"].as_str().unwrap_or_default(), tr("Affected artboards")));
    ui.add_space(8.);
    ui.columns(2, |cols| {
        for (col, (key, label)) in cols.iter_mut().zip([("design", "Submitted design"), ("code", "Production")]) {
            col.label(egui::RichText::new(tr(label)).small().color(t.text_secondary));
            col.label(row[key].as_str().unwrap_or_default());
        }
    });
    ui.add_space(6.);
    match status {
        "kept" => {
            ui.strong(tr("Draft kept"));
        }
        "updated" => {
            ui.strong(tr("Design updated"));
        }
        _ => {
            ui.small(tr("Update only this field across the shared design. Other edits and Ready for Dev stay intact."));
        }
    }
    decisions(ui, status)
}

/// Past events never issue requests. Only the live rows above can be acted on.
fn history(ui: &mut egui::Ui, receipts: &Value) {
    let Some(events) = receipts["_history"].as_array().filter(|v| !v.is_empty()) else { return };
    ui.add_space(8.);
    ui.strong(tr("History on this device"));
    for event in events.iter().rev().take(100) {
        let (Some(component), Some(field), Some(at)) = (event["component"].as_str(), event["label"].as_str(), event["at"].as_u64()) else { continue };
        let action = match event["choice"].as_str() {
            Some("keep") => tr("Draft kept"),
            Some("update") => tr("Design updated"),
            Some("undo") if event["status"] == "kept" => tr("Update undone · Draft kept"),
            Some("undo") => tr("Decision undone"),
            _ => continue,
        };
        ui.separator();
        ui.label(format!("{component} · {action}"));
        let time = crate::canvas::comments::ago_long(at);
        ui.small(format!("{field} · {} {} · {time}", tr("Affected artboards"), event["count"].as_u64().unwrap_or_default()));
    }
}

pub(super) fn advance(app: &mut FigApp, ctx: &Context, state: &mut State) {
    if !editable(app) || app.session.tool.dev_mode || app.ui.present.is_some() || app.ui.code_preview.editor.is_some() || state.sheet.show {
        return;
    }
    let inbox = &mut state.inbox;
    let mut notice = None;
    for row in &inbox.rows {
        let Some(id) = row["id"].as_str() else { continue };
        if inbox.announced.insert(id.to_owned()) && inbox.receipts[id].is_null() {
            inbox.open = true;
            notice = Some(format!(
                "{} · {} · {} {}",
                tr("Production has changed"),
                row["component"].as_str().unwrap_or_default(),
                tr("Affected artboards"),
                row["reach"].as_array().map_or(0, Vec::len)
            ));
        }
    }
    if let Some(message) = notice {
        app.toast(message);
    }
    if state.preview.is_some() || !inbox.open {
        return;
    }
    let mut request = None;
    if inbox.from_bell && !app.ui.notices.is_open() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        inbox.open = false;
    }
    egui::Window::new(tr("Production updates"))
        .id(egui::Id::unique("production_updates"))
        .default_width(404.)
        .default_height(280.)
        .vscroll(true)
        .open(&mut inbox.open)
        .show(ctx, |ui| {
            if !inbox.error.is_empty() {
                ui.label(&inbox.error);
            }
            if inbox.busy {
                ui.spinner();
            }
            if inbox.rows.is_empty() {
                ui.label(tr("No current production updates."));
            }
            ui.add_enabled_ui(state.job.is_none(), |ui| {
                for row in &inbox.rows {
                    let Some(id) = row["id"].as_str() else { continue };
                    let status = inbox.receipts[id].as_str().unwrap_or("pending");
                    if let Some(action) = ui
                        .push_id(id, |ui| {
                            egui::Frame::group(ui.style()).inner_margin(12).corner_radius(8).show(ui, |ui| choice(ui, row, status)).inner
                        })
                        .inner
                    {
                        request = Some(json!({"op":"draft_choice","choice":action,"previous":status,
                            "root":state.root,"id":id,"expected":row,"ready":row["ready"]}));
                    }
                }
            });
            history(ui, &inbox.receipts);
        });
    if !inbox.open && inbox.from_bell {
        inbox.from_bell = false;
        ctx.memory_mut(|m| m.request_focus(crate::notices::bell_id()));
    }
    if let Some(request) = request {
        if request["choice"] == "preview" {
            match super::impact::Preview::new(app, &request["expected"], &state.production) {
                Ok(preview) => {
                    inbox.open = false;
                    inbox.error.clear();
                    state.preview = Some(preview);
                    ctx.request_repaint();
                }
                Err(error) => inbox.error = error,
            }
            return;
        }
        submit(app, ctx, state, request);
    }
}

pub(super) fn submit(app: &FigApp, ctx: &Context, state: &mut State, request: Value) {
    let inbox = &mut state.inbox;
    if let Err(error) = workspace::writable(app, &state.root) {
        inbox.error = error;
        return;
    }
    inbox.busy = true;
    inbox.error.clear();
    state.polling = false;
    state.start(ctx, request);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers_drag_tests::Ui;
    use figcraft_engine::Session;

    #[test]
    fn only_editors_can_accept_a_production_update() {
        let mut ui = Ui::new(Session::new());
        let app = &mut ui.app;
        assert!(editable(app));
        app.ui.offline.member_id = "member".into();
        app.ui.offline.status = "synced".into();
        for role in ["viewer", "commenter", "removed", ""] {
            app.ui.offline.role = role.into();
            assert!(!editable(app));
        }
        app.ui.offline.role = "editor".into();
        assert!(editable(app));
        app.ui.offline.status = "removed".into();
        assert!(!editable(app));
        app.ui.offline.status = "offline".into();
        app.control_synthetic = true;
        assert!(!editable(app));
    }
}

//! Desktop offline teams. The native host owns networking and consumes actions for the active file.

use std::collections::VecDeque;

use egui::{Sense, Ui, vec2};

use crate::FigApp;
use crate::a11y;
use crate::i18n::{tr, trf};
use crate::theme::Tokens;

impl FigApp {
    pub fn offline_restricted(&self) -> bool {
        self.automation_roots.is_some()
            || self.control_synthetic
            || figcraft_engine::file_access::automated()
            || figcraft_engine::file_access::network_refused().is_some()
    }
    pub fn offline_editor_busy(&self) -> bool {
        #[cfg(target_os = "macos")]
        if self.ui.code_preview.editing_team_source() {
            return true;
        }
        self.ui.present.is_some()
    }
}

pub enum Action {
    Host,
    AutoHost(bool),
    SetRole(String, String),
    Remove(String),
    Join(String),
    Sync,
    Disconnect,
    Resume,
    Resolve(String, String),
    Restore(String),
}

pub struct Member {
    pub id: String,
    pub name: String,
    pub role: String,
    pub online: bool,
}

pub struct Conflict {
    pub key: String,
    pub label: String,
    pub mine: String,
    pub team: String,
}

// No Debug or serialization: the invite, draft and pending Join are credentials.
pub struct State {
    pub panel: SharePanel,
    pub status: String,
    pub message: String,
    pub host: bool,
    pub members: Vec<Member>,
    pub member_id: String,
    pub access_notice: String,
    pub shared: Vec<(String, String)>,
    pub auto_host: bool,
    pub role: String,
    pub commenter_invite: Option<String>,
    pub viewer_invite: Option<String>,
    pub invite: Option<String>,
    pub draft: String,
    pub conflicts: Vec<Conflict>,
    pub history: Vec<(String, String)>,
    pub actions: VecDeque<Action>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            panel: SharePanel::default(),
            status: "off".into(),
            message: String::new(),
            host: false,
            members: Vec::new(),
            member_id: String::new(),
            access_notice: String::new(),
            shared: Vec::new(),
            auto_host: false,
            role: String::new(),
            commenter_invite: None,
            viewer_invite: None,
            invite: None,
            draft: String::new(),
            conflicts: Vec::new(),
            history: Vec::new(),
            actions: VecDeque::new(),
        }
    }
}

/// The panel lives with the active local document, never in saved preferences.
/// A pending copy records only the requested permission, never the invite.
#[derive(Default)]
pub struct SharePanel {
    role: Permission,
    pending: Option<Permission>,
    copied: Option<Permission>,
    removal: Option<Removal>,
}

struct Removal {
    tab: usize,
    owner: String,
    id: String,
    name: String,
    role: String,
    origin: egui::Id,
    focus_cancel: bool,
}

impl Removal {
    fn valid(&self, state: &State, tab: usize) -> bool {
        self.tab == tab
            && state.host
            && state.status == "hosting"
            && state.member_id == self.owner
            && self.id != self.owner
            && state.actions.is_empty()
            && state.members.iter().any(|m| m.id == self.id && m.name == self.name && m.role == self.role && m.role != "host")
    }
}

enum MemberChoice {
    Role(String),
    Remove(egui::Id),
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Permission {
    #[default]
    View,
    Comment,
    Edit,
}

impl Permission {
    fn invite(self, state: &State) -> Option<&str> {
        match self {
            Self::View => state.viewer_invite.as_deref(),
            Self::Comment => state.commenter_invite.as_deref(),
            Self::Edit => state.invite.as_deref(),
        }
    }
}

fn role_name(role: &str) -> &'static str {
    match role {
        "editor" => tr("Can edit"),
        "commenter" => tr("Can comment"),
        "viewer" => tr("Can view"),
        "host" => tr("Owner"),
        _ => "",
    }
}

impl State {
    pub(crate) fn active(&self) -> bool {
        !matches!(self.status.as_str(), "" | "off")
    }

    pub(crate) fn status_label(&self) -> &'static str {
        match self.status.as_str() {
            "hosting" => tr("Sharing on your network"),
            "synced" => tr("Synced"),
            "offline" => tr("Offline"),
            "syncing" => tr("Syncing…"),
            "conflict" => tr("Review conflicting edits"),
            "removed" => tr("Access removed"),
            "paused" => tr("Sync paused"),
            "error" => tr("Sync failed"),
            _ => tr("Only you"),
        }
    }
}

fn person(ui: &mut Ui, name: &str, role: &str, online: Option<bool>, t: &Tokens) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
        let fill = match online {
            None => t.success,
            Some(false) => t.text_secondary,
            Some(true) => crate::theme::under_white(t, crate::comments::author_color(name)),
        };
        crate::live::avatar(ui.painter(), rect.center(), 11.0, name, fill);
        let detail = match online {
            Some(true) if !role.is_empty() => format!("{} · {role}", tr("Online")),
            Some(true) => tr("Online").to_owned(),
            Some(false) => tr("Offline").to_owned(),
            None => role.to_owned(),
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            crate::widgets::label(ui, &detail, t.text_secondary);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(name).truncate()).on_hover_text(name);
            });
        });
    });
}

fn short_id(id: &str) -> String {
    format!("#{id:.8}")
}

fn remove_button(ui: &mut Ui, t: &Tokens) -> egui::Response {
    let ink = crate::theme::text_ink(t.danger, ui.visuals().panel_fill);
    ui.button(egui::RichText::new(tr("Remove access")).strong().color(ink))
}

fn confirm_removal(ui: &mut Ui, state: &mut State, t: &Tokens) {
    let Some(mut target) = state.panel.removal.take() else { return };
    let prompt = trf("Remove access for {name} {id}?", &[("name", &target.name), ("id", &short_id(&target.id))]);
    a11y::announce(&ui.strong(&prompt), &prompt);
    ui.label(tr("Old links will expire. They keep their local copy and need a new link to rejoin."));
    ui.horizontal(|ui| {
        let cancel = ui.button(tr("Cancel"));
        if target.focus_cancel {
            cancel.request_focus();
            target.focus_cancel = false;
        }
        let remove = remove_button(ui, t);
        if cancel.clicked() || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            ui.memory_mut(|m| m.request_focus(target.origin));
        } else if remove.clicked() && !remove.double_clicked() && !remove.triple_clicked() {
            state.panel.copied = None;
            state.actions.push_back(Action::Remove(target.id));
        } else {
            state.panel.removal = Some(target);
        }
    });
}

fn member_row(ui: &mut Ui, member: &Member, hosting: bool, t: &Tokens) -> Option<MemberChoice> {
    let id = short_id(&member.id);
    let status = if member.online { tr("Online") } else { tr("Offline") };
    let current = role_name(&member.role);
    let mut action = None;
    let mut remove = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 132.0).max(1.0));
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add(egui::Label::new(&member.name).truncate()).on_hover_text(&member.name);
            ui.horizontal(|ui| {
                crate::widgets::label(ui, &id, t.text_secondary);
                crate::widgets::label(ui, status, t.text_secondary);
            });
        });
        // Share treats clicks outside its bounds as dismissal unless a submenu is
        // open for that pass. Close the role menu on the following pass instead.
        let dismiss = ui.scope_id().with("dismiss-role");
        if ui.data_mut(|data| data.remove_temp::<bool>(dismiss)).is_some() {
            egui::containers::menu::MenuState::from_ui(ui, |state, _| state.open_item = None);
        }
        if !hosting || member.role == "host" {
            ui.add_enabled(false, egui::Button::new(current));
            return;
        }
        let config = egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let (button, menu) = egui::containers::menu::SubMenuButton::new(current).config(config).ui(ui, |ui| {
            for role in ["viewer", "commenter", "editor"] {
                let selected = member.role == role;
                if ui.selectable_label(selected, role_name(role)).clicked() {
                    if !selected {
                        action = Some(MemberChoice::Role(role.into()));
                    }
                    return true;
                }
            }
            ui.separator();
            remove = remove_button(ui, t).clicked();
            remove
        });
        if remove {
            action = Some(MemberChoice::Remove(button.id));
        }
        // Keep Share open for the host's response and return focus to this member.
        if menu.as_ref().is_some_and(|response| response.inner) {
            ui.data_mut(|data| data.insert_temp(dismiss, true));
            button.request_focus();
            ui.request_repaint();
        }
        a11y::submenu(&button, &format!("{current} · {} {id}", member.name), menu.is_some());
    });
    action
}

fn copy_link(ui: &mut Ui, state: &mut State, role: Permission) {
    if let Some(invite) = role.invite(state) {
        crate::egui_copy_text(ui.ctx(), invite);
        state.panel.copied = Some(role);
    }
}

fn invite_controls(ui: &mut Ui, state: &mut State, t: &Tokens) {
    let roles = [Permission::View, Permission::Comment, Permission::Edit];
    let chosen = &mut state.panel.role;
    let active = roles.iter().position(|r| r == chosen).unwrap_or_default();
    ui.strong(tr("Invite people"));
    if let Some(role) = crate::widgets::segmented_text(ui, &[tr("Can view"), tr("Can comment"), tr("Can edit")], active).and_then(|i| roles.get(i)) {
        *chosen = *role;
        state.panel.copied = None;
    }
    let role = *chosen;
    let hint = match role {
        Permission::View => tr("Anyone with this link can view the design and linked previews."),
        Permission::Comment => tr("Anyone with this link can view linked previews and comment on the design."),
        Permission::Edit => tr("Anyone with this link can edit the design and linked preview files."),
    };
    crate::widgets::label(ui, hint, t.text_secondary);
    if !state.active() {
        crate::widgets::label(ui, tr("Copying a link starts sharing on your local network."), t.text);
    }
    ui.horizontal(|ui| {
        let enabled = state.panel.pending.is_none() && (!state.active() || role.invite(state).is_some());
        if crate::widgets::button(ui, tr("Copy link"), true, enabled).clicked() {
            if state.active() {
                copy_link(ui, state, role);
            } else {
                state.panel.pending = Some(role);
                state.draft.clear();
                state.actions.push_back(Action::Host);
            }
        }
        if state.panel.copied == Some(role) {
            a11y::announce(&ui.label(tr("Link copied")), tr("Link copied"));
        }
    });
}

fn join_row(ui: &mut Ui, state: &mut State, reconnect: bool) {
    let label = if reconnect { tr("New team link") } else { tr("Join a project") };
    let prompt = ui.strong(label);
    ui.horizontal(|ui| {
        let width = (ui.available_width() - if reconnect { 110.0 } else { 72.0 }).max(48.0);
        ui.add(egui::TextEdit::singleline(&mut state.draft).password(true).hint_text(tr("Paste a team link")).char_limit(256).desired_width(width))
            .labelled_by(prompt.id);
        let button = if reconnect { tr("Reconnect") } else { tr("Join") };
        if crate::widgets::button(ui, button, false, !state.draft.trim().is_empty()).clicked() {
            state.actions.push_back(Action::Join(state.draft.trim().to_owned()));
            state.draft.clear();
        }
    });
}

/// Return true when the user asks for the original live sharing settings.
pub(crate) fn share_project(app: &mut FigApp, ui: &mut Ui, t: &Tokens) -> bool {
    let restricted = app.offline_restricted();
    let me = figcraft_engine::cmd::comment::user_name(&app.session);
    let people = app.team_people();
    let tab = app.session.active;
    let state = &mut app.ui.offline;
    ui.spacing_mut().interact_size.y = 26.0;
    ui.strong(tr("Share this file"));
    if restricted || !ui.input(|i| i.focused) || state.panel.removal.as_ref().is_some_and(|r| !r.valid(state, tab)) {
        state.panel.removal = None;
    }
    if restricted {
        state.panel.pending = None;
        ui.label(tr("Offline teams are unavailable during automation or in a restricted window."));
        return false;
    }
    // Start and copy are one explicit gesture. The host can take several frames to prepare.
    // Never copy on a later visit, from a guest, after a failed start, or into a background app.
    if !ui.input(|i| i.focused) {
        state.panel.pending = None;
    }
    if state.host && state.invite.is_some() {
        if let Some(role) = state.panel.pending.take() {
            state.panel.role = role;
            copy_link(ui, state, role);
        }
    } else if state.status != "syncing" && state.actions.is_empty() {
        state.panel.pending = None;
    }
    let mine = if state.status == "removed" {
        ""
    } else if state.host || !state.active() {
        tr("Owner")
    } else {
        role_name(&state.role)
    };
    person(ui, &trf("{name} (you)", &[("name", &me)]), mine, None, t);
    if state.active() && !state.host && !state.member_id.is_empty() {
        ui.horizontal(|ui| {
            ui.label(tr("Your member ID"));
            ui.label(short_id(&state.member_id));
        });
    }
    if state.active() {
        let label = state.status_label();
        a11y::announce(&ui.label(egui::RichText::new(label).strong()), label);
    }
    if !state.message.is_empty() && state.message != "Saved locally and synced." {
        a11y::announce(&ui.label(&state.message), &state.message);
    }
    if state.status == "removed" {
        if state.message.is_empty() {
            ui.label(tr("Ask the owner for a new link to rejoin."));
        }
        ui.separator();
        join_row(ui, state, true);
        history(ui, state);
        return false;
    }
    if !state.conflicts.is_empty() {
        conflicts(ui, state);
    }
    if state.active() && !state.access_notice.is_empty() {
        a11y::announce(&ui.label(&state.access_notice), &state.access_notice);
    }
    if state.active() && state.host && !state.members.is_empty() {
        ui.separator();
        ui.strong(tr("People with access"));
        let confirming = state.panel.removal.is_some();
        egui::ScrollArea::vertical().max_height(118.0).id_salt("team-members").show(ui, |ui| {
            for member in &state.members {
                if member.id == state.member_id || member.id.is_empty() {
                    continue;
                }
                let scope = egui::UiBuilder::new().scope_id(ui.scope_id().with(&member.id));
                let row =
                    ui.scope_builder(scope, |ui| member_row(ui, member, state.status == "hosting" && !confirming && state.actions.is_empty(), t));
                match row.inner {
                    Some(MemberChoice::Role(role)) => {
                        state.panel.copied = None;
                        state.actions.push_back(Action::SetRole(member.id.clone(), role));
                    }
                    Some(MemberChoice::Remove(origin)) => {
                        state.panel.removal = Some(Removal {
                            tab,
                            owner: state.member_id.clone(),
                            id: member.id.clone(),
                            name: member.name.clone(),
                            role: member.role.clone(),
                            origin,
                            focus_cancel: true,
                        });
                    }
                    None => {}
                }
            }
        });
        if confirming {
            ui.push_id("confirm-removal", |ui| confirm_removal(ui, state, t));
            return false;
        }
        ui.label(tr("Changing a role expires old links for new joins. Existing members keep access."));
    } else if state.active() && !people.is_empty() {
        egui::ScrollArea::vertical().max_height(118.0).id_salt("team-people").show(ui, |ui| {
            for (name, online, role) in people {
                person(ui, &name, role_name(&role), Some(online), t);
            }
        });
    }
    if !state.active() || state.host && state.invite.is_some() {
        ui.separator();
        invite_controls(ui, state, t);
    }
    if !state.active() {
        ui.separator();
        join_row(ui, state, false);
        ui.separator();
        return crate::widgets::button(ui, tr("Sharing settings"), false, true).clicked();
    }
    if state.host || !state.role.is_empty() {
        if matches!(state.status.as_str(), "paused" | "error") {
            let label = if state.host { tr("Resume hosting") } else { tr("Resume sync") };
            if crate::widgets::button(ui, label, true, true).clicked() {
                state.actions.push_back(if state.host { Action::Resume } else { Action::Sync });
            }
        }
        ui.separator();
        ui.collapsing(tr("Sharing settings"), |ui| settings(ui, state));
    }
    false
}

fn settings(ui: &mut Ui, state: &mut State) {
    if state.host {
        let mut auto = state.auto_host;
        if ui.checkbox(&mut auto, tr("Host automatically when I reopen this project")).changed() {
            state.actions.push_back(Action::AutoHost(auto));
        }
        ui.label(tr("Choosing a different invite role leaves earlier links valid."));
    } else if matches!(state.status.as_str(), "offline" | "paused" | "error") {
        join_row(ui, state, true);
    }
    ui.horizontal_wrapped(|ui| {
        if !matches!(state.status.as_str(), "paused" | "error" | "conflict")
            && ui.add_enabled(state.status != "syncing", egui::Button::new(tr("Sync now"))).clicked()
        {
            state.actions.push_back(Action::Sync);
        }
        if ui.button(tr("Disconnect")).clicked() {
            state.actions.push_back(Action::Disconnect);
        }
    });
    history(ui, state);
}

fn preview_paint(value: &str) -> Option<figcraft_color::Paint> {
    use figcraft_color::{Color, Paint};
    if value.starts_with('#') {
        return Color::from_hex(value).map(Paint::solid);
    }
    if !value.starts_with(['{', '[']) {
        return None;
    }
    serde_json::from_str::<Paint>(value)
        .ok()
        .or_else(|| serde_json::from_str::<Vec<Paint>>(value).ok()?.into_iter().find(|p| p.visible))
        .or_else(|| serde_json::from_str::<Color>(value).ok().map(Paint::solid))
}

/// Underline the differing span without slicing through a Unicode scalar.
fn changed_text(ui: &mut Ui, label: &str, value: &str, other: &str) {
    let Some(offset) = label.rfind(value) else {
        ui.label(label);
        return;
    };
    let common_bytes = |a: char, b: char| (a == b).then(|| a.len_utf8());
    let start: usize = value.chars().zip(other.chars()).map_while(|(a, b)| common_bytes(a, b)).sum();
    let suffix: usize = value[start..].chars().rev().zip(other[start..].chars().rev()).map_while(|(a, b)| common_bytes(a, b)).sum();
    let (before, rest) = label.split_at(offset + start);
    let (changed, after) = rest.split_at(value.len() - suffix - start);
    let t = Tokens::get(ui.ctx());
    let mut job = egui::text::LayoutJob::default();
    let plain = egui::TextFormat::simple(crate::theme::regular(12.0), t.text);
    job.append(before, 0.0, plain.clone());
    job.append(
        changed,
        0.0,
        egui::TextFormat {
            background: t.selected_row,
            underline: egui::Stroke::new(1.0, t.text),
            color: crate::theme::text_ink(t.text, t.selected_row),
            ..plain.clone()
        },
    );
    job.append(after, 0.0, plain);
    ui.label(job);
}

fn compare(ui: &mut Ui, conflict: &Conflict) {
    let values = [&conflict.mine, &conflict.team];
    let numbers = values.map(|v| v.parse::<f64>().ok().filter(|n| n.is_finite()));
    let scale = numbers.iter().flatten().map(|n| n.abs()).fold(0.0, f64::max);
    ui.columns(2, |columns| {
        for (index, ui) in columns.iter_mut().enumerate() {
            let value = values[index];
            let label = if index == 0 { trf("My edit: {value}", &[("value", value)]) } else { trf("Team edit: {value}", &[("value", value)]) };
            egui::Frame::group(ui.style()).inner_margin(5).show(ui, |ui| {
                ui.set_min_width(ui.available_width().max(1.0));
                if let Some(paint) = preview_paint(value) {
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().max(1.0), 24.0), Sense::hover());
                    crate::widgets::paint_swatch(ui.painter(), rect, &paint);
                } else if let Some(number) = numbers[index]
                    && scale > 0.0
                {
                    ui.add(egui::ProgressBar::new((number.abs() / scale) as f32).desired_height(8.0));
                }
                changed_text(ui, &label, value, values[1 - index]);
            });
        }
    });
}

fn conflicts(ui: &mut Ui, state: &mut State) {
    ui.separator();
    ui.strong(tr("Compare edits"));
    ui.label(tr("Keep both applies the team edit and saves your pre-sync version for recovery."));
    for conflict in &state.conflicts {
        ui.push_id(&conflict.key, |ui| {
            ui.strong(&conflict.label);
            compare(ui, conflict);
            ui.horizontal_wrapped(|ui| {
                for (label, pick) in [(tr("Mine"), "mine"), (tr("Team"), "team"), (tr("Keep both"), "both")] {
                    if ui.button(label).clicked() {
                        state.actions.push_back(Action::Resolve(conflict.key.clone(), pick.into()));
                    }
                }
            });
        });
    }
}

fn history(ui: &mut Ui, state: &mut State) {
    if !state.history.is_empty() {
        ui.separator();
        ui.strong(tr("Recoverable versions"));
        for (id, label) in &state.history {
            ui.push_id(id, |ui| {
                ui.label(label);
                if ui.button(tr("Restore")).clicked() {
                    state.actions.push_back(Action::Restore(id.clone()));
                }
            });
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::live_tests::{Harness, has_text, text_center, texts};

    fn open(h: &mut Harness) -> Vec<egui::Shape> {
        let shapes = h.frames(3);
        let share = text_center(&shapes, "Share");
        h.click(share);
        h.frames(3)
    }

    #[test]
    fn share_defaults_to_view_and_completes_one_requested_copy() {
        let (mut h, _) = Harness::new();
        let shapes = open(&mut h);
        assert!(h.app.ui.offline.actions.is_empty());
        for label in ["Can view", "Can comment", "Can edit", "Join", "Sharing settings", "Export…"] {
            assert!(has_text(&shapes, label), "{label}");
        }
        for label in ["Start sharing", "Advanced", "Compare edits", "Host automatically when I reopen this project"] {
            assert!(!has_text(&shapes, label));
        }
        h.click(text_center(&shapes, "Copy link"));
        assert!(matches!(h.app.ui.offline.actions.pop_front(), Some(Action::Host)));
        h.app.ui.offline.status = "syncing".into();
        let shapes = h.frames(2);
        assert!(!has_text(&shapes, "Copy link"));
        let state = &mut h.app.ui.offline;
        state.host = true;
        state.status = "hosting".into();
        state.invite = Some("edit-test".into());
        state.viewer_invite = Some("view-test".into());
        let copied: Vec<_> = (0..4)
            .flat_map(|_| h.frame_output(vec![]).platform_output.commands)
            .filter_map(|c| match c {
                egui::OutputCommand::CopyText(text) => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(copied, ["view-test"]);
        assert!(has_text(&h.frames(2), "Link copied"));
    }

    #[test]
    fn closing_share_cancels_a_deferred_copy_and_guests_cannot_invite() {
        let (mut h, _) = Harness::new();
        let shapes = open(&mut h);
        h.click(text_center(&shapes, "Copy link"));
        assert!(matches!(h.app.ui.offline.actions.pop_front(), Some(Action::Host)));
        h.app.ui.offline.status = "syncing".into();
        h.frame(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        h.frames(3);
        assert!(h.app.ui.offline.panel.pending.is_none());
        let state = &mut h.app.ui.offline;
        state.status = "offline".into();
        state.role = "commenter".into();
        state.invite = Some("not-for-guests".into());
        let shapes = open(&mut h);
        assert!(has_text(&shapes, "Can comment") && has_text(&shapes, "Offline"));
        assert!(!has_text(&shapes, "Copy link") && !has_text(&shapes, "Invite people"));
    }

    fn member(id: &str, online: bool) -> Member {
        Member { id: id.into(), name: "Alex".into(), role: "editor".into(), online }
    }

    #[test]
    fn host_changes_only_the_selected_member_even_with_duplicate_names() {
        let (mut h, _) = Harness::new();
        let state = &mut h.app.ui.offline;
        state.host = true;
        state.status = "hosting".into();
        state.members = vec![member("12345678ab", true), member("87654321cd", false)];
        state.invite = Some("sample-edit".into());
        let shapes = open(&mut h);
        assert!(has_text(&shapes, "#12345678") && has_text(&shapes, "Offline"));
        let target = text_center(&shapes, "#87654321");
        let role = texts(&shapes)
            .into_iter()
            .filter(|(s, ..)| s == "Can edit")
            .map(|(_, p, size)| p + size / 2.0)
            .min_by(|a, b| (a.y - target.y).abs().total_cmp(&(b.y - target.y).abs()))
            .unwrap();
        h.click(role);
        let shapes = h.frames(3);
        let choices: Vec<_> = texts(&shapes).into_iter().filter(|(s, ..)| s == "Can comment").collect();
        assert_eq!(choices.len(), 2, "invite and member menus");
        let (_, p, size) = choices.last().unwrap();
        h.click(*p + *size / 2.0);
        let state = &mut h.app.ui.offline;
        assert!(matches!(state.actions.pop_front(), Some(Action::SetRole(id, role)) if id == "87654321cd" && role == "commenter"));
        assert!(state.actions.is_empty());
        state.access_notice = "Role updated".into();
        assert!(has_text(&h.frames(3), "Role updated"));
    }

    fn request_removal(h: &mut Harness) -> Vec<egui::Shape> {
        let state = &mut h.app.ui.offline;
        state.host = true;
        state.status = "hosting".into();
        state.members = vec![member("12345678ab", false)];
        let shapes = open(h);
        h.click(text_center(&shapes, "Can edit"));
        let shapes = h.frames(3);
        h.click(text_center(&shapes, "Remove access"));
        let shapes = h.frames(3);
        assert!(has_text(&shapes, "Remove access for Alex #12345678?"));
        assert!(h.app.ui.offline.actions.is_empty());
        shapes
    }

    #[test]
    fn removal_requires_confirmation_and_queues_the_full_id_once() {
        let (mut h, _) = Harness::new();
        let shapes = request_removal(&mut h);
        let confirm = text_center(&shapes, "Remove access");
        h.click(confirm);
        h.click(confirm);
        let actions = &mut h.app.ui.offline.actions;
        assert!(matches!(actions.pop_front(), Some(Action::Remove(id)) if id == "12345678ab"));
        assert!(actions.is_empty());
    }

    #[test]
    fn cancelling_removal_returns_to_sharing_without_an_action() {
        let (mut h, _) = Harness::new();
        let shapes = request_removal(&mut h);
        h.click(text_center(&shapes, "Cancel"));
        let shapes = h.frames(3);
        assert!(has_text(&shapes, "People with access") && !has_text(&shapes, "Cancel"));
        assert!(h.app.ui.offline.actions.is_empty());
    }

    #[test]
    fn escape_cancels_removal_without_sending_an_action() {
        let (mut h, _) = Harness::new();
        request_removal(&mut h);
        h.frame(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        h.frames(3);
        assert!(h.app.ui.offline.panel.removal.is_none());
        assert!(h.app.ui.offline.actions.is_empty());
    }

    #[test]
    fn removal_cannot_follow_a_replacement_member_or_another_tab() {
        let (mut h, _) = Harness::new();
        request_removal(&mut h);
        let state = &mut h.app.ui.offline;
        let pending = state.panel.removal.as_ref().unwrap();
        assert!(!pending.valid(state, pending.tab + 1));
        state.members[0].role = "host".into();
        assert!(!pending.valid(state, pending.tab));
        state.members[0] = member("12345678cd", false);
        assert!(!has_text(&h.frames(3), "Cancel"));
        assert!(h.app.ui.offline.panel.removal.is_none());
        assert!(h.app.ui.offline.actions.is_empty());
    }

    #[test]
    fn removed_guest_can_rejoin_or_recover_without_syncing() {
        let (mut h, _) = Harness::new();
        let state = &mut h.app.ui.offline;
        state.status = "removed".into();
        state.role = "editor".into();
        state.history.push(("version".into(), "Local copy".into()));
        state.draft = "replacement".into();
        let shapes = open(&mut h);
        for label in ["Access removed", "New team link", "Restore", "Reconnect"] {
            assert!(has_text(&shapes, label), "{label}");
        }
        for label in ["Can edit", "Sync now", "Resume sync", "Copy link"] {
            assert!(!has_text(&shapes, label), "{label}");
        }
        h.click(text_center(&shapes, "Reconnect"));
        assert!(matches!(h.app.ui.offline.actions.pop_front(), Some(Action::Join(link)) if link == "replacement"));
    }

    #[test]
    fn guest_sees_own_id_and_only_a_live_host_can_change_roles() {
        let (mut h, _) = Harness::new();
        let state = &mut h.app.ui.offline;
        state.status = "synced".into();
        state.role = "viewer".into();
        state.member_id = "0123456789".into();
        state.members = vec![member("12345678ab", true), member("0123456789", true)];
        let shapes = open(&mut h);
        assert!(has_text(&shapes, "#01234567"));
        assert!(!has_text(&shapes, "Can edit"));
        h.app.ui.offline.host = true;
        h.app.ui.offline.status = "paused".into();
        let shapes = h.frames(3);
        assert!(!has_text(&shapes, "#01234567"));
        h.click(text_center(&shapes, "Can edit"));
        assert!(!has_text(&h.frames(3), "Can comment"));
        assert!(h.app.ui.offline.actions.is_empty());
    }

    #[test]
    fn team_settings_pause_and_resume_without_granting_auto_host() {
        let (mut h, _) = Harness::new();
        h.app.ui.offline.host = true;
        h.app.ui.offline.status = "hosting".into();
        let shapes = open(&mut h);
        h.click(text_center(&shapes, "Sharing settings"));
        h.skip(0.5);
        let shapes = h.frames(3);
        h.click(text_center(&shapes, "Disconnect"));
        assert!(matches!(h.app.ui.offline.actions.pop_front(), Some(Action::Disconnect)));
        h.app.ui.offline.status = "paused".into();
        let shapes = h.frames(3);
        h.click(text_center(&shapes, "Resume hosting"));
        assert!(matches!(h.app.ui.offline.actions.pop_front(), Some(Action::Resume)));
        assert!(h.app.ui.offline.actions.is_empty());
    }

    #[test]
    fn keep_both_targets_the_compared_edit() {
        let (mut h, _) = Harness::new();
        let state = &mut h.app.ui.offline;
        state.status = "conflict".into();
        state.conflicts.push(Conflict { key: "node-1".into(), label: "Title".into(), mine: "Blue".into(), team: "Red".into() });
        let shapes = open(&mut h);
        assert!(has_text(&shapes, "My edit: Blue") && has_text(&shapes, "Team edit: Red"));
        h.click(text_center(&shapes, "Keep both"));
        assert!(matches!(h.app.ui.offline.actions.pop_front(), Some(Action::Resolve(key, pick)) if key == "node-1" && pick == "both"));
    }

    #[test]
    fn host_opts_in_and_copies_only_the_selected_invite() {
        let (mut h, _) = Harness::new();
        let state = &mut h.app.ui.offline;
        state.host = true;
        state.status = "hosting".into();
        state.invite = Some("sample-edit".into());
        state.commenter_invite = Some("sample-comment".into());
        state.viewer_invite = Some("sample-view".into());
        let shapes = open(&mut h);
        assert!(h.app.ui.offline.actions.is_empty());
        h.click(text_center(&shapes, "Sharing settings"));
        h.skip(0.5);
        let shapes = h.frames(3);
        h.click(text_center(&shapes, "Host automatically when I reopen this project"));
        assert!(matches!(h.app.ui.offline.actions.pop_front(), Some(Action::AutoHost(true))));
        for (name, expected) in [("Can comment", "sample-comment"), ("Can edit", "sample-edit"), ("Can view", "sample-view")] {
            let shapes = h.frames(2);
            h.click(text_center(&shapes, name));
            let shapes = h.frames(2);
            assert!(texts(&shapes).iter().all(|(label, ..)| !label.contains("sample-")));
            let pos = text_center(&shapes, "Copy link");
            let mut copied = Vec::new();
            for pressed in [true, false] {
                let out = h.frame_output(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() },
                ]);
                for command in out.platform_output.commands {
                    if let egui::OutputCommand::CopyText(text) = command {
                        copied.push(text);
                    }
                }
            }
            assert_eq!(copied, [expected]);
        }
    }

    #[test]
    fn native_and_hex_fills_are_compared_side_by_side() {
        let (mut h, _) = Harness::new();
        let state = &mut h.app.ui.offline;
        state.status = "conflict".into();
        state.conflicts.push(Conflict {
            key: "fill".into(),
            label: "Fill".into(),
            mine: "#ff0000".into(),
            team: r#"[{"type":"solid","color":{"r":0,"g":0,"b":1,"a":1}}]"#.into(),
        });
        assert!(preview_paint(&state.conflicts[0].mine).is_some());
        assert!(preview_paint(&state.conflicts[0].team).is_some());
        open(&mut h);
        // Compare opaque swatches once the popup has finished fading in.
        h.skip(0.5);
        let shapes = h.frames(3);
        let swatch = |color| {
            shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(r) if r.fill == color && r.rect.width() > 24.0 => Some(r.rect),
                    _ => None,
                })
                .unwrap_or_else(|| {
                    panic!(
                        "Missing {color:?} in {:?}",
                        shapes
                            .iter()
                            .filter_map(|shape| match shape {
                                egui::Shape::Rect(r) if (r.rect.height() - 24.0).abs() < 1.0 => Some((r.rect, r.fill)),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                    )
                })
        };
        let mine = swatch(egui::Color32::RED);
        let team = swatch(egui::Color32::BLUE);
        assert!(mine.right() <= team.left() && mine.y_range().contains(team.center().y));
    }

    #[test]
    fn invite_is_masked_and_synthetic_click_cannot_join() {
        let (mut h, _) = Harness::new();
        h.app.ui.offline.draft = "example draft".into();
        let shapes = open(&mut h);
        assert!(texts(&shapes).iter().all(|(s, ..)| !s.contains("example draft")));
        assert!(has_text(&shapes, "Join"));
        let join = text_center(&shapes, "Join");
        h.app.control_synthetic = true;
        h.click(join);
        assert!(h.app.ui.offline.actions.is_empty());
        // The blocked click can dismiss the popup. Start a separate real interaction.
        let (mut h, _) = Harness::new();
        h.app.ui.offline.draft = "example draft".into();
        let shapes = open(&mut h);
        h.click(text_center(&shapes, "Join"));
        assert!(matches!(h.app.ui.offline.actions.pop_front(), Some(Action::Join(value)) if value == "example draft"));
        assert!(h.app.ui.offline.draft.is_empty());
    }
}

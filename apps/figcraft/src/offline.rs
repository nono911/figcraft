//! A local team is explicitly started from a design, never from a document
//! command. Host state and the last shared revision survive the app closing.
//! Network and source scans run away from the UI thread.
mod access;
mod network;
mod project;
#[cfg(test)]
mod removal_tests;
mod store;
#[cfg(test)]
mod tests;
mod text;
mod wire;

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use figcraft_collab_net::offline as net;
use figcraft_doc::Document;
use figcraft_engine::cmd::file::{CompletedNativeSave, PreparedNativeSave};
use figcraft_format::image_hash;
use figcraft_ui_egui::{
    FigApp,
    offline_ui::{Action, Conflict, State as Panel},
};
use project::{Project, Review, Round, State};
use serde_json::json;
use store::{ENTRY, Scan, Store, directory, read, safe, write};
use wire::{Head, Host, Remote};

const REINVITE: &str = "Ask the host for a new invitation.";
const REMOVED_MESSAGE: &str = "Your local copy is safe. Ask the owner for a new link to rejoin.";

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// Each guest profile keeps one private credential per pinned team, across
// invitations, permissions, and endpoint changes. Never put it in a design.
fn random_key() -> Result<String> {
    use figcraft_collab_net::token::secret;
    Ok(image_hash(format!("{}{}", secret()?, secret()?).as_bytes()))
}

fn credential(store: &Store) -> Result<String> {
    let key = String::from_utf8(read(&safe(&store.0, "member.key")?, 64)?).map_err(|_| "Invalid membership file.")?;
    if !store::digest(&key) {
        return Err("Invalid membership file.".into());
    }
    Ok(key)
}

fn prepare_member(store: &Store, guest_invite: Option<&str>) -> Result<String> {
    let path = safe(&store.0, "member.key")?;
    if !path.try_exists().map_err(err)? {
        // Serialize first use across windows. A guest can have several working
        // copies, but changing the invitation role must not create a new identity.
        let parent = store.0.parent().ok_or("Missing private team folder.")?;
        let lock =
            std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(safe(parent, "membership.lock")?).map_err(err)?;
        lock.lock().map_err(err)?;
        if !path.try_exists().map_err(err)? {
            let secret = if let Some(invite) = guest_invite {
                let key = net::team_key(invite)?;
                let (pin, _) = key.split_once('#').ok_or("Invalid team.")?;
                let shared = safe(parent, &format!("guest-{}.key", image_hash(pin.as_bytes())))?;
                if !shared.try_exists().map_err(err)? {
                    write(&shared, random_key()?.as_bytes())?;
                }
                let key = String::from_utf8(read(&shared, 64)?).map_err(|_| "Invalid membership file.")?;
                if !store::digest(&key) {
                    return Err("Invalid membership file.".into());
                }
                key
            } else {
                random_key()?
            };
            write(&path, secret.as_bytes())?;
        }
    }
    Ok(image_hash(credential(store)?.as_bytes()))
}

// Enrollment codes are needed only for a new member. The transport's pinned
// invitation continues to identify saved working copies and Bonjour moves.
fn split_link(link: &str) -> Result<(&str, &str)> {
    match link.split_once('~') {
        Some((base, ticket)) if store::digest(ticket) && link.len() <= 256 => Ok((base, ticket)),
        Some(_) => Err("Invalid team link.".into()),
        None => Ok((link, "")),
    }
}

fn profile(config: &Path, name: &str) -> Result<PathBuf> {
    let dir = safe(config, name)?;
    directory(&dir)?;
    Ok(dir)
}
fn private(config: &Path, root: &Path) -> Result<PathBuf> {
    let id = image_hash(root.as_os_str().as_encoded_bytes());
    safe(&profile(config, "OfflineTeams")?, &id)
}
fn managed(config: &Path, path: Option<&str>) -> Option<PathBuf> {
    let path = Path::new(path?);
    let root = path.parent()?;
    (path.file_name()? == ENTRY && root.parent()? == config.join("Designs") && !root.is_symlink() && !path.is_symlink()).then(|| root.to_owned())
}

struct Opening {
    project: Project,
    host: Option<Host>,
    open: bool,
}

fn new_team(config: &Path, existing: Option<PathBuf>, doc: &Document, bind: IpAddr) -> Result<Opening> {
    let open = existing.is_none();
    if open && doc.nodes().any(|n| n.plugin_data.contains_key("figcraft.codePreview")) {
        return Err("Open the linked design folder first so everyone gets the preview files.".into());
    }
    let root = existing.unwrap_or_else(|| config.join("Designs").join(format!("Team-{}", chrono::Utc::now().timestamp_micros())));
    let store = Store::open(private(config, &root)?)?;
    if store.0.join("state.json").exists() {
        return Err("This design already has a team. Resume it instead.".into());
    }
    let files = Scan::capture(&store, &root, doc, None, true)?.files;
    store.check(&files)?;
    let base = Head { revision: 1, files };
    store.save("head.json", &base)?;
    let host = wire::start(store.clone(), bind, None)?;
    write(&safe(&store.0, "identity")?, &host.secret())?;
    let state = State {
        title: doc.name.clone(),
        auto_host: false,
        role: "editor".into(),
        base,
        host: true,
        paused: false,
        rejoining: false,
        invite: host.invite(),
        history: vec![],
    };
    let project = Project { root, store, state };
    if open {
        project.materialize()?;
    } else {
        project.remember()?;
    }
    Ok(Opening { project, host: Some(host), open })
}

fn same_team(a: &str, b: &str) -> Result<bool> {
    let first = net::team_key(a)?;
    let second = net::team_key(b)?;
    Ok(first.split_once('#').ok_or("Invalid team.")?.0 == second.split_once('#').ok_or("Invalid team.")?.0)
}

// Legacy guest folders were keyed by the initial link's permission.
// Reuse an existing copy on this profile even if the new link changes it.
fn guest_root(config: &Path, transport: &str) -> Result<PathBuf> {
    let id = image_hash(net::team_key(transport)?.as_bytes());
    let designs = profile(config, "Designs")?;
    let default = designs.join(format!("Team-{}", &id[..20]));
    if private(config, &default)?.join("state.json").is_file() {
        return Ok(default);
    }
    for entry in std::fs::read_dir(&designs).map_err(err)? {
        let entry = entry.map_err(err)?;
        if !entry.file_name().to_string_lossy().starts_with("Team-") || !entry.file_type().map_err(err)?.is_dir() {
            continue;
        }
        let root = entry.path();
        let folder = private(config, &root)?;
        if folder.join("state.json").is_file()
            && let Ok(state) = Store::open(folder)?.load::<State>("state.json")
            && !state.host
            && same_team(&state.invite, transport).unwrap_or(false)
        {
            return Ok(root);
        }
    }
    Ok(default)
}

fn join(config: &Path, mut invite: String) -> Result<Opening> {
    let (transport, _) = split_link(&invite)?;
    let root = guest_root(config, transport)?;
    let store = Store::open(private(config, &root)?)?;
    prepare_member(&store, Some(transport))?;
    if store.0.join("state.json").exists() {
        let mut state: State = store.load("state.json")?;
        if state.host || !same_team(&state.invite, transport)? {
            return Err("Choose the original team file.".into());
        }
        // Validate even a pre-ticket link before opening a saved team as a member.
        let (role, admitted) = Remote { cancel: Default::default(), store: &store, invite: &invite, transferred: 0 }.register(&state.base)?;
        state.role = role;
        state.rejoining |= admitted;
        state.invite = net::relocate(&state.invite, net::address(transport)?)?;
        state.paused = false;
        let project = Project { root, store, state };
        project.remember()?;
        return Ok(Opening { project, host: None, open: true });
    }
    let (base, role) = network::initial(&store, &mut invite)?;
    let invite = split_link(&invite)?.0.to_owned();
    let state = State { title: String::new(), auto_host: false, role, base, host: false, paused: false, rejoining: false, invite, history: vec![] };
    let project = Project { root, store, state };
    project.materialize()?;
    Ok(Opening { project, host: None, open: true })
}

fn resume(project: &Project, bind: IpAddr) -> Result<Host> {
    let secret = read(&safe(&project.store.0, "identity")?, 8192)?;
    let host = wire::start(project.store.clone(), bind, Some(&secret))?;
    if net::team_key(&host.invite())? != net::team_key(&project.state.invite)? {
        return Err("The team's invitation changed.".into());
    }
    Ok(host)
}

struct Work {
    cancel: net::Cancellation,
    snapshot: Arc<Document>,
    result: JoinHandle<Result<(Round, Option<String>)>>,
}
struct Incoming {
    head: Head,
    restoring: bool,
    publish: bool,
}
struct Saving {
    result: JoinHandle<Result<CompletedNativeSave>>,
    // Advance the base only after the native version is durable.
    incoming: Option<Incoming>,
}

struct Team {
    member_id: String,
    enrollment: Option<String>,
    access_notice: String,
    removed_member: Option<String>,
    saving: Option<Saving>,
    net: network::Network,
    project: Project,
    host: Option<Host>,
    work: Option<Work>,
    cached: Option<(Arc<Document>, Scan)>,
    review: Review,
    next: Instant,
    next_save: Instant,
    status: &'static str,
    message: String,
    restore: Option<String>,
    failures: u32,
    transferred: usize,
}
impl Drop for Team {
    fn drop(&mut self) {
        if let Some(job) = &self.work {
            job.cancel.cancel();
        }
        self.net.stop();
    }
}
impl Team {
    fn new(project: Project, host: Option<Host>) -> Self {
        let status = if !project.state.host && project.state.role == "removed" {
            "removed"
        } else if project.state.paused || (project.state.host && host.is_none() && !project.state.auto_host) {
            "paused"
        } else if project.state.host {
            "hosting"
        } else {
            "syncing"
        };
        Self {
            member_id: String::new(),
            enrollment: None,
            access_notice: String::new(),
            removed_member: None,
            net: network::Network::new(),
            saving: None,
            project,
            host,
            work: None,
            cached: None,
            review: Review::default(),
            next: Instant::now(),
            next_save: Instant::now(),
            status,
            message: if status == "removed" { REMOVED_MESSAGE.into() } else { String::new() },
            restore: None,
            failures: 0,
            transferred: 0,
        }
    }
    fn bind(&mut self, app: &mut FigApp) -> Result<()> {
        self.member_id = prepare_member(&self.project.store, (!self.project.state.host).then_some(self.project.state.invite.as_str()))?;
        use figcraft_engine::live::Access;
        let ds = app.session.ds_mut().map_err(err)?;
        ds.team_access = Some(match self.project.state.role.as_str() {
            "editor" => Access::Edit,
            "commenter" => Access::Comment,
            _ => Access::View,
        });
        if self.project.state.title.is_empty() {
            self.project.state.title = ds.doc.name.clone();
            self.project.remember()?;
        }
        let path = self.project.root.join(ENTRY).to_string_lossy().to_string();
        let shared = &mut app.ui.offline.shared;
        shared.retain(|(_, p)| p != &path);
        shared.insert(0, (self.project.state.title.clone(), path));
        app.set_team_peers(vec![]);
        self.net.known = self
            .project
            .store
            .load::<Vec<String>>("names.json")
            .unwrap_or_default()
            .into_iter()
            .take(64)
            .filter(|n| n.len() <= 256 && !n.chars().any(char::is_control))
            .collect();
        app.set_team_names(self.net.known.clone());
        self.show(&mut app.ui.offline);
        Ok(())
    }
    fn removed(&mut self, app: &mut FigApp) -> Result<()> {
        if let Some(work) = &self.work {
            work.cancel.cancel();
        }
        self.net.stop();
        self.enrollment = None;
        self.review = Review::default();
        self.restore = None;
        self.status = "removed";
        self.project.state.role = "removed".into();
        self.project.state.paused = true;
        self.project.state.rejoining = true;
        self.access_notice.clear();
        self.message = REMOVED_MESSAGE.into();
        app.set_team_peers(vec![]);
        self.net.known.clear();
        let _ = self.project.store.save("names.json", &self.net.known);
        app.set_team_names(Vec::new());
        app.session.ds_mut().map_err(err)?.team_access = Some(figcraft_engine::live::Access::View);
        self.project.remember()
    }

    fn apply_role(&mut self, app: &mut FigApp, role: &str) -> Result<()> {
        use figcraft_engine::live::Access;
        if self.project.state.host || role.is_empty() || self.project.state.role == role {
            return Ok(());
        }
        let access = match role {
            "editor" => Access::Edit,
            "commenter" => Access::Comment,
            "viewer" => Access::View,
            _ => return Err("Unknown access level.".into()),
        };
        app.session.ds_mut().map_err(err)?.team_access = Some(access);
        self.project.state.role = role.into();
        self.access_notice = "Your access changed. See your permission next to your name.".into();
        self.project.remember()?;
        self.net.reset();
        if self.status == "conflict" {
            self.review = Review::default();
            self.status = "syncing";
            self.next = Instant::now();
        }
        Ok(())
    }
    fn show(&mut self, p: &mut Panel) {
        if self.project.state.role == "removed" {
            p.role.clear();
        } else {
            p.role.clone_from(&self.project.state.role);
        }
        p.member_id.clone_from(&self.member_id);
        p.auto_host = self.project.state.auto_host;
        if let Some(host) = &self.host {
            // Only a fresh roster can confirm that this particular member returned.
            if host.refresh_panel(p) && self.removed_member.as_ref().is_some_and(|id| p.members.iter().any(|m| &m.id == id)) {
                self.removed_member = None;
                self.access_notice.clear();
            }
        } else {
            for member in &mut p.members {
                member.online = false;
            }
            p.viewer_invite = None;
            p.commenter_invite = None;
            p.invite = None;
        }
        p.access_notice.clone_from(&self.access_notice);
        p.host = self.project.state.host;

        p.status = self.status.into();
        p.message = self.message.clone();
        p.history = self.project.state.history.iter().rev().cloned().collect();
        p.conflicts = self
            .review
            .conflicts
            .iter()
            .map(|c| Conflict { key: c.key.clone(), label: c.label.clone(), mine: c.mine.clone(), team: c.team.clone() })
            .collect();
    }
    fn action(&mut self, action: Action) -> Result<()> {
        if let Action::Remove(id) = action {
            if !self.project.state.host || self.member_id == id {
                return Err("Only the owner can remove a teammate.".into());
            }
            let host = self.host.as_ref().ok_or("Resume sharing to manage access.")?;
            self.removed_member = None;
            self.access_notice = match host.remove(&id) {
                Ok(()) => {
                    self.net.reset();
                    self.removed_member = Some(id);
                    "Access removed. Copy a new link to invite someone again.".into()
                }
                Err(e) => format!("Access was not removed. {e}"),
            };
            return Ok(());
        }
        if self.status == "removed" && !matches!(action, Action::Join(_) | Action::Restore(_)) {
            return Err(REINVITE.into());
        }
        if let Action::SetRole(id, role) = action {
            if !self.project.state.host || self.member_id == id {
                return Err("Only the owner can change a teammate’s access.".into());
            }
            let host = self.host.as_ref().ok_or("Resume sharing to manage access.")?;
            self.removed_member = None;
            self.access_notice = match host.change(&id, &role) {
                Ok(()) => "Access updated. Offline members will see it when they reconnect.".into(),
                Err(e) => format!("Access was not changed. {e}"),
            };
            return Ok(());
        }
        if self.saving.is_some() && !matches!(action, Action::Disconnect | Action::AutoHost(_)) {
            self.message = "Saving your team copy. Try again in a moment.".into();
            return Ok(());
        }
        if let Action::AutoHost(enabled) = action {
            if !self.project.state.host {
                return Err("Only the host can change this setting.".into());
            }
            self.project.state.auto_host = enabled;
            self.project.remember()?;
            return Ok(());
        }
        if matches!(action, Action::Disconnect) {
            if let Some(work) = &self.work {
                work.cancel.cancel();
            }
            self.net.stop();
            self.host = None;
            self.enrollment = None;
            self.restore = None;
            self.project.state.paused = true;
            self.status = "paused";
            self.next_save = Instant::now();
            self.message = "Sync is paused.".into();
            self.project.remember()?;
            self.review = Review::default();
            return Ok(());
        }
        if self.work.is_some() {
            self.message = "Wait for this sync to finish.".into();
            return Ok(());
        }
        match action {
            Action::Resume | Action::Sync => {
                self.net.reset();
                self.project.state.paused = false;
                self.project.remember()?;
            }
            Action::Join(invite) if !self.project.state.host => {
                let (transport, ticket) = split_link(&invite)?;
                // Only adopt the endpoint. A new link may carry a different
                // initial role, but the client keeps its saved credentials.
                let saved = &self.project.state.invite;
                if !same_team(saved, transport)? {
                    return Err("That invite belongs to a different team.".into());
                }
                if self.status == "removed" && ticket.is_empty() {
                    return Err(REINVITE.into());
                }
                self.project.state.invite = net::relocate(saved, net::address(transport)?)?;
                self.enrollment = (!ticket.is_empty()).then_some(invite);
                self.net.reset();
                self.project.state.paused = false;
                self.project.remember()?;
            }
            Action::Resolve(key, pick) => {
                if !self.review.conflicts.iter().any(|c| c.key == key) || !matches!(pick.as_str(), "mine" | "team" | "both") {
                    return Err("Review the latest changes.".into());
                }
                self.review.choices.insert(key.clone(), pick);
                self.review.conflicts.retain(|c| c.key != key);
                if !self.review.conflicts.is_empty() {
                    return Ok(());
                }
            }
            Action::Restore(key) => {
                if !self.project.state.history.iter().any(|(id, _)| id == &key) {
                    return Err("Unknown saved version.".into());
                }
                // Persist the pause before touching any files, even on an auto-host.
                self.net.stop();
                self.host = None;
                self.project.state.paused = true;
                self.project.remember()?;
                self.restore = Some(key);
                self.review = Review::default();
            }
            _ => return Err("Open a different design to start another team.".into()),
        }
        if !self.project.state.paused {
            self.restore = None;
        }
        self.message.clear();
        self.status = "syncing";
        self.next = Instant::now();
        Ok(())
    }
    fn launch(&mut self, doc: Arc<Document>, ctx: &egui::Context) {
        let mut project = self.project.clone();
        let review = self.review.clone();
        let restore = self.restore.clone();
        let enrollment = self.enrollment.take();
        let snapshot = doc.clone();
        let cache = self.cached.clone();
        let wake = ctx.clone();
        let cancel = net::Cancellation::default();
        self.work = Some(Work {
            cancel: cancel.clone(),
            snapshot,
            result: std::thread::spawn(move || {
                if restore.is_none()
                    && let Some(link) = enrollment
                {
                    // A fresh link can arrive before an offline guest has
                    // received the removal notice. Protect that draft too.
                    let (_, admitted) =
                        Remote { cancel: cancel.clone(), store: &project.store, invite: &link, transferred: 0 }.register(&project.state.base)?;
                    project.state.rejoining |= admitted;
                }
                let changed = cache.as_ref().is_none_or(|(saved, _)| !Arc::ptr_eq(saved, &doc));
                let outcome = Scan::capture(&project.store, &project.root, &doc, cache.as_ref().map(|(_, scan)| scan), changed)
                    .and_then(|scan| network::synchronize(project, &doc, scan, review, restore, &cancel));
                wake.request_repaint();
                outcome
            }),
        });
    }
    fn save(&mut self, app: &mut FigApp, ctx: &egui::Context, incoming: Option<Incoming>) -> Result<()> {
        let save = PreparedNativeSave::prepare(&mut app.session, &json!({})).map_err(err)?.ok_or("Reopen the local team copy before syncing.")?;
        let wake = ctx.clone();
        let result = std::thread::spawn(move || {
            let outcome = save.write().map_err(err);
            wake.request_repaint();
            outcome
        });
        self.message = "Saving local copy…".into();
        self.saving = Some(Saving { result, incoming });
        ctx.request_repaint_after(Duration::from_millis(100));
        Ok(())
    }
    fn finish(&mut self, app: &mut FigApp, ctx: &egui::Context, uid: u64, round: Round, snapshot: Arc<Document>) -> Result<()> {
        self.transferred = self.transferred.saturating_add(round.transferred);
        self.apply_role(app, &round.role)?;
        let current = app.session.ds().map_err(err)?;
        if current.uid != uid || !Arc::ptr_eq(&snapshot, &current.doc) {
            return Err("Retry: local edits arrived while syncing.".into());
        }
        if !round.review.conflicts.is_empty() {
            self.review = round.review;
            self.status = "conflict";
            self.message = "Choose how to combine the edits. Your local version is safe.".into();
            self.cached = Some((snapshot, round.before));
            return Ok(());
        }
        let changed = round.before.files != round.head.files;

        if changed {
            let reason = if round.restricted {
                self.access_notice = "Your offline edits were kept in Recoverable versions. They were not shared.".into();
                "Offline edits before access changed"
            } else if round.restoring {
                "Before restore"
            } else if self.review.choices.values().any(|p| p == "both") {
                "Kept local copy"
            } else {
                "Before sync"
            };
            self.project.checkpoint(&round.before.files, reason)?;
            safe(&self.project.root, ENTRY)?;
            self.project.install(&round.before.files, &round.head.files)?;
        } else {
            self.cached = Some((snapshot, round.before));
        }
        let incoming = Incoming { publish: round.publish_from.is_some(), head: round.publish_from.unwrap_or(round.head), restoring: round.restoring };
        if changed && let Some(doc) = round.doc {
            app.session.apply_remote(uid, doc);
            return self.save(app, ctx, Some(incoming));
        }
        // An unchanged, pre-cover guest copy needs a normal guarded
        // local save too. Never add device-specific previews to the ledger.
        if self.project.state.rejoining && !incoming.restoring && self.project.missing_cover()? {
            return self.save(app, ctx, Some(incoming));
        }
        self.acknowledge(incoming)
    }
    fn acknowledge(&mut self, Incoming { head, restoring, publish }: Incoming) -> Result<()> {
        if restoring {
            self.restore = None;
            self.project.state.paused = true;
            self.host = None;
            if self.project.state.role == "removed" {
                self.status = "removed";
                self.message = REMOVED_MESSAGE.into();
            } else {
                self.status = "paused";
                self.message = "Restored locally. Resume sync when ready to share.".into();
            }
        } else {
            if self.project.state.base.revision != head.revision || self.project.state.rejoining {
                self.project.state.rejoining = false;
                self.project.state.base = head;
                self.project.remember()?;
            }
            if self.project.state.paused {
                self.status = "paused";
                self.message = "Saved locally. Sync is paused.".into();
            } else if publish {
                self.status = "syncing";
                self.message = "Saved locally. Sharing merged changes…".into();
            } else {
                self.status = if self.project.state.host { "hosting" } else { "synced" };
                self.message = "Saved locally and synced.".into();
            }
        }
        self.review = Review::default();
        self.failures = 0;
        self.next = Instant::now() + if publish { Duration::ZERO } else { Duration::from_secs(4) };
        if restoring {
            self.project.remember()?;
        }
        Ok(())
    }

    fn tick(&mut self, app: &mut FigApp, ctx: &egui::Context, uid: u64) -> Result<()> {
        let ds = app.session.ds().map_err(err)?;
        if self.project.root.join(ENTRY) != Path::new(ds.path.as_deref().unwrap_or_default()) {
            return Err("The team copy moved. Reopen the original design.".into());
        }
        if let Some(save) = &self.saving {
            if !save.result.is_finished() {
                ctx.request_repaint_after(Duration::from_millis(100));
                return Ok(());
            }
            let save = self.saving.take().ok_or("Missing local save.")?;
            let saved = save.result.join().map_err(|_| "The team file could not be saved.")??;
            saved.commit(&mut app.session);
            self.next_save = Instant::now() + Duration::from_secs(4);
            if let Some(incoming) = save.incoming {
                self.acknowledge(incoming)?;
            } else {
                self.message = if app.session.ds().is_ok_and(|d| d.is_dirty()) {
                    "New local changes pending."
                } else if self.status == "paused" {
                    "Saved locally. Sync is paused."
                } else {
                    "Saved locally."
                }
                .into();
            }
        }
        // Drain a cancelled worker before another can write the same journal.
        if self.work.as_ref().is_some_and(|w| w.cancel.cancelled()) {
            if self.work.as_ref().is_some_and(|w| w.result.is_finished()) {
                self.work = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let ds = app.session.ds().map_err(err)?;
        let busy =
            ds.interaction.is_some() || ds.text_edit.is_some() || ds.preview.is_some() || ds.text_preview.is_some() || app.offline_editor_busy();
        // Local durability is independent of route probing and retry backoff.
        if !busy && ds.is_dirty() && self.status != "error" {
            let now = Instant::now();
            if now >= self.next_save || (now >= self.next && self.work.is_none() && !matches!(self.status, "paused" | "conflict")) {
                return self.save(app, ctx, None);
            }
            ctx.request_repaint_after(self.next_save.saturating_duration_since(now));
        }
        if self.restore.is_some() || self.project.state.paused || self.project.state.rejoining || self.enrollment.is_some() {
            app.set_team_peers(vec![]);
        } else if !self.connectivity(app, ctx)? {
            return Ok(());
        }
        if busy {
            ctx.request_repaint_after(Duration::from_millis(500));
            return Ok(());
        }
        if let Some(work) = self.work.as_ref() {
            if work.cancel.cancelled() || !work.result.is_finished() {
                ctx.request_repaint_after(Duration::from_millis(250));
                return Ok(());
            }
            let work = self.work.take().ok_or("Missing sync result.")?;
            let (round, moved) = work.result.join().map_err(|_| "Sync stopped. Local changes were kept.")??;
            if let Some(invite) = moved {
                self.project.state.invite = invite;
                self.project.remember()?;
                self.net.reset();
            }
            self.finish(app, ctx, uid, round, work.snapshot)?;
            if self.saving.is_some() {
                return Ok(());
            }
        }
        if matches!(self.status, "paused" | "conflict" | "error" | "removed") {
            return Ok(());
        }
        if self.next <= Instant::now() {
            safe(&self.project.root, ENTRY)?;
            directory(&self.project.root)?;
            if app.session.ds().is_ok_and(|d| d.is_dirty()) {
                return self.save(app, ctx, None);
            }
            let doc = app.session.ds().map_err(err)?.doc.clone();
            if self.cached.as_ref().is_none_or(|(old, _)| !Arc::ptr_eq(old, &doc)) {
                self.status = "syncing";
            }
            self.launch(doc, ctx);
            ctx.request_repaint_after(Duration::from_millis(250));
        } else {
            ctx.request_repaint_after(self.next.saturating_duration_since(Instant::now()));
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Controller {
    config: Option<PathBuf>,
    home: bool,
    listing: Option<JoinHandle<Vec<(String, String)>>>,
    active: Option<u64>,
    teams: HashMap<u64, Team>,
    opening: Option<(u64, JoinHandle<Result<Opening>>)>,
}

impl Controller {
    fn attach(&mut self, app: &mut FigApp, opening: Opening) -> Result<()> {
        if opening.open {
            let path = safe(&opening.project.root, ENTRY)?;
            app.run_user("file.open", json!({"path":path})).ok_or("Could not open the local team copy.")?;
            app.ui.home = false;
        }
        let uid = app.session.ds().map_err(err)?.uid;
        let mut team = Team::new(opening.project, opening.host);
        team.bind(app)?;
        self.active = Some(uid);
        self.teams.insert(uid, team);
        Ok(())
    }
    fn switch(&mut self, app: &mut FigApp, config: &Path, uid: u64) -> Result<()> {
        self.active = Some(uid);
        app.set_team_peers(vec![]);
        app.ui.offline = Panel { shared: std::mem::take(&mut app.ui.offline.shared), ..Panel::default() };
        if let Some(team) = self.teams.get_mut(&uid) {
            team.net.reset();
            team.bind(app)?;
            return Ok(());
        }
        let Some(root) = managed(config, app.session.ds().map_err(err)?.path.as_deref()) else { return Ok(()) };
        let folder = private(config, &root)?;
        if !folder.join("state.json").is_file() {
            return Ok(());
        }
        let store = Store::open(folder)?;
        let state: State = store.load("state.json")?;
        store::validate(&state.base.files)?;
        // An existing host can explicitly opt in to auto-hosting for this file.
        // Previously authorized guests automatically retry while this file is open.
        let mut team = Team::new(Project { root, store, state }, None);
        if team.project.state.host && team.status == "paused" {
            team.message = "Resume hosting to let teammates reconnect.".into();
        }
        team.bind(app)?;
        self.teams.insert(uid, team);
        Ok(())
    }
    pub fn tick(&mut self, app: &mut FigApp, ctx: &egui::Context) {
        if self.config.is_none() {
            self.config = crate::services::config_dir();
        }
        let Some(config) = self.config.clone() else { return };
        self.drive(app, ctx, config);
    }
    fn drive(&mut self, app: &mut FigApp, ctx: &egui::Context, config: PathBuf) {
        self.teams.retain(|id, team| {
            app.session.docs.iter().any(|d| d.uid == *id && d.path.as_deref().map(Path::new) == Some(team.project.root.join(ENTRY).as_path()))
        });
        if app.offline_restricted() {
            return;
        }
        if app.ui.home && !self.home && self.listing.is_none() {
            let root = config.clone();
            let wake = ctx.clone();
            self.listing = Some(std::thread::spawn(move || {
                let items = shared_projects(&root);
                wake.request_repaint();
                items
            }));
            app.set_team_peers(vec![]);
        }
        self.home = app.ui.home;
        if self.listing.as_ref().is_some_and(|job| job.is_finished()) {
            if let Some(items) = self.listing.take().and_then(|job| job.join().ok())
                && self.home
            {
                app.ui.offline.shared = items;
            }
        } else if self.listing.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if app.ui.home {
            return;
        }
        let Ok(ds) = app.session.ds() else { return };
        if ds.branch_of.is_some() || ds.preview.is_some() || app.session.live_shared() || app.ui.view_only.is_some() {
            app.ui.offline.actions.clear();
            app.ui.offline.message = "Open a local, editable main design to use an offline team.".into();
            return;
        }
        let uid = ds.uid;
        if self.active != Some(uid)
            && let Err(e) = self.switch(app, &config, uid)
        {
            app.ui.offline.message = e;
            return;
        }
        if let Some((owner, worker)) = &self.opening {
            if !worker.is_finished() {
                ctx.request_repaint_after(Duration::from_millis(250));
                return;
            }
            let same = *owner == uid;
            if let Some((_, job)) = self.opening.take() {
                let result = job.join().map_err(|_| "Could not open the offline team.".to_string()).and_then(|v| v).and_then(|opened| {
                    if !same {
                        return Err("The original file is no longer active. Reopen the saved team copy.".into());
                    }
                    self.attach(app, opened)
                });
                if let Err(e) = result {
                    app.ui.offline.status = "off".into();
                    app.ui.offline.message = e;
                }
            }
            ctx.request_repaint();
            return;
        }
        // A heartbeat can revoke access before the cancelled scan has
        // drained. Keep the user's one-shot invitation queued for this tab
        // until tick has finished draining the scan or local save.
        let waiting = matches!(app.ui.offline.actions.front(), Some(Action::Join(_)))
            && self.teams.get(&uid).is_some_and(|t| t.status == "removed" && (t.work.is_some() || t.saving.is_some()));
        let action = if waiting {
            ctx.request_repaint_after(Duration::from_millis(100));
            None
        } else {
            app.ui.offline.actions.pop_front()
        };
        if let Some(team) = self.teams.get_mut(&uid) {
            let result = action.map_or(Ok(()), |a| team.action(a)).and_then(|()| team.tick(app, ctx, uid));
            if let Err(e) = result {
                if !team.project.state.host && (e == REINVITE || team.project.state.role == "removed") {
                    if let Err(reason) = team.removed(app) {
                        team.message = format!("Access removed. Could not save this status. {reason}");
                    } else if e != REINVITE {
                        team.message = e;
                    }
                    team.show(&mut app.ui.offline);
                    return;
                }
                let network = e.starts_with("Connection:");
                if network {
                    app.set_team_peers(vec![]);
                    team.net.reset();
                }
                // A grant may change between poll and push. Re-read the host’s
                // decision before attempting to publish the local copy again.
                let retry = e.starts_with("Retry:") || (!team.project.state.host && e == "Access denied");
                team.status = if network {
                    "offline"
                } else if retry {
                    "syncing"
                } else {
                    "error"
                };
                team.message = if network { "Offline. Reconnecting automatically…".into() } else { e };
                team.failures = team.failures.saturating_add(1);
                let wait = if network { Duration::from_secs(1 << team.failures.min(3)) } else { Duration::from_millis(750) };
                team.next = Instant::now() + wait;
                if network || retry {
                    ctx.request_repaint_after(wait);
                }
            }
            team.show(&mut app.ui.offline);
        } else if let Some(action) = action {
            let Ok(ds) = app.session.ds() else { return };
            let root = managed(&config, ds.path.as_deref());
            let doc = ds.doc.clone();
            if app.offline_editor_busy() {
                app.ui.offline.message = "Finish editing this layer first.".into();
                return;
            }
            if matches!(action, Action::Host) && root.is_some() && ds.is_dirty() && app.run("file.save", json!({})).is_none() {
                app.ui.offline.message = "Save the local design before sharing.".into();
                return;
            }
            let wake = ctx.clone();
            app.ui.offline.status = "syncing".into();
            app.ui.offline.message = "Preparing a local team copy…".into();
            self.opening = Some((
                uid,
                std::thread::spawn(move || {
                    let result = match action {
                        Action::Join(invite) => join(&config, invite),
                        Action::Host => net::local_ip().and_then(|addr| new_team(&config, root, &doc, addr)),
                        _ => Err("Open a local design first.".into()),
                    };
                    wake.request_repaint();
                    result
                }),
            ));
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

// Index only managed project copies. Never follow a path stored in a document
// or show a team's invitation in Recents.
fn shared_projects(config: &Path) -> Vec<(String, String)> {
    let Ok(folder) = safe(config, "Designs") else { return vec![] };
    let Ok(entries) = std::fs::read_dir(folder) else { return vec![] };
    let mut items: Vec<_> = entries
        .flatten()
        .filter_map(|item| {
            if !item.file_type().ok()?.is_dir() {
                return None;
            }
            let root = item.path();
            let entry = safe(&root, ENTRY).ok()?;
            if !entry.is_file() {
                return None;
            }
            let folder = private(config, &root).ok()?;
            let state: State = Store(folder).load("state.json").ok()?;
            let title = if state.title.trim().is_empty() { item.file_name().to_string_lossy().to_string() } else { state.title };
            Some((title, entry.to_string_lossy().into_owned()))
        })
        .collect();
    items.sort();
    items
}

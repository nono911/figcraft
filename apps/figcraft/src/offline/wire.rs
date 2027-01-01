//! The host orders complete revisions. A stale writer must fetch and merge
//! against the new head. Only content missing at the other end travels.
use super::store::{DOCUMENT, Index, MAX, Store, validate};
use super::{Result, access::Grants, err};
use figcraft_collab_net::offline::{self, Role};
use figcraft_format::image_hash;
use figcraft_ui_egui::offline_ui::Member;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};
type Roster = BTreeMap<String, (Instant, Value)>;
fn label(role: Role) -> &'static str {
    match role {
        Role::Editor => "editor",
        Role::Viewer => "viewer",
        Role::Commenter => "commenter",
    }
}

use std::net::IpAddr;
use std::sync::{Arc, Mutex};

#[derive(Clone, Serialize, Deserialize, Default)]
pub(super) struct Head {
    pub revision: u64,
    pub files: Index,
}
// Persist the accepted index digest with the head in one atomic write. This
// lets a reconnecting writer distinguish its own lost reply from a competing
// writer winning the same revision, even if the team has since moved on.
#[derive(Serialize, Deserialize)]
struct Ledger {
    #[serde(flatten)]
    head: Head,
    #[serde(default)]
    receipts: BTreeMap<u64, String>,
}

fn fingerprint(files: &Index) -> Result<String> {
    Ok(image_hash(&serde_json::to_vec(files).map_err(err)?))
}

#[derive(Serialize, Deserialize, Default)]
struct Packet {
    // Only in requests inside the pinned TLS channel. Never echo or persist these.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    credential: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    ticket: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    receipt: String,
    op: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    person: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    peers: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retained: Option<BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    admitted: bool,
    revision: u64,
    #[serde(default, skip_serializing_if = "Index::is_empty")]
    files: Index,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    blocks: Vec<(String, usize)>,
}
impl Packet {
    fn new(op: &str, revision: u64) -> Self {
        Self { op: op.into(), revision, ..Self::default() }
    }
    fn encode(&self, store: &Store) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self).map_err(err)?;
        if bytes.len() > 12 << 20 {
            return Err("Team file list too long.".into());
        }
        let mut out = (bytes.len() as u32).to_be_bytes().to_vec();
        out.extend(bytes);
        if self.op == "data" || self.op == "push" {
            for (key, len) in &self.blocks {
                let content = store.get(key)?;
                if content.len() != *len || out.len() + len > MAX + (12 << 20) {
                    return Err("Team data exceeds the transfer limit.".into());
                }
                out.extend(content);
            }
        }
        Ok(out)
    }
    fn decode(bytes: &[u8]) -> Result<(Self, &[u8])> {
        let len = u32::from_be_bytes(bytes.get(..4).and_then(|s| s.try_into().ok()).ok_or("Invalid team message.")?) as usize;
        if len > 12 << 20 || len + 4 > bytes.len() {
            return Err("Invalid team file list.".into());
        }
        let packet: Self = serde_json::from_slice(&bytes[4..4 + len]).map_err(err)?;
        if packet.blocks.len() > 16384 {
            return Err("Too many team files.".into());
        }
        Ok((packet, &bytes[4 + len..]))
    }
    fn include(&mut self, store: &Store, keys: BTreeSet<String>) -> Result<()> {
        for key in keys {
            let size = store.get(&key)?.len();
            self.blocks.push((key, size));
        }
        Ok(())
    }
    fn import(&self, store: &Store, mut bytes: &[u8], expected: &BTreeSet<String>) -> Result<()> {
        let mut remaining = expected.clone();
        if bytes.len() > MAX {
            return Err("Too much team data.".into());
        }
        for (key, n) in &self.blocks {
            let data = bytes.get(..*n).ok_or("Incomplete team file.")?;
            if !remaining.remove(key) || image_hash(data) != *key {
                return Err("Team file verification failed.".into());
            }
            store.put(data)?;
            bytes = &bytes[*n..];
        }
        if !remaining.is_empty() || !bytes.is_empty() {
            return Err("Incomplete team transfer.".into());
        }
        Ok(())
    }
}

fn difference(next: &Index, old: &Index) -> BTreeSet<String> {
    let known: BTreeSet<_> = old.values().collect();
    next.values().filter(|v| !known.contains(v)).cloned().collect()
}

fn serve(store: &Store, ledger: &mut Ledger, role: Role, owner: bool, p: Packet, payload: &[u8]) -> Result<Vec<u8>> {
    let head = &ledger.head;
    let mut reply = Packet::new("ok", head.revision);
    reply.role = label(role).into();
    reply.admitted = p.admitted;
    match p.op.as_str() {
        "receipt" => {
            // Do not send historical files or their fingerprints.
            reply.receipt = match ledger.receipts.get(&p.revision) {
                Some(digest) if *digest == p.receipt => "accepted",
                Some(_) => "other",
                None => "unknown",
            }
            .into();
        }
        "poll" => {
            if p.revision != head.revision {
                reply.files = head.files.clone();
            }
        }
        "pull" | "push" if p.revision != head.revision => reply.op = "retry".into(),
        "pull" => {
            let available: BTreeSet<_> = head.files.values().collect();
            let keys: BTreeSet<_> = p.blocks.into_iter().map(|(key, _)| key).collect();
            if keys.iter().any(|k| !available.contains(k)) {
                return Err("Unknown team file.".into());
            }
            reply.op = "data".into();
            reply.include(store, keys)?;
        }
        "push" => {
            if role == Role::Viewer || (!owner && super::store::mirror(&p.files).ne(super::store::mirror(&head.files))) {
                return Err("Access denied".into());
            }
            validate(&p.files)?;
            if role == Role::Commenter
                && p.files.iter().filter(|(k, _)| k.as_str() != DOCUMENT).ne(head.files.iter().filter(|(k, _)| k.as_str() != DOCUMENT))
            {
                return Err("Access denied".into());
            }
            if p.files.get(".figcraft-code-preview-id") != head.files.get(".figcraft-code-preview-id")
                || head.files.iter().any(|(k, v)| k.starts_with(".figcraft-ready/") && p.files.get(k) != Some(v))
            {
                return Err("Team identity and approved files cannot be replaced.".into());
            }
            p.import(store, payload, &difference(&p.files, &head.files))?;
            store.check(&p.files)?;
            if p.files[DOCUMENT] != head.files[DOCUMENT]
                || p.files.iter().filter(|(k, _)| k.starts_with("@image/")).ne(head.files.iter().filter(|(k, _)| k.starts_with("@image/")))
            {
                let next = store.document(&p.files)?;
                if role == Role::Commenter {
                    // Never accept arbitrary bytes as a comment edit. Rebuild the
                    // candidate from the approved document and just its new threads.
                    let mut expected = (*store.document(&head.files)?).clone();
                    expected.comments.clone_from(&next.comments);
                    let mut check = head.files.clone();
                    store.capture_doc(&expected, &mut check)?;
                    if check != p.files {
                        return Err("Access denied".into());
                    }
                }
            }
            let next = Head { revision: head.revision.checked_add(1).ok_or("Team history full.")?, files: p.files };
            let mut receipts = ledger.receipts.clone();
            receipts.insert(next.revision, fingerprint(&next.files)?);
            while receipts.len() > 1024 {
                receipts.pop_first();
            }
            let saved = Ledger { head: next, receipts };
            store.save("head.json", &saved)?;
            *ledger = saved;
            reply.revision = ledger.head.revision;
        }
        _ => return Err("Unknown team request.".into()),
    }
    reply.encode(store)
}

/// The permission editor is only held locally by the process hosting the file.
/// No wire operation can mutate grants. Role changes and commits are serialized.
pub(super) struct Host {
    inner: offline::Host,
    access: Arc<Mutex<Grants>>,
    commits: Arc<Mutex<()>>,
    peers: Arc<Mutex<Roster>>,
}

impl Host {
    pub fn close_and_wait(self) {
        self.inner.close_and_wait();
    }
    pub fn invite(&self) -> String {
        self.inner.invite()
    }
    pub fn secret(&self) -> Vec<u8> {
        self.inner.secret()
    }
    #[cfg(all(test, target_os = "macos"))]
    pub fn service_label(&self) -> String {
        self.inner.service_label()
    }

    fn link(&self, grants: &Grants, role: Role) -> String {
        let ticket = grants.ticket(role);
        let base = self.inner.invite_for(role);
        if ticket.is_empty() { base } else { format!("{base}~{ticket}") }
    }

    #[cfg(test)]
    pub fn invite_for(&self, role: Role) -> String {
        self.link(&self.access.lock().unwrap(), role)
    }

    /// Whether the roster was refreshed, rather than left at its previous value.
    pub fn refresh_panel(&self, panel: &mut super::Panel) -> bool {
        // Keep the UI responsive during a membership save. Never mix
        // invitations from different generations in a single frame.
        let Ok(grants) = self.access.try_lock() else { return false };
        let edit = self.link(&grants, Role::Editor);
        if panel.invite.as_ref() != Some(&edit) {
            panel.viewer_invite = Some(self.link(&grants, Role::Viewer));
            panel.commenter_invite = Some(self.link(&grants, Role::Commenter));
            panel.invite = Some(edit);
        }
        let Ok(roster) = self.peers.try_lock() else { return false };
        panel.members = grants
            .members()
            .into_iter()
            .map(|(id, name, role)| {
                let online = roster.get(&id).is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(5));
                Member { id, name, role, online }
            })
            .collect();
        true
    }
    pub fn remove(&self, id: &str) -> Result<()> {
        // Use the same lock order as a commit and heartbeat. Once removal
        // succeeds no queued writer or late heartbeat can revive this member.
        let _gate = self.commits.try_lock().map_err(|_| "A save is finishing. Try again in a moment.")?;
        let mut grants = self.access.lock().map_err(|_| "Access settings are unavailable.")?;
        let mut peers = self.peers.lock().map_err(|_| "Team is busy.")?;
        grants.remove(id)?;
        peers.remove(id);
        Ok(())
    }

    pub fn change(&self, id: &str, role: &str) -> Result<()> {
        let _guard = self.commits.try_lock().map_err(|_| "A save is finishing. Try changing access again.")?;
        let mut grants = self.access.lock().map_err(|_| "Access settings are unavailable.")?;
        grants.change(id, role)?;
        if let Ok(mut peers) = self.peers.lock()
            && let Some((_, person)) = peers.get_mut(id)
        {
            person["role"] = Value::String(role.into());
        }
        Ok(())
    }
}

pub(super) fn start(store: Store, addr: IpAddr, saved: Option<&[u8]>) -> Result<Host> {
    // A busy TCP port may belong to a different application, but two windows
    // must never independently host the same on-disk head on different ports.
    // Hold this lease through shutdown, including any accepted requests.
    let lease =
        std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(super::safe(&store.0, "host.lock")?).map_err(err)?;
    let until = Instant::now() + Duration::from_millis(500);
    loop {
        match lease.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            Err(std::fs::TryLockError::WouldBlock) => return Err("This project is already hosted in another window.".into()),
            Err(e) => return Err(err(e)),
        }
    }
    let state: Ledger = store.load("head.json")?;
    store.check(&state.head.files)?;
    let lock = Mutex::new(state);
    // Presence is ephemeral. A large file transfer must not stall cursor updates.
    let owner = super::prepare_member(&store, None)?;
    let access = Arc::new(Mutex::new(Grants::open(&store, owner.clone())?));
    let peers = Arc::new(Mutex::new(Roster::new()));
    let commits = Arc::new(Mutex::new(()));
    let grants = access.clone();
    let roster = peers.clone();
    let gate = commits.clone();
    let inner = offline::host_with_role(
        addr,
        saved,
        Arc::new(move |invite, request| {
            let _lease = &lease;
            let (mut packet, payload) = Packet::decode(&request)?;
            if !super::store::digest(&packet.credential) {
                return Err("Update FigCraft to join this team.".into());
            }
            let id = image_hash(packet.credential.as_bytes());
            if packet.op == "presence" {
                if request.len() > 8192 {
                    return Err("Presence is too large.".into());
                }
                let person = packet.person.as_mut().filter(|p| p.is_object()).ok_or("Invalid team member.")?;
                let mut guard = grants.lock().map_err(|_| "Team is busy.")?;
                let role = guard.authorize(&id, invite, &packet.ticket, person["name"].as_str())?;
                // Presence is public to peers. Whitelist fields, and never accept a
                // client supplied id, permission, or private credential as identity.
                *person = serde_json::json!({"peer":id,"name":person["name"],"page":person["page"],"cursor":person["cursor"],"selection":person["selection"]});
                let mut active = roster.lock().map_err(|_| "Team is busy.")?;
                // Prune cached offline names without sending the roster of
                // offline profiles or any private credentials to other devices.
                packet.retained = Some(
                    guard.members().into_iter().filter(|(member, _, _)| member != &id).map(|(_, name, _)| image_hash(name.as_bytes())).collect(),
                );
                return heartbeat(&store, &mut active, role, packet);
            }
            let mut head = lock.lock().map_err(|_| "Team is busy.")?;
            let _write = if packet.op == "push" { Some(gate.lock().map_err(|_| "Team is busy.")?) } else { None };
            let mut acl = grants.lock().map_err(|_| "Team is busy.")?;
            packet.admitted = packet.op == "poll" && acl.role(&id).is_none();
            let role = if packet.op == "poll" { acl.authorize(&id, invite, &packet.ticket, None)? } else { acl.role(&id).ok_or(super::REINVITE)? };
            drop(acl);
            serve(&store, &mut head, role, id == owner, packet, payload)
                .map_err(|reason| if reason == "Access denied" { reason } else { "The host could not verify or store this revision.".into() })
        }),
    )?;
    Ok(Host { inner, access, peers, commits })
}
fn heartbeat(store: &Store, roster: &mut Roster, role: Role, packet: Packet) -> Result<Vec<u8>> {
    let mut person = packet.person.ok_or("Missing presence.")?;
    let id = person["peer"].as_str().filter(|s| super::store::digest(s)).ok_or("Invalid peer.")?.to_owned();
    let now = Instant::now();
    roster.retain(|_, (at, _)| now.saturating_duration_since(*at) < Duration::from_secs(5));
    if roster.len() >= 64 && !roster.contains_key(&id) {
        return Err("Team is full.".into());
    }
    person["role"] = Value::String(label(role).into());
    roster.insert(id.clone(), (now, person));
    let mut result = Packet::new("ok", 0);
    result.role = label(role).into();
    result.retained = packet.retained;
    result.peers = roster.iter().filter(|(k, _)| *k != &id).map(|(_, (_, v))| v.clone()).collect();
    result.encode(store)
}

pub(super) struct Presence {
    pub peers: Vec<Value>,
    pub role: String,
    pub retained: Option<BTreeSet<String>>,
}
pub(super) struct Remote<'a> {
    pub cancel: offline::Cancellation,
    pub store: &'a Store,
    pub invite: &'a str,
    pub transferred: usize,
}
impl Remote<'_> {
    fn exchange(&mut self, mut req: Packet, expected: Option<&BTreeSet<String>>) -> Result<Packet> {
        let (transport, ticket) = super::split_link(self.invite)?;
        req.credential = super::credential(self.store)?;
        req.ticket = ticket.into();
        let bytes = req.encode(self.store)?;
        let response = offline::exchange_cancellable(transport, &bytes, &self.cancel).map_err(|e| {
            if matches!(
                e.as_str(),
                "Access denied" | super::REINVITE | "This team has reached its member limit." | "Update FigCraft to join this team."
            ) || e.starts_with("The host could not verify")
            {
                e
            } else {
                format!("Connection: {e}")
            }
        })?;
        self.transferred += bytes.len() + response.len();
        let (reply, data) = Packet::decode(&response)?;
        if reply.op == "retry" {
            return Err("Retry: team changed during sync.".into());
        }
        if let Some(keys) = expected {
            if reply.op != "data" {
                return Err("Unexpected team data.".into());
            }
            reply.import(self.store, data, keys)?;
        } else if reply.op != "ok" {
            return Err("Unexpected team response.".into());
        }
        Ok(reply)
    }
    pub fn pulse(&mut self, person: Value) -> Result<Presence> {
        let mut packet = Packet::new("presence", 0);
        packet.person = Some(person);
        let reply = self.exchange(packet, None)?;
        Ok(Presence { peers: reply.peers, role: reply.role, retained: reply.retained })
    }
    #[cfg(test)]
    pub fn presence(&mut self, person: Value) -> Result<Vec<Value>> {
        Ok(self.pulse(person)?.peers)
    }

    // A working copy created before member IDs may be offline when the
    // owner rotates the links. Enroll with a fresh link before normal sync.
    pub fn register(&mut self, base: &Head) -> Result<(String, bool)> {
        let response = self.exchange(Packet::new("poll", base.revision), None)?;
        let role = response.role;
        match role.as_str() {
            "viewer" | "commenter" | "editor" => Ok((role, response.admitted)),
            _ => Err("Unknown access level.".into()),
        }
    }

    pub fn fetch(&mut self, base: &Head) -> Result<(Head, String)> {
        let response = self.exchange(Packet::new("poll", base.revision), None)?;
        let role = match response.role.as_str() {
            "editor" | "viewer" | "commenter" => response.role,
            "" => "editor".into(), // Goal 24 hosts only issued editor invites.
            _ => return Err("Unknown access level.".into()),
        };
        if response.revision == base.revision {
            return Ok((base.clone(), role));
        }
        if response.revision < base.revision {
            return Err("The host is on an older revision. Local changes were kept.".into());
        }
        validate(&response.files)?;
        let missing: BTreeSet<_> = response.files.values().filter(|k| !self.store.has(k)).cloned().collect();
        if !missing.is_empty() {
            let mut req = Packet::new("pull", response.revision);
            req.blocks = missing.iter().map(|k| (k.clone(), 0)).collect();
            self.exchange(req, Some(&missing))?;
        }
        self.store.check(&response.files)?;
        Ok((Head { revision: response.revision, files: response.files }, role))
    }
    pub fn accepted(&mut self, pending: &Head, latest: &Head) -> Result<bool> {
        if latest.revision <= pending.revision {
            return Ok(latest.revision == pending.revision && latest.files == pending.files);
        }
        let mut probe = Packet::new("receipt", pending.revision);
        probe.receipt = fingerprint(&pending.files)?;
        match self.exchange(probe, None)?.receipt.as_str() {
            "accepted" => Ok(true),
            "other" => Ok(false),
            _ => {
                Err("The host no longer has the receipt for an interrupted sync. Local work was kept. Review the team copy before continuing.".into())
            }
        }
    }
    pub fn push(&mut self, team: Head, files: Index) -> Result<Head> {
        if files == team.files {
            return Ok(team);
        }
        self.store.check(&files)?;
        let mut req = Packet::new("push", team.revision);
        req.include(self.store, difference(&files, &team.files))?;
        req.files = files.clone();
        let response = self.exchange(req, None)?;
        if response.revision != team.revision + 1 {
            return Err("Unexpected team revision.".into());
        }
        Ok(Head { revision: response.revision, files })
    }
}

#[test]
fn heartbeat_reports_invitation_role_even_if_peer_claims_editor() {
    let store = Store(Default::default());
    let mut roster = Roster::new();
    let pulse = |id: &[u8]| {
        let mut packet = Packet::new("presence", 0);
        packet.person = Some(serde_json::json!({"peer":image_hash(id),"role":"editor"}));
        packet
    };
    heartbeat(&store, &mut roster, Role::Viewer, pulse(b"first")).unwrap();
    let reply = heartbeat(&store, &mut roster, Role::Editor, pulse(b"second")).unwrap();
    let (packet, _) = Packet::decode(&reply).unwrap();
    assert_eq!(packet.peers.len(), 1);
    assert_eq!(packet.peers[0]["role"], "viewer");
}

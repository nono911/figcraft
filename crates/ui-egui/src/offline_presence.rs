//! Local team presence is transient. Only comments (including their @names) enter the document.

use egui::{Align2, Rect, Sense, Shape, Stroke, vec2};
use figcraft_doc::NodeId;
use figcraft_engine::cmd::comment::user_name;
use serde_json::{Value, json};

use crate::{FigApp, comments, live, theme};

const MAX_SELECTION: usize = 64;
const MAX_PEERS: usize = 64;

#[derive(Default)]
pub(crate) struct State {
    cursor: Option<(u64, NodeId, [f64; 2])>,
    document: Option<u64>,
    peers: Vec<Peer>,
    known: Option<(u64, Vec<String>)>,
}

struct Peer {
    id: String,
    name: String,
    role: String,
    page: NodeId,
    cursor: Option<[f64; 2]>,
    selection: Vec<NodeId>,
}

fn node(value: &Value) -> Option<NodeId> {
    let id = value.as_str()?;
    if !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    id.parse().ok()
}

fn parse_peer(value: &Value) -> Option<Peer> {
    let id = value.get("peer")?.as_str()?.trim();
    let name = value.get("name")?.as_str()?.trim();
    if id.is_empty() || id.len() > 256 || name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        return None;
    }
    let page = node(value.get("page")?)?;
    let cursor = value["cursor"].as_array().and_then(|p| {
        let [x, y] = p.as_slice() else { return None };
        let point = [x.as_f64()?, y.as_f64()?];
        point.iter().all(|n| n.abs() <= 1e12).then_some(point)
    });
    let selection = value["selection"].as_array().into_iter().flatten().take(MAX_SELECTION).filter_map(node).collect();
    // The host overwrites this field with the authenticated invitation role.
    let role = value["role"].as_str().filter(|role| matches!(*role, "editor" | "viewer" | "commenter")).unwrap_or_default();
    Some(Peer { id: id.into(), name: name.into(), role: role.into(), page, cursor, selection })
}

impl FigApp {
    /// The active canvas only. Transport adds the peer id and scopes delivery to the team.
    pub fn team_presence(&self) -> Value {
        let Ok(ds) = self.session.ds() else { return Value::Null };
        let cursor = self.ui.team.cursor.filter(|(uid, page, _)| (*uid, *page) == (ds.uid, ds.page)).map(|(_, _, p)| p);
        json!({
            "name": user_name(&self.session), "page": ds.page.to_string(), "cursor": cursor,
            "selection": ds.selection.iter().take(MAX_SELECTION).map(ToString::to_string).collect::<Vec<_>>(),
        })
    }

    /// Replace the active document's roster, including on disconnect (an empty list).
    pub fn set_team_peers(&mut self, peers: Vec<Value>) {
        let team = &mut self.ui.team;
        team.document = self.session.ds().ok().map(|ds| ds.uid);
        team.peers = peers.iter().take(MAX_PEERS).filter_map(parse_peer).collect();
        team.peers.sort_by(|a, b| a.id.cmp(&b.id));
        team.peers.dedup_by(|a, b| a.id == b.id);
    }

    /// Previously seen display names are local to one team. They remain
    /// available in the mention picker while peers or the host are offline.
    pub fn set_team_names(&mut self, names: Vec<String>) {
        self.ui.team.known = self.session.ds().ok().map(|d| (d.uid, names));
    }

    /// The host excludes our peer id. Keep distinct connections even when
    /// display names coincide. Offline history has names only, never roles.
    pub(crate) fn team_people(&self) -> Vec<(String, bool, String)> {
        let Ok(ds) = self.session.ds() else { return Vec::new() };
        // Live peers can arrive before the first roster refresh. The host
        // uses the saved grants, never the name cache, for offline rows.
        let state = &self.ui.offline;
        if state.status == "removed" {
            return Vec::new();
        }
        if state.host && !state.members.is_empty() {
            return state.members.iter().map(|m| (m.name.clone(), m.online, m.role.clone())).collect();
        }
        let team = &self.ui.team;
        let mut rows = Vec::new();
        let mut seen = std::collections::HashSet::from([user_name(&self.session).to_lowercase()]);
        if team.document == Some(ds.uid) {
            for peer in &team.peers {
                seen.insert(peer.name.to_lowercase());
                rows.push((peer.name.clone(), true, peer.role.clone()));
            }
        }
        if !state.host
            && let Some((_, names)) = team.known.as_ref().filter(|(uid, _)| *uid == ds.uid)
        {
            for name in names {
                let name = name.trim();
                if !name.is_empty() && seen.insert(name.to_lowercase()) {
                    rows.push((name.into(), false, String::new()));
                }
            }
        }
        rows
    }

    pub(crate) fn team_comment_people(&self) -> Vec<String> {
        let Ok(ds) = self.session.ds() else { return Vec::new() };
        let mut people = ds.doc.comment_people();
        let cached = self.ui.team.known.as_ref().filter(|(id, _)| *id == ds.uid).map(|(_, names)| names.as_slice()).unwrap_or_default();
        if self.ui.team.document == Some(ds.uid) && (!cached.is_empty() || !self.ui.team.peers.is_empty()) {
            let mut known: std::collections::HashSet<_> = people.iter().map(|name| name.to_lowercase()).collect();
            for name in self.ui.team.peers.iter().map(|p| &p.name).chain(cached) {
                if known.insert(name.to_lowercase()) {
                    people.push(name.clone());
                }
            }
            people.sort_by_cached_key(|name| name.to_lowercase());
        }
        people
    }
}

pub(crate) fn draw(app: &mut FigApp, ui: &mut egui::Ui, painter: &egui::Painter, t: &theme::Tokens) {
    let Ok(ds) = app.session.ds() else { return };
    let rect = app.canvas.rect;
    app.ui.team.cursor = ui.input(|i| i.pointer.hover_pos()).filter(|p| rect.contains(*p)).map(|p| {
        let point = app.to_page(p);
        (ds.uid, ds.page, [point.x, point.y])
    });
    let team = &app.ui.team;
    if team.document != Some(ds.uid) || team.peers.is_empty() {
        return;
    }
    // The board pill also draws the people bar while its inspector is hidden.
    let in_bar = live::team_in_bar(app) && (app.ui.right_panel_rect.is_some() || (!ds.view.ui_hidden && figcraft_engine::board::is_board(&ds.doc)));
    let slots = ((rect.width() / 30.0) as usize).clamp(1, 6);
    let overflow = team.peers.len() > slots;
    for (i, peer) in team.peers.iter().enumerate() {
        let fill = theme::under_white(t, comments::author_color(&peer.name));
        if peer.page == ds.page {
            for &id in &peer.selection {
                if ds.doc.page_of(id) == Some(ds.page)
                    && let Some(quad) = crate::canvas::node_quad(app, &ds.doc, id)
                {
                    painter.add(Shape::closed_line(quad.to_vec(), Stroke::new(1.5, fill)));
                }
            }
            if ds.view.multiplayer_cursors
                && let Some([x, y]) = peer.cursor
            {
                let tip = app.to_screen(x, y);
                if rect.contains(tip) {
                    live::pointer(painter, tip, fill);
                    live::name_tag(painter, tip + vec2(12.0, 16.0), Align2::LEFT_TOP, &peer.name, fill);
                }
            }
        }
        if in_bar || i >= slots {
            continue;
        }
        let center = rect.right_top() + vec2(-26.0 - i as f32 * 27.0, 26.0);
        painter.circle_filled(center, 14.0, t.panel);
        let label = if overflow && i == slots - 1 {
            painter.text(center, Align2::CENTER_CENTER, format!("+{}", team.peers.len() - i), theme::semibold(11.0), t.text);
            team.peers[i..].iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
        } else {
            live::avatar(painter, center, 12.0, &peer.name, fill);
            peer.name.clone()
        };
        let response = ui.interact(Rect::from_center_size(center, vec2(26.0, 26.0)), ui.scope_id().with(("team-peer", &peer.id)), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label.clone()));
        response.on_hover_text(label);
    }
}

#[test]
fn team_people_keep_connections_distinct_and_history_local() {
    let mut app = FigApp::new(figcraft_engine::Session::new(), Box::new(crate::NoServices));
    app.session.prefs.user_name = "Me".into();
    app.set_team_peers(vec![
        json!({"peer":"a","name":"Sam","page":"1","role":"viewer"}),
        json!({"peer":"b","name":"Sam","page":"1","role":"editor"}),
        json!({"peer":"c","name":"Me","page":"1","role":"owner"}),
    ]);
    app.set_team_names(["me", "SAM", "Lee", "lee"].map(String::from).to_vec());
    assert_eq!(
        app.team_people(),
        vec![
            ("Sam".into(), true, "viewer".into()),
            ("Sam".into(), true, "editor".into()),
            ("Me".into(), true, String::new()),
            ("Lee".into(), false, String::new()),
        ]
    );
    app.run("file.new", json!({})).unwrap();
    assert!(app.team_people().is_empty());
}

#[test]
fn removed_people_do_not_reappear_from_history() {
    let mut app = FigApp::new(figcraft_engine::Session::new(), Box::new(crate::NoServices));
    app.set_team_names(vec!["Former".into()]);
    app.ui.offline.host = true;
    app.ui.offline.invite = Some("test".into());
    assert!(app.team_people().is_empty());
    app.set_team_peers(vec![serde_json::json!({"peer":"first","name":"Joined","page":"1","role":"editor"})]);
    assert_eq!(app.team_people(), vec![("Joined".into(), true, "editor".into())]);
    app.ui.offline.host = false;
    app.ui.offline.status = "removed".into();
    assert!(app.team_people().is_empty());
}

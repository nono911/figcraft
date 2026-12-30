use super::*;
use figcraft_doc::NodeKind;
use net::Role;
use std::net::Ipv4Addr;

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn remote<'a>(project: &'a Project, invite: &'a str) -> Remote<'a> {
    Remote { cancel: Default::default(), store: &project.store, invite, transferred: 0 }
}

#[test]
fn removal_evicts_presence_and_invalidates_all_outstanding_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let first = new_team(&root.join("host"), None, &Document::new("Design"), LOCAL).unwrap();
    let host = first.host.as_ref().unwrap();
    let survivor = join(&root.join("survivor"), host.invite_for(Role::Viewer)).unwrap().project;
    // Issue ticketed invitations before removal so the test also covers reuse
    // of a previously valid ticket, even on a profile with a saved copy.
    host.change(&image_hash(credential(&survivor.store).unwrap().as_bytes()), "editor").unwrap();
    let links = [Role::Editor, Role::Commenter, Role::Viewer].map(|role| host.invite_for(role));
    let config = root.join("guest");
    let guest = join(&config, links[0].clone()).unwrap().project;
    let id = image_hash(credential(&guest.store).unwrap().as_bytes());
    let mut client = remote(&guest, &guest.state.invite);
    let mut observer = remote(&survivor, &survivor.state.invite);
    client.pulse(json!({"name":"Guest"})).unwrap();
    let visible = |observer: &mut Remote<'_>| observer.presence(json!({"name":"Observer"})).unwrap().iter().any(|p| p["peer"] == id);
    assert!(visible(&mut observer));
    let mut panel = Panel::default();
    host.refresh_panel(&mut panel);
    assert!(panel.members.iter().any(|m| m.id == id && m.online));

    host.remove(&id).unwrap();
    host.refresh_panel(&mut panel);
    assert!(!panel.members.iter().any(|m| m.id == id));
    assert!(!visible(&mut observer));
    let names = observer.pulse(json!({"name":"Observer"})).unwrap().retained.unwrap();
    assert!(!names.contains(&image_hash(b"Guest")));
    assert!(client.pulse(json!({"name":"Guest"})).is_err());
    assert!(client.fetch(&guest.state.base).is_err());
    for link in links {
        assert!(join(&config, link.clone()).is_err());
        assert!(join(&root.join("new"), link).is_err());
    }
    assert_eq!(observer.fetch(&survivor.state.base).unwrap().1, "editor");
}

#[test]
fn removal_survives_restart_until_reinvited_on_the_same_copy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut doc = Document::new("Design");
    let frame = doc.create(doc.first_page().unwrap(), NodeKind::Frame, "Original", 0., 0., 100., 100.).unwrap();
    let mut first = new_team(&root.join("host"), None, &doc, LOCAL).unwrap();
    let host = first.host.as_ref().unwrap();
    let config = root.join("guest");
    let guest = join(&config, host.invite_for(Role::Editor)).unwrap().project;
    let survivor = join(&root.join("survivor"), host.invite_for(Role::Editor)).unwrap().project;
    let id = image_hash(credential(&guest.store).unwrap().as_bytes());
    host.remove(&id).unwrap();
    first.host.take().unwrap().close_and_wait();

    let host = resume(&first.project, LOCAL).unwrap();
    let active = host.invite();
    let mut client = remote(&guest, &active);
    let base = &guest.state.base;
    doc.get_mut(frame).unwrap().name = "Changed".into();
    let mut files = base.files.clone();
    guest.store.capture_doc(&doc, &mut files).unwrap();
    assert!(client.push(base.clone(), files.clone()).is_err());
    assert!(client.fetch(base).is_err());
    assert!(client.pulse(json!({"name":"Guest"})).is_err());
    assert!(join(&root.join("new"), active.clone()).is_err());

    let returned = join(&config, host.invite_for(Role::Viewer)).unwrap().project;
    assert_eq!(returned.root, guest.root);
    assert!(image_hash(credential(&returned.store).unwrap().as_bytes()) == id);
    assert_eq!(returned.state.role, "viewer");
    assert_eq!(client.fetch(base).unwrap().1, "viewer");
    assert!(client.push(base.clone(), files).is_err());

    let mut editor = remote(&survivor, &active);
    let mut changes = survivor.state.base.files.clone();
    survivor.store.capture_doc(&doc, &mut changes).unwrap();
    let updated = editor.push(survivor.state.base.clone(), changes).unwrap();
    let (latest, role) = client.fetch(base).unwrap();
    assert_eq!(role, "viewer");
    assert_eq!(latest.revision, updated.revision);
    assert_eq!(guest.store.document(&latest.files).unwrap().get(frame).unwrap().name, "Changed");
}

#[test]
fn fresh_edit_link_before_the_first_reconnect_keeps_the_previous_draft_private() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut doc = Document::new("Design");
    let id = doc.create(doc.first_page().unwrap(), NodeKind::Frame, "Original", 0., 0., 20., 20.).unwrap();
    let first = new_team(&root.join("host"), None, &doc, LOCAL).unwrap();
    let host = first.host.as_ref().unwrap();
    let config = root.join("guest");
    let copy = join(&config, host.invite()).unwrap().project;
    let member = image_hash(credential(&copy.store).unwrap().as_bytes());
    host.remove(&member).unwrap();
    assert!(join(&config, host.invite()).is_err());
    let rejoined = join(&config, host.invite_for(Role::Editor)).unwrap().project;
    doc.get_mut(id).unwrap().name = "Previous offline work".into();
    let scan = Scan::capture(&rejoined.store, &rejoined.root, &doc, None, true).unwrap();
    let round = rejoined.sync(&doc, scan, Review::default(), None, &Default::default()).unwrap();
    assert!(round.restricted && round.publish_from.is_none());
    assert_eq!(round.doc.unwrap().get(id).unwrap().name, "Original");
    assert_eq!(remote(&copy, &host.invite()).fetch(&copy.state.base).unwrap().0.revision, copy.state.base.revision);
}

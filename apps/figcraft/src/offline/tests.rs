use super::*;
use figcraft_doc::{NodeId, NodeKind};
use figcraft_engine::Session;
use figcraft_ui_egui::NoServices;
use net::Role;
use std::{fs, net::Ipv4Addr};

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const PAGE: &str = "src/pages/V2Home.tsx";

fn cover(root: &Path) -> Vec<u8> {
    let file = fs::File::open(root.join(ENTRY)).unwrap();
    figcraft_format::thumbnail::thumbnail_png(file).expect("shared file has a local cover")
}

fn app_at(config: &Path, path: &Path) -> FigApp {
    let mut app = FigApp::new(Session::empty(), Box::new(NoServices));
    #[cfg(target_os = "macos")]
    app.set_design_folder(config.join("Designs"));
    app.session.execute("file.open", &json!({"path":path})).unwrap();
    app.ui.home = false;
    app
}

#[test]
fn native_copy_rejects_stale_writes_and_unsafe_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut doc = Document::new("Design");
    let id = doc.create(doc.first_page().unwrap(), NodeKind::Frame, "Before", 0., 0., 100., 100.).unwrap();
    let host = new_team(&root.join("one"), None, &doc, LOCAL).unwrap();
    let invite = &host.project.state.invite;
    let other = join(&root.join("two"), invite.clone()).unwrap();
    assert_eq!(cover(&other.project.root), figcraft_engine::cmd::file::thumbnail(&doc).unwrap());
    let mut client = Remote { cancel: Default::default(), store: &other.project.store, invite, transferred: 0 };
    let first = &other.project.state.base;
    let mut files = first.files.clone();
    doc.get_mut(id).unwrap().name = "Changed".into();
    client.store.capture_doc(&doc, &mut files).unwrap();
    let head = client.push(first.clone(), files.clone()).unwrap();
    assert_eq!(head.revision, 2);
    assert!(client.push(first.clone(), files).err().unwrap().starts_with("Retry:"));
    for path in ["../escape", ".env", "src/pages/../bad.tsx", "package.json", ".git/config", "src/pages/Bad.tsx/../../file"] {
        let mut bad = head.files.clone();
        bad.insert(path.into(), image_hash(b"bad"));
        assert!(store::validate(&bad).is_err());
    }
    let production = root.join("production");
    fs::create_dir_all(production.join(".git")).unwrap();
    assert!(directory(&production.join("nested")).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&production, other.project.root.join("src")).unwrap();
        assert!(safe(&other.project.root, PAGE).is_err());
    }
}

#[test]
fn roles_restrict_local_edits_and_authorize_writes_on_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut doc = Document::new("Design");
    let id = doc.create(doc.first_page().unwrap(), NodeKind::Frame, "Original", 0., 0., 100., 100.).unwrap();
    let first = new_team(&root.join("host"), None, &doc, LOCAL).unwrap();
    let host = first.host.as_ref().unwrap();
    let mut changed = doc.clone();
    changed.get_mut(id).unwrap().name = "Not a comment".into();
    for role in [Role::Viewer, Role::Commenter] {
        let invite = host.invite_for(role);
        let config = root.join(format!("{role:?}"));
        let guest = join(&config, invite.clone()).unwrap();
        let mut app = app_at(&config, &guest.project.root.join(ENTRY));
        let mut ctl = Controller::default();
        let uid = app.session.ds().unwrap().uid;
        ctl.switch(&mut app, &config, uid).unwrap();
        assert!(app.session.execute("node.set", &json!({"id":id,"props":{"name":"Blocked"}})).is_err());
        assert_eq!(app.session.doc().unwrap().get(id).unwrap().name, "Original");
        let project = &guest.project;
        let mut client = Remote { cancel: Default::default(), store: &project.store, invite: &invite, transferred: 0 };
        let base = &project.state.base;
        let mut invalid = base.files.clone();
        project.store.capture_doc(&changed, &mut invalid).unwrap();
        assert_eq!(client.push(base.clone(), invalid).err().as_deref(), Some("Access denied"));
        let mut source = base.files.clone();
        source.insert(PAGE.into(), project.store.put(b"draft").unwrap());
        assert_eq!(client.push(base.clone(), source).err().as_deref(), Some("Access denied"));
        let comment = app.session.execute("comment.add", &json!({"x":1,"y":1,"text":"@Designer review this","author":"PM"}));
        assert_eq!(comment.is_ok(), role == Role::Commenter, "{comment:?}");
        if role == Role::Commenter {
            let mut valid = base.files.clone();
            project.store.capture_doc(app.session.doc().unwrap(), &mut valid).unwrap();
            let updated = client.push(base.clone(), valid).unwrap();
            assert_eq!(updated.revision, 2);
            assert_eq!(project.store.document(&updated.files).unwrap().comments[0].first.text, "@Designer review this");
        }
    }
}

#[cfg(target_os = "macos")]
mod profiles {
    use super::*;
    // dns-sd local-only registration keeps fixture metadata off the physical LAN.
    struct LocalService(std::process::Child);
    impl Drop for LocalService {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn publish(host: &Host) -> LocalService {
        let id = host.service_label();
        let addr = net::address(&host.invite()).unwrap();
        assert!(addr.ip().is_loopback());
        LocalService(
            std::process::Command::new("/usr/bin/dns-sd")
                .args([
                    "-lo",
                    "-t",
                    "120",
                    "-P",
                    &id,
                    "_figcraft._tcp",
                    "local.",
                    &addr.port().to_string(),
                    &format!("{id}.local."),
                    &addr.ip().to_string(),
                    &format!("addr={addr}"),
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
    fn copy_tree(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for e in fs::read_dir(from).unwrap() {
            let item = e.unwrap();
            let path = to.join(item.file_name());
            let kind = item.file_type().unwrap();
            assert!(!kind.is_symlink());
            if kind.is_dir() {
                copy_tree(&item.path(), &path);
            } else {
                fs::copy(item.path(), path).unwrap();
            }
        }
    }

    struct User {
        app: FigApp,
        config: PathBuf,
        controller: Controller,
        ctx: egui::Context,
        uid: u64,
    }
    impl User {
        fn open(config: PathBuf, root: &Path) -> Self {
            let mut app = app_at(&config, &root.join(ENTRY));
            let uid = app.session.ds().unwrap().uid;
            let mut controller = Controller::default();
            controller.switch(&mut app, &config, uid).unwrap();
            Self { app, config, controller, uid, ctx: egui::Context::default() }
        }
        fn team(&self) -> &Team {
            &self.controller.teams[&self.uid]
        }
        fn active(&mut self) -> &mut Team {
            self.controller.teams.get_mut(&self.uid).unwrap()
        }
        fn root(&self) -> &Path {
            &self.team().project.root
        }
        fn doc(&self) -> &Document {
            self.app.session.doc().unwrap()
        }
        fn edit(&mut self, id: NodeId, props: serde_json::Value) {
            self.app.session.execute("node.set", &json!({"id":id,"props":props})).unwrap();
            self.app.session.execute("file.save", &json!({})).unwrap();
        }
        fn replace(&self, old: &str, new: &str) {
            let path = self.root().join(PAGE);
            let value = fs::read_to_string(&path).unwrap();
            assert!(value.contains(old));
            fs::write(path, value.replacen(old, new, 1)).unwrap();
        }
        fn drive_until(&mut self, done: impl Fn(&Team) -> bool) {
            let start = Instant::now();
            loop {
                self.controller.drive(&mut self.app, &self.ctx, self.config.clone());
                let t = self.team();
                assert_ne!(t.status, "error", "{}", t.message);
                if done(t) {
                    return;
                }
                assert!(start.elapsed().as_secs() < 120, "{} {}", t.status, t.message);
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn round(&mut self, automatic: bool) -> usize {
            // Include both legs of a merge that must save before publishing.
            self.active().transferred = 0;
            if !automatic {
                self.active().next = Instant::now();
            }
            let start = Instant::now();
            let mut running = false;
            loop {
                self.controller.drive(&mut self.app, &self.ctx, self.config.clone());
                let t = self.team();
                assert_ne!(t.status, "error", "{}", t.message);
                if t.work.is_some() {
                    running = true;
                } else if running && t.saving.is_none() {
                    return t.transferred;
                }
                assert!(start.elapsed().as_secs() < 120, "{} {}", t.status, t.message);
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    }

    // Drive the real Share popup using pointer events. Keep all invitations
    // in egui's in-memory output and bind the resulting host only to loopback.
    struct ShareWindow {
        ctx: egui::Context,
        time: f64,
        labels: HashMap<String, egui::Pos2>,
        roles: Vec<(String, egui::Pos2)>,
        copied: Vec<String>,
    }

    impl ShareWindow {
        fn open(app: &mut FigApp) -> Self {
            app.session.live.install(Box::new(figcraft_collab_net::NetLink::new(Arc::new(|| {}))));
            let mut window =
                Self { ctx: figcraft_ui_egui::framework::headless_context(), time: 0.0, labels: HashMap::new(), roles: Vec::new(), copied: vec![] };
            for _ in 0..3 {
                window.frame(app, vec![]);
            }
            window.click(app, "Share");
            assert!(app.ui.offline.actions.is_empty());
            assert!(window.copied.is_empty());
            assert!(window.labels.contains_key("Share this file"));
            window
        }
        fn frame(&mut self, app: &mut FigApp, events: Vec<egui::Event>) {
            self.time += 1.0 / 30.0;
            app.before_input(&self.ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440., 900.))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| app.ui(ui));
            output.textures_delta.clear();
            self.labels.clear();
            self.roles.clear();
            fn collect(shape: &egui::Shape, labels: &mut HashMap<String, egui::Pos2>, roles: &mut Vec<(String, egui::Pos2)>) {
                match shape {
                    egui::Shape::Text(t) => {
                        assert!(!t.galley.text().contains("figcraft-team://"), "An invitation appeared in plain text");
                        if matches!(t.galley.text(), "Can edit" | "Can comment" | "Can view") {
                            roles.push((t.galley.text().into(), t.pos + t.galley.size() / 2.));
                        }
                        labels.insert(t.galley.text().into(), t.pos + t.galley.size() / 2.);
                    }
                    egui::Shape::Vec(shapes) => {
                        for s in shapes {
                            collect(s, labels, roles);
                        }
                    }
                    _ => {}
                }
            }
            for s in output.shapes {
                collect(&s.shape, &mut self.labels, &mut self.roles);
            }
            for command in output.platform_output.commands {
                if let egui::OutputCommand::CopyText(value) = command {
                    self.copied.push(value);
                }
            }
        }
        fn click(&mut self, app: &mut FigApp, label: &str) {
            let pos = *self.labels.get(label).unwrap_or_else(|| panic!("Missing Share control {label}"));
            self.click_at(app, pos);
        }
        fn open_role(&mut self, app: &mut FigApp, id: &str, from: &str) {
            let y = self.labels[&format!("#{id:.8}")].y;
            let pos = self
                .roles
                .iter()
                .filter(|(text, _)| text == from)
                .map(|(_, p)| *p)
                .min_by(|a, b| (a.y - y).abs().total_cmp(&(b.y - y).abs()))
                .unwrap();
            self.click_at(app, pos);
        }
        fn set_role(&mut self, app: &mut FigApp, id: &str, from: &str, to: &str, key: &str) {
            self.open_role(app, id, from);
            let submenu = self.roles.iter().rev().find(|(text, _)| text == to).unwrap().1;
            self.click_at(app, submenu);
            assert!(
                matches!(app.ui.offline.actions.front(),Some(Action::SetRole(target,role)) if target==id && role==key),
                "Expected the chosen member and permission"
            );
        }
        fn click_at(&mut self, app: &mut FigApp, pos: egui::Pos2) {
            for pressed in [true, false] {
                self.frame(
                    app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() },
                    ],
                );
            }
            for _ in 0..3 {
                self.frame(app, vec![]);
            }
        }
    }

    #[test]
    #[ignore = "Requires an explicit local React fixture with 485 boards and FIGCRAFT_PREVIEW_TEST=1"]
    fn offline_three_real_profiles() {
        let fixture = PathBuf::from(std::env::var_os("FIGCRAFT_OFFLINE_FIXTURE").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let config = base.join("designer");
        let root = open_fixture(&config, &fixture);
        fs::write(root.join(".env"), "private test marker").unwrap();
        let production = base.join("Production");
        fs::create_dir_all(production.join(".git")).unwrap();
        fs::write(production.join("App.tsx"), "production sentinel").unwrap();
        let mut app = app_at(&config, &root.join(ENTRY));
        app.session.prefs.user_name = "Designer".into();
        let mut window = ShareWindow::open(&mut app);
        window.click(&mut app, "Can edit");
        window.click(&mut app, "Copy link");
        assert!(matches!(app.ui.offline.actions.pop_front(), Some(Action::Host)));
        assert!(app.ui.offline.actions.is_empty());
        app.ui.offline.status = "syncing".into();
        window.frame(&mut app, vec![]);
        let first = app.session.doc().unwrap();
        let mut frames: Vec<_> = first.nodes().filter(|n| n.plugin_data.contains_key("figcraft.codePreview")).map(|n| n.id).collect();
        frames.sort();
        assert_eq!(frames.len(), 485);
        let (one, two, three) = (frames[0], frames[1], frames[2]);
        let host = new_team(&config, Some(root.clone()), first, LOCAL).unwrap();
        let invite = host.project.state.invite.clone();
        let start = host.project.state.base.files.clone();
        eprintln!("QA Created team · {} items · {} pages · {} boards", start.len(), first.pages.len(), frames.len());
        let mut controller = Controller::default();
        controller.attach(&mut app, host).unwrap();
        window.frame(&mut app, vec![]);
        window.frame(&mut app, vec![]);
        assert!(window.copied.len() == 1 && window.copied[0] == invite);
        let guest = |name: &str| {
            let cfg = base.join(name);
            let mut app = FigApp::new(Session::new(), Box::new(NoServices));
            app.ui.home = false;
            app.set_design_folder(cfg.join("Designs"));
            let mut guest_window = ShareWindow::open(&mut app);
            app.ui.offline.draft = window.copied[0].clone();
            guest_window.frame(&mut app, vec![]);
            guest_window.click(&mut app, "Join");
            let Some(Action::Join(link)) = app.ui.offline.actions.pop_front() else { panic!("Join was not queued") };
            assert!(link == invite && app.ui.offline.draft.is_empty());
            let copy = join(&cfg, link).unwrap();
            assert!(copy.project.state.base.files == start);
            assert_eq!(image_hash(&cover(&copy.project.root)), image_hash(&cover(&root)));
            assert!(!copy.project.root.join(".env").exists());
            assert!(!copy.project.root.join("package.json").exists());
            let mut controller = Controller::default();
            controller.attach(&mut app, copy).unwrap();
            let uid = app.session.ds().unwrap().uid;
            User { config: cfg, app, controller, uid, ctx: egui::Context::default() }
        };
        let mut b = guest("developer");
        let mut c = guest("pm");
        assert_eq!(shared_projects(&c.config).len(), 1);
        for (name, user) in [("Developer", &mut b), ("PM", &mut c)] {
            user.app.session.prefs.user_name = name.into();
            let mut person = user.app.team_presence();
            person["peer"] = json!(image_hash(name.as_bytes()));
            person["cursor"] = json!([40., 25.]);
            person["selection"] = json!([one.to_string()]);
            let project = &user.team().project;
            let peers = Remote { cancel: Default::default(), invite: &invite, store: &project.store, transferred: 0 }.presence(person).unwrap();
            if name == "PM" {
                assert!(peers.iter().any(|p| p["name"] == "Developer" && p["selection"][0] == one.to_string()));
            }
        }
        let host = &controller.teams[&app.session.ds().unwrap().uid];
        let mut desk = app.team_presence();
        desk["peer"] = json!(image_hash(b"designer"));
        let peers = Remote { cancel: Default::default(), invite: &invite, store: &host.project.store, transferred: 0 }.presence(desk).unwrap();
        assert_eq!(peers.len(), 2);
        eprintln!("QA TLS presence and shared projects · two peers visible");
        assert!(peers.iter().all(|p| p["role"] == "editor"));
        app.set_team_peers(peers);
        for _ in 0..4 {
            window.frame(&mut app, vec![]);
        }
        for name in ["Developer", "PM", "Online · Can edit"] {
            assert!(window.labels.contains_key(name), "Missing Share row {name}");
        }
        eprintln!("QA Share popup · one editor copy · two masked joins · both roles visible");
        drop(window);
        drop(controller);
        drop(app);
        let mut a = User::open(config, &root);
        assert_eq!(a.team().status, "paused");
        a.active().action(Action::AutoHost(true)).unwrap();
        a.edit(one, json!({"name":"ส่วนหัวใหม่"}));
        b.edit(one, json!({"opacity":0.75}));
        c.edit(two, json!({"name":"หน้าของทีม"}));
        figcraft_ui_egui::control::handle(&mut a.app, &a.ctx, "ui.codePreview", &json!({"op":"setHandoff","id":three,"ready":true})).unwrap();
        a.app.session.execute("file.save", &json!({})).unwrap();
        let handoff = a.doc().get(three).unwrap().plugin_data["figcraft.readySource"].clone();
        b.replace("โปรไฟล์ของฉัน", "หน้าของฉัน");
        c.replace("#5b6b82", "#5b6980");
        c.app.session.execute("comment.add", &json!({"x":40,"y":30,"text":"@Developer ตรวจหน้านี้ด้วย","author":"PM"})).unwrap();
        b.round(false);
        c.round(false);
        assert_eq!((b.team().status, c.team().status), ("offline", "offline"));
        let folder = c.root().to_owned();
        let cfg = c.config.clone();
        drop(c);
        let mut c = User::open(cfg, &folder);
        assert_eq!(c.doc().get(two).unwrap().name, "หน้าของทีม");
        c.round(true);
        assert_eq!(c.team().status, "offline");
        eprintln!("QA Offline edits persisted with host stopped and a guest restarted");
        let config = a.config.clone();
        drop(a);
        let mut a = User::open(config, &root);
        assert!(a.team().project.state.auto_host);
        let moved: IpAddr = "::1".parse().unwrap();
        let old_port = net::address(&invite).unwrap().port();
        let occupied = std::net::TcpListener::bind((moved, old_port)).unwrap();
        a.active().net.bind = Some(moved);
        let initial = a.round(true);
        assert_ne!(net::address(&a.team().project.state.invite).unwrap().port(), old_port);
        drop(occupied);
        eprintln!("QA moved address with occupied port recovered");
        assert_eq!(a.team().status, "hosting");
        let _service = publish(a.team().host.as_ref().unwrap());
        for u in [&mut b, &mut c] {
            u.active().next = Instant::now() + Duration::from_secs(90);
            u.active().net.simulate_sleep();
        }
        let delta = [initial, b.round(true), c.round(true), a.round(false), b.round(false)];
        for u in [&a, &b, &c] {
            assert_eq!(net::address(&u.team().project.state.invite).unwrap().ip(), moved);
            assert_eq!(net::team_key(&u.team().project.state.invite).unwrap(), net::team_key(&invite).unwrap());
            assert!(u.doc().comments.iter().any(|t| t.first.text == "@Developer ตรวจหน้านี้ด้วย"));
        }
        eprintln!("QA Sleep/wake + opted-in restart + Bonjour 127.0.0.1 to ::1 verified · offline @mention synced");
        eprintln!("QA delta bytes {delta:?}");
        assert!(delta.iter().all(|&d| d < 16 << 20));
        check_convergence(&mut a, &mut b, &mut c, [one, two, three], &start, &handoff);
        stress(&mut a, &mut b, &mut c, one, two, three);
        check_conflicts(&mut a, &mut b, &mut c, two, moved, &production);
        check_roles_and_restore(a, b, c, one, &production, &root);
    }

    #[test]
    fn production_three_profiles() {
        let Some(fixture) = std::env::var_os("FIGCRAFT_GOAL28_PROJECT") else { return };
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let config = base.join("Dev");
        let root = config.join("Designs/Original");
        copy_tree(Path::new(&fixture), &root);
        let mut app = app_at(&config, &root.join(ENTRY));
        let doc = app.session.doc().unwrap();
        let mut frames: Vec<_> = doc.nodes().filter(|n| n.plugin_data.contains_key("figcraft.codePreview")).map(|n| n.id).collect();
        frames.sort();
        assert_eq!(frames.len(), 485);
        let edit = frames[0];
        let ready = doc.nodes().find(|n| n.plugin_data.get("figcraft.codePreview").is_some_and(|s| s.contains("V2Desktop.dc.html"))).unwrap().id;
        let merge = std::env::var("FIGCRAFT_GOAL282_MERGE").ok();
        let mut repo = std::env::var_os("FIGCRAFT_GOAL28_REPO").map(PathBuf::from);
        let git = |dir: &Path, args: &[&str]| {
            assert!(std::process::Command::new("git").current_dir(dir).args(args).status().unwrap().success());
        };
        if merge.is_some() {
            git(&base, &["clone", "--no-local", "--branch", "main", "--", repo.as_ref().unwrap().to_str().unwrap(), "checkout"]);
            repo = Some(base.join("checkout"));
        }
        let request = |project: &Path, op: &str, key: &str, extra: serde_json::Value| {
            use std::io::Write;
            use std::process::{Command, Stdio};
            let mut child = Command::new("python3")
                .args(["-IB"])
                .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("preview/integration.py"))
                .current_dir("/")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut json = json!({"op":op,"root":project,"board":"V2Desktop.dc.html","ready":key});
            if project == root.as_path() {
                json["repo"] = json!(repo);
                json["path"] = json!("src/components/shared.tsx");
                json["component"] = json!("SharedPanel17");
            }
            json.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            child.stdin.take().unwrap().write_all(json.to_string().as_bytes()).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            let data: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert!(data["error"].is_null(), "{}", data["error"]);
            data
        };
        let opening = new_team(&config, Some(root.clone()), doc, LOCAL).unwrap();
        let guest = |name: &str, role| {
            let cfg = base.join(name);
            let copy = join(&cfg, opening.host.as_ref().unwrap().invite_for(role)).unwrap();
            User::open(cfg, &copy.project.root)
        };
        let mut designer = guest("Designer", Role::Editor);
        let mut pm = guest("PM", Role::Commenter);
        let mut controller = Controller::default();
        let uid = app.session.ds().unwrap().uid;
        controller.attach(&mut app, opening).unwrap();
        let mut dev = User { app, config, controller, uid, ctx: egui::Context::default() };
        dev.round(false);
        let linked = repo.is_some();
        if linked {
            request(&root, "link", "", json!({}));
            assert_eq!(request(&root, "map", "", json!({}))["count"], 6);
        } else {
            publish_preview(&root, "V2Desktop.dc.html", &cover(&root));
        }
        let manifest = fs::read(root.join(".figcraft-production/manifest.json")).unwrap();
        let images: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
        let keys =
            images["boards"].as_object().unwrap().values().map(|v| format!(".figcraft-production/{}.png", v.as_str().unwrap())).collect::<Vec<_>>();
        let name = keys[0].clone();
        let png = fs::read(root.join(&name)).unwrap();
        dev.round(true);
        for guest in [&mut designer, &mut pm] {
            guest.round(false);
            assert_eq!(fs::read(guest.root().join(".figcraft-production/manifest.json")).unwrap(), manifest);
            for path in &keys {
                assert_eq!(fs::read(guest.root().join(path)).unwrap(), fs::read(root.join(path)).unwrap());
            }
            assert!(!guest.root().join("link.json").exists());
        }
        assert!(pm.app.session.execute("node.set", &json!({"id":edit,"props":{"name":"blocked"}})).is_err());
        drop(dev.active().host.take());
        designer.edit(edit, json!({"name":"Designer change"}));
        dev.edit(edit, json!({"name":"Dev change"}));
        if linked && merge.is_none() {
            let path = designer.root().join("src/components/shared.tsx");
            let source = fs::read_to_string(&path).unwrap();
            let (a, b) = source.split_once("/* @component SharedPanel17 */").unwrap();
            fs::write(path, format!("{a}/* @component SharedPanel17 */{}", b.replacen("font-size: 24px", "font-size: 28px", 1))).unwrap();
        }
        figcraft_ui_egui::control::handle(&mut designer.app, &designer.ctx, "ui.codePreview", &json!({"op":"setHandoff","id":ready,"ready":true}))
            .unwrap();
        designer.app.session.execute("file.save", &json!({})).unwrap();
        let hash = designer.doc().get(ready).unwrap().plugin_data["figcraft.readySource"].clone();
        pm.app.session.execute("comment.add", &json!({"x":1,"y":2,"text":"Review production","author":"PM"})).unwrap();
        pm.app.session.execute("file.save", &json!({})).unwrap();
        designer.round(false);
        assert_eq!(designer.team().status, "offline");
        assert_eq!(fs::read(designer.root().join(&name)).unwrap(), png);
        dev.active().host = Some(resume(&dev.team().project, LOCAL).unwrap());
        dev.round(false);
        designer.round(false);
        assert_eq!(designer.team().status, "conflict");
        for conflict in designer.team().review.conflicts.clone() {
            designer.active().action(Action::Resolve(conflict.key, "mine".into())).unwrap();
        }
        designer.round(false);
        pm.round(false);
        dev.round(false);
        designer.round(false);
        for user in [&dev, &designer, &pm] {
            assert_eq!(user.doc().get(edit).unwrap().name, "Designer change");
            assert_eq!(user.doc().get(ready).unwrap().plugin_data["figcraft.readySource"], hash);
            assert_eq!(image_hash(&fs::read(user.root().join(".figcraft-ready").join(&hash).join("handoff.json")).unwrap()), hash);
            assert!(user.doc().comments.iter().any(|c| c.first.text == "Review production"));
        }
        if let Some(sha) = merge {
            assert!(sha.len() == 40 && sha.bytes().all(|c| c.is_ascii_hexdigit()));
            git(repo.as_ref().unwrap(), &["merge", "--ff-only", &sha]);
            let report = request(&root, "review", &hash, json!({}));
            let conflicts: Vec<_> = report["rows"].as_array().unwrap().iter().filter(|r| r["kind"] == "text" && r["conflict"] == true).collect();
            assert_eq!(conflicts.len(), 1);
            let conflict = conflicts[0];
            request(&root, "resolve", &hash, json!({"token":report["token"],"decision":{"id":conflict["id"],"choice":"code"}}));
            dev.round(false);
            designer.round(false);
            let manifest = fs::read(root.join(store::MANIFEST)).unwrap();
            assert_eq!(fs::read(designer.root().join(store::MANIFEST)).unwrap(), manifest);
            let published: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
            let update = &published["updates"][0];
            assert_eq!(update["ready"], hash);
            for key in ["field", "code", "design"] {
                assert!(update[key] == conflict[key]);
            }
            let path = "src/components/shared.tsx";
            let original = fs::read(designer.root().join(path)).unwrap();
            let mut previous = "pending";
            for (choice, status) in [
                ("keep", "kept"),
                ("undo", "pending"),
                ("update", "updated"),
                ("undo", "pending"),
                ("keep", "kept"),
                ("update", "updated"),
                ("undo", "kept"),
                ("undo", "pending"),
            ] {
                let result = request(designer.root(), "draft_choice", &hash, json!({"id":update["id"],"choice":choice,"previous":previous}));
                assert_eq!(result["status"], status);
                previous = status;
                let draft = fs::read(designer.root().join(path)).unwrap();
                assert_eq!(draft != original, choice == "update");
                designer.round(false);
                dev.round(false);
                assert!(fs::read(root.join(path)).unwrap() == draft);
                assert_eq!(dev.doc().get(ready).unwrap().plugin_data["figcraft.readySource"], hash);
            }
            eprintln!("Verified Keep Code, guest draft choices and undo across profiles");
        } else if linked {
            let report = request(&root, "review", &hash, json!({}));
            assert_eq!(report["reach"].as_array().unwrap().len(), 6);
            assert!(report["rows"].as_array().unwrap().iter().any(|r| r["safe"] == true && r["design"] == "28px"));
            eprintln!("Verified all six mapped renderings on two guests and read the Designer snapshot on Dev");
        }
        eprintln!("Verified 485 boards, auto-published preview, offline conflict resolution, Designer handoff and PM comment across three profiles");
    }

    fn open_fixture(config: &Path, fixture: &Path) -> PathBuf {
        if std::env::var_os("FIGCRAFT_TEST_PROJECT").as_deref() == Some(fixture.as_os_str()) {
            let mut app = FigApp::new(Session::empty(), Box::new(NoServices));
            app.set_design_folder(config.join("Designs"));
            let result =
                figcraft_ui_egui::control::handle(&mut app, &egui::Context::default(), "ui.codePreview", &json!({"op":"openReactProject"})).unwrap();
            assert_eq!(result["opened"], true);
            let path = app.session.ds().unwrap().path.as_deref().unwrap();
            let root = Path::new(path).parent().unwrap();
            assert_eq!(root.parent().unwrap(), config.join("Designs"));
            assert_ne!(root, fixture);
            assert!(!root.join(".git").exists() && !root.join(".env").exists());
            eprintln!("QA linked project opened as an isolated managed design");
            return root.to_owned();
        }
        let root = config.join("Designs").join("Original");
        copy_tree(fixture, &root);
        root
    }

    fn check_convergence(a: &mut User, b: &mut User, c: &mut User, [one, two, three]: [NodeId; 3], start: &store::Index, handoff: &str) {
        let merged = a.team().project.state.base.clone();
        for user in [&mut *a, &mut *b, &mut *c] {
            assert!(
                user.team().project.state.base.files == merged.files,
                "{} {} rev {} vs {} · {:?}",
                user.team().status,
                user.team().message,
                user.team().project.state.base.revision,
                merged.revision,
                user.team().review.conflicts.iter().map(|v| &v.label).collect::<Vec<_>>()
            );
            let doc = user.doc();
            assert_eq!(doc.nodes().filter(|n| n.plugin_data.contains_key("figcraft.codePreview")).count(), 485);
            assert_eq!(doc.pages.len(), 28);
            assert_eq!(doc.get(one).unwrap().name, "ส่วนหัวใหม่");
            assert_eq!(doc.get(one).unwrap().opacity, 0.75);
            assert_eq!(doc.get(two).unwrap().name, "หน้าของทีม");
            assert_eq!(doc.get(three).unwrap().plugin_data["figcraft.readySource"], handoff);
            assert_eq!(doc.get(three).unwrap().dev_status, figcraft_doc::DevStatus::ReadyForDev);
            assert_eq!(image_hash(&fs::read(user.root().join(".figcraft-ready").join(handoff).join("handoff.json")).unwrap()), handoff);
            let page = fs::read_to_string(user.root().join(PAGE)).unwrap();
            assert!(page.contains("หน้าของฉัน") && page.contains("#5b6980"));
            assert!(doc.validate().is_empty());
            let saved = app_at(&user.config, &user.root().join(ENTRY));
            assert_eq!(saved.session.doc().unwrap().get(one).unwrap().name, "ส่วนหัวใหม่");
            assert!(user.round(false) < 1024, "idle polls should carry no content");
        }
        let mut pages = 0;
        for (key, hash) in &merged.files {
            if key.starts_with('@') {
                continue;
            }
            for u in [&a, &b, &c] {
                assert_eq!(&image_hash(&fs::read(u.root().join(key)).unwrap()), hash);
            }
            if key.starts_with("src/pages/") {
                pages += 1;
                assert_eq!(start[key] != *hash, key == PAGE);
                println!("BOARD,{key},{hash},PASS,PASS,PASS");
            }
        }
        assert_eq!(pages, 485);
        if let Some(path) = std::env::var_os("FIGCRAFT_OFFLINE_QA_EXPORT") {
            let path = PathBuf::from(path);
            fs::create_dir(&path).unwrap();
            copy_tree(b.root(), &path);
        }
        eprintln!("QA 3 copies converged · revision {} · 485 React boards · 28 pages · frozen handoff verified", merged.revision);
    }

    fn check_conflicts(a: &mut User, b: &mut User, c: &mut User, two: NodeId, moved: IpAddr, production: &Path) {
        drop(a.active().host.take());
        b.edit(two, json!({"name":"งานของนักพัฒนา"}));
        c.edit(two, json!({"name":"งานของ PM"}));
        b.replace("หน้าของฉัน", "ทีมพัฒนา");
        c.replace("หน้าของฉัน", "ทีมผลิตภัณฑ์");
        a.active().host = Some(resume(&a.team().project, moved).unwrap());
        b.round(false);
        c.round(false);
        assert_eq!(c.team().status, "conflict");
        let picks = c.team().review.conflicts.clone();
        assert_eq!(picks.len(), 2);
        for p in picks {
            let pick = if p.key.starts_with("source/") { "mine" } else { "both" };
            c.active().action(Action::Resolve(p.key, pick.into())).unwrap();
        }
        c.round(false);
        assert_eq!(c.team().status, "synced");
        let version = c.team().project.state.history.last().unwrap().0.clone();
        a.round(false);
        b.round(false);
        for user in [&a, &b, &c] {
            assert_eq!(user.doc().get(two).unwrap().name, "งานของนักพัฒนา");
            assert!(fs::read_to_string(user.root().join(PAGE)).unwrap().contains("ทีมผลิตภัณฑ์"));
            assert!(user.team().project.state.base.files == a.team().project.state.base.files);
        }
        c.active().action(Action::Restore(version)).unwrap();
        c.round(false);
        assert_eq!(c.team().status, "paused");
        assert_eq!(c.doc().get(two).unwrap().name, "งานของ PM");
        assert!(a.round(false) < 1024);
        assert_eq!(a.doc().get(two).unwrap().name, "งานของนักพัฒนา");
        assert_eq!(fs::read_to_string(production.join("App.tsx")).unwrap(), "production sentinel");
        assert_eq!(fs::read_dir(production).unwrap().count(), 2);
        eprintln!("QA Native + React conflicts resolved · restored previous copy on PM device only");
    }

    fn check_member_access(a: &mut User, b: &mut User, c: &mut User, one: NodeId) {
        // Both originally joined on one editor link. One is still connected,
        // the other paused on a recovered local copy. Exercise the actual menu.
        let dev = b.team().member_id.clone();
        let pm_id = c.team().member_id.clone();
        assert_ne!(dev, pm_id);
        let old = a.team().host.as_ref().unwrap().invite_for(Role::Editor);
        a.round(false);
        let mut window = ShareWindow::open(&mut a.app);
        window.set_role(&mut a.app, &dev, "Can edit", "Can view", "viewer");
        a.controller.drive(&mut a.app, &a.ctx, a.config.clone());
        assert!(a.team().access_notice.starts_with("Access updated"), "{}", a.team().access_notice);
        b.round(false);
        assert_eq!(b.team().project.state.role, "viewer");
        assert!(b.app.session.execute("node.set", &json!({"id":one,"props":{"name":"Denied"}})).is_err());
        assert_eq!(c.team().project.state.role, "editor");
        assert!(join(&a.config.join("fresh-profile"), old.clone()).is_err());
        let role = |app: &FigApp, id: &str| app.ui.offline.members.iter().find(|m| m.id == id).unwrap().role.clone();
        assert_eq!(role(&a.app, &pm_id), "editor");
        assert_eq!(role(&a.app, &dev), "viewer");
        // Promote the same member on the same copy without a new invitation.
        a.active().action(Action::SetRole(dev.clone(), "editor".into())).unwrap();
        b.round(false);
        assert_eq!(b.team().project.state.role, "editor");
        assert!(b.app.session.execute("node.set", &json!({"id":one,"props":{"name":"Offline draft"}})).is_ok());
        b.app.session.execute("file.save", &json!({})).unwrap();
        a.active().action(Action::SetRole(dev.clone(), "viewer".into())).unwrap();
        let prev = b.team().project.state.history.len();
        b.round(false);
        assert_eq!(b.team().project.state.role, "viewer");
        assert!(b.team().project.state.history.len() > prev);
        assert_eq!(b.doc().get(one).unwrap().name, a.doc().get(one).unwrap().name);
        let (key, _) = b.team().project.state.history.last().unwrap();
        let saved: store::Index = b.team().project.store.load(&format!("{key}.json")).unwrap();
        assert_eq!(b.team().project.store.document(&saved).unwrap().get(one).unwrap().name, "Offline draft");
        a.active().action(Action::SetRole(pm_id.clone(), "commenter".into())).unwrap();
        c.active().action(Action::Resume).unwrap();
        c.round(false);
        assert_eq!(c.team().project.state.role, "commenter");
        assert!(c.active().action(Action::SetRole(dev.clone(), "editor".into())).is_err());
        assert_eq!(role(&a.app, &dev), "viewer");
        assert!(b.team().project.state.base.files == a.team().project.state.base.files);
        assert!(c.team().project.state.base.files == a.team().project.state.base.files);
        assert_eq!(b.team().member_id, dev);
        assert_eq!(c.team().member_id, pm_id);
        eprintln!(
            "QA Share per-person · same edit link · Viewer/Editor/Viewer + offline PM to Commenter · old link denied · unsent draft recoverable"
        );
        drop(window);
        let fresh = a.team().host.as_ref().unwrap().invite_for(Role::Viewer);
        let original = net::team_key(&b.team().project.state.invite).unwrap();
        b.active().action(Action::Join(fresh)).unwrap();
        b.round(false);
        assert!(net::team_key(&b.team().project.state.invite).unwrap() == original);
        assert_eq!(b.team().project.state.role, "viewer");
    }

    fn rejoin(user: &mut User, link: String, role: &str) {
        let root = user.root().to_owned();
        let id = user.team().member_id.clone();
        // Keep an already cancelled worker alive through the first
        // Reconnect click, even on a machine that finishes scans quickly.
        assert!(user.team().work.is_none());
        let (tx, rx) = std::sync::mpsc::channel();
        user.active().work = Some(Work {
            cancel: Default::default(),
            snapshot: user.app.session.ds().unwrap().doc.clone(),
            result: std::thread::spawn(move || {
                let _ = rx.recv();
                Err("cancelled".into())
            }),
        });
        user.team().work.as_ref().unwrap().cancel.cancel();
        user.app.ui.offline.draft = link;
        let mut popup = ShareWindow::open(&mut user.app);
        assert!(popup.labels.contains_key("Access removed"));
        popup.click(&mut user.app, "Reconnect");
        assert!(matches!(user.app.ui.offline.actions.front(), Some(Action::Join(_))));
        user.controller.drive(&mut user.app, &user.ctx, user.config.clone());
        assert!(matches!(user.app.ui.offline.actions.front(), Some(Action::Join(_))));
        tx.send(()).unwrap();
        user.drive_until(|t| t.status == "synced" && t.work.is_none() && t.saving.is_none());
        assert_eq!(user.team().status, "synced");
        assert_eq!(user.team().project.state.role, role);
        assert_eq!(user.team().member_id, id);
        assert_eq!(user.root(), root);
        assert!(!user.team().project.state.rejoining);
    }

    #[test]
    fn reconnect_once_while_cancelled_work_drains_restores_old_copy_and_notice() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let mut doc = Document::new("Design");
        doc.create(doc.first_page().unwrap(), NodeKind::Frame, "Cover", 0., 0., 120., 80.).unwrap();
        let host = new_team(&base.join("host"), None, &doc, LOCAL).unwrap();
        let mut owner = Team::new(host.project, host.host);
        let cfg = base.join("user");
        let saved = join(&cfg, owner.host.as_ref().unwrap().invite_for(Role::Editor)).unwrap().project;
        // Older local copies were created without a thumbnail.
        fs::write(saved.root.join(ENTRY), saved.store.archive(&saved.state.base.files).unwrap()).unwrap();
        let mut user = User::open(cfg, &saved.root);
        let id = user.team().member_id.clone();
        owner.action(Action::Remove(id.clone())).unwrap();
        let mut panel = Panel::default();
        owner.show(&mut panel);
        assert!(panel.access_notice.starts_with("Access removed"));
        user.drive_until(|t| t.status == "removed" && t.work.is_none());
        rejoin(&mut user, owner.host.as_ref().unwrap().invite_for(Role::Editor), "editor");
        assert_eq!(user.team().member_id, id);
        assert_eq!(user.team().project.state.role, "editor");
        assert_eq!(user.root(), saved.root);
        owner.show(&mut panel);
        assert!(panel.access_notice.is_empty());
        assert!(panel.members.iter().any(|m| m.id == id));
        assert_eq!(image_hash(&cover(user.root())), image_hash(&cover(&owner.project.root)));
    }

    fn online_removal(a: &mut User, b: &mut User, c: &mut User, one: NodeId) {
        let dev = b.team().member_id.clone();
        let owner = a.team().member_id.clone();
        assert!(c.active().action(Action::Remove(dev.clone())).is_err());
        assert!(a.active().action(Action::Remove(owner)).is_err());
        a.active().action(Action::SetRole(dev.clone(), "editor".into())).unwrap();
        b.round(false);
        assert_eq!(b.team().project.state.role, "editor");
        a.round(false);
        let old = a.team().host.as_ref().unwrap().invite_for(Role::Editor);
        let mut window = ShareWindow::open(&mut a.app);
        window.open_role(&mut a.app, &dev, "Can edit");
        window.click(&mut a.app, "Remove access");
        assert!(a.app.ui.offline.actions.is_empty());
        assert!(window.labels.contains_key("Cancel"));
        window.click(&mut a.app, "Remove access");
        assert!(matches!(a.app.ui.offline.actions.front(),Some(Action::Remove(id)) if id==&dev));
        a.controller.drive(&mut a.app, &a.ctx, a.config.clone());
        assert!(a.team().access_notice.starts_with("Access removed"), "{}", a.team().access_notice);
        assert!(!a.app.ui.offline.members.iter().any(|m| m.id == dev));
        assert!(a.app.ui.offline.members.iter().any(|m| m.id == c.team().member_id));
        // Keep the next document poll in the future. A live heartbeat alone
        // must stop this member, including when there is no document change.
        b.active().next = Instant::now() + Duration::from_secs(180);
        b.drive_until(|t| t.status == "removed");
        assert!(b.team().project.state.paused);
        assert!(b.app.session.execute("node.set", &json!({"id":one,"props":{"name":"Blocked"}})).is_err());
        assert!(join(&b.config, old.clone()).is_err());
        assert!(join(&a.config.join("late-profile"), old).is_err());
        c.app.session.execute("comment.add", &json!({"x":1,"y":2,"text":"PM stays connected","author":"PM"})).unwrap();
        c.round(false);
        a.round(false);
        let sees = |u: &User| u.doc().comments.iter().any(|t| t.first.text == "PM stays connected");
        assert!(sees(a) && sees(c) && !sees(b));
        rejoin(b, a.team().host.as_ref().unwrap().invite_for(Role::Editor), "editor");
        a.controller.drive(&mut a.app, &a.ctx, a.config.clone());
        assert!(a.app.ui.offline.access_notice.is_empty());
        assert!(a.app.ui.offline.members.iter().any(|m| m.id == dev && m.role == "editor"));
        assert_eq!(image_hash(&cover(b.root())), image_hash(&cover(a.root())));
        let expected = &a.team().project.state.base.files;
        assert!(b.team().project.state.base.files == *expected);
        let mut checked = 0;
        for (path, hash) in expected.iter().filter(|(k, _)| k.starts_with("src/pages/") && k.ends_with(".tsx")) {
            for user in [&*a, &*b, &*c] {
                assert_eq!(image_hash(&fs::read(user.root().join(path)).unwrap()), *hash);
            }
            checked += 1;
        }
        assert_eq!(checked, 485);
        eprintln!("QA editor rejoined on first click during cancellation · notice cleared · covers match · 485 TSX files verified");
        assert!(sees(b));
        b.edit(one, json!({"name":"Reinvited editor"}));
        b.round(false);
        a.round(false);
        c.round(false);
        assert_eq!(c.doc().get(one).unwrap().name, "Reinvited editor");
        eprintln!("QA online removal · confirmed in Share · heartbeat stopped · PM kept syncing · old links denied · editor rejoined and published");
    }

    fn offline_removal(a: &mut User, b: &mut User, c: &mut User, one: NodeId) {
        let dev = b.team().member_id.clone();
        b.active().action(Action::Disconnect).unwrap();
        b.edit(one, json!({"name":"Unshared offline draft"}));
        b.replace("ทีมผลิตภัณฑ์", "ร่างออฟไลน์");
        let old = a.team().host.as_ref().unwrap().invite_for(Role::Editor);
        a.active().action(Action::Remove(dev.clone())).unwrap();
        assert!(a.team().access_notice.starts_with("Access removed"));
        a.edit(one, json!({"name":"Only on team"}));
        a.round(false);
        c.round(false);
        assert_eq!(c.doc().get(one).unwrap().name, "Only on team");
        b.active().action(Action::Resume).unwrap();
        b.drive_until(|t| t.status == "removed" && t.work.is_none());
        assert_eq!(b.doc().get(one).unwrap().name, "Unshared offline draft");
        assert!(fs::read_to_string(b.root().join(PAGE)).unwrap().contains("ร่างออฟไลน์"));
        assert!(!fs::read_to_string(a.root().join(PAGE)).unwrap().contains("ร่างออฟไลน์"));
        *b = User::open(b.config.clone(), b.root());
        assert_eq!(b.team().status, "removed");
        assert!(b.active().action(Action::Sync).is_err());
        b.active().action(Action::Join(old)).unwrap();
        b.drive_until(|t| t.status == "removed" && t.work.is_none());
        rejoin(b, a.team().host.as_ref().unwrap().invite_for(Role::Viewer), "viewer");
        assert!(b.app.session.execute("comment.add", &json!({"x":1,"y":2,"text":"denied"})).is_err());
        let (key, _) = b.team().project.state.history.last().unwrap();
        let local: store::Index = b.team().project.store.load(&format!("{key}.json")).unwrap();
        assert_eq!(b.team().project.store.document(&local).unwrap().get(one).unwrap().name, "Unshared offline draft");
        assert!(String::from_utf8(b.team().project.store.get(&local[PAGE]).unwrap()).unwrap().contains("ร่างออฟไลน์"));
        a.round(false);
        c.round(false);
        let expected = &a.team().project.state.base.files;
        for user in [&*a, &*b, &*c] {
            assert!(user.team().project.state.base.files == *expected);
            assert_eq!(user.doc().get(one).unwrap().name, "Only on team");
            assert_eq!(user.doc().pages.len(), 28);
            assert_eq!(user.doc().nodes().filter(|n| n.plugin_data.contains_key("figcraft.codePreview")).count(), 485);
        }
        let mut count = 0;
        for (path, hash) in expected.iter().filter(|(k, _)| k.starts_with("src/pages/")) {
            for user in [&*a, &*b, &*c] {
                assert_eq!(image_hash(&fs::read(user.root().join(path)).unwrap()), *hash);
            }
            println!("REJOIN,{path},{hash},PASS,PASS,PASS");
            count += 1;
        }
        assert_eq!(count, 485);
        eprintln!(
            "QA offline removal · local Native and TSX drafts safe after restart · old link denied · viewer rejoined · 485 boards synced across all three"
        );
    }

    fn check_roles_and_restore(mut a: User, mut b: User, mut c: User, one: NodeId, production: &Path, root: &Path) {
        check_member_access(&mut a, &mut b, &mut c, one);
        online_removal(&mut a, &mut b, &mut c, one);
        offline_removal(&mut a, &mut b, &mut c, one);
        let pm_config = c.config.clone();
        let dev_config = b.config.clone();
        drop(c);
        drop(b);
        let surface = |config: PathBuf, role: Role| {
            let copy = join(&config, a.team().host.as_ref().unwrap().invite_for(role)).unwrap();
            let user = User::open(config, &copy.project.root);
            assert_eq!(user.doc().nodes().filter(|n| n.plugin_data.contains_key("figcraft.codePreview")).count(), 485);
            user
        };
        let mut viewer = surface(dev_config, Role::Viewer);
        let mut pm = surface(pm_config, Role::Commenter);
        assert_eq!(pm.team().project.state.role, "commenter");
        assert_eq!(viewer.team().project.state.role, "viewer");
        for user in [&mut viewer, &mut pm] {
            assert!(user.app.session.execute("node.set", &json!({"id":one,"props":{"name":"Blocked"}})).is_err());
        }
        assert!(viewer.app.session.execute("comment.add", &json!({"x":1,"y":2,"text":"blocked"})).is_err());
        pm.app.session.execute("comment.add", &json!({"x":3,"y":4,"text":"@Designer พร้อมแล้ว","author":"PM"})).unwrap();
        pm.round(false);
        a.round(false);
        viewer.round(false);
        for user in [&a, &pm, &viewer] {
            assert!(user.doc().comments.iter().any(|t| t.first.text == "@Designer พร้อมแล้ว"));
        }
        eprintln!("QA 485 boards · editor, commenter and viewer · restricted updates rejected");
        let recover = a.team().project.state.history.last().unwrap().0.clone();
        a.active().action(Action::Disconnect).unwrap();
        a.active().net.no_route = true;
        a.active().action(Action::Restore(recover)).unwrap();
        a.round(false);
        assert_eq!(a.team().status, "paused");
        assert!(a.team().host.is_none());
        assert_eq!(a.team().transferred, 0);
        eprintln!("QA host restored from local history offline, no network transfer");
        let config = a.config.clone();
        drop(a);
        let closed = User::open(config, root);
        assert_eq!(closed.team().status, "paused");
        assert!(closed.team().host.is_none());
        assert_eq!(fs::read_to_string(production.join("App.tsx")).unwrap(), "production sentinel");
        assert_eq!(fs::read_dir(production).unwrap().count(), 2);
        eprintln!("QA explicit Disconnect overrides auto-host after reopen");
    }

    fn stress(a: &mut User, b: &mut User, c: &mut User, one: NodeId, two: NodeId, three: NodeId) {
        // A second managed copy with the same source ID must freeze its own CSS.
        let other = b.config.join("Designs").join("Second");
        copy_tree(b.root(), &other);
        let css = "src/styles/tokens.css";
        let original = fs::read(b.root().join(css)).unwrap();
        fs::write(other.join(css), b"/* isolated copy */").unwrap();
        let mut app = app_at(&b.config, &b.root().join(ENTRY));
        for root in [b.root(), &other] {
            if root == other {
                app.session.execute("file.open", &json!({"path":root.join(ENTRY)})).unwrap();
            }
            figcraft_ui_egui::control::handle(&mut app, &b.ctx, "ui.codePreview", &json!({"op":"setHandoff","id":three,"ready":true})).unwrap();
            let hash = &app.session.doc().unwrap().get(three).unwrap().plugin_data["figcraft.readySource"];
            let frozen = fs::read(root.join(".figcraft-ready").join(hash).join(css)).unwrap();
            assert_eq!(frozen, fs::read(root.join(css)).unwrap());
        }
        assert_eq!(fs::read(b.root().join(css)).unwrap(), original);
        drop(app);
        eprintln!("QA two managed copies with the same ID have separate handoffs");

        // Edit after the worker published, before the UI observes its reply.
        let new = b.app.session.execute("frame.create", &json!({"x":0,"y":0,"width":20,"height":20,"name":"Retry proof"})).unwrap();
        let id = NodeId(new["id"].as_u64().unwrap());
        b.app.session.execute("file.save", &json!({})).unwrap();
        let snapshot = b.app.session.ds().unwrap().doc.clone();
        let ctx = b.ctx.clone();
        b.active().launch(snapshot, &ctx);
        let start = Instant::now();
        while !b.team().work.as_ref().unwrap().result.is_finished() {
            assert!(start.elapsed().as_secs() < 120);
            std::thread::sleep(Duration::from_millis(10));
        }
        b.edit(id, json!({"name":"Retry proof final"}));
        b.drive_until(|t| t.work.is_none());
        assert!(b.team().message.starts_with("Retry:"));
        // Lose even the client's local confirmation, then restart the guest.
        // A different writer advances the host before the original writer returns.
        fs::remove_file(b.team().project.store.0.join("confirmed.json")).unwrap();
        c.edit(one, json!({"opacity":0.65}));
        c.round(false);
        let config = b.config.clone();
        let path = b.root().to_owned();
        *b = User::open(config, &path);
        b.round(false);
        a.round(false);
        c.round(false);
        for u in [&*a, &*b, &*c] {
            assert_eq!(u.doc().nodes().filter(|n| n.name.starts_with("Retry proof")).count(), 1);
            assert_eq!(u.doc().get(id).unwrap().name, "Retry proof final");
            assert_eq!(u.doc().get(one).unwrap().opacity, 0.65);
        }
        eprintln!("QA late local edit, lost receipt, competing advance and guest restart kept exactly one new frame");

        // Cancel before the worker can contact the host, then verify the server revision.
        let before = a.team().project.state.base.revision;
        b.edit(two, json!({"name":"Paused draft"}));
        let snapshot = b.app.session.ds().unwrap().doc.clone();
        let ctx = b.ctx.clone();
        b.active().launch(snapshot, &ctx);
        b.active().action(Action::Disconnect).unwrap();
        b.drive_until(|t| t.work.is_none());
        a.round(false);
        assert_eq!(a.team().project.state.base.revision, before);
        assert_ne!(a.doc().get(two).unwrap().name, "Paused draft");
        b.active().action(Action::Resume).unwrap();
        b.round(false);
        a.round(false);
        c.round(false);
        assert_eq!(a.doc().get(two).unwrap().name, "Paused draft");
        eprintln!("QA disconnect during a scan prevented publication until Resume");

        // Two designers change opposite parts of a decimal on the same line.
        let path = |u: &User| u.root().join(css);
        let css_value = |width: &str| {
            let mut data = original.clone();
            data.extend_from_slice(format!("\n.card{{width:{width}px}}").as_bytes());
            data
        };
        fs::write(path(a), css_value("10.5")).unwrap();
        a.round(false);
        b.round(false);
        c.round(false);
        fs::write(path(b), css_value("20.5")).unwrap();
        fs::write(path(c), css_value("10.8")).unwrap();
        b.round(false);
        c.round(false);
        assert_eq!(c.team().status, "conflict");
        assert_eq!(c.team().review.conflicts.len(), 1);
        c.active().action(Action::Resolve(format!("source/{css}"), "team".into())).unwrap();
        c.round(false);
        a.round(false);
        for u in [&*a, &*b, &*c] {
            assert_eq!(fs::read(path(u)).unwrap(), css_value("20.5"));
        }
        fs::write(path(a), &original).unwrap();
        a.app.session.execute("edit.delete", &json!({"ids":[id]})).unwrap();
        a.round(false);
        b.round(false);
        c.round(false);
        eprintln!("QA decimal conflict blocked the invented third width and respected Team");

        // No private route: force auto-host to fail, make an unsaved native edit
        // during the network retry delay, and reopen it from disk.
        a.active().host.take().unwrap().close_and_wait();
        a.active().net.no_route = true;
        a.active().next = Instant::now();
        a.drive_until(|t| t.status == "offline");
        a.active().next = Instant::now() + Duration::from_secs(90);
        a.active().next_save = Instant::now();
        a.app.session.execute("node.set", &json!({"id":one,"props":{"opacity":0.75}})).unwrap();
        a.drive_until(|t| t.saving.is_none());
        let disk = app_at(&a.config, &a.root().join(ENTRY));
        assert_eq!(disk.session.doc().unwrap().get(one).unwrap().opacity, 0.75);
        assert!(a.team().host.is_none());
        a.active().net.no_route = false;
        a.active().net.simulate_sleep();
        a.round(true);
        b.round(false);
        c.round(false);
        for u in [&*a, &*b, &*c] {
            assert!(u.team().project.state.base.files == a.team().project.state.base.files);
            assert_eq!(u.doc().nodes().filter(|n| n.plugin_data.contains_key("figcraft.codePreview")).count(), 485);
            assert!(!u.doc().contains(id));
            assert_eq!(u.doc().get(one).unwrap().opacity, 0.75);
            assert!(u.doc().validate().is_empty());
        }
        eprintln!("QA host autosaved offline, woke, and all 485 linked boards converged");
    }
}

#[test]
fn accepted_push_survives_lost_reply_and_host_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let doc = Document::new("Design");
    let mut first = new_team(&root.join("host"), None, &doc, LOCAL).unwrap();
    assert!(resume(&first.project, LOCAL).is_err(), "the same on-disk team cannot have two hosts");
    let mut guest = join(&root.join("guest"), first.project.state.invite.clone()).unwrap().project;
    let mut local = doc.clone();
    let page = local.first_page().unwrap();
    let id = local.create(page, NodeKind::Frame, "One", 0., 0., 100., 100.).unwrap();
    let capture = |doc: &Document| Scan::capture(&guest.store, &guest.root, doc, None, true).unwrap();
    let cancel = net::Cancellation::default();
    let published = guest.sync(&local, capture(&local), Review::default(), None, &cancel).unwrap();
    assert_eq!(published.head.revision, 2);
    // Lose the acknowledgement before the client commits it. The host accepts
    // another writer's unrelated change, then restarts from the saved ledger.
    fs::remove_file(guest.store.0.join("confirmed.json")).unwrap();
    let mut other = local.clone();
    other.get_mut(page).unwrap().name = "Other".into();
    let mut remote = Remote { cancel: Default::default(), store: &guest.store, invite: &guest.state.invite, transferred: 0 };
    let latest = remote.push(published.head.clone(), capture(&other).files).unwrap();
    assert!(!remote.accepted(&Head { revision: 2, files: guest.state.base.files.clone() }, &latest).unwrap());
    first.host.take().unwrap().close_and_wait();
    let host = resume(&first.project, LOCAL).unwrap();
    guest.state.invite = host.invite();
    local.get_mut(id).unwrap().name = "Updated".into();
    let retry = guest.sync(&local, capture(&local), Review::default(), None, &cancel).unwrap();
    assert!(retry.review.conflicts.is_empty());
    let candidate = retry.doc.unwrap();
    assert_eq!(candidate.get(page).unwrap().children, vec![id]);
    assert_eq!(candidate.get(id).unwrap().name, "Updated");
    assert_eq!(candidate.get(page).unwrap().name, "Other");
    assert_eq!(retry.publish_from.unwrap().revision, latest.revision);
    let ledger: Head = first.project.store.load("head.json").unwrap();
    assert_eq!(ledger.revision, latest.revision, "a staged merge must not escape before local validation");
}

#[test]
fn disconnect_cancels_before_poll_and_keeps_the_copy_paused() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let doc = Document::new("Local");
    let owner = new_team(&dir.join("host"), None, &doc, LOCAL).unwrap();
    let config = dir.join("guest");
    let guest = join(&config, owner.project.state.invite.clone()).unwrap();
    let mut team = Team::new(guest.project, None);
    let project = team.project.clone();
    let snapshot = Arc::new(doc);
    let mut changed = (*snapshot).clone();
    changed.get_mut(changed.first_page().unwrap()).unwrap().name = "Private".into();
    let scan = Scan::capture(&project.store, &project.root, &changed, None, true).unwrap();
    let cancel = net::Cancellation::default();
    let worker = cancel.clone();
    let (go, wait) = std::sync::mpsc::channel();
    team.work = Some(Work {
        snapshot,
        cancel,
        result: std::thread::spawn(move || {
            wait.recv().unwrap();
            network::synchronize(project, &changed, scan, Review::default(), None, &worker)
        }),
    });
    team.action(Action::Disconnect).unwrap();
    let work = team.work.take().unwrap();
    go.send(()).unwrap();
    assert!(work.result.join().unwrap().is_err());
    let state: State = team.project.store.load("state.json").unwrap();
    assert!(state.paused);
    let ledger: Head = owner.project.store.load("head.json").unwrap();
    assert_eq!(ledger.revision, 1);
}

#[test]
fn host_can_save_and_restore_while_no_route_is_available() {
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().canonicalize().unwrap();
    let doc = Document::new("Local");
    let page = doc.first_page().unwrap();
    let mut owner = new_team(&config, None, &doc, LOCAL).unwrap();
    owner.host.take().unwrap().close_and_wait();
    let files = owner.project.state.base.files.clone();
    owner.project.state.auto_host = true;
    owner.project.checkpoint(&files, "Original").unwrap();
    let version = owner.project.state.history[0].0.clone();
    let path = owner.project.root.join(ENTRY);
    let mut app = app_at(&config, &path);
    let uid = app.session.ds().unwrap().uid;
    let mut ctl = Controller::default();
    ctl.switch(&mut app, &config, uid).unwrap();
    ctl.teams.get_mut(&uid).unwrap().net.no_route = true;
    let ctx = egui::Context::default();
    ctl.drive(&mut app, &ctx, config.clone());
    assert_eq!(ctl.teams[&uid].status, "offline");
    assert!(!ctl.teams[&uid].message.contains("Saved locally"));
    app.session.execute("node.set", &json!({"id":page,"props":{"name":"Offline"}})).unwrap();
    let drive = |ctl: &mut Controller, app: &mut FigApp| {
        let start = Instant::now();
        loop {
            ctl.drive(app, &ctx, config.clone());
            let team = &ctl.teams[&uid];
            assert!(start.elapsed().as_secs() < 30 && team.status != "error", "{}", team.message);
            if team.work.is_none() && team.saving.is_none() && team.restore.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    drive(&mut ctl, &mut app);
    assert_eq!(app_at(&config, &path).session.doc().unwrap().get(page).unwrap().name, "Offline");
    let team = ctl.teams.get_mut(&uid).unwrap();
    team.action(Action::Disconnect).unwrap();
    team.action(Action::Restore(version)).unwrap();
    drive(&mut ctl, &mut app);
    assert_eq!(ctl.teams[&uid].status, "paused");
    assert!(ctl.teams[&uid].host.is_none());
    assert_eq!(app_at(&config, &path).session.doc().unwrap().get(page).unwrap().name, doc.get(page).unwrap().name);
}

#[test]
fn changed_access_survives_restart_and_is_checked_on_direct_upload() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut doc = Document::new("Design");
    let frame = doc.create(doc.first_page().unwrap(), NodeKind::Frame, "Before", 0., 0., 100., 100.).unwrap();
    let mut first = new_team(&root.join("host"), None, &doc, LOCAL).unwrap();
    let guest = join(&root.join("guest"), first.project.state.invite.clone()).unwrap().project;
    let id = image_hash(credential(&guest.store).unwrap().as_bytes());
    first.host.as_ref().unwrap().change(&id, "viewer").unwrap();
    first.host.take().unwrap().close_and_wait();
    let host = resume(&first.project, LOCAL).unwrap();
    let active = host.invite();
    let mut client = Remote { cancel: Default::default(), store: &guest.store, invite: &active, transferred: 0 };
    let (head, role) = client.fetch(&guest.state.base).unwrap();
    assert_eq!(role, "viewer");
    let role = client.pulse(json!({"name":"Renamed","peer":"spoof","role":"editor"})).unwrap().role;
    assert_eq!(role, "viewer");
    doc.get_mut(frame).unwrap().name = "Direct change".into();
    let mut files = head.files.clone();
    guest.store.capture_doc(&doc, &mut files).unwrap();
    assert_eq!(client.push(head.clone(), files.clone()).err().as_deref(), Some("Access denied"));
    assert!(join(&root.join("new"), active.clone()).is_err());
    let fresh = host.invite_for(Role::Editor);
    assert_eq!(join(&root.join("new"), fresh.clone()).unwrap().project.state.role, "editor");
    assert_eq!(join(&root.join("guest"), fresh.clone()).unwrap().project.state.role, "viewer");
    client.invite = &fresh;
    assert_eq!(client.fetch(&head).unwrap().1, "viewer");
    assert_eq!(client.push(head.clone(), files.clone()).err().as_deref(), Some("Access denied"));
    host.change(&id, "editor").unwrap();
    assert!(client.push(head, files).is_ok());
}

#[test]
fn saved_copy_can_enroll_after_missing_the_upgrade_while_offline() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let first = new_team(&root.join("host"), None, &Document::new("Design"), LOCAL).unwrap();
    let host = first.host.as_ref().unwrap();
    let config = root.join("guest");
    let guest = join(&config, host.invite()).unwrap().project;
    let id = image_hash(credential(&guest.store).unwrap().as_bytes());
    host.change(&id, "viewer").unwrap();
    // Reproduce an older saved copy without a profile key by moving only
    // its saved state to a new, empty profile.
    let other = root.join("legacy");
    let copy = profile(&other, "Designs").unwrap().join(guest.root.file_name().unwrap());
    let store = Store::open(private(&other, &copy).unwrap()).unwrap();
    store.save("state.json", &guest.state).unwrap();
    let legacy = join(&other, host.invite_for(Role::Editor)).unwrap().project;
    assert_eq!(legacy.root, copy);
    assert!(legacy.state.invite == host.invite());
    let mut client = Remote { cancel: Default::default(), store: &legacy.store, invite: &legacy.state.invite, transferred: 0 };
    assert_eq!(client.fetch(&legacy.state.base).unwrap().1, "editor");
}

fn publish_preview(root: &Path, board: &str, data: &[u8]) -> String {
    directory(&root.join(store::MIRROR)).unwrap();
    let hash = image_hash(data);
    let name = format!("{}{hash}.png", store::MIRROR);
    write(&root.join(&name), data).unwrap();
    let manifest = json!({"version":1,"boards":{(board):hash}});
    write(&root.join(store::MANIFEST), manifest.to_string().as_bytes()).unwrap();
    name
}

#[test]
fn production_is_host_only_and_excludes_private_files() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let mut doc = Document::new("Design");
    doc.create(doc.first_page().unwrap(), NodeKind::Frame, "Board", 0., 0., 100., 100.).unwrap();
    let host = new_team(&base.join("dev"), None, &doc, LOCAL).unwrap();
    let owner = &host.project;
    let png = cover(&owner.root);
    let name = publish_preview(&owner.root, "Board.html", &png);
    let unrelated = format!("{}{}.png", store::MIRROR, image_hash(b"unrelated"));
    fs::write(owner.root.join(&unrelated), b"unrelated").unwrap();
    let scan = || Scan::capture(&owner.store, &owner.root, &doc, None, false);
    let round = owner.sync(&doc, scan().unwrap(), Review::default(), None, &Default::default()).unwrap();
    assert!(round.head.files.contains_key(&name));
    let manifest = json!({"version":1, "boards":{"Board.html":image_hash(&png)}, "updates":[{
        "id":image_hash(b"choice"), "board":"Board.html", "component":"Panel", "ready":image_hash(b"snapshot"),
        "field":[0,"style","font-size"], "label":"Title", "design":"28px", "code":"24px", "reach":["Board.html"]
    }]});
    for role in [Role::Editor, Role::Commenter] {
        let invite = host.host.as_ref().unwrap().invite_for(role);
        let guest = join(&base.join(format!("{role:?}")), invite).unwrap().project;
        assert_eq!(fs::read(guest.root.join(&name)).unwrap(), png);
        let mut forged = round.head.files.clone();
        forged.insert(store::MANIFEST.into(), guest.store.put(manifest.to_string().as_bytes()).unwrap());
        assert!(!guest.root.join(&unrelated).exists());
        let mut client = Remote { cancel: Default::default(), store: &guest.store, invite: &guest.state.invite, transferred: 0 };
        assert_eq!(client.push(round.head.clone(), forged).err().unwrap(), "Access denied");
        let mut deleted = round.head.files.clone();
        deleted.retain(|k, _| !k.starts_with(store::MIRROR));
        assert_eq!(client.push(round.head.clone(), deleted).err().unwrap(), "Access denied");
        fs::remove_file(guest.root.join(store::MANIFEST)).unwrap();
        fs::remove_file(guest.root.join(&name)).unwrap();
        let local = Scan::capture(&guest.store, &guest.root, &doc, None, true).unwrap();
        let restored = guest.sync(&doc, local, Review::default(), None, &Default::default()).unwrap();
        assert_eq!(restored.head.files, round.head.files);
        guest.install(&restored.before.files, &restored.head.files).unwrap();
        assert_eq!(fs::read(guest.root.join(&name)).unwrap(), png);
    }
    fs::write(owner.root.join(store::MANIFEST), manifest.to_string()).unwrap();
    assert!(scan().is_ok());
    for (key, value) in [
        ("repo", json!("private")),
        ("field", json!([0, "attribute", "href"])),
        ("code", json!("x".repeat(501))),
        ("ready", json!("../snapshot")),
        ("reach", json!(["Board.html", "Unknown.html"])),
        ("component", json!("../Panel")),
    ] {
        let mut invalid = manifest.clone();
        invalid["updates"][0][key] = value;
        fs::write(owner.root.join(store::MANIFEST), invalid.to_string()).unwrap();
        assert!(scan().is_err(), "{key}");
    }
    fs::write(owner.root.join(store::MANIFEST), manifest.to_string()).unwrap();
    fs::write(owner.root.join(&name), b"invalid").unwrap();
    assert!(scan().is_err());
    publish_preview(&owner.root, "../Private.html", &png);
    assert!(scan().is_err());
    fs::write(owner.root.join(store::MANIFEST), br#"{"version":1,"boards":{},"repo":"private"}"#).unwrap();
    assert!(scan().is_err());
}

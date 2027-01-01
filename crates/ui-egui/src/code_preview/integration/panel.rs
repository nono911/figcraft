//! Keep Git, review decisions and trusted script execution in Dev Mode.
use super::{
    Action::{Primary, Secondary},
    BTreeSet, Context, FigApp, Sheet, State, TextureHandle, Value, json, owner, studio, tr, workspace,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use egui::Ui;

fn texture(ctx: &Context, data: &[u8]) -> Result<TextureHandle, String> {
    preview_texture(ctx, data, u32::MAX)
}

pub(super) fn preview_texture(ctx: &Context, data: &[u8], side: u32) -> Result<TextureHandle, String> {
    Ok(ctx.load_texture("review", preview_image(data, side)?, egui::TextureOptions::LINEAR))
}

pub(super) fn preview_image(data: &[u8], side: u32) -> Result<egui::ColorImage, String> {
    let reader = image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Png);
    let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
    if u64::from(w) * u64::from(h) > 24_000_000 {
        return Err(tr("Preview exceeds the image limit.").into());
    }
    let image = image::load_from_memory_with_format(data, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    let image = if w.max(h) > side { image.thumbnail(side, side) } else { image }.into_rgba8();
    let (w, h) = image.dimensions();
    Ok(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], image.as_raw()))
}

fn picture(ui: &mut Ui, image: &TextureHandle, label: &str) {
    let width = ui.available_width().min(image.size_vec2().x);
    let shown = ui.image((image.id(), image.size_vec2() * (width / image.size_vec2().x)));
    crate::a11y::image(&shown, label);
}

fn viewer(app: &mut FigApp, ui: &mut Ui, state: &mut State) -> Result<(), String> {
    let s = &mut state.sheet;
    let hash =
        state.production[&s.board].as_str().filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())).ok_or("Preview unavailable")?;
    ui.strong(&s.board);
    ui.small(tr("Read-only reference · Mapped components on the linked design"));
    if s.textures.is_empty() {
        let png = workspace::read(&state.root, &format!(".figcraft-production/{hash}.png"), 16 << 20)?;
        if figcraft_format::image_hash(&png) != hash {
            return Err(tr("Waiting for a verified production preview.").into());
        }
        s.textures.push(texture(ui.ctx(), &png)?);
        s.png = png;
    }
    if !app.session.tool.dev_mode
        && app.session.active_read_only().is_none()
        && app.ui.view_only.is_none()
        && Secondary.button(ui, tr("Place a reference image beside my draft")).clicked()
        && let Some(bounds) = s.frame.and_then(|id| app.session.doc().ok()?.world_bounds(id))
    {
        app.try_run_user("image.place", json!({"data":STANDARD.encode(&s.png),"x":bounds.x1+64.0,"y":bounds.y0})).map_err(|e| e.to_string())?;
        s.show = false;
    }
    if let Some(t) = s.textures.first() {
        picture(ui, t, tr("Production preview"));
    }
    Ok(())
}

fn field(ui: &mut Ui, label: &str, value: &mut String) {
    let title = ui.label(tr(label));
    ui.add(egui::TextEdit::singleline(value).desired_width(ui.available_width())).labelled_by(title.id);
}

fn conflict(ui: &mut Ui, row: &Value, id: &str, manual: &mut Option<String>, value: &mut String) -> Option<Value> {
    let resolution = match row["resolution"].as_str() {
        Some("design") => Some("Kept design"),
        Some("code") => Some("Kept code"),
        Some("manual") => Some("Resolved manually"),
        _ => None,
    };
    if let Some(label) = resolution {
        ui.strong(tr(label));
        ui.label(format!("{} · {}", tr("Proposed value"), row["proposed"].as_str().unwrap_or("—")));
        return Secondary.button(ui, tr("Reopen conflict")).clicked().then(|| json!({"id":id,"choice":"reopen"}));
    }
    if row["merged"] == true {
        ui.strong(tr("Manual resolution merged"));
        return None;
    }
    if row["conflict"] == true {
        ui.strong(tr("Conflict"));
    }
    if row["resolvable"] != true || row["conflict"] != true {
        if row["safe"] != true {
            ui.label(tr("Manual code review required."));
        }
        return None;
    }
    ui.small(tr("Resolving leaves the draft and main unchanged. Approve selected edits separately."));
    ui.add_space(6.);
    let mut decision = None;
    let edit = ui
        .horizontal_wrapped(|ui| {
            if Secondary.button(ui, tr("Keep Design")).clicked() {
                decision = Some(json!({"id":id,"choice":"design"}));
            }
            if Secondary.button(ui, tr("Keep Code")).clicked() {
                decision = Some(json!({"id":id,"choice":"code"}));
            }
            Secondary.button(ui, tr("Resolve manually"))
        })
        .inner;
    if edit.clicked() && manual.as_deref() != Some(id) {
        *manual = Some(id.to_owned());
        *value = row["design"].as_str().unwrap_or_default().to_owned();
    }
    if manual.as_deref() == Some(id) {
        let title = ui.label(tr("Manual value"));
        let input = ui.add(egui::TextEdit::singleline(value).id_salt(id).desired_width(ui.available_width())).labelled_by(title.id);
        if edit.clicked() {
            input.request_focus();
        }
        ui.horizontal_wrapped(|ui| {
            if Primary.button(ui, tr("Apply resolution")).clicked() {
                decision = Some(json!({"id":id,"choice":"manual","value":value}));
            }
            if Secondary.button(ui, tr("Cancel")).clicked() {
                *manual = None;
                edit.request_focus();
            }
        });
    }
    decision
}

fn changes(ui: &mut Ui, s: &mut Sheet) -> Option<Value> {
    let rows = s.data["rows"].as_array()?;
    ui.separator();
    let reach = s.data["reach"].as_array().map_or(0, Vec::len);
    ui.collapsing(format!("{} · {reach}", tr("Affected artboards")), |ui| {
        if let Some(items) = s.data["reach"].as_array() {
            for item in items {
                ui.label(item.as_str().unwrap_or_default());
            }
        }
    });
    if rows.is_empty() {
        ui.label(tr("No component differences in this handoff."));
        return None;
    }
    ui.small(tr("Only selected visual edits will be staged. Layout, behavior and conflicts may require manual work."));
    for row in rows {
        let Some(id) = row["id"].as_str() else { continue };
        let decision = ui
            .group(|ui| {
                let mut checked = s.checked.contains(id);
                let title = format!("{}  ·  {}", row["label"].as_str().unwrap_or_default(), row["risk"].as_str().unwrap_or_default());
                if ui.add_enabled(row["safe"] == true, egui::Checkbox::new(&mut checked, title)).changed() {
                    if checked {
                        s.checked.insert(id.to_owned());
                    } else {
                        s.checked.remove(id);
                    }
                    s.confirm = false;
                }
                ui.columns(3, |cols| {
                    for (col, (key, label)) in cols.iter_mut().zip([("before", "Last sync"), ("design", "Ready for Dev"), ("code", "Current main")]) {
                        col.small(tr(label));
                        col.label(row[key].as_str().unwrap_or("—"));
                    }
                });
                ui.small(row["reason"].as_str().unwrap_or_default());
                ui.push_id(id, |ui| conflict(ui, row, id, &mut s.manual, &mut s.value)).inner
            })
            .inner;
        if decision.is_some() {
            return decision;
        }
    }
    None
}

fn prepared(ui: &mut Ui, s: &mut Sheet) -> Option<&'static str> {
    let p = &s.data["prepared"];
    let branch = p["branch"].as_str()?;
    ui.separator();
    ui.heading(tr("Review staged changes"));
    ui.monospace(branch);
    ui.small(p["path"].as_str().unwrap_or_default());
    let visual = &p["visual"];
    if s.textures.is_empty()
        && let Some(images) = visual["images"].as_array()
    {
        for image in images {
            if let Ok(data) = STANDARD.decode(image.as_str().unwrap_or_default())
                && let Ok(t) = texture(ui.ctx(), &data)
            {
                s.textures.push(t);
            }
        }
    }
    if s.textures.len() != 3 {
        ui.label(tr("Preview unavailable. Prepare again."));
        return None;
    }
    ui.columns(3, |cols| {
        for ((col, image), label) in cols.iter_mut().zip(&s.textures).zip(["Production", "Proposed", "Pixel difference"]) {
            col.strong(tr(label));
            picture(col, image, tr(label));
        }
    });
    ui.small(format!("{} · {}", tr("Changed pixels"), visual["changedPixels"]));
    ui.collapsing(tr("Code diff"), |ui| {
        egui::ScrollArea::both().max_height(260.0).show(ui, |ui| {
            ui.monospace(p["diff"].as_str().unwrap_or_default());
        });
    });
    if let Some(url) = p["pr"]["url"].as_str() {
        ui.label(url);
        return None;
    }
    let staged: BTreeSet<_> = p["ids"].as_array()?.iter().filter_map(Value::as_str).map(str::to_owned).collect();
    if staged != s.checked {
        ui.label(tr("Selection changed. Prepare a fresh worktree."));
        return None;
    }
    if let Some(checks) = p["checks"]["results"].as_array() {
        if checks.is_empty() {
            ui.label(tr("No supported checks found. PR blocked."));
        }
        for row in checks {
            ui.label(format!("{} · {} {}", row["name"].as_str()?, row["status"].as_str()?, row["output"].as_str()?));
        }
    }
    ui.small(tr("This runs the checkout’s npm scripts locally. Continue only for a trusted project."));
    if Secondary.button(ui, tr("Run trusted project checks")).clicked() {
        return Some("checks");
    }
    if p["checks"]["passed"] == true {
        if let Some(origin) = p["origin"].as_str().filter(|s| !s.is_empty()) {
            ui.monospace(origin);
            ui.checkbox(&mut s.confirm, tr("I reviewed the preview, diff and destination. Push this branch and open a PR to main."));
            if Primary.enabled(ui, tr("Create pull request"), s.confirm).clicked() {
                return Some("publish");
            }
        } else {
            ui.label(tr("A matching GitHub origin is required to publish."));
        }
    }
    None
}

fn developer(app: &mut FigApp, ui: &mut Ui, state: &mut State) -> Option<&'static str> {
    let s = &mut state.sheet;
    ui.strong(&s.board);
    if !state.linked {
        ui.label(tr("Link a trusted local checkout. Only this machine stores the path. Mapped production previews will be visible to your team."));
        if Secondary.button(ui, tr("Choose repository…")).clicked() {
            let uid = state.uid;
            app.pick_folder(tr("Choose repository"), move |app, path| {
                if owner(app) && studio::repository_allowed(app) && app.ui.code_preview.integration.uid == uid {
                    app.ui.code_preview.integration.sheet.repo = Some(path);
                }
            });
        }
        if let Some(path) = &s.repo {
            ui.monospace(path.display().to_string());
            if Primary.button(ui, tr("Link local main")).clicked() {
                return Some("link");
            }
        }
        return None;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Local main"));
        ui.monospace(s.data["sha"].as_str().and_then(|v| v.get(..8)).unwrap_or_default());
        ui.small(tr("Auto-sync while open"));
    });
    let mut op = None;
    ui.collapsing(tr("Repository settings"), |ui| {
        ui.monospace(s.data["repo"].as_str().unwrap_or_default());
        ui.small(tr("Disconnecting stops updates. Existing snapshots and worktrees are retained."));
        if Secondary.button(ui, tr("Disconnect repository")).clicked() {
            op = Some("unlink");
        }
    });
    let names = s.data["components"].as_array()?;
    if names.is_empty() {
        ui.label(tr("This board has no mapped shared React definitions."));
        return op;
    }
    ui.separator();
    let mut component = s.component.clone();
    egui::ComboBox::from_label(tr("Design component")).selected_text(&component).show_ui(ui, |ui| {
        for name in names.iter().filter_map(Value::as_str) {
            ui.selectable_value(&mut component, name.to_owned(), name);
        }
    });
    if s.component != component {
        s.component = component;
        s.manual = None;
        s.checked.clear();
        s.confirm = false;
        for key in ["token", "rows", "prepared", "advice"] {
            s.data[key] = Value::Null;
        }
    }
    if let Some(path) = s.data["mappings"][&s.component].as_str() {
        ui.monospace(path);
        if Secondary.button(ui, tr("Remove mapping")).clicked() {
            return Some("unmap");
        }
    } else {
        field(ui, "Component file relative to repository", &mut s.path);
        if Primary.button(ui, tr("Map and share production previews")).clicked() {
            return Some("map");
        }
        return op;
    }
    if !state.ready.contains_key(&s.board) {
        ui.label(tr("Waiting for the designer to mark this frame Ready for Dev."));
        return op;
    }
    if Secondary.button(ui, tr("Compare approved design with main")).clicked() {
        s.manual = None;
        return Some("review");
    }
    if let Some(decision) = changes(ui, s) {
        s.decision = decision;
        return Some("resolve");
    }
    if s.data["rows"].as_array().is_some_and(|items| !items.is_empty()) {
        if Primary.enabled(ui, tr("Approve selection and prepare worktree"), !s.checked.is_empty()).clicked() {
            return Some("prepare");
        }
        ui.separator();
        if Secondary.button(ui, tr("Ask Codex · Send counts only")).clicked() {
            return Some("advise");
        }
        if let Some(text) = s.data["advice"].as_str() {
            ui.label(text);
        }
        field(ui, "Request changes from the designer", &mut s.message);
        if Secondary.enabled(ui, tr("Post comment on frame"), !s.message.trim().is_empty()).clicked()
            && let Some(b) = s.frame.and_then(|id| app.session.doc().ok()?.world_bounds(id))
        {
            match app.try_run_user("comment.add", json!({"x":b.x0+8.0,"y":b.y0+8.0,"anchor":true,"text":s.message.trim()})) {
                Ok(_) => {
                    s.message.clear();
                    app.toast(tr("Comment added"));
                }
                Err(e) => state.error = e.to_string(),
            }
        }
        if let Some(action) = prepared(ui, s) {
            return Some(action);
        }
    }
    op
}

pub(super) fn window(app: &mut FigApp, ctx: &Context, state: &mut State) {
    let mut open = true;
    let label = if state.sheet.viewer { "Production preview" } else { "Design review" };
    egui::Window::new(tr(label)).id(egui::Id::unique("design_review")).open(&mut open).default_width(680.0).default_height(620.0).vscroll(true).show(
        ctx,
        |ui| {
            if !state.error.is_empty() {
                ui.label(&state.error);
            }
            if state.sheet.viewer {
                if let Err(e) = viewer(app, ui, state) {
                    ui.label(e);
                }
            } else if state.job.is_some() && !state.polling {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("Checking project…"));
                });
            } else if let Some(op) = ui.add_enabled_ui(state.job.is_none(), |ui| developer(app, ui, state)).inner {
                state.action(ctx, op);
            }
        },
    );
    if !open {
        state.sheet = Sheet::default();
    }
}

//! Studio-only update coordinator. Networking and verification stay off the egui thread.
//! A scheduled install is consumed by the normal, guarded application shutdown hook.
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{self, Receiver},
};
use std::time::Duration;
use studio_update::{
    feed::{self, Release},
    install,
};

enum Stage {
    Idle,
    Checking,
    Downloading(Release),
    Ready(Release, PathBuf),
    Current,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Plan {
    Later,
    OnQuit,
    Restart,
    Rollback,
}

pub(super) struct Studio {
    version: &'static str,
    target: Option<PathBuf>,
    dir: Option<PathBuf>,
    beta: bool,
    automatic: bool,
    open: bool,
    requested: bool,
    notify: bool,
    confirm: bool,
    backup: bool,
    outcome: Option<String>,
    stage: Stage,
    plan: Plan,
    rx: Option<Receiver<Stage>>,
    progress: Arc<AtomicU64>,
}

impl Studio {
    pub(super) fn new(version: &'static str, config: Option<PathBuf>) -> Self {
        let target = std::env::current_exe().ok().and_then(|exe| {
            if !exe.ends_with("Contents/MacOS/FigCraftStudio") {
                return None;
            }
            exe.ancestors().nth(3).filter(|p| p.extension().is_some_and(|ext| ext == "app")).map(PathBuf::from)
        });
        let backup = target.as_deref().is_some_and(install::has_backup);
        let dir = config.map(|p| p.join("StudioUpdates"));
        let settings: serde_json::Value = dir
            .as_ref()
            .and_then(|d| fs::read(d.join("settings.json")).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let outcome = dir.as_ref().and_then(|d| {
            let path = d.join("last-result.txt");
            let text = fs::read_to_string(&path).ok()?;
            let _ = fs::remove_file(path);
            // A different installation or a manual rollback can share this profile.
            if text.starts_with("Installed Studio ") && text != format!("Installed Studio {version}.") {
                return None;
            }
            Some(text)
        });
        let open = outcome.as_ref().is_some_and(|s| s.starts_with("Update failed"));
        Self {
            version,
            target,
            dir,
            beta: settings["beta"].as_bool().unwrap_or(false),
            automatic: settings["automatic"].as_bool().unwrap_or(true),
            open,
            requested: false,
            notify: false,
            confirm: false,
            backup,
            outcome,
            stage: Stage::Idle,
            plan: Plan::Later,
            rx: None,
            progress: Arc::default(),
        }
    }

    fn save(&mut self) {
        if let Some(dir) = &self.dir {
            let data = serde_json::json!({"beta":self.beta, "automatic":self.automatic});
            if let Err(e) = fs::create_dir_all(dir).and_then(|_| fs::write(dir.join("settings.json"), data.to_string())) {
                self.outcome = Some(format!("Could not save settings: {e}"));
            }
        }
    }

    pub(super) fn request(&mut self) {
        self.open = true;
        if self.rx.is_none() && !matches!(self.stage, Stage::Ready(..)) {
            self.requested = true;
        }
    }

    fn check(&mut self, ctx: &egui::Context) {
        let Some(dir) = self.dir.clone() else {
            self.stage = Stage::Failed("Updates need a writable Studio profile.".into());
            return;
        };
        if self.target.as_ref().is_none_or(|app| !app.join("Contents/MacOS/studio-update").is_file()) {
            self.stage = Stage::Failed("Updates require the installed Studio app bundle.".into());
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.stage = Stage::Checking;
        self.progress.store(0, Ordering::Relaxed);
        let (current, beta, progress, ctx) = (self.version, self.beta, self.progress.clone(), ctx.clone());
        let worker = std::thread::Builder::new().name("studio-release".into()).spawn(move || {
            let result = feed::check(current, beta).and_then(|release| {
                let Some(release) = release else { return Ok(Stage::Current) };
                tx.send(Stage::Downloading(release.clone())).map_err(|e| e.to_string())?;
                ctx.request_repaint();
                let file = feed::download(&release, &dir, |bytes| progress.store(bytes, Ordering::Relaxed))?;
                Ok(Stage::Ready(release, file))
            });
            let _ = tx.send(result.unwrap_or_else(Stage::Failed));
            ctx.request_repaint();
        });
        if let Err(error) = worker {
            self.rx = None;
            self.stage = Stage::Failed(error.to_string());
        }
    }

    pub(super) fn tick(&mut self, ctx: &egui::Context, startup: bool) {
        let manual = std::mem::take(&mut self.requested);
        if (manual || (startup && self.automatic && !self.open)) && self.rx.is_none() {
            self.notify = !manual;
            self.check(ctx);
        }
        while let Some(rx) = &self.rx {
            self.stage = match rx.try_recv() {
                Ok(stage) => stage,
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(180));
                    break;
                }
                Err(mpsc::TryRecvError::Disconnected) => Stage::Failed("The update check was interrupted.".into()),
            };
            if matches!(self.stage, Stage::Ready(..)) && self.notify {
                self.open = true;
            }
            if !matches!(self.stage, Stage::Downloading(_)) {
                self.rx = None;
            }
        }
    }

    fn status(&self, ui: &mut egui::Ui) {
        match &self.stage {
            Stage::Idle => {
                ui.label("Check GitHub for new Studio releases.");
            }
            Stage::Checking => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Checking for updates…");
                });
            }
            Stage::Failed(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            Stage::Current => {
                ui.strong("You’re up to date");
            }
            Stage::Ready(release, _) | Stage::Downloading(release) => {
                let ready = matches!(self.stage, Stage::Ready(..));
                ui.strong(format!("Studio {} {}", release.version, if ready { "is ready" } else { "is downloading" }));
                if !ready {
                    let value = self.progress.load(Ordering::Relaxed) as f32 / release.size.max(1) as f32;
                    ui.add(egui::ProgressBar::new(value).show_percentage());
                }
                if !release.notes.trim().is_empty() {
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().max_height(118.0).show(ui, |ui| {
                        ui.add(egui::Label::new(release.notes.chars().take(3200).collect::<String>()).wrap());
                    });
                }
                ui.hyperlink_to("View release on GitHub", format!("https://github.com/nono911/figcraft/releases/tag/v{}", release.version));
            }
        }
    }

    fn actions(&mut self, ui: &mut egui::Ui, clean: bool) {
        if !clean && (self.backup || matches!(self.stage, Stage::Ready(..))) {
            ui.label("Save your work and finish any agent task before restarting.");
        }
        if self.confirm {
            ui.label("Restore the previous app and restart? Your files and settings will stay in place.");
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    self.confirm = false;
                }
                if ui.add_enabled(clean, egui::Button::new("Restore and restart")).clicked() {
                    self.plan = Plan::Rollback;
                }
            });
        } else if self.plan == Plan::OnQuit {
            ui.horizontal(|ui| {
                ui.label("Will install when you quit.");
                if ui.button("Cancel update").clicked() {
                    self.plan = Plan::Later;
                }
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                if matches!(self.stage, Stage::Ready(..)) {
                    if ui.add_enabled(clean, egui::Button::new("Restart and update")).clicked() {
                        self.plan = Plan::Restart;
                    }
                    if ui.button("Install on quit").clicked() {
                        self.plan = Plan::OnQuit;
                    }
                } else if ui.add_enabled(self.rx.is_none(), egui::Button::new("Check again")).clicked() {
                    self.requested = true;
                }
                if self.backup && ui.add_enabled(self.rx.is_none(), egui::Button::new("Restore previous…")).clicked() {
                    self.confirm = true;
                }
            });
        }
        if matches!(self.plan, Plan::Restart | Plan::Rollback) {
            self.open = false;
            self.confirm = false;
            ui.ctx().send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, clean: bool) {
        if !self.open {
            return;
        }
        let mut visible = true;
        egui::Window::new("Studio updates")
            .open(&mut visible)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(390.0);
                ui.horizontal(|ui| {
                    ui.weak(format!("Installed  {}", self.version));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(self.rx.is_none() && self.plan == Plan::Later && !self.confirm, |ui| {
                            let old = self.beta;
                            ui.selectable_value(&mut self.beta, true, "Beta");
                            ui.selectable_value(&mut self.beta, false, "Stable");
                            if self.beta != old {
                                self.save();
                                self.stage = Stage::Idle;
                                self.requested = true;
                            }
                        });
                    });
                });
                ui.separator();
                if let Some(message) = &self.outcome {
                    ui.label(message);
                }
                self.status(ui);
                ui.add_space(8.0);
                if ui.checkbox(&mut self.automatic, "Check and download at startup").changed() {
                    self.save();
                }
                ui.separator();
                self.actions(ui, clean);
            });
        if !visible || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.open = false;
            self.notify = false;
            self.confirm = false;
        }
    }

    pub(super) fn on_exit(&mut self) {
        if self.plan == Plan::Later {
            return;
        }
        if let Err(e) = self.launch_helper() {
            log::error!("Studio update: {e}");
            if let Some(dir) = &self.dir {
                let _ = fs::write(dir.join("last-result.txt"), format!("Update failed: {e}"));
            }
        }
    }

    fn launch_helper(&mut self) -> Result<(), String> {
        let app = self.target.as_ref().ok_or("No Studio bundle")?;
        let dir = self.dir.as_ref().ok_or("No Studio profile")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut command = Command::new(app.join("Contents/MacOS/studio-update"));
        command.arg("after-exit").arg(app).arg(dir).arg(std::process::id().to_string()).arg(self.version);
        match std::mem::replace(&mut self.plan, Plan::Later) {
            Plan::Rollback => {
                command.arg("rollback");
            }
            plan @ (Plan::Restart | Plan::OnQuit) => {
                let Stage::Ready(release, archive) = &self.stage else { return Err("Download is incomplete".into()) };
                command.arg(if plan == Plan::Restart { "restart" } else { "on-quit" }).arg(archive).arg(&release.sha256).arg(&release.version);
            }
            Plan::Later => return Ok(()),
        }
        command.current_dir("/").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
}

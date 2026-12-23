//! A renderer lives only as long as its Present tab is on screen. No browser debugging
//! port, filesystem URL or network listener is exposed to the imported page.
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};

use base64::{Engine, engine::general_purpose::STANDARD};
use egui::{ColorImage, Context};
use serde_json::Value;

pub(super) struct Frame {
    pub data: Value,
    pub pixels: Option<ColorImage>,
    pub clipboard: bool,
}

pub(super) struct Worker {
    pub requests: SyncSender<Value>,
    pub frames: Receiver<Result<Frame, String>>,
    child: Option<Child>,
    repository: bool,
}

pub(super) fn python() -> PathBuf {
    if let Some(path) = std::env::var_os("FIGCRAFT_PREVIEW_PYTHON") {
        return PathBuf::from(path);
    }
    let framework = PathBuf::from("/Library/Frameworks/Python.framework/Versions/3.13/bin/python3");
    if framework.is_file() { framework } else { PathBuf::from("/opt/homebrew/bin/python3") }
}

pub(super) fn helper() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if let Some(contents) = exe.parent().and_then(|p| p.parent())
        && contents.file_name().is_some_and(|s| s == "Contents")
    {
        let script = contents.join("Resources/preview/preview.py");
        if script.is_file() {
            return Ok(script);
        }
        return Err("Preview runtime is missing from the app.".to_owned());
    }
    Ok(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/figcraft/preview/preview.py"))
}

impl Worker {
    pub fn start(ctx: &Context) -> Result<Self, String> {
        Self::start_mode(ctx, false)
    }

    pub fn start_repository(ctx: &Context) -> Result<Self, String> {
        Self::start_mode(ctx, true)
    }

    fn start_mode(ctx: &Context, repository: bool) -> Result<Self, String> {
        let mut cmd = Command::new(python());
        cmd.arg("-I").arg("-u").arg(helper()?).current_dir("/").env_clear().env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin");
        for key in ["HOME", "TMPDIR", "LANG", "PLAYWRIGHT_BROWSERS_PATH"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("Could not start preview. Check Python and Playwright. {e}"))?;
        let mut input = child.stdin.take().ok_or("Runtime input unavailable")?;
        let mut output = BufReader::new(child.stdout.take().ok_or("Runtime output unavailable")?);
        let (requests, rx) = mpsc::sync_channel::<Value>(64);
        let (tx, frames) = mpsc::sync_channel(2);
        let wake = ctx.clone();
        std::thread::spawn(move || {
            while let Ok(request) = rx.recv() {
                let reply = (|| {
                    serde_json::to_writer(&mut input, &request).map_err(|e| e.to_string())?;
                    input.write_all(b"\n").and_then(|()| input.flush()).map_err(|e| e.to_string())?;
                    let mut line = String::new();
                    output.by_ref().take(24 * 1024 * 1024).read_line(&mut line).map_err(|e| e.to_string())?;
                    if !line.ends_with('\n') {
                        return Err("Renderer unavailable. Check Python, Playwright and Chromium, then retry.".into());
                    }
                    let data: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
                    let pixels = if let Some(png) = data["png"].as_str().filter(|s| !s.is_empty()) {
                        let bytes = STANDARD.decode(png).map_err(|e| e.to_string())?;
                        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?.into_rgba8();
                        Some(ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw()))
                    } else {
                        None
                    };
                    Ok(Frame { data, pixels, clipboard: matches!(request["op"].as_str(), Some("copy" | "cut")) })
                })();
                let end = reply.is_err();
                if tx.send(reply).is_err() {
                    break;
                }
                wake.request_repaint();
                if end {
                    break;
                }
            }
        });
        Ok(Self { requests, frames, child: Some(child), repository })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.requests.try_send(serde_json::json!({"op":"close"}));
        if let Some(mut child) = self.child.take() {
            let repository = self.repository;
            std::thread::spawn(move || {
                if repository {
                    // The helper owns the dev server. Let it finish the request and
                    // tear down the server on close or EOF.
                    let _ = child.wait();
                    return;
                }
                for _ in 0..30 {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }
}

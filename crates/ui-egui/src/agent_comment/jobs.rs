//! The planner sees only the selected element. Only the local renderer
//! receives a path, revision and target ID, all supplied by the editor.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use figcraft_agent::{ApiKind, Provider};
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Job {
    Inspect,
    Plan,
    Preview,
    Apply,
    Undo,
}
pub(super) struct Task {
    pub kind: Job,
    rx: Receiver<Result<Value, String>>,
    cancel: Arc<AtomicBool>,
}

pub(super) fn run(plan: bool, request: Value) -> Result<Value, String> {
    let mut cmd = crate::code_preview::comment_process(plan)?;
    let mut paths: Vec<PathBuf> =
        ["/usr/bin", "/bin", "/usr/sbin", "/sbin", "/opt/homebrew/bin", "/usr/local/bin"].iter().map(PathBuf::from).collect();
    if let Some(home) = std::env::var_os("HOME") {
        paths.insert(0, PathBuf::from(home).join(".local/bin"));
    }
    cmd.current_dir("/").env_clear().env("PATH", std::env::join_paths(paths).map_err(|e| e.to_string())?);
    for k in ["HOME", "TMPDIR", "LANG", "PLAYWRIGHT_BROWSERS_PATH"] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    let error = tr("Agent unavailable. Try again.");
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| error)?;
    let input = child.stdin.take().ok_or(error)?;
    let written = serde_json::to_writer(input, &request);
    let result = child.wait_with_output().map_err(|_| error)?;
    if written.is_err() || !result.status.success() || result.stdout.len() > 32 << 20 {
        return Err(error.into());
    }
    let reply: Value = serde_json::from_slice(&result.stdout).map_err(|_| error)?;
    if let Some(e) = reply["error"].as_str() {
        return Err(e.to_owned());
    }
    Ok(reply)
}

/// Resolve the selection at send time. An invalid saved index is not permission to use another account.
pub(super) fn selected(app: &FigApp) -> Option<&Provider> {
    let settings = &app.chat.agents;
    settings.providers.get(settings.active).filter(|p| p.ready())
}

pub(super) fn label(p: &Provider) -> String {
    let model = if p.model.is_empty() { tr("Default model") } else { &p.model };
    format!("{} · {}", p.name, model)
}

// Credentials, endpoints, chat history and local paths never enter the planner helper.
fn routed(mut request: Value, p: &Provider) -> Value {
    request["provider"] = json!(match p.kind {
        ApiKind::ClaudeCode => "claudeCode",
        ApiKind::Codex => "codex",
        ApiKind::OpenCode => "openCode",
        ApiKind::OpenAiCompletions | ApiKind::AnthropicMessages => "api",
    });
    request["model"] = json!(p.model);
    if p.kind == ApiKind::Codex
        && let Some(effort) = p.reasoning.effort()
    {
        request["effort"] = json!(effort);
    }
    request
}

fn propose(request: Value, p: &Provider, cancel: &Arc<AtomicBool>) -> Result<Value, String> {
    let mut input = routed(request, p);
    if p.kind.is_cli() {
        return run(true, input);
    }
    let error = tr("The selected model could not complete this edit. Check Agent settings.");
    input["phase"] = json!("prepare");
    let prepared = run(true, input.clone())?;
    let system = prepared["system"].as_str().ok_or(error)?;
    let prompt = prepared["prompt"].as_str().ok_or(error)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(error.into());
    }
    // Use the panel's own no-tool HTTP adapter. Never surface an endpoint's raw error.
    let reply = figcraft_agent::complete(p, system, prompt, cancel).map_err(|_| error)?;
    if reply.len() > 16384 || cancel.load(Ordering::Relaxed) {
        return Err(error.into());
    }
    input["phase"] = json!("validate");
    input["answer"] = json!(reply);
    run(true, input)
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Task {
    fn spawn(ctx: &Context, kind: Job, work: impl FnOnce(&Arc<AtomicBool>) -> Result<Value, String> + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work(&flag));
            ctx.request_repaint();
        });
        Self { kind, rx, cancel }
    }
    pub fn start(ctx: &Context, kind: Job, request: Value) -> Self {
        debug_assert!(kind != Job::Plan);
        Self::spawn(ctx, kind, move |_| run(false, request))
    }
    pub fn submit(ctx: &Context, request: Value, provider: Provider) -> Self {
        Self::spawn(ctx, Job::Plan, move |cancel| propose(request, &provider, cancel))
    }
    pub fn poll(&self) -> Option<Result<Value, String>> {
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(tr("Agent unavailable. Try again.").into())),
        }
    }
}

pub(super) fn plan(target: &Value, prompt: &str) -> Value {
    let style: serde_json::Map<_, _> = target["style"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| {
            target["allowed"].as_array().is_some_and(|a| a.iter().any(|x| x == k.as_str())) && v.as_str().is_some_and(|s| s.chars().count() <= 64)
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    json!({"prompt":prompt.trim(),"target":{
        "label":target["label"].as_str().unwrap_or_default().chars().take(256).collect::<String>(),
        "text":target["text"].as_str().unwrap_or_default().chars().take(1000).collect::<String>(),
        "style":style,"allowed":target["allowed"]
    }})
}

pub(super) fn pictures(ctx: &Context, result: &Value) -> Result<[egui::TextureHandle; 2], String> {
    let load = |name: &str| {
        let error = tr("Agent unavailable. Try again.");
        let data = STANDARD.decode(result[name].as_str().ok_or(error)?).map_err(|_| error)?;
        crate::code_preview::integration::comment_image(ctx, &data)
    };
    Ok([load("before")?, load("after")?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planner_receives_only_the_public_routing_fields() {
        for (kind, code) in [
            (ApiKind::Codex, "codex"),
            (ApiKind::OpenCode, "openCode"),
            (ApiKind::ClaudeCode, "claudeCode"),
            (ApiKind::OpenAiCompletions, "api"),
            (ApiKind::AnthropicMessages, "api"),
        ] {
            let mut provider = Provider::new("private name", kind, "private url");
            provider.api_key = "private key".into();
            provider.model = "model-id".into();
            provider.reasoning = figcraft_agent::config::Reasoning::Low;
            let mut expected = json!({"provider":code,"model":"model-id"});
            if kind == ApiKind::Codex {
                expected["effort"] = json!("low");
            }
            assert_eq!(routed(json!({}), &provider), expected);
        }
    }

    #[test]
    #[ignore = "requires local Python preview helpers and loopback networking"]
    fn api_comments_use_the_selected_endpoint_without_tools() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        for kind in [ApiKind::OpenAiCompletions, ApiKind::AnthropicMessages] {
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut p = Provider::new("Local", kind, &format!("http://{}/v1", server.local_addr().unwrap()));
            p.model = "chosen-model".into();
            p.api_key = "test-key".into();
            let handler = std::thread::spawn(move || {
                let (mut socket, _) = server.accept().unwrap();
                socket.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                let mut input = BufReader::new(&socket);
                let mut size = 0;
                for line in input.by_ref().lines() {
                    let line = line.unwrap().to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(n) = line.strip_prefix("content-length:") {
                        size = n.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; size];
                input.read_exact(&mut body).unwrap();
                let data: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(data["model"], "chosen-model");
                assert!(data.get("tools").is_none_or(|v| v == &json!([])));
                let proposal = json!({"scope":"ask","complete":true,"width":"300px"}).to_string();
                let stream = if kind == ApiKind::OpenAiCompletions {
                    let event = json!({"choices":[{"index":0,"delta":{"content":proposal},"finish_reason":"stop"}]});
                    format!("data: {event}\n\ndata: [DONE]\n\n")
                } else {
                    let event = json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":proposal}});
                    format!("event: content_block_delta\ndata: {event}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n")
                };
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{stream}",
                    stream.len()
                )
                .unwrap();
            });
            let input = plan(&json!({"label":"card","style":{"width":"100px"},"allowed":["width"]}), "Set width to 300px");
            let result = propose(input, &p, &Arc::new(AtomicBool::new(false))).unwrap();
            handler.join().unwrap();
            assert_eq!(result, json!({"scope":"ask","edits":{"width":"300px"}}));
        }
    }
}

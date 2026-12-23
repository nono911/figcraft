//! Detached Studio drafts consume the shared Codex event format, but cannot use
//! craft-agent's interactive launcher: it always attaches a live MCP server.
//! Never forward the editor's grant or pick up global MCP servers for these runs.
use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use craft_agent::CliKind;
use craft_agent::cli::{Parsed, Parser};

use super::{Image, SOL, Usage};

#[derive(Default)]
pub(super) struct DraftResult {
    pub body: String,
    pub usage: Usage,
    pub stopped: bool,
    pub error: Option<String>,
}

pub(super) fn command(program: &Path, workdir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(workdir).env_remove("CRAFT_AGENT_MCP_TOKEN").env_remove("FIGCRAFT_MCP_TOKEN").env_remove("FIGCRAFT_CONTROL_TOKEN").args([
        "exec",
        "--json",
        "--skip-git-repo-check",
        "--sandbox",
        "read-only",
        "--ephemeral",
        "--ignore-user-config",
        "--model",
        SOL,
    ]);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

fn decode(output: impl Read) -> std::io::Result<DraftResult> {
    let mut result = DraftResult::default();
    let mut parser = Parser::new(CliKind::Codex);
    for line in BufReader::new(output).lines() {
        for event in parser.line(&line?) {
            match event {
                Parsed::Text(text) => result.body.push_str(&text),
                Parsed::Usage(u) => {
                    result.usage.input = result.usage.input.saturating_add(u.input);
                    result.usage.output = result.usage.output.saturating_add(u.output);
                }
                Parsed::Error(e) if !e.is_empty() => result.error = Some(crate::neutral::clip(&e, 2000)),
                _ => {}
            }
        }
    }
    Ok(result)
}

fn execute(mut cmd: Command, rules: &str, prompt: &str, cancel: &AtomicBool) -> std::io::Result<DraftResult> {
    // Anonymous files keep images/prompts off the command line and cannot deadlock
    // on full pipes. Only the completed draft is ever consumed by Studio.
    let mut input = tempfile::tempfile()?;
    writeln!(input, "{rules}\n\n---\n\n{prompt}")?;
    input.rewind()?;
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(DraftResult { stopped: true, ..Default::default() });
    }
    let mut child = cmd.stdin(input).stdout(Stdio::from(stdout.try_clone()?)).stderr(Stdio::from(stderr.try_clone()?)).spawn()?;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            #[cfg(unix)]
            let _ = Command::new("/bin/kill").args(["-KILL", "--", &format!("-{}", child.id())]).status();
            let _ = child.kill();
            let _ = child.wait();
            return Ok(DraftResult { stopped: true, ..Default::default() });
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if stdout.metadata()?.len() > 64 * 1024 * 1024 {
        return Err(std::io::Error::other("Studio draft output exceeded 64 MiB"));
    }
    stdout.rewind()?;
    let mut result = decode(stdout)?;
    if !status.success() && result.error.is_none() {
        let mut bytes = vec![];
        stderr.rewind()?;
        stderr.take(4096).read_to_end(&mut bytes)?;
        result.error = Some(format!("Codex exited with {status}: {}", String::from_utf8_lossy(&bytes).trim()));
    }
    Ok(result)
}

pub(super) fn run(program: &Path, workdir: &Path, rules: &str, prompt: &str, images: &[Image], cancel: &AtomicBool) -> Result<DraftResult, String> {
    std::fs::create_dir_all(workdir).map_err(|e| e.to_string())?;
    let dir = tempfile::tempdir_in(workdir).map_err(|e| e.to_string())?;
    let mut cmd = command(program, workdir);
    for (index, image) in images.iter().enumerate() {
        let ext = match image.mime.as_str() {
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            _ => "png",
        };
        let path = std::path::absolute(dir.path().join(format!("{index}.{ext}"))).map_err(|e| e.to_string())?;
        let data = base64::engine::general_purpose::STANDARD.decode(&image.data).map_err(|e| e.to_string())?;
        std::fs::write(&path, data).map_err(|e| e.to_string())?;
        cmd.arg("--image").arg(path);
    }
    cmd.args(["--", "-"]);
    execute(cmd, rules, prompt, cancel).map_err(|e| format!("Cannot run Studio draft: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_stream_is_model_text_only_and_counts_usage() {
        let stream = r#"{"type":"thread.started","thread_id":"ignore"}
{"type":"item.completed","item":{"type":"command_execution","aggregated_output":"ignore"}}
{"type":"item.completed","item":{"type":"agent_message","text":"ภาษาไทย"}}
{"type":"turn.completed","usage":{"input_tokens":11,"output_tokens":3}}
"#;
        let draft = decode(stream.as_bytes()).unwrap();
        assert_eq!(draft.body, "ภาษาไทย");
        assert_eq!((draft.usage.input, draft.usage.output), (11, 3));
        assert!(draft.error.is_none());
    }

    #[test]
    fn cancellation_never_starts_a_draft_or_leaves_attachments() {
        let root = tempfile::tempdir().unwrap();
        let img = Image { mime: "image/png".into(), data: "YWJj".into() };
        let draft = run(Path::new("missing-cli"), root.path(), "rules", "text", &[img], &AtomicBool::new(true)).unwrap();
        assert!(draft.stopped);
        assert_eq!(root.path().read_dir().unwrap().count(), 0);
    }
}

"""Optional aggregate-only assessment. The model never controls a merge."""
import json
from pathlib import Path
import subprocess
import tempfile


MODEL = "gpt-6.3-astra"
_DISABLED = (
    "shell_tool", "shell_snapshot", "apps", "plugins", "hooks", "multi_agent_v2",
    "browser_use", "browser_use_external", "computer_use", "in_app_browser",
    "image_generation", "view_image", "goals", "code_mode", "tool_suggest",
)
# Render local text only. An unexpected model response cannot become markup,
# instructions, an approval, an ID or an executable command.
_ADVICE = {
    "compare": "Compare the design and production previews before selecting individual changes.",
    "conflicts": "Review overlapping changes with the code owner before accepting visual edits.",
    "shared": "Check the affected instances at different widths before changing the shared component.",
    "manual": "Plan a code review for layout and behavior changes. Check interaction and navigation paths.",
    "production": "Review independent production edits before bringing them back into the design.",
    "copy": "Check changed text for wrapping, truncation and accessibility across instances.",
}


def _summary(rows, reach):
    counts = {"instances": min(reach, 1000000) if type(reach) is int and reach > 0 else 0}
    for key in ("conflict", "code_only", "safe"):
        counts[key] = sum(row.get(key) is True for row in rows)
    for key, options in (("risk", ("low", "medium", "high")),
                         ("kind", ("text", "style", "attribute", "structure"))):
        for option in options:
            counts[option] = sum(row.get(key) == option for row in rows)
    return counts


def advise(rows, reach) -> str:
    """Return plain advisory text or raise ValueError without exposing CLI logs."""
    prompt = (
        "Choose the most important review priority from the schema for a "
        "shared design component. Use only the aggregate counts below. "
        "Do not use tools. code_only counts independent production edits.\n"
        + json.dumps(_summary(rows, reach))
    )
    schema = {"type": "object", "additionalProperties": False, "required": ["priority"],
              "properties": {"priority": {"type": "string", "enum": list(_ADVICE)}}}
    try:
        with tempfile.TemporaryDirectory(prefix="figcraft-review-") as directory:
            root = Path(directory)
            cwd = root / "empty"
            cwd.mkdir()
            spec, output = root / "schema.json", root / "reply.json"
            spec.write_text(json.dumps(schema), encoding="utf-8")
            args = [
                "codex", "exec", "--model", MODEL, "--effort", "low",
                "--ephemeral", "--ignore-user-config", "--ignore-rules",
                "--skip-git-repo-check", "--sandbox", "read-only",
                "--no-read-memories", "--no-subagents", "--web-search", "disabled",
                "-c", 'approval_policy="never"', "-c", "mcp_servers={}",
                "-c", "project_doc_max_bytes=0",
                "--output-schema", str(spec), "--output-last-message", str(output),
            ]
            for feature in _DISABLED:
                args.extend(["--disable", feature])
            result = subprocess.run(args + ["-"], input=prompt.encode(), cwd=cwd,
                                    timeout=60, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if result.returncode:
                raise ValueError(f"Codex could not run {MODEL}. Check CLI version, sign-in and model access.")
            if not output.is_file() or output.stat().st_size > 1024:
                raise ValueError("Codex returned no usable recommendation.")
            reply = json.loads(output.read_bytes())
            if not isinstance(reply, dict) or set(reply) != {"priority"}:
                raise ValueError("Unexpected Codex recommendation format.")
            return _ADVICE[reply["priority"]]
    except subprocess.TimeoutExpired:
        raise ValueError("Codex review timed out. No changes were made.") from None
    except (OSError, subprocess.SubprocessError):
        raise ValueError("Cannot start the local Codex review. Check CLI installation and access.") from None
    except (KeyError, TypeError, UnicodeError, json.JSONDecodeError):
        raise ValueError("Codex returned an invalid recommendation.") from None

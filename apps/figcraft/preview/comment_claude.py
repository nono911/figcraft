"""Run one structured preview request using the local Claude Code login."""
import json
import os
import sys
from pathlib import Path
import subprocess


def _unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError
    return obj


def run(prompt: str, schema: dict, cwd: Path, model: str) -> str:
    # Safe mode excludes project/user context while retaining subscription auth.
    args = [
        "claude", "--print", "--safe-mode", "--setting-sources", "",
        "--tools", "", "--permission-mode", "dontAsk", "--strict-mcp-config",
        "--disable-slash-commands", "--no-session-persistence",
        "--settings", '{"autoMemoryEnabled":false,"disableAllHooks":true}',
        "--system-prompt", "Return only the requested structured design proposal.",
        "--output-format", "json", "--json-schema", json.dumps(schema),
    ]
    if model:
        args.append("--model=" + model)
    env = {k: os.environ[k] for k in ("HOME", "PATH", "TMPDIR", "LANG") if k in os.environ}
    if sys.platform == "darwin":
        # Claude Code needs USER to find the current login in Keychain.
        import pwd
        env["USER"] = pwd.getpwuid(os.getuid()).pw_name
    result = subprocess.run(args, env=env, input=prompt.encode(), cwd=cwd, timeout=60,
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    if result.returncode:
        raise subprocess.SubprocessError("Claude Code request failed")
    if len(result.stdout) > 65536:
        raise ValueError
    envelope = json.loads(result.stdout, object_pairs_hook=_unique)
    if (not isinstance(envelope, dict) or envelope.get("type") != "result"
            or envelope.get("subtype") != "success" or envelope.get("is_error") is not False
            or not isinstance(envelope.get("structured_output"), dict)):
        raise ValueError
    return json.dumps(envelope["structured_output"], ensure_ascii=False)

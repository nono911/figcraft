"""One-shot OpenCode 2 planner. Only the caller interprets the reply."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def _check_config(cwd):
    # System policy overrides local settings. Never run with unknown overrides.
    if sys.platform == "darwin":
        import pwd

        managed = Path("/Library/Managed Preferences")
        user = pwd.getpwuid(os.getuid()).pw_name
        paths = [Path("/Library/Application Support/opencode"),
                 managed / "ai.opencode.managed.plist",
                 managed / user / "ai.opencode.managed.plist"]
    elif sys.platform.startswith(("linux", "freebsd")):
        paths = [Path("/etc/opencode")]
    else:
        raise ValueError
    for parent in (cwd, *cwd.parents):
        paths.extend(parent / name for name in
                     (".opencode", "opencode.json", "opencode.jsonc"))
    for path in paths:
        try:
            path.lstat()
        except FileNotFoundError:
            continue
        raise ValueError


def run(prompt: str, schema: dict, cwd: Path, model: str) -> str:
    cwd = cwd.resolve(strict=True)
    _check_config(cwd)
    if model and not re.fullmatch(r"[\w][\w.-]*/[\w./:#-]+", model, re.ASCII):
        raise ValueError
    with tempfile.TemporaryDirectory(dir=cwd.parent) as directory:
        home = Path(directory)
        config = home / ".config" / "opencode"
        config.mkdir(parents=True)
        denied = ("tool.use", "plugin.use", "skill.use", "mcp.use",
                  "integration.connect", "websearch.use")
        settings = {
            "policies": [{"action": action, "resource": "*", "effect": "deny"}
                         for action in denied],
            "permissions": [{"action": "*", "resource": "*", "effect": "deny"}],
            "share": "disabled",
        }
        (config / "opencode.json").write_text(json.dumps(settings), encoding="utf-8")
        # Retain the CLI's credential store, while isolating config, state and cache.
        env = {k: os.environ[k] for k in ("PATH", "TMPDIR", "LANG") if k in os.environ}
        env.update(HOME=directory, XDG_CONFIG_HOME=str(config.parent),
                   XDG_DATA_HOME=str(Path.home() / ".local" / "share"),
                   OPENCODE_DISABLE_PROJECT_CONFIG="1", OPENCODE_DISABLE_AUTOUPDATE="1",
                   OPENCODE_DISABLE_CLAUDE_CODE="1", OPENCODE_DISABLE_EXTERNAL_SKILLS="1")
        options = dict(cwd=cwd, env=env, check=True, stderr=subprocess.DEVNULL)
        version = subprocess.run(["opencode", "--version"], stdin=subprocess.DEVNULL,
                                 stdout=subprocess.PIPE, timeout=5, **options).stdout
        match = re.fullmatch(rb"(?:opencode )?v?2\.(\d+)\.(\d+)", version.strip())
        if not match or tuple(map(int, match.groups())) < (2, 6):
            raise ValueError
        args = ["opencode", "run", "--standalone", "--log-level", "none"]
        if model:
            args.extend(["--model", model])
        message = ("Return only one JSON object matching this JSON Schema, without Markdown. "
                   + json.dumps(schema) + "\n" + prompt)
        with tempfile.TemporaryFile(dir=directory) as output:
            subprocess.run(args, input=message.encode(), stdout=output, timeout=60, **options)
            output.seek(0)
            reply = output.read(16385)
        if len(reply) > 16384 or not reply.strip():
            raise ValueError
        return reply.decode()

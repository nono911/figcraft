"""Offline checks for the isolated Claude Code planner."""
import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import comment_claude


@patch("comment_claude.subprocess.run")
class ClaudePlannerTests(unittest.TestCase):
    def test_isolated_invocation_and_structured_output(self, execute):
        proposal = {"complete": True, "scope": "one", "text": "สวัสดี"}
        envelope = {"type": "result", "subtype": "success", "is_error": False,
                    "result": "ignored", "structured_output": proposal}
        execute.return_value = subprocess.CompletedProcess([], 0, json.dumps(envelope).encode())
        for model in ("", "claude-sonnet-5-5"):
            with patch.dict("os.environ", {"ANTHROPIC_API_KEY": "ignored"}):
                reply = comment_claude.run("หัวข้อ", {}, Path("empty"), model)
            self.assertEqual(json.loads(reply), proposal)
            args, options = execute.call_args
            cmd = args[0]
            self.assertEqual(cmd[0], "claude")
            self.assertEqual([a for a in cmd if a.startswith("--model")],
                             ["--model=" + model] if model else [])
            for flag in ("--safe-mode", "--strict-mcp-config", "--no-session-persistence",
                         "--disable-slash-commands", "--print"):
                self.assertIn(flag, cmd)
            self.assertEqual(cmd[cmd.index("--tools") + 1], "")
            self.assertEqual(cmd[cmd.index("--json-schema") + 1], "{}")
            self.assertNotIn("ANTHROPIC_API_KEY", options["env"])
            self.assertEqual(options["input"], "หัวข้อ".encode())
            self.assertEqual(options["cwd"], Path("empty"))
            self.assertEqual(options["stderr"], subprocess.DEVNULL)
            self.assertEqual(options["timeout"], 60)

    def test_rejects_unstructured_or_error_output(self, execute):
        for output in (b"{}", b"[]", b"x" * 65537,
                       b'{"type":"result","subtype":"success","is_error":false,"result":"{}"}',
                       b'{"type":"result","subtype":"success","is_error":true,"structured_output":{}}',
                       b'{"type":"result","subtype":"success","is_error":false,'
                       b'"structured_output":{"text":"a","text":"b"}}'):
            execute.return_value = subprocess.CompletedProcess([], 0, output)
            with self.assertRaises(ValueError):
                comment_claude.run("prompt", {}, Path("empty"), "")

    def test_cli_failure_is_redacted(self, execute):
        execute.return_value = subprocess.CompletedProcess([], 1, b"private")
        with self.assertRaises(subprocess.SubprocessError) as error:
            comment_claude.run("private", {}, Path("empty"), "")
        self.assertNotIn("private", str(error.exception))

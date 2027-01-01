import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import comment_opencode


class OpenCodeTests(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.cwd = Path(root.name).resolve() / "empty"
        self.cwd.mkdir()
        self.model = "provider/name#high"
        self.schema = {"type": "object"}
        self.prompt = "private comment"
        self.reply = b'{"complete":true}'

    def run_plan(self):
        return comment_opencode.run(self.prompt, self.schema, self.cwd, self.model)

    def fake_cli(self, args, **kwargs):
        if "--version" in args:
            return subprocess.CompletedProcess(args, 0, b"opencode v2.2.6\n")
        self.assertIn("--standalone", args)
        self.assertNotIn("--auto", args)
        self.assertEqual(args[args.index("--model") + 1], self.model)
        self.assertNotIn(self.prompt, " ".join(args))
        self.assertIn(self.prompt.encode(), kwargs["input"])
        self.assertIn(json.dumps(self.schema).encode(), kwargs["input"])
        env = kwargs["env"]
        self.assertNotIn("OPENCODE_SERVER", env)
        self.assertNotEqual(Path(env["HOME"]), Path.home())
        config = Path(env["XDG_CONFIG_HOME"]) / "opencode/opencode.json"
        rules = json.loads(config.read_text())["policies"]
        self.assertTrue({"tool.use", "plugin.use", "mcp.use", "websearch.use", "skill.use"}
                        <= {r["action"] for r in rules
                            if r["resource"] == "*" and r["effect"] == "deny"})
        kwargs["stdout"].write(self.reply)

    @patch.dict("os.environ", {"OPENCODE_SERVER": "unexpected"})
    def test_isolated_request_preserves_raw_json(self):
        with patch("subprocess.run", self.fake_cli):
            self.assertEqual(self.run_plan(), self.reply.decode())

    @patch("subprocess.run")
    def test_old_cli_never_receives_prompt(self, cli):
        cli.return_value.stdout = b"opencode v2.2.5"
        with self.assertRaises(ValueError):
            self.run_plan()
        self.assertEqual(cli.call_count, 1)
        self.assertNotIn("input", cli.call_args.kwargs)

    @patch("subprocess.run")
    def test_refuses_ancestor_config(self, cli):
        (self.cwd.parent / ".opencode").mkdir()
        with self.assertRaises(ValueError):
            self.run_plan()
        cli.assert_not_called()

    def test_no_truncated_reply(self):
        self.reply = b"{}" + b" " * 16383
        with patch("subprocess.run", self.fake_cli), self.assertRaises(ValueError):
            self.run_plan()

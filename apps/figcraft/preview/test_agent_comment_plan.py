import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import Mock, patch

import agent_comment_plan as planner


def request(prompt="เปลี่ยนข้อความเป็น สวัสดี", *, routing=None, **metadata):
    target = {"label": "Title", "allowed": ["text", "color"], **metadata}
    if routing is None:
        routing = {"provider": "codex", "model": ""}
    return json.dumps({"prompt": prompt, "target": target, **routing}).encode()


class CommentTests(unittest.TestCase):
    @patch("agent_comment_plan.subprocess.run")
    def test_isolated_proposal(self, run):
        def respond(args, **kw):
            self.assertFalse(list(kw["cwd"].iterdir()))
            self.assertNotIn("Title", str(args))
            self.assertNotIn("--model", args)
            self.assertNotIn("--effort", args)
            self.assertIn("เปลี่ยนข้อความ", kw["input"].decode())
            self.assertIn("--ignore-user-config", args)
            self.assertIn("--no-subagents", args)
            self.assertIn("mcp_servers={}", args)
            self.assertIn("shell_tool", args)
            schema = json.loads(Path(args[args.index("--output-schema")+1]).read_bytes())
            self.assertEqual(set(schema["properties"]), {"text", "color", "complete", "scope"})
            output = Path(args[args.index("--output-last-message")+1])
            output.write_bytes('{"scope":"ask","complete":true,"text":"สวัสดี","color":null}'.encode())

        run.side_effect = respond
        self.assertEqual(planner.plan(request()), {"scope": "ask", "edits": {"text": "สวัสดี"}})
        self.assertFalse(run.call_args.kwargs["cwd"].exists())

    @patch("agent_comment_plan.subprocess.run")
    def test_scope_is_separate_from_edits(self, run):
        for prompt, scope in (("Make all instances red", "all"),
                              ("เปลี่ยนเฉพาะตัวนี้เป็นสีแดง", "one")):
            def respond(args, **kw):
                reply = {"scope": scope, "complete": True, "color": "#ff0000", "text": None}
                Path(args[args.index("--output-last-message")+1]).write_text(json.dumps(reply))

            run.side_effect = respond
            self.assertEqual(planner.plan(request(prompt)),
                             {"scope": scope, "edits": {"color": "#ff0000"}})

    @patch("agent_comment_plan.subprocess.run")
    def test_invalid_targets_never_reach_cli(self, run):
        for raw in (b"[]", b"{}", request(path="/private/file"), request(allowed=["cmd"]),
                    request(style={"backgroundImage": "url(secret)"}), request(text="a"*1001),
                    request(allowed=[{}]), request(label="\x00")):
            self.assertIn("error", planner.plan(raw))
        run.assert_not_called()

    @patch("agent_comment_plan.subprocess.run")
    def test_reject_whole_proposal_on_unexpected_edit(self, run):
        for reply in ('{"complete":true,"text":"hello","color":null}',
                      '{"scope":"page","complete":true,"text":"hello","color":null}',
                      '{"scope":"ask","complete":false,"text":"partial","color":null}',
                      '{"scope":"ask","complete":true,"color":"red;display:none","text":"hello"}',
                      '{"scope":"ask","complete":true,"text":"hello","color":null,"width":"1px"}',
                      '{"scope":"ask","complete":true,"color":null,"text":null}', '{"scope":"ask","complete":true,"color":null,"text":{}}',
                      '{"scope":"ask","complete":true,"text":"one","text":"two","color":null}', 'x'*16385):
            def respond(args, **kw):
                Path(args[args.index("--output-last-message")+1]).write_bytes(reply.encode())

            run.side_effect = respond
            self.assertIn("error", planner.plan(request()))

    @patch("agent_comment_plan.subprocess.run")
    def test_cli_failures_do_not_leak_logs(self, run):
        for error in (OSError("private"), subprocess.CalledProcessError(1, "private"),
                      subprocess.TimeoutExpired("private", 60)):
            run.side_effect = error
            self.assertNotIn("private", planner.plan(request())["error"])

    @patch("agent_comment_plan.subprocess.run", side_effect=OSError)
    def test_codex_selection_stays_out_of_prompt(self, run):
        route = {"provider": "codex", "model": "chosen-model", "effort": "high"}
        self.assertIn("error", planner.plan(request(routing=route)))
        run.assert_called_once()
        args = run.call_args.args[0]
        for key in ("model", "effort"):
            self.assertEqual(args[args.index("--" + key) + 1], route[key])
            self.assertNotIn(route[key].encode(), run.call_args.kwargs["input"])

    @patch("agent_comment_plan._run")
    def test_invalid_routes_do_not_dispatch(self, run):
        for route in ({}, {"provider": "codex"}, {"provider": "other", "model": ""},
                      {"provider": "openCode", "model": "--help"},
                      {"provider": "claudeCode", "model": "", "effort": "low"},
                      {"provider": "codex", "model": "", "effort": "--help"},
                      {"provider": "api", "model": "", "phase": "prepare"},
                      {"provider": "api", "model": "chosen", "phase": "validate"},
                      {"provider": "api", "model": "chosen", "phase": "prepare", "answer": "{}"}):
            self.assertIn("error", planner.plan(request(routing=route)))
        run.assert_not_called()

    @patch("agent_comment_plan.subprocess.run")
    def test_selected_adapter_only(self, run):
        for provider, module in (("claudeCode", "comment_claude"), ("openCode", "comment_opencode")):
            adapter = Mock()
            route = {"provider": provider, "model": "vendor/chosen-model"}
            adapter.run.return_value = '{"scope":"one","complete":true,"text":"OK","color":null}'
            with patch.dict("sys.modules", {module: adapter}):
                self.assertEqual(planner.plan(request(routing=route))["edits"], {"text": "OK"})
                prompt, schema, cwd, model = adapter.run.call_args.args
                self.assertEqual(model, route["model"])
                self.assertNotIn(model, prompt)
                self.assertIn("text", schema["required"])
                self.assertFalse(cwd.exists())
                adapter.run.side_effect = OSError("private")
                self.assertNotIn("private", planner.plan(request(routing=route))["error"])
        run.assert_not_called()

    @patch("agent_comment_plan._run")
    def test_api_schema_and_validation(self, run):
        route = {"provider": "api", "model": "private-model", "phase": "prepare"}
        prepared = planner.plan(request(routing=route))
        self.assertEqual(set(json.loads(prepared["prompt"])), {"prompt", "target"})
        self.assertNotIn(route["model"], str(prepared))
        self.assertIn('"additionalProperties": false', prepared["system"])
        valid = '{"scope":"one","complete":true,"text":"OK","color":null}'
        route.update(phase="validate", answer=valid)
        self.assertEqual(planner.plan(request(routing=route)), {"scope": "one", "edits": {"text": "OK"}})
        for answer in (valid.replace("true", "false"), valid.replace("null", '"red"'),
                       valid.replace('"OK"', '"other","text":"OK"'), valid + " " * 16384):
            route.update(answer=answer)
            self.assertIn("error", planner.plan(request(routing=route)))
        run.assert_not_called()

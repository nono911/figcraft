import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import integration_agent as agent


class AgentTests(unittest.TestCase):
    @patch("integration_agent.subprocess.run")
    def test_only_aggregate_counts_leave_the_review(self, run):
        def inspect(args, **kw):
            self.assertEqual(list(kw["cwd"].iterdir()), [])
            self.assertNotIn("sensitive", str(args) + str(kw["input"]))
            counts = json.loads(kw["input"].splitlines()[-1])
            self.assertEqual(counts["instances"], 0)
            self.assertEqual(counts["conflict"], 1)
            self.assertEqual(args[args.index("--model")+1], "gpt-6.3-astra")
            self.assertIn("--ignore-user-config", args)
            self.assertIn("--no-subagents", args)
            self.assertIn("shell_tool", args)
            Path(args[args.index("--output-last-message")+1]).write_text('{"priority":"conflicts"}')
            return subprocess.CompletedProcess(args, 0)

        run.side_effect = inspect
        advice = agent.advise([dict(code="sensitive", risk="sensitive", conflict=True)], "sensitive")
        self.assertIn("overlapping", advice)

    @patch("integration_agent.subprocess.run")
    def test_unexpected_model_output_and_errors_are_never_forwarded(self, run):
        def inject(args, **kw):
            Path(args[args.index("--output-last-message")+1]).write_text('{"priority":"sensitive"}')
            return subprocess.CompletedProcess(args, 0)
        for failure in (inject, subprocess.TimeoutExpired("sensitive", 60), OSError("sensitive")):
            run.side_effect = failure
            with self.assertRaises(ValueError) as caught:
                agent.advise([], 1)
            self.assertNotIn("sensitive", str(caught.exception))

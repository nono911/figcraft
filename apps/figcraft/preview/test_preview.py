"""Behavior tests for the isolated renderer, using only synthetic files."""

import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
import unittest


HELPER = Path(__file__).with_name("preview.py")
MOBILE = "V2Home.dc.html"


class PreviewTest(unittest.TestCase):
    def setUp(self):
        self.tmp = TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name) / "src"
        self.root.mkdir()
        (self.root / "_runtime").mkdir()
        self.proc = subprocess.Popen(
            [sys.executable, "-I", "-u", str(HELPER)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        self.addCleanup(self.stop)

    def stop(self):
        if self.proc.poll() is None:
            try:
                self.call("close")
                self.proc.wait(timeout=10)
            except (BrokenPipeError, subprocess.TimeoutExpired):
                self.proc.kill()
                self.proc.wait(timeout=10)
        for stream in (self.proc.stdin, self.proc.stdout, self.proc.stderr):
            stream.close()

    def call(self, op, **kwargs):
        self.proc.stdin.write(json.dumps({"op": op, **kwargs}) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            self.fail(f"Renderer exited: {self.proc.stderr.read()}")
        return json.loads(line)

    def open(self):
        return self.call("open", root=str(self.root), file=MOBILE, width=390, height=844)

    def observe(self):
        reply = self.call("observe")
        self.assertTrue(reply["ok"], reply.get("error"))
        return reply["observation"]

    def click(self, element_id):
        control = next(c for c in self.observe()["controls"] if c["id"] == element_id)
        rect = control["rect"]
        return self.call(
            "click", x=rect["x"] + rect["width"] / 2,
            y=rect["y"] + rect["height"] / 2,
        )

    def write_board(self, body):
        (self.root / MOBILE).write_text(
            "<!doctype html><meta charset=utf-8>" + body, encoding="utf-8"
        )

    def write_manifests(self, boards, resources=()):
        (self.root / ".figcraft-code-preview-boards.json").write_text(json.dumps(boards))
        (self.root / ".figcraft-code-preview-files.json").write_text(json.dumps([*boards, *resources]))

    def test_draft_copy_in_an_open_project_only_grants_a_generated_board(self):
        self.write_board("<h1>Original</h1>")
        self.write_manifests({MOBILE: [390, 844]})
        self.assertTrue(self.open()["ok"])
        name = "DesignCopy9_123.dc.html"
        (self.root / name).write_text("<h1>Draft</h1>")
        extra = self.root / ".figcraft-design-boards.json"
        extra.write_text(json.dumps({name: [390, 844]}))
        reply = self.call("open", root=str(self.root), file=name)
        self.assertTrue(reply["ok"], reply.get("error"))
        self.assertEqual(reply["file"], name)
        extra.write_text(json.dumps({"../private.html": [390, 844]}))
        reply = self.call("open", root=str(self.root), file="DesignCopy8_123.dc.html")
        self.assertFalse(reply["ok"])
        self.assertTrue(self.open()["ok"])

    def test_text_clipboard_scroll_and_reload(self):
        self.write_board(
            "<input id=field value=old>"
            "<a id=same href=V2Home.dc.html>Reload this board</a>"
            "<input id=file type=file>"
            "<div style=height:1200px>Original</div>"
        )
        initial = self.open()
        self.assertTrue(initial["ok"], initial.get("error"))
        self.assertEqual(base64.b64decode(initial["png"])[:8], b"\x89PNG\r\n\x1a\n")
        self.assertTrue(self.click("field")["focus"])
        self.assertTrue(self.call("key", key="Meta+a")["ok"])
        self.assertTrue(self.call("text", text="ทดสอบ")["ok"])
        self.assertEqual(self.observe()["active"]["value"], "ทดสอบ")
        self.assertTrue(self.call("paste", text="ภาษาไทย")["ok"])
        self.assertEqual(self.observe()["active"]["value"], "ทดสอบภาษาไทย")
        self.call("key", key="Meta+a")
        self.assertEqual(self.call("copy")["selection"], "ทดสอบภาษาไทย")
        self.assertEqual(self.call("cut")["selection"], "ทดสอบภาษาไทย")
        self.assertEqual(self.observe()["active"]["value"], "")
        same = self.click("same")
        self.assertTrue(same["ok"], same.get("error"))
        self.assertEqual(same["attempted_url"], MOBILE)
        self.assertTrue(self.click("file")["ok"])
        self.assertEqual(self.observe()["active"]["value"], "")
        self.call("wheel", x=300, y=400, dx=0, dy=500)
        self.assertGreater(self.observe()["scroll"]["y"], 0)
        self.assertTrue(self.call("reset", width=400, height=800)["ok"])
        self.assertEqual(self.observe()["scroll"]["y"], 0)
        self.assertEqual(
            next(c["value"] for c in self.observe()["controls"] if c["id"] == "field"),
            "old",
        )
        self.write_board("<p style=color:red>Changed source</p>")
        self.assertTrue(self.call("reload")["ok"])
        self.assertIn("Changed source", self.observe()["body"])
        (self.root / MOBILE).unlink()
        self.assertFalse(self.call("reload")["ok"])
        self.write_board("<script>throw new Error('synthetic runtime error')</script>")
        broken = self.call("reload")
        self.assertFalse(broken["ok"])
        self.assertIn("synthetic runtime error", broken["error"])
        self.write_board("<p>Recovered</p>")
        self.assertTrue(self.call("reload")["ok"])
        self.assertIn("Recovered", self.observe()["body"])

    def test_source_capability_and_network_denial(self):
        requests = []

        class HostileServer(BaseHTTPRequestHandler):
            def do_GET(self):
                requests.append(self.path)
                self.send_response(200)
                self.end_headers()

            def log_message(self, *_):
                pass

        server = ThreadingHTTPServer(("127.0.0.1", 0), HostileServer)
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        url = f"http://127.0.0.1:{server.server_port}/forbidden"
        sentinel = Path(self.tmp.name) / "outside.txt"
        sentinel.write_text("OUTSIDE SENTINEL")
        (self.root / "forbidden.html").write_text("<p>FORBIDDEN BOARD</p>")
        (self.root / "_runtime" / "react.js").write_text(
            "document.getElementById(\"safe\").textContent=\"Allowed script ran\";"
        )
        self.write_board(
            f"""<p id=safe></p><script src="_runtime/react.js"></script>
            <a id=other href="forbidden.html">Other board</a><br>
            <a id=external href="{url}">External</a>
            <script>
              fetch("{url}").catch(() => {{}});
              fetch("forbidden.html").catch(() => {{}});
              fetch("{sentinel.as_uri()}").catch(() => {{}});
              try {{ new WebSocket("ws://127.0.0.1:{server.server_port}/ws") }}
              catch (_) {{}}
            </script>
            <img src="{url}">
            <iframe src="{sentinel.as_uri()}"></iframe>
            <script src="forbidden.html"></script>"""
        )
        initial = self.open()
        self.assertTrue(initial["ok"], initial.get("error"))
        self.assertIn("Allowed script ran", self.observe()["body"])
        self.assertNotIn("OUTSIDE SENTINEL", self.observe()["body"])
        self.assertNotIn("FORBIDDEN BOARD", self.observe()["body"])
        other = self.click("other")
        self.assertTrue(other["ok"], other.get("error"))
        self.assertEqual(other["attempted_url"], "forbidden.html")
        self.assertEqual(other["url"], MOBILE)
        self.assertIn("forbidden.html", [entry["url"] for entry in other["denied"]])
        external = self.click("external")
        self.assertTrue(external["ok"], external.get("error"))
        self.assertEqual(external["attempted_url"], url)
        self.assertEqual(external["url"], MOBILE)
        self.assertEqual(requests, [])
        self.assertNotIn("FORBIDDEN BOARD", self.observe()["body"])

    def test_symlink_scripts_are_refused_and_recoverable(self):
        sentinel = Path(self.tmp.name) / "external.js"
        sentinel.write_text("document.body.textContent=\"OUTSIDE SENTINEL\";")
        script = self.root / "_runtime" / "react.js"
        script.symlink_to(sentinel)
        self.write_board("<script src=_runtime/react.js></script><p>Inside</p>")
        initial = self.open()
        self.assertFalse(initial["ok"])
        self.assertIn("unsafe", initial["error"])
        script.unlink()
        script.write_text("document.documentElement.dataset.safe = \"true\";")
        repaired = self.call("reload")
        self.assertTrue(repaired["ok"], repaired.get("error"))
        self.assertIn("Inside", self.observe()["body"])
        self.assertNotIn("OUTSIDE SENTINEL", self.observe()["body"])

    def test_full_project_navigation_resources_and_batch(self):
        second = "Other.dc.html"
        assets = self.root / "assets"
        assets.mkdir()
        (assets / "safe.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>')
        (assets / "unlisted.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>')
        css = self.root / "ds" / "kit" / "bundle.css"
        css.parent.mkdir(parents=True)
        css.write_text("#style { color: rgb(10,20,30) }")
        (self.root / second).write_text("<p>Other board</p>")
        self.write_board(
            '<link rel="stylesheet" href="ds/kit/bundle.css">'
            '<p id="style">Style</p><img src="assets/safe.svg" onload="this.after(\'Image loaded\')">'
            '<img src="assets/unlisted.svg" onerror="this.after(\'Unlisted denied\')">'
            '<script>window.addEventListener("load",()=>{if(getComputedStyle(document.querySelector("#style")).color==="rgb(10, 20, 30)")document.body.append("CSS loaded")})</script>'
            '<button data-dc-tpl="1" onclick="this.textContent=\'Changed\'">Press</button>'
            '<input data-dc-tpl="2" value="old">'
            '<select data-dc-tpl="3"><option>One</option><option>Two</option></select>'
            '<button data-dc-tpl="4" disabled>Disabled</button>'
            '<p><a id="next" data-dc-tpl="5" href="Other.dc.html">Next board</a></p>'
            '<p><a data-dc-tpl="6" href="V2Home.dc.html">Same board</a></p>'
        )
        self.write_manifests({MOBILE: [390, 844], second: [1280, 1200]},
                             ["assets/safe.svg", "ds/kit/bundle.css"])
        opened = self.call("open", root=str(self.root), file=MOBILE, full=True, capture=False)
        self.assertTrue(opened["ok"], opened.get("error"))
        body = self.observe()["body"]
        self.assertIn("Image loaded", body)
        self.assertIn("CSS loaded", body)
        self.assertIn("Unlisted denied", body)
        navigated = self.click("next")
        self.assertEqual(navigated["file"], second)
        self.assertEqual((navigated["width"], navigated["height"]), (1280, 1200))
        self.assertTrue(navigated["can_back"])
        self.assertEqual(self.call("back")["file"], MOBILE)
        points = [dict(id=i, template=str(i), nth=0, kind=kind)
                  for i, kind in enumerate(["button", "text", "select-one", "button", "a", "a"], 1)]
        tested = self.call("batch", points=points, capture=False)
        self.assertTrue(tested["ok"], tested.get("error"))
        results = tested["results"]
        self.assertEqual([result["classification"] for result in results],
                         ["state", "state", "state", "disabled", "navigation", "navigation"])
        self.assertEqual(results[4]["attempted_url"], second)
        self.assertEqual(results[5]["attempted_url"], MOBILE)
        self.assertEqual(tested["url"], MOBILE)
        self.assertNotIn("png", tested)
        cover = self.call("open", root=str(self.root), file=second, full=True, cover=True)
        self.assertTrue(cover["ok"], cover.get("error"))
        self.assertEqual(base64.b64decode(cover["cover"])[:2], b"\xff\xd8")
        self.assertNotIn("png", cover)

    def test_unsafe_manifest_path_is_refused(self):
        self.write_board("<p>Inside</p>")
        self.write_manifests({MOBILE: [390, 844]}, ["assets/../outside.svg"])
        opened = self.open()
        self.assertFalse(opened["ok"])
        self.assertIn("permissions", opened["error"])


if __name__ == "__main__":
    unittest.main()

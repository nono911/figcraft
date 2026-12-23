"""Overview cache tests. No browser, external project or network needed."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import Mock

from preview import BOARD_MANIFEST, FILE_MANIFEST, CoverSync
from react_source import COMPONENTS, MANIFEST, SHEET
from unified_components import COMPONENT_FILE, EMPTY_MODULE, add_definition


class CoverSyncTest(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.files = ["A.dc.html", "B.dc.html"]
        self.req = dict(root=tmp.name, sourceId="a" * 32, saved=0, known=dict.fromkeys(self.files))
        self.watch = CoverSync()
        self.shared = root / COMPONENT_FILE
        self.a = root / "src/pages/A.tsx"
        module = add_definition(EMPTY_MODULE, "Child", "<Span>One</Span>")
        module = add_definition(module, "Parent", "<Div><Child /></Div>")
        for name, data in {
            MANIFEST: json.dumps(dict(version=1, unified=True)),
            FILE_MANIFEST: json.dumps(self.files),
            BOARD_MANIFEST: json.dumps(dict.fromkeys(self.files, [390, 844])),
            ".figcraft-code-preview-id": self.req["sourceId"],
            COMPONENT_FILE: module, COMPONENTS: "", SHEET: "",
            "src/pages/A.tsx": "<Page><Parent /></Page>",
            "src/pages/B.tsx": 'import {Child} from "./shared"; <Page><Div /></Page>',
            **dict.fromkeys(self.files, "<html></html>"),
        }.items():
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(data)
        initial = self.watch.step(None, self.req)
        self.assertFalse(initial["more"])
        self.req["known"].update(initial["baseline"])

    def test_nested_definition_invalidates_callers_only(self):
        self.shared.write_text(self.shared.read_text().replace("One", "Two"))
        revised = self.watch.scan(self.req, self.files)
        self.assertEqual([n for n in self.files if revised[n][0] != self.req["known"][n]], self.files[:1])

    def test_new_save_during_render_drops_the_stale_frame(self):
        self.a.write_text("<Page>Two</Page>")
        renderer = Mock(context=None, sources=None)
        self.watch.renderer = renderer

        def render(req):
            self.a.write_text("<Page>Three</Page>")
            return dict(file=req["file"], cover="old")

        renderer.run.side_effect = render
        reply = self.watch.step(None, self.req)
        self.assertTrue(reply["more"])
        self.assertNotIn("cover", reply)
        renderer.run.side_effect = None
        renderer.run.return_value = dict(file=self.files[0], cover="fresh")
        reply = self.watch.step(None, self.req)
        self.assertEqual(reply["cover"], "fresh")
        self.req["known"][reply["file"]] = reply["key"]
        self.assertFalse(self.watch.step(None, self.req)["more"])

    def test_changed_marker_and_symlink_are_refused(self):
        with self.assertRaises(ValueError):
            self.watch.step(None, dict(self.req, sourceId="b" * 32))
        self.a.unlink()
        self.a.symlink_to(self.shared)
        with self.assertRaises(ValueError):
            self.watch.step(None, self.req)

"""End-to-end comment editing on an isolated two-page design."""
import json
from pathlib import Path
import tempfile
import unittest

from agent_comment import Draft, check_root, validate
from preview import BOARD_MANIFEST, FILE_MANIFEST, Preview, sync_playwright
from react_source import COMPONENTS, MANIFEST, SHEET
from unified_components import COMPONENT_FILE, EMPTY_MODULE, add_definition
from visual_edit import Conflict, MARKER


class CommentTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        playwright = sync_playwright().start()
        cls.addClassCleanup(playwright.stop)
        cls.view = Preview(playwright)
        cls.addClassCleanup(cls.view.close)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve() / "Designs" / "Sample"
        self.page = self.root / "src/pages/a.tsx"
        self.shared = self.root / COMPONENT_FILE
        self.page.parent.mkdir(parents=True)
        self.shared.parent.mkdir(parents=True)
        (self.root / SHEET).parent.mkdir(parents=True)
        self.shared.write_text(add_definition(EMPTY_MODULE, "Panel",
                                             '<Div style="padding: 8px"><H1>ทดสอบ</H1></Div>'))
        (self.root / COMPONENTS).write_text("export const buttonDefaults = /* @defaults */ {} /* @enddefaults */;")
        (self.root / SHEET).write_text("/* @shared */")
        (self.root / MARKER).write_text("a"*32)
        (self.root / MANIFEST).write_text(json.dumps(dict(version=1, unified=True)))
        boards = {"a.dc.html": [390, 480], "b.dc.html": [390, 480]}
        for name in boards:
            (self.root / name).write_text("<html><head></head><body><x-dc><helmet></helmet></x-dc></body></html>")
            self.page.with_name(name[0] + ".tsx").write_text(
                'import { Panel } from "../components/shared";\n'
                '/* @canvas */<Page><Panel /><Div>Local</Div></Page>/* @endcanvas */')
        (self.root / BOARD_MANIFEST).write_text(json.dumps(boards))
        (self.root / FILE_MANIFEST).write_text(json.dumps(list(boards)))
        self.view.open(dict(root=str(self.root), file="a.dc.html"), defer=True)
        self.draft = Draft(self.view, "a"*32)
        result = self.draft.run_request(dict(op="inspect"))
        self.rows = {row["id"]: row for row in result["nodes"]}
        self.child = next(row for row in self.rows.values() if row["text"] == "ทดสอบ")
        self.req = dict(id=self.child["id"], revision=result["revision"], all=False,
                        edits={"text": "ใหม่", "color": "#008800", "fontSize": "32px"})

    def test_translucent_backdrop_preserves_dialog_and_heading_picks(self):
        page = self.page.read_text()
        for color, expected in [("rgba(0,0,0,.5)", "ทดสอบ"), ("#FFFFFF", "Div")]:
            modal = ('<Div style="position:absolute;inset:0">'
                     f'<Div style="position:absolute;inset:0;background:{color}"></Div>'
                     '<Section role="dialog" aria-modal="true" '
                     'style="position:absolute;top:250px;width:100px;height:60px">Dialog</Section></Div>')
            self.page.write_text(page.replace("</Page>", modal + "</Page>"))
            rows = self.draft.run_request(dict(op="inspect"))["nodes"]

            def pick(node):
                x, y, w, h = node["rect"]
                for row in reversed(rows):
                    a, b, width, height = row["rect"]
                    if a <= x+w/2 <= a+width and b <= y+h/2 <= b+height:
                        return row["label"]

            self.assertEqual(pick(self.child), expected)
            dialog = next(row for row in rows if row["label"] == "Dialog" and row["rect"][2] < .5)
            self.assertEqual(pick(dialog), "Dialog")

    def test_preview_scopes_and_undo(self):
        self.assertTrue(self.child["detaches"])
        self.assertEqual(self.child["count"], 2)
        parent = self.rows[self.child["parent"]]
        self.assertFalse(parent["detaches"])
        self.assertEqual(parent["component"], "Panel")
        before = self.page.read_bytes(), self.shared.read_bytes()
        preview = self.draft.run_request(dict(self.req, op="preview"))
        self.assertNotEqual(preview["before"], preview["after"])
        self.assertEqual(before, (self.page.read_bytes(), self.shared.read_bytes()))
        for scope in (True, False):
            applied = self.draft.run_request(dict(self.req, op="apply", all=scope))
            self.assertEqual(applied["count"], 2 if scope else 1)
            self.assertEqual(self.page.read_bytes() == before[0], scope)
            self.assertEqual(self.shared.read_bytes() == before[1], not scope)
            changed = (self.shared if scope else self.page).read_text()
            for literal in ("ใหม่", "#008800", "32px"):
                self.assertIn(literal, changed)
            self.draft.run_request(dict(op="undo", undo=applied["undo"]))
            self.assertEqual(before, (self.page.read_bytes(), self.shared.read_bytes()))

    def test_override_and_stale_undo(self):
        req = dict(self.req, op="apply", id=self.child["parent"], edits={"opacity": "0.5"})
        receipt = self.draft.run_request(req)["undo"]
        self.assertIn("<Panel ", self.page.read_text())
        self.assertIn("padding: 8px; opacity: 0.5", self.page.read_text())
        with self.assertRaisesRegex(ValueError, "overrides"):
            self.draft.run_request(dict(req, all=True, revision=receipt["revision"]))
        changed = self.page.read_bytes()
        self.page.with_name("b.tsx").write_text("external edit")
        with self.assertRaises(Conflict):
            self.draft.run_request(dict(op="undo", undo=receipt))
        with self.assertRaises(Conflict):
            self.draft.run_request(req)
        self.assertEqual(self.page.read_bytes(), changed)

    def test_unsafe_edits_and_repository(self):
        for value in ("1;display:none", "url(x)", "2"):
            with self.assertRaises(ValueError):
                validate({"opacity": value}, ["opacity"])
        with self.assertRaises(ValueError):
            check_root(self.root / ".figcraft-production")
        (self.root.parent / ".git").touch()
        with self.assertRaises(ValueError):
            self.draft.run_request(dict(self.req, op="apply"))

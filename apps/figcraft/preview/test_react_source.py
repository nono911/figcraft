"""Original, offline React bridge fixtures. No customer files or host-side JSX execution."""

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from preview import Preview, sync_playwright
from react_source import COMPONENTS, MANIFEST, SHEET, JsxDocument, parse_page


class ReactSourceTest(unittest.TestCase):
    def test_protect_expressions_and_comments(self):
        for fragment in [
            "<Button onClick={run}>OK</Button>",
            "<Button>{value}</Button>",
            "<Button {...props}/>",
            '<Button ref="x" />',
            "<Span></Div>",
        ]:
            with self.subTest(fragment=fragment), self.assertRaises(ValueError):
                JsxDocument("<Page>" + fragment + "</Page>")
        doc = JsxDocument(
            '<Page><Div><Button onClick="{{handler}}">OK</Button><P>First</P><P>Last</P></Div></Page>'
        )
        with self.assertRaises(ValueError):
            doc.edit({"kind": "prop", "id": 2, "name": "onClick", "value": "unsafe"})
        with self.assertRaises(ValueError):
            doc.edit({"kind": "duplicate", "id": 2})
        changed, _ = doc.edit({"kind": "move", "id": 3, "target": 4, "position": "after"})
        self.assertIn("<P>Last</P><P>First</P>", changed)
        self.assertIn('onClick="{{handler}}"', changed)

    def test_reject_markup_and_literal_roundtrip(self):
        source = "/* @canvas */ <Page><Button>Save</Button></Page> /* @endcanvas */"
        _, doc = parse_page(source)
        value = 'ไทย <b> & " }'
        changed, _ = doc.edit({"kind": "text", "id": 1, "value": value})
        self.assertNotIn("<b>", changed)
        self.assertEqual(JsxDocument(changed).describe(1)["text"], value)
        with self.assertRaises(ValueError):
            doc.edit({"kind": "text", "id": 1, "value": "{{logic}}"})
        with self.assertRaises(ValueError):
            parse_page(source + source)


class ReactSessionTest(unittest.TestCase):
    file = "sample.dc.html"
    source_id = "4" * 32
    module = "export const buttonDefaults = /* @defaults */ {} /* @enddefaults */;"
    page = "export default function Board(){ return (/* @canvas */\n<Page><Div><Button>Save</Button><Button>Other</Button></Div></Page>\n/* @endcanvas */); }"

    @classmethod
    def setUpClass(cls):
        pw = sync_playwright().start()
        cls.addClassCleanup(pw.stop)
        cls.preview = Preview(pw)
        cls.addClassCleanup(cls.preview.close)

    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.root = Path(d.name)
        self.path = self.root / "src/pages/sample.tsx"
        self.library = self.root / COMPONENTS
        self.tokens = self.root / SHEET
        for file in [self.path, self.tokens, self.library]:
            file.parent.mkdir(parents=True)
        self.library.write_text(self.module)
        self.path.write_text(self.page)
        self.tokens.write_text(":root {\n--primary:#246;\n}\n/* @shared */\n")
        (self.root / self.file).write_text(
            "<!doctype html><html><head></head><body><x-dc><helmet></helmet>ignored</x-dc></body></html>"
        )
        (self.root / MANIFEST).write_text(json.dumps({"version": 1, "pages": [self.file]}))
        (self.root / ".figcraft-code-preview-id").write_text(self.source_id)
        (self.root / ".figcraft-code-preview-boards.json").write_text(json.dumps({self.file: [390, 420]}))
        (self.root / ".figcraft-code-preview-files.json").write_text(json.dumps([self.file]))
        self.req = {
            "op": "open",
            "file": self.file,
            "root": d.name,
            "editor": True,
            "sourceId": self.source_id,
            "full": True,
        }
        self.r = self.preview.run(self.req)
        self.assertEqual(self.r["source"], "src/pages/sample.tsx")
        self.assertEqual(self.r["nodes"][1]["line"], 2)

    def edit(self, kind, **options):
        result = self.preview.run(
            {"op": "design", "action": dict(kind=kind, id=2, revision=self.r["revision"], **options)}
        )
        if result["ok"] and not result.get("unchanged"):
            self.r = result
        return result

    def test_local_override_and_shared_library(self):
        self.edit("prop", name="default variant", value="secondary")
        self.assertIn('"variant": "secondary"', self.library.read_text())
        self.assertEqual(self.path.read_text(), self.page)
        self.assertIn("src/components/index.tsx", self.r["diff"])
        self.edit("prop", name="variant", value="danger")
        self.assertEqual(
            self.preview.page.locator("button").evaluate_all("(a)=>a.map(e=>e.dataset.fcVariant)"),
            ["danger", "secondary"],
        )
        self.edit("prop", name="variant", value="inherit")
        self.assertEqual(self.path.read_text(), self.page)
        for _ in range(3):
            self.edit("undo")
        self.assertEqual(self.library.read_text(), self.module)
        self.assertEqual(self.path.read_text(), self.page)
        self.edit("redo")
        self.assertIn("secondary", self.library.read_text())

    def test_watch_jsx_and_conflict(self):
        alt = self.path.with_suffix(".jsx")
        self.path.rename(alt)
        self.r = self.preview.run(self.req)
        self.edit("text", value="บันทึก")
        self.assertIn("บันทึก", alt.read_text())
        self.library.write_text(self.module.replace("{}", '{"size":"large"}'))
        self.assertTrue(self.edit("watch", dirty=True)["conflict"])
        self.assertTrue(self.edit("style", values={"width": "33px"})["conflict"])
        self.edit("reload")
        self.assertFalse(self.r["undo"])
        self.assertEqual(self.r["nodes"][1]["props"]["default size"], "large")
        self.path.write_text(self.page)
        with self.assertRaises(ValueError):
            self.preview.run(self.req)

    def test_token_shared_and_history(self):
        original = self.tokens.read_bytes()
        self.edit("token", name="--primary", value="#765432")
        self.edit("shared", values={"color": "var(--primary)"})
        self.assertEqual(self.r["nodes"][2]["computed"]["color"], "rgb(118, 84, 50)")
        self.edit("undo")
        self.edit("undo")
        self.assertEqual(self.tokens.read_bytes(), original)
        with self.assertRaises(ValueError):
            self.edit("token", name="--primary", value="red;} #unsafe {")
        self.assertEqual(self.tokens.read_bytes(), original)

    def test_file_guards(self):
        other = self.path.with_name("other.tsx")
        self.path.rename(other)
        self.path.symlink_to(other)
        with self.assertRaises(ValueError):
            self.edit("text", value="unsafe")
        self.assertEqual(other.read_text(), self.page)

    def test_write_collision(self):
        editor = self.preview.editor
        render = editor.render

        def race(*args):
            reply = render(*args)
            self.library.write_text(self.module + " // external")
            return reply

        editor.render = race
        self.assertTrue(self.edit("prop", name="default variant", value="danger")["conflict"])
        self.assertEqual(self.library.read_text(), self.module + " // external")


if __name__ == "__main__":
    unittest.main()

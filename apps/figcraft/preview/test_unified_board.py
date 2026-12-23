"""End-to-end source editing with Chromium and an original synthetic board."""

import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from preview import Preview, sync_playwright
from react_source import COMPONENTS, MANIFEST, SHEET
from unified_board import BoardDocument
from unified_components import COMPONENT_FILE, EMPTY_MODULE, SharedComponents, add_definition


class ImagePickerTest(unittest.TestCase):
    def test_only_manifest_images_can_replace_a_linked_literal(self):
        original = '<Page><Img src="assets/a.svg" /><Img src="other.svg" /></Page>'
        doc = BoardDocument(original, SharedComponents(EMPTY_MODULE))
        doc.images = ("assets/a.svg", "assets/b.webp")
        linked, other = [n for n in doc.parser.nodes if n.component == "Img"]
        self.assertEqual(doc.props(linked)["src"], doc.images[0])
        self.assertNotIn("src", doc.props(other))
        op = dict(kind="prop", id=linked.identifier, name="src", value=doc.images[1])
        edited, selected = doc.edit(op)
        self.assertEqual(edited, original.replace(doc.images[0], doc.images[1]))
        self.assertEqual(selected, linked.identifier)
        for value in ("../outside.svg", "https://example.org/a.svg", "assets/unlisted.svg"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                doc.edit(dict(op, value=value))
        with self.assertRaises(ValueError):
            doc.edit(dict(op, id=other.identifier))


class UnifiedBoardTest(unittest.TestCase):
    file = "sample.dc.html"
    source_id = "5" * 32
    initial_page = """import { Div, Page, P, Section } from "../components";
export default function Board(){ return (
/* @canvas */
<Page><Div><Section style="padding: 12px;"><P>Original</P></Section><P>Neighbor</P></Div></Page>
/* @endcanvas */
); }
"""

    @classmethod
    def setUpClass(cls):
        playwright = sync_playwright().start()
        cls.addClassCleanup(playwright.stop)
        cls.preview = Preview(playwright)
        cls.addClassCleanup(cls.preview.close)

    def setUp(self):
        fixture = tempfile.TemporaryDirectory()
        self.addCleanup(fixture.cleanup)
        self.root = Path(fixture.name)
        self.page = self.root / "src/pages/sample.tsx"
        self.shared = self.root / COMPONENT_FILE
        self.sheet = self.root / SHEET
        self.primitive = self.root / COMPONENTS
        self.page.parent.mkdir(parents=True)
        self.shared.parent.mkdir(parents=True)
        self.sheet.parent.mkdir(parents=True)
        self.page.write_text(self.initial_page)
        self.shared.write_text(EMPTY_MODULE)
        self.sheet.write_text(":root { --primary: #123456; }\n/* @shared */\n")
        self.primitive.write_text("export const buttonDefaults = /* @defaults */ {} /* @enddefaults */;\n")
        (self.root / self.file).write_text(
            "<!doctype html><html><head></head><body><x-dc><helmet></helmet>original</x-dc></body></html>"
        )
        self.destination = self.page.with_name("destination.tsx")
        self.destination_initial = self.initial_page.replace(
            "<Div><Section style=\"padding: 12px;\"><P>Original</P></Section><P>Neighbor</P></Div>",
            "<Div><P>Destination</P></Div>")
        self.destination.write_text(self.destination_initial)
        (self.root / "destination.dc.html").write_text((self.root / self.file).read_text())
        for file, data in [
            (MANIFEST, {"version": 1, "unified": True}),
            (".figcraft-code-preview-boards.json", {self.file: [390, 420], "destination.dc.html": [390, 420]}),
            (".figcraft-code-preview-files.json", [self.file, "destination.dc.html"]),
        ]:
            (self.root / file).write_text(json.dumps(data))
        (self.root / ".figcraft-code-preview-id").write_text(self.source_id)
        self.result = self.preview.run({
            "op": "open", "file": self.file, "root": fixture.name,
            "editor": True, "sourceId": self.source_id, "full": True,
        })
        self.assertTrue(self.result.get("unified"))

    def action(self, kind, identifier=None, **options):
        request = dict(kind=kind, revision=self.result["revision"], **options)
        if identifier is not None:
            request["id"] = identifier
        response = self.preview.run({"op": "design", "action": request})
        if response.get("ok") and not response.get("unchanged"):
            self.result = response
        return response

    def node(self, component, text=None):
        return next(
            node for node in self.result["nodes"]
            if node["component"] == component and (text is None or (node["text"] or "").strip() == text)
        )

    def test_variant_on_shared_button_and_inheritance(self):
        self.shared.write_text(add_definition(EMPTY_MODULE, "SaveAction", '<Button variant="primary">Save</Button>'))
        self.page.write_text('import { SaveAction } from "../components/shared";\n'
                             + self.initial_page.replace("<P>Neighbor</P>", "<SaveAction />"))
        self.assertTrue(self.action("watch")["ok"])
        save = self.node("SaveAction")
        self.assertFalse(save["canText"])
        self.assertEqual(save["props"]["variant"], "inherit")
        before = self.page.read_bytes()
        self.assertTrue(self.action("prop", save["id"], name="variant", value="danger")["ok"])
        self.assertEqual(self.preview.page.locator("button").get_attribute("data-fc-variant"), "danger")
        self.assertTrue(self.action("prop", save["id"], name="variant", value="inherit")["ok"])
        self.assertEqual(self.preview.page.locator("button").get_attribute("data-fc-variant"), "primary")
        self.assertEqual(self.page.read_bytes(), before)

    def test_extract_undo_redo_and_edit_shared_definition(self):
        target = self.node("Section")
        extracted = self.action("extract", target["id"], name="Card", slot=True)
        self.assertTrue(extracted["ok"])
        self.assertIn("<Card><P>Original</P></Card>", self.page.read_text())
        self.assertIn("<Slot />", self.shared.read_text())
        self.assertIn("src/pages/sample.tsx", extracted["diff"])
        self.assertIn(COMPONENT_FILE, extracted["diff"])
        self.assertEqual(self.preview.page.locator("section p").text_content(), "Original")
        self.assertTrue(self.action("undo")["ok"])
        self.assertEqual(self.page.read_text(), self.initial_page)
        self.assertEqual(self.shared.read_text(), EMPTY_MODULE)
        self.assertTrue(self.action("redo")["ok"])
        caller = self.node("Card")
        self.assertTrue(caller["canEditShared"])
        self.assertTrue(self.action("style", caller["id"], values={"width": "240px"})["ok"])
        self.assertIn('padding: 12px; width: 240px', self.page.read_text())
        neighbor = self.node("P", "Neighbor")
        self.assertTrue(self.action("insert", neighbor["id"], name="Card", source=COMPONENT_FILE, position="after")["ok"])
        self.assertEqual(self.preview.page.locator("section").count(), 2)
        caller = self.node("Card")
        self.assertTrue(self.action("editShared", caller["id"])["ok"])
        self.assertEqual(self.result["componentEditing"], "Card")
        definition = self.node("Section")
        self.assertFalse(definition["canDelete"])
        self.assertTrue(self.action("style", definition["id"], values={"background-color": "red"})["ok"])
        self.assertIn("background-color: red", self.shared.read_text())
        self.assertTrue(self.action("backToBoard")["ok"])
        self.assertIsNone(self.result["componentEditing"])
        colors = self.preview.page.locator("section").evaluate_all("(nodes)=>nodes.map(n=>getComputedStyle(n).backgroundColor)")
        # One caller overrides the whole root style, the other inherits it.
        self.assertEqual(colors, ["rgba(0, 0, 0, 0)", "rgb(255, 0, 0)"])

    def test_cross_board_move_shared_instance_undo_and_redo(self):
        target = self.node("Section")
        self.assertTrue(self.action("extract", target["id"], name="Card", slot=True)["ok"])
        before = self.page.read_text()
        shared = self.shared.read_text()
        caller = self.node("Card")
        moved = self.action("moveAcross", caller["id"], targetBoard="destination.dc.html")
        self.assertTrue(moved["ok"])
        self.assertNotIn("<Card>", self.page.read_text())
        self.assertIn('<Card><P>Original</P></Card>', self.destination.read_text())
        self.assertIn('import { Card } from "../components/shared";', self.destination.read_text())
        self.assertEqual(moved["destinationBoard"], "destination.dc.html")
        self.assertTrue(moved["destinationSelection"])
        self.assertEqual(self.shared.read_text(), shared)
        destination = self.destination.read_text()
        for file in ("destination.dc.html", self.file):
            self.result = self.preview.run({"op": "open", "file": file, "root": str(self.root),
                                            "editor": True, "sourceId": self.source_id, "full": True})
        self.assertTrue(self.result["undo"])
        self.assertTrue(self.action("undo")["ok"])
        self.assertEqual(self.page.read_text(), before)
        self.assertEqual(self.destination.read_text(), self.destination_initial)
        self.assertTrue(self.action("redo")["ok"])
        self.assertEqual(self.destination.read_text(), destination)
        self.destination.write_text(destination + "// External save\n")
        self.assertTrue(self.action("undo")["conflict"])
        self.assertTrue(self.destination.read_text().endswith("// External save\n"))

    def test_cross_board_point_uses_measured_target_and_rejects_stale_destination(self):
        dest = self.preview.run({"op": "open", "file": "destination.dc.html", "root": str(self.root),
                                 "editor": True, "sourceId": self.source_id, "full": True})
        item = next(row for row in dest["nodes"] if row["component"] == "P")
        x, y, w, h = item["rect"]
        self.result = self.preview.run({"op": "open", "file": self.file, "root": str(self.root),
                                        "editor": True, "sourceId": self.source_id, "full": True})
        target = self.node("Section")
        self.destination.write_text(self.destination_initial + "// external save\n")
        result = self.action("moveAcross", target["id"], targetBoard="destination.dc.html",
                             targetPoint=[x + w / 2, y + h / 4], targetRevision=dest["revision"])
        self.assertTrue(result["conflict"])
        self.assertEqual(self.page.read_text(), self.initial_page)
        result = self.action("moveAcross", target["id"], targetBoard="destination.dc.html",
                             targetPoint=[x + w / 2, y + h / 4])
        self.assertTrue(result["ok"])
        self.assertIn("</Section><P>Destination", self.destination.read_text())

    def test_cross_board_freeform_uses_static_absolute_offsets(self):
        target = self.node("Section")
        result = self.action("moveAcross", target["id"], targetBoard="destination.dc.html",
                             mode="freeform", targetPoint=[42, 94])
        self.assertTrue(result["ok"])
        self.assertIn("position: absolute", self.destination.read_text())
        self.assertIn("left: 42.00px", self.destination.read_text())
        self.assertIn("top: 94.00px", self.destination.read_text())

    def test_cross_board_rejects_unique_bindings_and_can_empty_source(self):
        self.page.write_text(self.initial_page.replace("<Section style=", '<Section id="unique" style='))
        self.assertTrue(self.action("watch")["ok"])
        target = self.node("Section")
        with self.assertRaises(ValueError):
            self.action("moveAcross", target["id"], targetBoard="destination.dc.html")
        self.assertEqual(self.destination.read_text(), self.destination_initial)
        self.page.write_text(self.initial_page)
        self.assertTrue(self.action("watch")["ok"])
        target = self.node("Div")
        self.assertTrue(self.action("moveAcross", target["id"], targetBoard="destination.dc.html")["ok"])
        self.assertIn("<Page></Page>", self.page.read_text())
        self.assertTrue(self.action("undo")["ok"])
        self.assertEqual(self.page.read_text(), self.initial_page)

    def test_cross_board_commit_rolls_back_first_file(self):
        target = self.node("Section")
        real_replace = os.replace

        def interrupted(source, destination, *args, **kwargs):
            if destination == self.page.name:
                raise OSError("second file interruption")
            return real_replace(source, destination, *args, **kwargs)

        with patch("unified_files.os.replace", side_effect=interrupted):
            result = self.action("moveAcross", target["id"], targetBoard="destination.dc.html")
        self.assertTrue(result["conflict"])
        self.assertEqual(self.page.read_text(), self.initial_page)
        self.assertEqual(self.destination.read_text(), self.destination_initial)
        self.assertFalse(list(self.root.rglob(".fc-*")))

    def test_atomic_extraction_rollback_and_external_conflict(self):
        target = self.node("Section")
        real_replace = os.replace

        def interrupted(source, destination, *args, **kwargs):
            if destination == self.page.name:
                raise OSError("synthetic second-file commit interruption")
            return real_replace(source, destination, *args, **kwargs)

        with patch("unified_files.os.replace", side_effect=interrupted):
            result = self.action("extract", target["id"], name="Card", slot=True)
        self.assertTrue(result["conflict"])
        self.assertEqual(self.page.read_text(), self.initial_page)
        self.assertEqual(self.shared.read_text(), EMPTY_MODULE)
        self.assertFalse(list(self.root.rglob(".fc-*")))
        self.assertTrue(self.action("reload")["ok"])
        self.page.write_text(self.initial_page + "// External source edit\n")
        result = self.action("style", target["id"], values={"width": "123px"})
        self.assertTrue(result["conflict"])
        self.assertTrue(self.page.read_text().endswith("// External source edit\n"))
        self.assertEqual(self.shared.read_text(), EMPTY_MODULE)


if __name__ == "__main__":
    unittest.main()

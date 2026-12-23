"""Original synthetic JSX fixtures for annotated-board structural edits."""

import unittest

from react_source import JsxDocument
from unified_components import EMPTY_MODULE, SharedComponents, add_definition
from unified_edit import describe, edit, extract, library, PRIMITIVES, SHARED


def document(text, module=EMPTY_MODULE):
    return JsxDocument(text, SharedComponents(module))


def apply(doc, kind, identifier, **options):
    return edit(doc, dict(kind=kind, id=identifier, **options))


class UnifiedEditTest(unittest.TestCase):
    def test_batch_styles_and_selection_remapping(self):
        doc = document('<Page><Div><P style="color: red">A</P><P>B</P></Div></Page>')
        changed, selected = apply(
            doc, "styles", 2, ids=[1, 2, 3], edits=[
                {"id": 2, "values": {"color": "blue", "width": "90px"}},
                {"id": 3, "values": {"height": "28px"}},
            ],
        )
        self.assertEqual(doc.edit_selection, [1, 2, 3])
        self.assertEqual(selected, 2)
        revised = doc.with_text(changed)
        self.assertEqual(revised.describe(2)["style"], {"color": "blue", "width": "90px"})
        self.assertEqual(revised.describe(3)["style"], {"height": "28px"})
        with self.assertRaises(ValueError):
            apply(doc, "styles", 2, ids=[2, 3], edits=[
                {"id": 2, "values": {"width": '10px; display:none'}},
                {"id": 3, "values": {"height": "28px"}},
            ])

    def test_group_ungroup_wrap_and_multiple_transfers(self):
        text = '<Page><Div><P>A</P>&#10;<P>B</P><P>C</P></Div><Section /></Page>'
        doc = document(text)
        grouped, selected = apply(doc, "group", 3, ids=[3, 2])
        self.assertIn("<Div><P>A</P>&#10;<P>B</P></Div>", grouped)
        self.assertTrue(describe(doc.with_text(grouped), doc.with_text(grouped).node(selected))["canUngroup"])
        ungrouped, _ = apply(doc.with_text(grouped), "ungroup", selected)
        self.assertEqual(ungrouped, text)
        moved, selected = apply(doc, "move", 3, ids=[2, 3], target=5, position="inside")
        self.assertIn("<Section ><P>A</P>&#10;<P>B</P></Section>", moved)
        self.assertEqual(doc.with_text(moved).describe(selected)["text"], "B")
        pasted, selected = apply(doc, "paste", 3, ids=[2, 3], target=3, position="after")
        self.assertEqual(pasted.count("<P>A</P>"), 2)
        self.assertEqual(doc.with_text(pasted).describe(selected)["text"], "B")
        duplicated, _ = apply(doc, "duplicate", 3, ids=[2, 3])
        self.assertEqual(duplicated, pasted)
        deleted, selected = apply(doc, "delete", 2, ids=[2, 3])
        self.assertIn("<P>C</P>", deleted)
        self.assertNotIn("<P>A</P>", deleted)
        self.assertEqual(selected, 1)
        wrapped, _ = apply(doc, "wrap", 4)
        self.assertIn("<Div><P>C</P></Div>", wrapped)

    def test_protects_bindings_and_noncontiguous_sources(self):
        doc = document('<Page><Div><Button onClick="{{handler}}">Run</Button><P>A</P><P>B</P><P>C</P></Div><Section /></Page>')
        for kind in ("duplicate", "delete", "copy", "wrap"):
            with self.subTest(kind=kind), self.assertRaises(ValueError):
                apply(doc, kind, 2)
        with self.assertRaises(ValueError):
            apply(doc, "move", 2, target=6, position="inside")
        with self.assertRaises(ValueError):
            apply(doc, "group", 3, ids=[3, 5])
        with self.assertRaises(ValueError):
            apply(doc, "move", 1, target=3, position="inside")
        changed, _ = apply(doc, "move", 2, target=3, position="after")
        self.assertIn('<P>A</P><Button onClick="{{handler}}">Run</Button>', changed)
        conditional = document('<Page><Div><ScIf cond="{{shown}}"><P>Bound</P></ScIf><P>A</P></Div></Page>')
        with self.assertRaises(ValueError):
            apply(conditional, "delete", 2)

    def test_generated_import_names_cannot_shadow_existing_declarations(self):
        doc = document("<Page><Div><P>Title</P></Div></Page>")
        for name in ("Board", "ReactElement", "TemplateProps", "Slot", "Button"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                extract(doc, {"id": 2, "name": name})
            with self.subTest(name=name), self.assertRaises(ValueError):
                add_definition(EMPTY_MODULE, name, "<P>Title</P>")

    def test_extract_insert_swap_and_slot_nesting(self):
        doc = document('<Page><Div><Section style="color: red"><P>Keep</P></Section><P>Next</P></Div></Page>')
        changed, anchor, name, body = extract(doc, {"id": 2, "name": "Card", "slot": True})
        self.assertEqual(body, '<Section style="color: red"><Slot /></Section>')
        self.assertEqual(changed[anchor:anchor + 6], "<Card>")
        module = add_definition(EMPTY_MODULE, name, body)
        card = document(changed, module)
        self.assertTrue(describe(card, card.node(2))["canInsert"])
        self.assertTrue(describe(card, card.node(2))["canEditShared"])
        self.assertIn({"name": "Card", "source": SHARED}, library(card)[0])
        unchanged, _ = apply(card, "style", 2, values={"color": "red"})
        self.assertEqual(unchanged, changed)
        styled, _ = apply(card, "style", 2, values={"width": "200px"})
        self.assertIn('style="color: red; width: 200px"', styled)
        inserted, selected = apply(card, "insert", 2, source=PRIMITIVES, name="Button")
        self.assertIn("<Card><P>Keep</P><Button>Button</Button></Card>", inserted)
        self.assertEqual(card.with_text(inserted).node(selected).component, "Button")
        module = add_definition(module, "Panel", "<Div><Slot /></Div>")
        card = document(changed, module)
        swapped, selected = apply(card, "swap", 2, name="Panel", source=SHARED)
        self.assertEqual(card.with_text(swapped).node(selected).component, "Panel")
        self.assertIn("<Panel><P>Keep</P></Panel>", swapped)
        module = add_definition(module, "ListBox", "<Div><Ul><Slot /></Ul></Div>")
        list_box = document("<Page><Div><ListBox /></Div></Page>", module)
        with self.assertRaises(ValueError):
            apply(list_box, "insert", 2, name="P", source=PRIMITIVES)
        module = add_definition(module, "Fixed", "<Div><P>Static</P></Div>")
        card = document(changed, module)
        with self.assertRaises(ValueError):
            apply(card, "swap", 2, name="Fixed", source=SHARED)

    def test_definition_logic_and_root_protection(self):
        module = add_definition(EMPTY_MODULE, "Bound", '<Div id="unique"><P>Content</P></Div>')
        doc = document("<Page><Div><Bound /><Section /></Div></Page>", module)
        self.assertFalse(describe(doc, doc.node(2))["canCopy"])
        with self.assertRaises(ValueError):
            apply(doc, "move", 2, target=3, position="inside")
        self.assertNotIn({"name": "Bound", "source": SHARED}, library(doc)[0])
        with self.assertRaises(ValueError):
            apply(doc, "insert", 3, name="Bound", source=SHARED)
        editor = document("<Page><Div><P>A</P><Slot /></Div></Page>", module)
        editor.editing_shared = "Bound"
        self.assertFalse(describe(editor, editor.node(1))["canDelete"])
        self.assertFalse(describe(editor, editor.node(1))["canPlaceSibling"])
        changed, _ = apply(editor, "insert", 2, name="P", source=PRIMITIVES, position="after")
        self.assertIn("<P>A</P><P>Text</P><Slot />", changed)


if __name__ == "__main__":
    unittest.main()

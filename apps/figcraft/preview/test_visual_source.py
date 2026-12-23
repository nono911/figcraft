"""Source-edit behavior using synthetic templates only."""

import re
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from visual_source import Document


class SourceEditTest(unittest.TestCase):
    def id_at(self, doc, literal):
        return doc.starts[doc.text.index(literal)]

    def test_markers_are_transient_and_do_not_enter_scripts_or_icons(self):
        source = (
            '<x-dc><helmet><style>p { color: red }</style></helmet>'
            '<section><svg><path d="M0 0"></path></svg><p>Hello</p></section></x-dc>'
            '<script type="text/x-dc">const sample = "<p>literal</p>";</script>'
        )
        doc = Document(source)
        result = doc.instrument()
        self.assertEqual(re.sub(r' data-fc-edit="\d+"', "", result), source)
        self.assertEqual(len(doc.nodes), 3)
        self.assertIn('<svg data-fc-edit="', result)
        self.assertNotIn('<path data-fc-edit=', result)
        self.assertTrue(result.endswith('<script type="text/x-dc">const sample = "<p>literal</p>";</script>'))

    def test_text_label_next_to_icon_preserves_markup_and_escapes_text(self):
        source = '<x-dc><button onClick="{{pick}}"><svg></svg>  A &amp; B  </button></x-dc>'
        doc = Document(source)
        identifier = self.id_at(doc, "<button")
        self.assertEqual(doc.describe(identifier)["text"], "A & B")
        result, selected = doc.edit({"kind": "text", "id": identifier, "value": "ไทย <&>"})
        self.assertEqual(selected, identifier)
        self.assertEqual(result, source.replace("A &amp; B", "ไทย &lt;&amp;&gt;"))
        with self.assertRaises(ValueError):
            doc.edit({"kind": "text", "id": identifier, "value": "{{unsafe}}"})
        self.assertEqual(doc.edit({"kind": "text", "id": identifier, "value": "A & B"})[0], source)

    def test_text_expressions_and_multiple_text_runs_are_protected(self):
        source = '<x-dc><div><p>Hi {{item}}</p><p>A<strong>B</strong>C</p></div></x-dc>'
        doc = Document(source)
        for snippet in ("<p>Hi", "<p>A"):
            identifier = self.id_at(doc, snippet)
            self.assertIsNone(doc.describe(identifier)["text"])
            with self.assertRaises(ValueError):
                doc.edit({"kind": "text", "id": identifier, "value": "Change"})

    def test_css_targeted_edit_with_entities_and_binding(self):
        source = (
            '<x-dc><div STYLE="font-family: &quot;A; B&quot;;  color : red ; '
            'opacity: {{fade}}; /* keep */ width: 12px" title="keep">Value</div></x-dc>'
        )
        doc = Document(source)
        identifier = self.id_at(doc, "<div")
        self.assertEqual(doc.describe(identifier)["style"]["font-family"], '"A; B"')
        result, selected = doc.edit({"kind": "style", "id": identifier,
            "values": {"color": "blue", "height": "24px"}})
        self.assertEqual(selected, identifier)
        self.assertEqual(result, source.replace("red", "blue").replace("12px", "12px; height: 24px"))
        with self.assertRaisesRegex(ValueError, "template expression"):
            doc.edit({"kind": "style", "id": identifier, "values": {"opacity": ""}})
        stripped, _ = doc.edit({"kind": "style", "id": identifier, "values": {"width": ""}})
        self.assertIn("/* keep */ ", stripped)
        self.assertNotIn("width:", stripped)
        self.assertEqual(doc.edit({"kind": "style", "id": identifier, "values": {"color": "red"}})[0], source)

    def test_css_syntax_and_attribute_injection(self):
        doc = Document("<div>Text</div>")
        for value in ("red; width: 20px", "{{danger}}", "rgb(1, 2", "red/*comment*/", "red\\"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                doc.edit({"kind": "style", "id": 1, "values": {"color": value}})
        result, _ = doc.edit({"kind": "style", "id": 1, "values": {"font-family": '"data-x=on", serif'}})
        self.assertEqual(Document(result).describe(1)["style"]["font-family"], '"data-x=on", serif')
        self.assertIn('&quot;data-x=on&quot;', result)
        expression = Document('<div style="{{computed}}"></div>')
        self.assertFalse(expression.describe(1)["canStyle"])

    def test_unquoted_void_attributes_preserve_actual_values(self):
        source = '<x-dc><div><img src=asset/></div></x-dc>'
        doc = Document(source)
        self.assertIn("src=asset/ data-fc-edit=", doc.instrument())
        doc = Document('<div style=color:red>One</div>')
        result, _ = doc.edit({"kind": "style", "id": 1, "values": {"color": "blue"}})
        self.assertEqual(result, '<div style="color:blue">One</div>')

    def test_sibling_move_preserves_handler_and_changes_selected_id(self):
        source = (
            '<x-dc><main><section><button onClick="{{go}}">First</button></section>\n'
            '<section><p>Second</p></section></main></x-dc><script>const go = 1;</script>'
        )
        doc = Document(source)
        identifier = self.id_at(doc, "<section><button")
        target = self.id_at(doc, "<section><p")
        self.assertTrue(doc.describe(identifier)["canMove"])
        self.assertFalse(doc.describe(identifier)["canDelete"])
        result, selected = doc.edit({"kind": "move", "id": identifier, "target": target, "position": "after"})
        changed = Document(result)
        self.assertGreater(result.index("First"), result.index("Second"))
        self.assertEqual(changed.node(selected).start, result.index("<section><button"))
        self.assertIn('onClick="{{go}}"', result)
        self.assertTrue(result.endswith("<script>const go = 1;</script>"))

    def test_duplicate_delete_and_static_reparent(self):
        source = '<x-dc><main><div><p>A</p></div><section><p>B</p></section></main></x-dc>'
        doc = Document(source)
        identifier = self.id_at(doc, "<p>A")
        target = self.id_at(doc, "<section")
        result, selected = doc.edit({"kind": "move", "id": identifier, "target": target, "position": "inside"})
        changed = Document(result)
        self.assertEqual(changed.describe(selected)["text"], "A")
        self.assertIn("<section><p>B</p><p>A</p></section>", result)
        duplicate, duplicate_id = changed.edit({"kind": "duplicate", "id": selected})
        new = Document(duplicate)
        self.assertEqual(new.describe(duplicate_id)["text"], "A")
        self.assertEqual(duplicate.count("<p>A</p>"), 2)
        deleted, parent = new.edit({"kind": "delete", "id": duplicate_id})
        self.assertEqual(deleted, result)
        self.assertEqual(Document(deleted).describe(parent)["tag"], "section")

    def test_unsafe_structure_protects_ids_scope_and_cycles(self):
        source = (
            '<x-dc><div><section id="bound"><p>A</p></section><section><p>B</p></section>'
            '<sc-for list="{{items}}"><p>{{row}}</p></sc-for></div></x-dc>'
        )
        doc = Document(source)
        bound_id = self.id_at(doc, '<section id=')
        target = self.id_at(doc, "<section><p>")
        loop = self.id_at(doc, "<p>{{row}}")
        for op in (
            {"kind": "duplicate", "id": bound_id},
            {"kind": "delete", "id": bound_id},
            {"kind": "move", "id": bound_id, "target": target, "position": "inside"},
            {"kind": "move", "id": loop, "target": target, "position": "before"},
            {"kind": "move", "id": bound_id, "target": self.id_at(doc, "<p>A"), "position": "after"},
        ):
            with self.subTest(op=op), self.assertRaises(ValueError):
                doc.edit(op)
        edited, _ = doc.edit({"kind": "style", "id": loop, "values": {"color": "red"}})
        self.assertIn('<p style="color: red">{{row}}</p>', edited)

    def test_raw_text_is_not_instrumented(self):
        source = '<div><textarea><p>Plain text</p></textarea><p>Label</p></div>'
        result = Document(source).instrument()
        self.assertIn("<p>Plain text</p></textarea>", result)
        self.assertIn('data-fc-edit=', result)


if __name__ == "__main__":
    unittest.main()

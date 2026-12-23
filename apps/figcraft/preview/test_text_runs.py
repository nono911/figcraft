"""Synthetic source and measurement fixtures for canvas text editing."""
import unittest
from html import unescape

from react_source import literal
from text_runs import attach, edit
from unified_board import BoardDocument
from unified_components import EMPTY_MODULE, SharedComponents


class TextRunTests(unittest.TestCase):
    def document(self, source, instances):
        source = source.replace("{", literal("{")).replace("}", literal("}"))
        doc = BoardDocument("<Page><Div>" + source + "</Div></Page>", SharedComponents(EMPTY_MODULE))
        nodes = [{"id": 1}]
        measured = [{"id": 1, "runs": [
            dict(text=text, dynamic=dynamic, rects=[[x, 4, 55, 17]])
            for x, (text, dynamic) in enumerate(runs)]} for runs in instances]
        attach(doc, nodes, measured)
        return doc, nodes[0].get("textRuns", [])

    def test_mixed_literals_and_two_interpolations_keep_sibling_source(self):
        token = "&#123;&#123;item.name&#125;&#125;"
        source = "<Span>icon</Span> ผู้เรียน " + token + " / {{total}}"
        doc, runs = self.document(source, [[(" ผู้เรียน ", False), ("เอ", True), (" / ", False), ("7", True)]])
        self.assertEqual([r["text"] for r in runs], ["ผู้เรียน", "เอ", "/", "7"])
        result, offset = edit(doc, dict(id=1, run=0, value="รายชื่อ & <ทีม>"))
        self.assertEqual(result, doc.text.replace("ผู้เรียน", "รายชื่อ &amp; &lt;ทีม&gt;"))
        self.assertIsNone(offset)
        result, offset = edit(doc, dict(id=1, run=1, value="บี"))
        self.assertIn(token, result)
        self.assertIn("item.name === 'เอ'", unescape(result))
        self.assertIn("item.name !== 'เอ'", unescape(result))
        self.assertIn(" / {{total}}", unescape(result))
        self.assertTrue(result[offset:].startswith("<Span"))
        self.assertIn(offset, doc.with_text(result).starts)

    def test_later_record_still_binds_after_first_record_is_renamed(self):
        doc, _ = self.document("{{row.title}}", [[("first", True)], [("second", True)]])
        result, _ = edit(doc, dict(id=1, run=0, value="custom one"))
        revised = doc.with_text(result)
        rows = [{"id": 1}]
        attach(revised, rows, [{"id": 1, "runs": [dict(text="second", dynamic=True, rects=[[4, 5, 70, 20]])]}])
        updated, _ = edit(revised, dict(id=1, run=0, value="custom two"))
        self.assertIn("custom one", updated)
        self.assertIn("custom two", updated)
        self.assertIn("{{row.title}}", unescape(updated))

    def test_repeated_values_not_guessed(self):
        doc, runs = self.document("{{item.name}}", [[(v, True)] for v in ["ก", "ข", "ก"]])
        self.assertEqual([r["text"] for r in runs], ["ข"])
        for key in [True, -1, 1, "0"]:
            with self.assertRaises(ValueError):
                edit(doc, dict(id=1, run=key, value="wrong"))
        with self.assertRaises(ValueError):
            edit(doc, dict(id=1, run=0, value="{{other}}"))

    def test_ambiguous_and_unsupported_expressions_stay_protected(self):
        for source, value in [("{{x == y}}", "true"), ("{{x}}", "a != b"), ("{{x}}", "{{y}}")]:
            _, runs = self.document(source, [[(value, True)]])
            self.assertFalse(runs)
        _, runs = self.document("{{a}} {{b}}", [[("unknown", True)]])
        self.assertFalse(runs)

    def test_numeric_display_keeps_original_value_and_escapes_replacement(self):
        doc, _ = self.document("{{score}}", [[("12", True)]])
        result, _ = edit(doc, dict(id=1, run=0, value="<test>"))
        self.assertIn("score == '12'", unescape(result))
        self.assertIn("{{score}}", unescape(result))
        self.assertIn("&lt;test&gt;", result)

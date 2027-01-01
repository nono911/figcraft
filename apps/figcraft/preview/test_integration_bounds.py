"""Original synthetic DOM examples for the read-only production projection."""
from unittest import TestCase

from integration_bounds import project
from preview import sync_playwright


class SemanticBounds(TestCase):
    @classmethod
    def setUpClass(cls):
        pw = cls.enterClassContext(sync_playwright())
        browser = pw.chromium.launch()
        cls.addClassCleanup(browser.close)
        cls.page = browser.new_page(viewport={"width": 640, "height": 360})

    def compare(self, before, after, style="", prop=None):
        self.page.set_content(
            '<div style="display:flex;align-items:center">'
            f'<div id="copy" style="{style}">{before if not prop else "Sample"}</div>'
            '<span data-fc-component="Span"><b data-fc-component="B">Badge</b></span></div>')
        row = dict(field=[0, "style" if prop else "text", prop or "0"], design=before, code=after)
        return project(self.page, self.page.locator("#copy"), row)

    def test_preserves_common_thai_middle_and_measures_badge(self):
        left, right, changes = self.compare("เก่า🌱ต้นไม้", "🌱ต้นไม้ในสวนของฉัน")
        removed, added, moved = changes
        self.assertEqual((removed["kind"], removed["before"], removed["production"]),
                         ("remove", "เก่า", []))
        self.assertEqual((added["kind"], added["after"], added["design"]),
                         ("add", "ในสวนของฉัน", []))
        self.assertLess(removed["design"][0][2], left[0][2])
        self.assertGreater(added["production"][0][0], right[0][0])
        self.assertEqual(moved["kind"], "move")
        self.assertGreater(moved["production"][0][0], moved["design"][0][0])

    def test_combining_mark_replacement_keeps_whole_cluster(self):
        _, _, changes = self.compare("🌱ก่", "🌱ก้")
        edit = changes[0]
        self.assertEqual((edit["kind"], edit["before"], edit["after"]), ("text", "ก่", "ก้"))
        self.assertTrue(edit["design"] and edit["production"])

    def test_wrapped_insertion_has_separate_line_rectangles(self):
        _, _, changes = self.compare("A", "A" + "x" * 25, "width:44px;overflow-wrap:anywhere")
        rects = changes[0]["production"]
        self.assertGreater(len(rects), 1)
        self.assertLess(rects[0][1], rects[-1][1])

    def test_style_values_and_already_applied(self):
        _, _, changes = self.compare("4px", "12px", "padding:4px", "padding")
        style = changes[0]
        self.assertEqual((style["kind"], style["property"], style["before"], style["after"]),
                         ("style", "padding", "4px", "12px"))
        self.assertGreater(style["production"][0][2], style["design"][0][2])
        self.assertEqual(self.compare("Same", "Same")[2], [])

    def test_badge_leaves_and_reenters_viewport(self):
        style = "white-space:nowrap;flex:none"
        short, long = "A", "A" * 100
        for before, after, op, absent in [(short, long, "remove", "production"),
                                          (long, short, "add", "design")]:
            _, _, changes = self.compare(before, after, style)
            badge, = [change for change in changes if change["property"] == "visibility"]
            self.assertEqual(badge["kind"], op)
            self.assertEqual(badge[absent], [])

"""Original synthetic review fixtures, with no production data."""
import unittest

from integration_review import analyze, apply, can_update, components, project, reconcile, update_draft


BASE = """export function Tile() {
  const root = (
    /* @component Tile */
    <Div style="gap: 2px"><H1>Heading</H1><Form><Span>Name</Span></Form></Div>
    /* @endcomponent */
  );
  return root;
}
"""


class ReviewTests(unittest.TestCase):
    def test_partial_merge_preserves_logic_and_unrelated_changes(self):
        code = BASE.replace("return root", "audit(); return root")
        design = BASE.replace("Heading", "Next").replace("2px", "4px").replace("Name", "Other")
        rows = analyze(BASE, design, code, "Tile", 5)
        self.assertEqual([r["safe"] for r in rows], [True, True, False])
        self.assertEqual(components(code), ["Tile"])
        merged = apply(BASE, design, code, "Tile", [rows[1]["id"]])
        self.assertEqual(merged, code.replace("Heading", "Next"))
        ancestor = reconcile(BASE, design, merged, "Tile")
        self.assertEqual(ancestor, BASE.replace("Heading", "Next"))
        self.assertEqual(len(analyze(ancestor, design, merged, "Tile")), 2)
        for ids in ([], [rows[2]["id"]], [rows[1]["id"]] * 2):
            with self.assertRaises(ValueError):
                apply(BASE, design, code, "Tile", ids)
        with self.assertRaises(ValueError):
            apply(BASE, design, merged, "Tile", [rows[0]["id"]])

    def test_conflicts_and_production_only_changes(self):
        code = BASE.replace("Heading", "Production").replace("2px", "3px")
        design = BASE.replace("Heading", "Design")
        rows = analyze(BASE, design, code, "Tile")
        self.assertTrue(rows[0]["code_only"])
        self.assertTrue(rows[1]["conflict"])
        self.assertFalse(any(r["safe"] for r in rows))
        self.assertEqual(project(design, code, "Tile"), code)
        self.assertEqual(reconcile(BASE, design, code, "Tile"), BASE)

    def test_style_insertion_and_projection(self):
        design = BASE.replace("<H1>", '<H1 style="color: #123456; font-weight: 600">')
        rows = analyze(BASE, design, BASE, "Tile")
        merged = apply(BASE, design, BASE, "Tile", [r["id"] for r in rows])
        self.assertEqual(design, merged)
        self.assertEqual(analyze(BASE, project(design, BASE, "Tile"), BASE, "Tile"), [])
        self.assertEqual(reconcile(BASE, design, merged, "Tile"), merged)

    def test_untrusted_structural_and_layout_changes(self):
        for design in (BASE.replace("Heading", "<Nav>Next</Nav>"),
                       BASE.replace("2px", "url(evil)"),
                       BASE.replace("gap", "display").replace("2px", "none"),
                       BASE.replace("<H1>", '<H1 onClick="bad">')):
            rows = analyze(BASE, design, BASE, "Tile")
            self.assertTrue(rows)
            self.assertFalse(any(r["safe"] for r in rows))
            with self.assertRaises(ValueError):
                apply(BASE, design, BASE, "Tile", [r["id"] for r in rows])

    def test_css_rule_and_standalone_export(self):
        for base in ('.Tile { color: #abc; }', 'export function Tile() { return <Div style="color: #abc"/>; }'):
            design = base.replace("#abc", "#123")
            row, = analyze(base, design, base, "Tile")
            self.assertEqual(apply(base, design, base, "Tile", [row["id"]]), design)

    def test_nested_or_duplicate_markers_refused(self):
        nested = BASE.replace("Heading", "/* @component Nested */Heading/* @endcomponent */")
        for malformed in (BASE + BASE, nested, BASE + "/* @endcomponent */"):
            with self.assertRaises(ValueError):
                analyze(BASE, BASE, malformed, "Tile")

    def test_same_restructured_layout_with_divergent_copy_is_a_conflict(self):
        design = BASE.replace("<H1>", "<H2>").replace("</H1>", "</H2>")
        code = design.replace("Heading", "Other")
        row, = analyze(BASE, design, code, "Tile")
        self.assertTrue(row["conflict"])
        self.assertFalse(row["safe"])

    def test_resolution_preserves_evidence_and_requires_explicit_selection(self):
        design = BASE.replace("Heading", "Design").replace("2px", "4px")
        code = BASE.replace("Heading", "Code").replace("2px", "3px")
        args = BASE, design, code, "Tile"
        gap, title = analyze(*args)
        for row in (gap, title):
            self.assertTrue(row["resolvable"] and row["conflict"])
            self.assertFalse(row["safe"])
            with self.assertRaises(ValueError):
                apply(*args, [row["id"]])
        choices = {gap["id"]: {"choice": "design"},
                   title["id"]: {"choice": "manual", "value": "Together"}}
        resolved = analyze(*args, decisions=choices)
        for original, row in zip((gap, title), resolved):
            for key in ("before", "design", "code", "id"):
                self.assertEqual(original[key], row[key])
            self.assertFalse(row["conflict"])
            self.assertTrue(row["safe"])
            self.assertEqual(row["resolution"], choices[row["id"]]["choice"])
        self.assertEqual(resolved[1]["proposed"], "Together")
        self.assertEqual(apply(*args, [title["id"]], choices), code.replace("Code", "Together"))
        self.assertEqual(apply(*args, list(choices), choices), design.replace("Design", "Together"))
        choices[title["id"]] = {"choice": "code"}
        kept = analyze(*args, decisions=choices)[1]
        self.assertFalse(kept["conflict"] or kept["safe"])
        self.assertEqual(kept["proposed"], kept["code"])
        with self.assertRaises(ValueError):
            apply(*args, list(choices), choices)
        with self.assertRaises(ValueError):
            analyze(BASE, design, code + " ", "Tile", decisions=choices)

    def test_invalid_decisions_fail_before_any_selection_is_applied(self):
        args = BASE, BASE.replace("2px", "4px"), BASE.replace("2px", "3px"), "Tile"
        row, = analyze(*args)
        key = row["id"]
        invalid = [None, {}, {"choice": "unknown"}, {"choice": "manual"},
                   {"choice": "design", "value": "4px"}]
        invalid.extend({"choice": "manual", "value": v} for v in
                       (None, 4, "3px", "0; color: red", "url(x)"))
        for decisions in ([], {"unknown": {"choice": "code"}}, *({key: d} for d in invalid)):
            with self.subTest(decisions=decisions), self.assertRaises(ValueError):
                analyze(*args, decisions=decisions)
        manual = {key: {"choice": "manual", "value": "5px"}}
        self.assertEqual(apply(*args, [key], manual), BASE.replace("2px", "5px"))
        with self.assertRaises(ValueError):
            apply(*args, [key], {**manual, "stale": {"choice": "code"}})

    def test_sensitive_and_structural_conflicts_refuse_overrides(self):
        for original, left, right in (("Name", "First", "Last"),
                                      ("Heading", "<B>First</B>", "<P>Last</P>"),
                                      ("2px", "url(x)", "4px")):
            args = BASE, BASE.replace(original, left), BASE.replace(original, right), "Tile"
            row, = analyze(*args)
            self.assertTrue(row["conflict"])
            self.assertFalse(row["resolvable"])
            for decision in ({"choice": "design"}, {"choice": "manual", "value": "5px"}):
                with self.assertRaises(ValueError):
                    analyze(*args, decisions={row["id"]: decision})

    def test_manual_copy_cannot_change_jsx_or_component_boundaries(self):
        args = BASE, BASE.replace("Heading", "Design"), BASE.replace("Heading", "Code"), "Tile"
        row, = analyze(*args)
        for value in ("   ", "{run()}", "<B>Other</B>", "/* @endcomponent */",
                      "/* @component Other */", "Code"):
            decision = {row["id"]: {"choice": "manual", "value": value}}
            with self.subTest(value=value), self.assertRaises(ValueError):
                analyze(*args, decisions=decision)

    def test_manual_candidate_does_not_absorb_an_unselected_main_edit(self):
        design = BASE.replace("Heading", "Design")
        code = BASE.replace("Heading", "Code").replace("2px", "5px")
        args = BASE, design, code, "Tile"
        gap, title = analyze(*args)
        choice = {title["id"]: dict(choice="manual", value="Together")}
        candidate = apply(*args, [title["id"]], choice, onto_base=True)
        self.assertEqual(candidate, BASE.replace("Heading", "Together"))
        self.assertTrue(gap["code_only"])

    def test_keep_code_round_trip_preserves_independent_draft_edits(self):
        approved = BASE.replace("Heading", "Design").replace("2px", "4px")
        code = BASE.replace("Heading", "Code &amp; copy").replace("2px", "8px")
        draft = approved.replace("gap:", "color: red; gap:").replace("Name", "Design")
        for row in analyze(BASE, approved, code, "Tile"):
            args = "Tile", row["field"], row["design"], row["code"]
            self.assertTrue(can_update(approved, *args))
            changed = update_draft(approved, draft, *args)
            self.assertEqual(changed, draft.replace(row["design"], row["code"], 1))
            later = changed.replace("red", "blue")
            self.assertEqual(update_draft(approved, later, *args, undo=True),
                             draft.replace("red", "blue"))
            with self.assertRaises(ValueError):
                update_draft(approved, changed, *args)

    def test_draft_update_rejects_stale_or_sensitive_targets(self):
        for draft in (BASE.replace("Heading", "Edited"), BASE.replace("H1", "H2"),
                      BASE.replace("<Div ", '<Div onClick="save" '),
                      BASE.replace("<H1>", '<H1 title="{{value}}">')):
            for undo in (False, True):
                with self.assertRaises(ValueError):
                    update_draft(BASE, draft.replace("Heading", "Code") if undo else draft,
                                 "Tile", [1, "text", "0"], "Heading", "Code", undo=undo)

    def test_draft_update_rejects_tampered_or_unsupported_literals(self):
        title = [1, "text", "0"]
        for field, design, code in (
                (title, "Other", "Code"), (title, "Heading", "<Button/>"),
                (title, "Heading", "{{x}}"), (title, "Heading", "/* @endcomponent */"),
                (title, "Heading", None), (title, "Heading", " "),
                ([True, "text", "0"], "Heading", "Code"), (title[:2], "Heading", "Code"),
                ([1, "text", {}], "Heading", "Code"), ([3, "text", "0"], "Name", "Code"),
                ([0, "style", "gap"], "2px", "4px; display:none"),
                ([0, "style", "gap"], "2px", None)):
            self.assertFalse(can_update(BASE, "Tile", field, design, code))

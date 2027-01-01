"""Local review and publication boundaries, using a synthetic design and no network."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import TestCase
from unittest.mock import patch

import integration as service
from integration import COMPONENT_FILE, COMPONENTS, SHEET, digest, encoded
from unified_components import add_definition, EMPTY_MODULE


class ReviewBridge(TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        base = Path(temp.name).resolve()
        self.root = base / "Designs" / "Local"
        self.repo = base / "checked-out"
        self.repo.mkdir()
        self.board = "Board.dc.html"
        self.component = "TitleBlock"
        self.module = add_definition(EMPTY_MODULE, self.component, "<H1>Initial</H1>")
        self.source = self.module
        self.sha = "1" * 40
        self.page = "src/pages/Board.tsx"
        data = {
            ".figcraft-code-preview-id": "a" * 32, "Project.figcraft": "",
            ".figcraft-code-preview-boards.json": json.dumps({self.board: [480, 720]}),
            ".figcraft-code-preview-files.json": json.dumps([self.board]),
            ".figcraft-react.json": '{"version":1,"unified":true}',
            self.board: "<x-dc/>", COMPONENT_FILE: self.module, COMPONENTS: "", SHEET: "",
            self.page: "<Page><TitleBlock /></Page>",
        }
        for name, text in data.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        self.git = self.enterContext(patch.object(service, "git"))
        self.git.main.side_effect = lambda _: self.sha
        self.git.read.side_effect = lambda *_: self.source
        self.renderer = self.enterContext(patch.object(service.view, "render", side_effect=self.render))
        self.call("link", repo=str(self.repo))
        self.call("map", path=COMPONENT_FILE)

    def render(self, shell, projected, boards, dest):
        dest.mkdir(exist_ok=True)
        key = digest(projected.encode())
        return {name: key for name in boards}

    def call(self, op, **options):
        return service.run(dict(root=str(self.root), op=op, board=self.board,
                                component=self.component, **options))

    def ready(self, title):
        data = {p: (self.root / p).read_bytes()
                for p in (self.page, self.board, COMPONENTS, COMPONENT_FILE, SHEET)}
        data[COMPONENT_FILE] = self.module.replace("Initial", title).encode()
        index = encoded(dict(board=self.board, files={p: digest(raw) for p, raw in data.items()}))
        key = digest(index)
        for path, raw in {**data, "handoff.json": index}.items():
            file = self.root / ".figcraft-ready" / key / path
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(raw)
        return key

    def test_frozen_design_cannot_be_substituted_or_replayed(self):
        key = self.ready("Approved")
        (self.root / COMPONENT_FILE).write_text("New draft")
        review = self.call("review", ready=key)
        self.assertEqual(review["rows"][0]["design"], "Approved")
        other = self.ready("Different")
        with self.assertRaisesRegex(ValueError, "Review again"):
            self.call("prepare", ready=other, ids=[review["rows"][0]["id"]], token=review["token"])
        (self.root / ".figcraft-ready" / key / SHEET).write_text("changed")
        with self.assertRaisesRegex(ValueError, "Ready source"):
            self.call("review", ready=key)
        self.git.prepare.assert_not_called()
        self.git.publish.assert_not_called()

    def test_sync_uses_private_template_and_keeps_last_complete_preview(self):
        manifest = self.root / ".figcraft-production" / "manifest.json"
        old = manifest.read_bytes()
        self.call("poll")
        self.renderer.assert_called_once()
        self.sha = "2" * 40
        self.source = self.module.replace("Initial", "Live")
        (self.root / COMPONENT_FILE).write_text("Independent draft")
        self.call("poll")
        new = manifest.read_bytes()
        self.assertNotEqual(new, old)
        self.assertEqual(json.loads(new), {"version": 1, "boards": {self.board: digest(self.source.encode())}})
        self.assertEqual((self.root / COMPONENT_FILE).read_text(), "Independent draft")
        self.source = self.module.replace("H1", "Button")
        self.sha = "3" * 40
        with self.assertRaises(ValueError):
            self.call("poll")
        self.assertEqual(manifest.read_bytes(), new)
        self.git.prepare.assert_not_called()
        self.git.publish.assert_not_called()

    def test_manual_dependencies_are_visible_and_never_staged(self):
        (self.root / self.page).write_text("<Page><Button /></Page>")
        key = self.ready("Initial")
        result = self.call("review", ready=key)
        self.assertEqual(result["rows"][0]["risk"], "high")
        with self.assertRaises(ValueError):
            self.call("prepare", ready=key, token=result["token"], ids=[result["rows"][0]["id"]])
        self.git.prepare.assert_not_called()

    def conflict(self):
        key = self.ready("Designer")
        (self.root / COMPONENT_FILE).write_text(self.module.replace("Initial", "Designer"))
        self.source = self.module.replace("Initial", "Developer")
        self.sha = "2" * 40
        req = dict(ready=key, watch={self.board: key})
        alerts = self.call("poll", **req)["conflicts"]
        self.assertEqual(len(alerts), 1)
        self.assertFalse(alerts[0]["draft"])
        result = self.call("review", **req)
        self.assertEqual(alerts[0]["ids"], [result["rows"][0]["id"]])
        return req, result

    def test_keep_code_persists_without_staging_and_expires_on_new_main(self):
        req, review = self.conflict()
        row, = review["rows"]
        choice = dict(id=row["id"], choice="code")
        kept = self.call("resolve", **req, token=review["token"], decision=choice)
        self.assertNotEqual(kept["token"], review["token"])
        self.assertFalse(self.call("poll", **req)["conflicts"])
        self.assertEqual(self.call("review", **req)["rows"][0]["resolution"], "code")
        with self.assertRaises(ValueError):
            self.call("prepare", **req, token=kept["token"], ids=[row["id"]])
        self.sha = "3" * 40
        self.source = self.module.replace("Initial", "New version")
        with self.assertRaisesRegex(ValueError, "Review again"):
            self.call("resolve", **req, token=kept["token"], decision=dict(id=row["id"], choice="reopen"))
        self.assertTrue(self.call("poll", **req)["conflicts"])
        self.git.prepare.assert_not_called()

    def test_manual_resolution_is_separate_from_approval_and_reopen_invalidates_token(self):
        req, review = self.conflict()
        row, = review["rows"]
        args = dict(id=row["id"], choice="manual")
        with self.assertRaises(ValueError):
            self.call("resolve", **req, token=review["token"], decision=dict(args, value="{unsafe}"))
        result = self.call("resolve", **req, token=review["token"], decision=dict(args, value="Together"))
        self.assertEqual(result["rows"][0]["proposed"], "Together")
        self.assertFalse(result["conflicts"])
        self.git.prepare.assert_not_called()
        self.git.prepare.return_value = dict(branch="branch")
        with patch.object(service.view, "compare", return_value={}):
            self.call("prepare", **req, token=result["token"], ids=[row["id"]])
        self.assertEqual(self.git.prepare.call_args.args[2][COMPONENT_FILE], self.module.replace("Initial", "Together"))
        reopened = self.call("resolve", **req, token=result["token"], decision=dict(id=row["id"], choice="reopen"))
        self.assertTrue(reopened["conflicts"])
        self.assertNotIn("prepared", reopened)
        self.assertNotEqual(reopened["token"], review["token"])
        with self.assertRaises(ValueError):
            self.call("checks", **req, token=result["token"], branch="branch")
        self.git.checks.assert_not_called()
        self.assertEqual((self.root / COMPONENT_FILE).read_text(), self.module.replace("Initial", "Designer"))

    def test_unsubmitted_draft_is_warned_but_never_authorizes_code(self):
        req, review = self.conflict()
        row, = review["rows"]
        self.call("resolve", **req, token=review["token"], decision=dict(id=row["id"], choice="design"))
        (self.root / COMPONENT_FILE).write_text(self.module.replace("Initial", "New draft"))
        alert, = self.call("poll", **req)["conflicts"]
        self.assertTrue(alert["draft"])
        self.assertEqual(self.call("review", **req)["rows"][0]["proposed"], "Designer")
        with self.assertRaisesRegex(ValueError, "Ready"):
            self.call("resolve", decision=dict(id=row["id"], choice="design"), token=review["token"])
        other = self.ready("New draft")
        self.assertTrue(self.call("review", ready=other)["rows"][0]["conflict"])
        self.git.prepare.assert_not_called()

    def test_merged_manual_value_cannot_be_reverted_by_same_handoff(self):
        req, review = self.conflict()
        row, = review["rows"]
        result = self.call("resolve", **req, token=review["token"],
                           decision=dict(id=row["id"], choice="manual", value="Together"))
        self.git.prepare.return_value = dict(branch="branch")
        with patch.object(service.view, "compare", return_value={}):
            self.call("prepare", **req, token=result["token"], ids=[row["id"]])
        self.source = self.module.replace("Initial", "Together")
        self.sha = "3" * 40
        self.assertFalse(self.call("poll", **req)["conflicts"])
        reviewed = self.call("review", **req)
        merged, = reviewed["rows"]
        self.assertTrue(merged["merged"])
        self.assertFalse(merged["safe"])
        with self.assertRaisesRegex(ValueError, "new handoff"):
            self.call("prepare", **req, token=reviewed["token"], ids=[merged["id"]])
        self.assertTrue(self.call("review", ready=self.ready("Updated"))["rows"][0]["safe"])

    def offered(self):
        req, review = self.conflict()
        row, = review["rows"]
        kept = self.call("resolve", **req, token=review["token"],
                         decision=dict(id=row["id"], choice="code"))
        self.assertFalse(kept["conflicts"])
        manifest = self.root / ".figcraft-production" / "manifest.json"
        offer, = json.loads(manifest.read_bytes())["updates"]
        self.assertEqual(set(offer), {"id", "ready", "board", "component", "label",
                                      "field", "design", "code", "reach"})
        self.assertEqual(offer["reach"], [self.board])
        return req, offer, kept, manifest

    def test_preview_rejects_unrelated_boards_and_stale_values_before_rendering(self):
        _, row, _, _ = self.offered()
        request = dict(id=row["id"], ready=row["ready"], expected=row, boards=[self.board])
        with patch("integration_bounds.render") as render:
            for change in (dict(expected=None), dict(expected=dict(row, code="Unreviewed")),
                           dict(ready="f" * 64), dict(boards=[]), dict(boards=["Other.dc.html"]),
                           dict(boards=[self.board] * 2), dict(boards=[self.board] * 7)):
                with self.subTest(change=change), self.assertRaises(ValueError):
                    self.call("draft_preview", **{**request, **change})
            (self.root / COMPONENT_FILE).write_text(self.module)
            with self.assertRaisesRegex(ValueError, "Draft field"):
                self.call("draft_preview", **request)
            render.assert_not_called()

    def preview_page(self, body):
        (self.root / self.page).write_text("/* @canvas */<Page>" + body + "</Page>/* @endcanvas */")
        (self.root / self.board).write_text(
            "<!doctype html><html><head></head><body><x-dc><helmet></helmet></x-dc></body></html>")
        (self.root / COMPONENTS).write_text("export const buttonDefaults = /* @defaults */ {} /* @enddefaults */;")

    def test_preview_tracks_visible_instances_through_keep_and_update(self):
        _, row, _, _ = self.offered()
        self.preview_page('<H1>Designer</H1><TitleBlock /><Div style="display:none"><TitleBlock /></Div>'
                          '<Div><TitleBlock /></Div>')
        request = dict(id=row["id"], ready=row["ready"], expected=row, boards=[self.board])
        self.git.reset_mock()
        self.call("draft_choice", choice="keep", **request)

        def snapshot():
            return {f: digest(f.read_bytes()) for f in self.root.rglob("*") if f.is_file()}

        before = snapshot()
        result = self.call("draft_preview", **request)
        self.assertEqual(snapshot(), before)
        self.assertEqual(result["draftHash"], before[self.root / COMPONENT_FILE])
        self.assertEqual(result["draftValue"], row["design"])
        frame = result["boards"][self.board]
        first, second = frame["rects"]
        self.assertLess(first[1], second[1])
        self.assertGreater(frame["productionRects"][0][2], first[2])
        self.call("draft_choice", choice="update", previous="kept", **request)
        after = self.call("draft_preview", **request)
        self.assertEqual(after["draftValue"], row["code"])
        updated = after["boards"][self.board]
        self.assertNotEqual(updated["png"], frame["png"])
        self.assertEqual(updated["rects"], frame["productionRects"])
        self.assertEqual(updated["productionRects"], updated["rects"])
        self.assertFalse(self.git.mock_calls)

    def test_preview_excludes_instance_style_overrides(self):
        import integration_bounds
        self.preview_page('<TitleBlock style="padding:20px" /><TitleBlock />')
        module = self.module.replace("<H1>", '<H1 style="padding:4px">')
        row = dict(component=self.component, field=[0, "style", "padding"], code="12px")
        frame = integration_bounds.render(self.root, [self.board], module, row)["boards"][self.board]
        original, = frame["rects"]
        projected, = frame["productionRects"]
        self.assertGreater(projected[3], original[3])

    def test_receipts_are_private_and_do_not_need_a_repository(self):
        import shutil
        req, offer, _, manifest = self.offered()
        before = manifest.read_bytes()
        guest = self.root.parents[1] / "Guest" / "Designs" / "Copy"
        shutil.copytree(self.root, guest)
        original = (guest / COMPONENT_FILE).read_bytes()
        self.git.reset_mock()
        def act(choice):
            return service.run(dict(op="draft_choice", root=str(guest), ready=req["ready"],
                                    choice=choice, id=offer["id"], expected=offer))
        self.assertEqual(act("keep")["status"], "kept")
        self.assertEqual((guest / COMPONENT_FILE).read_bytes(), original)
        with self.assertRaises(ValueError):
            act("update")
        self.assertFalse(act("undo")["changed"])
        self.assertEqual(act("update")["status"], "updated")
        self.assertEqual((guest / COMPONENT_FILE).read_text(), self.source)
        self.assertTrue(act("undo")["changed"])
        self.assertEqual((guest / COMPONENT_FILE).read_bytes(), original)
        self.assertEqual(manifest.read_bytes(), before)
        self.assertEqual((guest / ".figcraft-production/manifest.json").read_bytes(), before)
        self.assertFalse(list(guest.rglob("draft.json")))
        self.assertFalse((service.private(guest) / "link.json").exists())
        self.assertFalse(self.git.mock_calls)

    def test_reconsider_kept_then_undo_each_decision(self):
        req, offer, _, manifest = self.offered()
        path = service.private(self.root) / "draft.json"
        source = self.root / COMPONENT_FILE
        before = source.read_bytes()
        self.git.reset_mock()

        def act(choice, previous):
            return self.call("draft_choice", **req, choice=choice, id=offer["id"],
                             previous=previous, expected=offer)

        act("keep", "pending")
        with self.assertRaises(ValueError):
            act("update", "pending")
        self.assertEqual(act("update", "kept")["status"], "updated")
        self.assertEqual(source.read_text(), self.source)
        with self.assertRaises(ValueError):
            act("undo", "kept")
        self.assertEqual(act("undo", "updated")["status"], "kept")
        self.assertEqual(source.read_bytes(), before)
        self.assertFalse(act("undo", "kept")["changed"])
        data = json.loads(path.read_bytes())
        self.assertNotIn(offer["id"], data)
        events = data["_history"]
        self.assertEqual([(e["choice"], e["status"]) for e in events],
                         [("keep", "kept"), ("update", "updated"), ("undo", "kept"), ("undo", "pending")])
        for event in events:
            self.assertIsInstance(event["at"], int)
            self.assertEqual(event, dict(id=offer["id"], component=offer["component"], label=offer["label"],
                                         choice=event["choice"], status=event["status"], at=event["at"],
                                         count=len(offer["reach"])))
        self.assertFalse(self.git.mock_calls)
        self.sha = "3" * 40
        self.call("poll", **req)
        self.assertNotIn("updates", json.loads(manifest.read_bytes()))
        self.assertEqual(json.loads(path.read_bytes()), data)

    def test_failed_receipt_write_rolls_back_reconsideration(self):
        req, offer, _, _ = self.offered()
        path = service.private(self.root) / "draft.json"
        source = self.root / COMPONENT_FILE
        self.call("draft_choice", **req, choice="keep", id=offer["id"])
        before = path.read_bytes(), source.read_bytes()
        with patch.object(service.draft_updates, "atomic", side_effect=OSError), self.assertRaises(OSError):
            self.call("draft_choice", **req, choice="update", previous="kept", id=offer["id"])
        self.assertEqual((path.read_bytes(), source.read_bytes()), before)

    def test_legacy_update_undo_and_history_limit(self):
        req, offer, _, _ = self.offered()
        path = service.private(self.root) / "draft.json"
        source = self.root / COMPONENT_FILE
        before = source.read_bytes()
        source.write_text(self.source)
        path.write_text(json.dumps({offer["id"]: "updated"}))
        def act(choice):
            return self.call("draft_choice", **req, choice=choice, id=offer["id"])

        self.assertEqual(act("undo")["status"], "pending")
        self.assertEqual(source.read_bytes(), before)
        data = json.loads(path.read_bytes())
        data["_history"] *= 100
        path.write_text(json.dumps(data))
        act("keep")
        data = json.loads(path.read_bytes())
        self.assertEqual(len(data["_history"]), 100)
        self.assertEqual(data["_history"][-1]["status"], "kept")
        self.assertEqual(data[offer["id"]], "kept")

    def test_reopen_and_resubmit_retire_a_pending_offer(self):
        req, offer, kept, manifest = self.offered()
        edited = kept["rows"][0]
        reopened = self.call("resolve", **req, token=kept["token"], decision=dict(id=edited["id"], choice="reopen"))
        self.assertNotIn("updates", json.loads(manifest.read_bytes()))
        with self.assertRaises(ValueError):
            self.call("draft_choice", **req, choice="update", id=offer["id"])
        self.call("resolve", **req, token=reopened["token"], decision=dict(id=edited["id"], choice="code"))
        new, = json.loads(manifest.read_bytes())["updates"]
        self.assertNotEqual(new["id"], offer["id"])
        self.call("poll", watch={self.board: self.ready("Next")})
        self.assertNotIn("updates", json.loads(manifest.read_bytes()))
        self.assertEqual((self.root / COMPONENT_FILE).read_text(), self.module.replace("Initial", "Designer"))

    def test_new_main_with_identical_images_withdraws_stale_notice(self):
        req, offer, _, manifest = self.offered()
        self.sha = "3" * 40
        self.call("poll", **req)
        self.assertNotIn("updates", json.loads(manifest.read_bytes()))
        with self.assertRaises(ValueError):
            self.call("draft_choice", **req, choice="update", id=offer["id"])

    def test_draft_field_changed_after_notice_or_update_is_never_overwritten(self):
        req, offer, _, _ = self.offered()
        source = self.root / COMPONENT_FILE
        before = source.read_text()
        later = self.module.replace("Initial", "More recent")
        def act(choice):
            return self.call("draft_choice", **req, choice=choice, id=offer["id"], expected=offer)
        source.write_text(later)
        with self.assertRaises(ValueError):
            act("update")
        self.assertEqual(source.read_text(), later)
        source.write_text(before)
        act("update")
        source.write_text(later)
        with self.assertRaises(ValueError):
            act("undo")
        self.assertEqual(source.read_text(), later)

    def test_displayed_value_and_ready_must_still_match(self):
        req, offer, _, manifest = self.offered()
        with self.assertRaises(ValueError):
            self.call("draft_choice", **req, choice="update", id=offer["id"], expected={**offer, "code": "Other"})
        with self.assertRaises(ValueError):
            self.call("draft_choice", ready=self.ready("Next"), choice="update", id=offer["id"])
        self.assertIn("updates", json.loads(manifest.read_bytes()))
        self.git.prepare.assert_not_called()

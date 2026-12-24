"""Exercise release reconciliation with synthetic archives and an in-memory GitHub CLI."""
import hashlib
from pathlib import Path
import plistlib
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import publish as p
import retry_build


class Retry(unittest.TestCase):
    def setUp(self):
        self.run = dict(event="push", status="completed", repository=dict(full_name=p.REPO),
                        head_repository=dict(full_name=p.REPO), path=".github/workflows/studio-release.yml",
                        head_branch="v0.28.0", head_sha="a" * 40)
        self.job = dict(name="build", conclusion="success", run_attempt=1, head_sha="a" * 40)
        self.asset = dict(name="studio-macos-arm64", expired=False)

    def select(self):
        with patch.object(retry_build, "api", side_effect=[
                {"sha": "a" * 40}, self.run, {"jobs": [self.job]}, {"artifacts": [self.asset]}]):
            return retry_build.select("v0.28.0", "123")

    def test_accept_original_or_numbered_artifact(self):
        self.assertEqual(self.select(), ("a" * 40, "studio-macos-arm64"))
        self.job["run_attempt"] = 2
        self.asset["name"] += "-2"
        self.assertEqual(self.select(), ("a" * 40, "studio-macos-arm64-2"))

    def test_reject_untrusted_or_mismatched_source(self):
        for field, value in [("event", "pull_request"), ("head_sha", "b" * 40),
                             ("head_branch", "main"), ("path", "other.yml"),
                             ("head_repository", dict(full_name="another/fork"))]:
            with self.subTest(field=field), patch.dict(self.run, {field: value}), self.assertRaises(ValueError):
                self.select()

    def test_reject_failed_expired_or_stale_build(self):
        with patch.dict(self.job, conclusion="failure"), self.assertRaises(ValueError):
            self.select()
        with patch.dict(self.asset, expired=True), self.assertRaises(ValueError):
            self.select()
        with patch.dict(self.job, run_attempt=2), self.assertRaises(ValueError):
            self.select()


class Publisher(unittest.TestCase):
    tag = "v0.28.0"
    commit = "a" * 40

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.stage = Path(folder.name)
        self.assets = {}
        self.exists = False
        self.writes = []
        self.make_bundle()
        fake = patch.object(p, "gh", self.command)
        fake.start()
        self.addCleanup(fake.stop)

    def make_bundle(self, marker="first"):
        path = self.stage / p.ARCHIVE
        with ZipFile(path, "w") as bundle:
            bundle.writestr("FigCraft Studio.app/Contents/Info.plist", plistlib.dumps({
                "CFBundleIdentifier": "local.figcraft.studio", "FigCraftVersion": self.tag[1:],
                "FigCraftBuildCommit": self.commit, "signature": marker,
            }))
        (self.stage / p.CHECKSUM).write_text(f"{p.digest(path)}  {p.ARCHIVE}\n")

        dmg = self.stage / p.DMG
        dmg.write_bytes(marker.encode() + b"koly" + bytes(508))
        (self.stage / (p.DMG + ".sha256")).write_bytes(p.checksum(p.digest(dmg), p.DMG))

    def command(self, *args):
        import json
        if args[0] == "api":
            if "/commits/" in args[1]:
                return json.dumps({"sha": self.commit})
            if not self.exists:
                raise subprocess.CalledProcessError(1, args, output='{"status":"404"}')
            return json.dumps({"tag_name": self.tag, "id": 10, "draft": False, "prerelease": "-beta." in self.tag,
                               "assets": [{"name": n, "state": "uploaded", "size": len(b),
                                           "digest": "sha256:" + hashlib.sha256(b).hexdigest()} for n, b in self.assets.items()]})
        self.assertEqual(args[2], self.tag)
        if args[1] == "download":
            name = args[4]
            (Path(args[6]) / name).write_bytes(self.assets[name])
            return ""
        self.assertIn(args[1], ("create", "upload"))
        self.assertNotIn("--clobber", args)
        if args[1] == "create":
            self.assertFalse(self.exists)
            self.assertEqual("--prerelease" in args, "-beta." in self.tag)
            self.exists = True
        for arg in args[3:]:
            if arg.startswith("--"):
                break
            path = Path(arg)
            self.assertNotIn(path.name, self.assets)
            self.assets[path.name] = path.read_bytes()
            self.writes.append(path.name)
        return ""

    def run_publish(self):
        return p.publish(self.stage, self.tag, self.commit)

    def test_create_then_preserve_resigned_release(self):
        self.run_publish()
        old = self.assets.copy()
        self.make_bundle("rebuilt")
        self.assertIn("No changes", self.run_publish())
        self.assertEqual(self.assets, old)
        self.assertEqual(self.writes, [p.ARCHIVE, p.CHECKSUM, p.DMG, p.DMG + ".sha256"])

    def test_repair_checksum_uses_existing_zip(self):
        self.run_publish()
        expected = self.assets.pop(p.CHECKSUM)
        self.make_bundle("rebuilt")
        self.run_publish()
        self.assertEqual(self.assets[p.CHECKSUM], expected)
        self.assertEqual(self.writes[4:], [p.CHECKSUM])

    def test_repair_missing_zip(self):
        self.run_publish()
        self.assets.pop(p.ARCHIVE)
        self.run_publish()
        self.assertEqual(self.writes[4:], [p.ARCHIVE])

    def test_reject_conflicting_checksum(self):
        self.run_publish()
        self.assets[p.CHECKSUM] = b"wrong"
        with self.assertRaises(ValueError):
            self.run_publish()
        self.assertEqual(len(self.writes), 4)

    def test_reject_moved_tag_or_wrong_version(self):
        with self.assertRaises(ValueError):
            p.publish(self.stage, self.tag, "b" * 40)
        self.tag = "v0.28.1"
        with self.assertRaises(ValueError):
            self.run_publish()
        self.assertFalse(self.writes)

    def test_add_installer_to_original_zip_release(self):
        self.run_publish()
        self.assets.pop(p.DMG)
        self.assets.pop(p.DMG + ".sha256")
        self.run_publish()
        self.assertEqual(self.writes[4:], [p.DMG, p.DMG + ".sha256"])

    def test_prevent_mixing_rebuild_with_published_zip(self):
        self.run_publish()
        self.assets.pop(p.DMG)
        self.assets.pop(p.DMG + ".sha256")
        self.make_bundle("rebuilt")
        with self.assertRaisesRegex(ValueError, "published ZIP"):
            self.run_publish()
        self.assertEqual(len(self.writes), 4)

    def test_reject_unrelated_zip_when_only_installer_survives(self):
        self.run_publish()
        self.assets.pop(p.ARCHIVE)
        self.assets.pop(p.CHECKSUM)
        self.make_bundle("rebuilt")
        with self.assertRaisesRegex(ValueError, "unrelated DMG"):
            self.run_publish()
        self.assertEqual(len(self.writes), 4)

    def test_repair_missing_installer(self):
        self.run_publish()
        previous = self.assets.pop(p.DMG)
        self.run_publish()
        self.assertEqual(self.assets[p.DMG], previous)
        self.assertEqual(self.writes[4:], [p.DMG])

    def test_restore_original_dmg_checksum(self):
        self.run_publish()
        expected = self.assets.pop(p.DMG + ".sha256")
        self.make_bundle("rebuilt")
        self.run_publish()
        self.assertEqual(self.assets[p.DMG + ".sha256"], expected)
        self.assertEqual(self.writes[4:], [p.DMG + ".sha256"])

    def test_refuse_conflicting_installer_checksum(self):
        self.run_publish()
        self.assets[p.DMG + ".sha256"] = b"wrong"
        with self.assertRaises(ValueError):
            self.run_publish()
        self.assertEqual(len(self.writes), 4)

    def test_refuse_wrong_image_or_missing_pair_before_create(self):
        image = self.stage / p.DMG
        image.write_bytes(bytes(512))
        (self.stage / (p.DMG + ".sha256")).write_bytes(p.checksum(p.digest(image), p.DMG))
        with self.assertRaisesRegex(ValueError, "UDIF"):
            self.run_publish()
        image.unlink()
        with self.assertRaises(ValueError):
            self.run_publish()
        self.assertFalse(self.writes)

    def test_legacy_retry_checks_existing_installer(self):
        self.run_publish()
        (self.stage / p.DMG).unlink()
        (self.stage / (p.DMG + ".sha256")).unlink()
        self.assertIn("No changes", self.run_publish())
        self.assets.pop(p.DMG)
        with self.assertRaises(ValueError):
            self.run_publish()
        self.assertEqual(len(self.writes), 4)

    def test_beta_stays_prerelease(self):
        self.tag += "-beta.1"
        self.make_bundle()
        self.run_publish()
        self.assertTrue(self.exists)

    def test_no_create_on_api_failure(self):
        with patch.object(p, "gh", side_effect=subprocess.CalledProcessError(1, "gh", output='{"status":"403"}')):
            with self.assertRaises(subprocess.CalledProcessError):
                p.release(self.tag)

    def test_reject_bad_artifact(self):
        (self.stage / p.CHECKSUM).write_bytes(b"wrong")
        with self.assertRaises(ValueError):
            self.run_publish()
        self.assertFalse(self.writes)


if __name__ == "__main__":
    unittest.main()

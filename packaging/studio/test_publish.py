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
        self.assertEqual(self.writes, [p.ARCHIVE, p.CHECKSUM])

    def test_repair_checksum_uses_existing_zip(self):
        self.run_publish()
        expected = self.assets.pop(p.CHECKSUM)
        self.make_bundle("rebuilt")
        self.run_publish()
        self.assertEqual(self.assets[p.CHECKSUM], expected)
        self.assertEqual(self.writes[2:], [p.CHECKSUM])

    def test_repair_missing_zip(self):
        self.run_publish()
        self.assets.pop(p.ARCHIVE)
        self.run_publish()
        self.assertEqual(self.writes[2:], [p.ARCHIVE])

    def test_reject_conflicting_checksum(self):
        self.run_publish()
        self.assets[p.CHECKSUM] = b"wrong"
        with self.assertRaises(ValueError):
            self.run_publish()
        self.assertEqual(len(self.writes), 2)

    def test_reject_moved_tag_or_wrong_version(self):
        with self.assertRaises(ValueError):
            p.publish(self.stage, self.tag, "b" * 40)
        self.tag = "v0.28.1"
        with self.assertRaises(ValueError):
            self.run_publish()
        self.assertFalse(self.writes)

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

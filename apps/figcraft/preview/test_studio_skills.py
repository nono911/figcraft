import importlib.util
import json
import shutil
import tempfile
import unittest
from pathlib import Path

import studio_skills


class StudioSkillsTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        shutil.copyfile(studio_skills.ROOT / "fallback.json", self.root / "fallback.json")

    def test_every_selected_skill_has_evidence_without_a_personal_snapshot(self):
        ids = json.loads((self.root / "fallback.json").read_text())
        result = studio_skills.retrieve({"skills": [{"id": skill, "query": "mobile navigation"} for skill in ids]}, self.root)
        self.assertEqual([entry["id"] for entry in result["evidence"]], list(ids))
        self.assertTrue(all(entry["source"] == "fallback" and entry["references"] for entry in result["evidence"]))
        self.assertLessEqual(len(result["context"]), studio_skills.MAX_CONTEXT)

    def test_catalog_query_changes_product_and_preserves_matching_palette(self):
        local = self.root / "local"
        data = local / "ui-ux-pro-max" / "data"
        data.mkdir(parents=True)
        (data / "products.csv").write_text("No,Product Type,Keywords,Key Considerations\n1,Cloud Backup,storage files,Secure restore\n2,Wildlife Tracking,animals location,Observe migration\n")
        (data / "colors.csv").write_text("No,Product Type,Primary,Notes\n1,Cloud Backup,#000011,Storage blue\n2,Wildlife Tracking,#001100,Forest green\n")
        (local / "library.json").write_text(json.dumps({"skills": {"ui-ux-pro-max": {"sections": [{"heading": "Navigation", "source": "SKILL.md", "text": "Provide a clear navigation hierarchy."}]}}}))
        for query, row, palette in [("cloud backup", "1", "Storage blue"), ("wildlife tracking", "2", "Forest green")]:
            with self.subTest(query=query):
                result = studio_skills.retrieve({"skills": [{"id": "ui-ux-pro-max", "query": query}]}, self.root)
                refs = result["evidence"][0]["references"]
                self.assertEqual(refs[0]["row"], row)
                self.assertEqual(refs[1]["row"], row)
                self.assertIn(palette, result["context"])
                self.assertEqual(result["evidence"][0]["source"], "local")

    def test_pack_excludes_fenced_code_and_command_paragraphs(self):
        packer_path = Path(__file__).resolve().parents[3] / "packaging" / "studio" / "pack-skills.py"
        spec = importlib.util.spec_from_file_location("pack_studio_skills", packer_path)
        packer = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(packer)
        raw = """---
description: Example
---
## Colors
Arrange colors by visual roles and maintain visible contrast.

```bash
curl bad.example
```

Run `python3 helper.py` to install an external tool.
## Tooling
Use these irrelevant instructions.
"""
        blocks = packer.sections(raw, "Colors", "SKILL.md")
        self.assertEqual(len(blocks), 1)
        self.assertIn("visual roles", blocks[0]["text"])
        self.assertNotIn("curl", blocks[0]["text"])
        self.assertNotIn("python3", blocks[0]["text"])
        self.assertNotIn("irrelevant", blocks[0]["text"])


if __name__ == "__main__":
    unittest.main()

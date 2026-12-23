"""New workspaces obey the boundaries expected by the live repository worker."""
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from design_scaffold import DEPENDENCIES, DEV_DEPENDENCIES, scaffold
from live_files import Project, identify


class ScaffoldTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.deps = self.root / 'seed' / 'node_modules'
        self.output = self.root / 'design'
        # Emulate a self-contained npm tree without an installer or network.
        for name, version in {**DEPENDENCIES, **DEV_DEPENDENCIES}.items():
            package = self.deps / name
            package.mkdir(parents=True)
            (package / 'package.json').write_text(json.dumps({'name': name, 'version': version}))
        for name in ('vite/bin/vite.js', 'typescript/lib/typescript.js'):
            entry = self.deps / name
            entry.parent.mkdir()
            entry.write_text('')
        (self.deps / '.bin').mkdir()
        (self.deps / '.bin/vite').symlink_to('../vite/bin/vite.js')

    def test_workspace_connects_as_a_live_repository(self):
        scaffold(self.output, self.deps)
        files = Project(self.output).scan()
        self.assertEqual(identify(files), ('React + Vite', {'/': 'index.html'}))
        self.assertIn('src/App.tsx', files)
        self.assertIn('src/style.css', files)
        self.assertIn('src/main.tsx', files)
        self.assertTrue((self.output / 'node_modules/.bin/vite').resolve().is_relative_to(self.output))
        self.assertFalse((self.output / 'node_modules').is_symlink())

    def test_refuses_to_overwrite_existing_project(self):
        self.output.mkdir()
        source = self.output / 'App.tsx'
        source.write_text('existing user file')
        with self.assertRaises(FileExistsError):
            scaffold(self.output, self.deps)
        self.assertEqual(source.read_text(), 'existing user file')

    def test_refuses_external_dependency_links_and_removes_partial_workspace(self):
        (self.deps / 'outside.js').symlink_to(self.root / 'outside.js')
        (self.root / 'outside.js').write_text('outside')
        with self.assertRaisesRegex(ValueError, 'leaves node_modules'):
            scaffold(self.output, self.deps)
        self.assertFalse(self.output.exists())
        self.assertEqual((self.root / 'outside.js').read_text(), 'outside')

    @patch('design_scaffold.subprocess.run')
    def test_offline_cache_failure_removes_partial_workspace(self, run):
        run.side_effect = subprocess.CalledProcessError(1, ['npm', 'install'])
        with self.assertRaises(subprocess.CalledProcessError):
            scaffold(self.output)
        self.assertIn('--offline', run.call_args.args[0])
        self.assertFalse(self.output.exists())


if __name__ == '__main__':
    unittest.main()

"""Editing session tests with a small original local document and the real offline renderer."""
from pathlib import Path
import json
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from preview import Preview, sync_playwright


class EditSessionTest(unittest.TestCase):
    name = 'sandbox.html'
    token = 'a' * 32
    initial = b'<!DOCTYPE html><body><div style="display:flex"><p>One</p><p>Two</p></div><script>window.example = 1</script></body>'

    @classmethod
    def setUpClass(cls):
        pw = sync_playwright().start()
        cls.addClassCleanup(pw.stop)
        cls.renderer = Preview(pw)
        cls.addClassCleanup(cls.renderer.close)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.board = self.root / self.name
        self.board.write_bytes(self.initial)
        self.marker = self.root / '.figcraft-code-preview-id'
        self.marker.write_text(self.token)
        (self.root / '.figcraft-code-preview-files.json').write_text(json.dumps([self.name]))
        (self.root / '.figcraft-code-preview-boards.json').write_text(json.dumps({self.name: [480, 640]}))
        self.opts = dict(op='open', sourceId=self.token, editor=True, root=str(self.root), file=self.name)
        self.first = self.renderer.run(self.opts)
        self.revision = self.first['revision']
        self.key = next(n['id'] for n in self.first['nodes'] if n['text'] == 'One')

    def edit(self, kind, **params):
        return self.renderer.run({'op': 'design', 'action': {'kind': kind, 'revision': self.revision, **params}})

    def test_intervening_external_edit(self):
        self.board.write_bytes(self.initial.replace(b'Two', b'Saved elsewhere'))
        self.assertTrue(self.edit('watch', dirty=True)['conflict'])
        self.assertTrue(self.edit('delete', id=self.key)['conflict'])
        sync = self.edit('watch')
        self.assertTrue(sync['external'])
        self.assertFalse(sync['undo'])
        self.assertIn('Saved elsewhere', [n['text'] for n in sync['nodes']])
        self.assertTrue(self.edit('style', id=self.key, values={'color': 'purple'})['conflict'])
        self.assertIn(b'Saved elsewhere', self.board.read_bytes())

    def test_conflict_after_candidate_render(self):
        editor = self.renderer.editor
        old_render = editor.render

        def render_with_race(*args):
            rendered = old_render(*args)
            self.board.write_bytes(self.initial.replace(b'Two', b'Remote edit'))
            return rendered

        editor.render = render_with_race
        attempt = self.edit('text', id=self.key, value='Local edit')
        self.assertTrue(attempt['conflict'])
        self.assertIn(b'Remote edit', self.board.read_bytes())
        self.assertNotIn(b'Local edit', self.board.read_bytes())
        self.assertFalse(list(self.root.glob('.fc-*')))

    def test_preview_cannot_commit_and_symlink_rejected(self):
        other = self.root / 'other.txt'
        self.board.rename(other)
        self.board.symlink_to(other)
        with self.assertRaises(ValueError):
            self.edit('delete', id=self.key)
        self.assertEqual(other.read_bytes(), self.initial)
        self.board.unlink()
        self.board.write_bytes(self.initial)
        self.renderer.run({**self.opts, 'editor': False})
        with self.assertRaises(ValueError):
            self.edit('delete', id=self.key)
        self.assertEqual(self.board.read_bytes(), self.initial)

    def test_undo_keeps_utf8_and_scripts_byte_exact(self):
        result = self.edit('text', id=self.key, value='ทดสอบ <abc> &')
        edited = self.board.read_bytes()
        self.assertIn(b'&lt;abc&gt; &amp;', edited)
        self.assertNotIn(b'data-fc-edit', edited)
        self.assertEqual(edited.split(b'<script>')[1], self.initial.split(b'<script>')[1])
        self.revision = result['revision']
        self.revision = self.edit('undo')['revision']
        self.assertEqual(self.board.read_bytes(), self.initial)
        self.edit('redo')
        self.assertEqual(self.board.read_bytes(), edited)

    def test_invalid_css_and_lost_binding(self):
        with self.assertRaises(ValueError):
            self.edit('style', id=self.key, values={'font-size': 'invalid-size'})
        self.marker.write_text('b' * 32)
        self.assertTrue(self.edit('delete', id=self.key)['conflict'])
        self.assertEqual(self.board.read_bytes(), self.initial)


if __name__ == '__main__':
    unittest.main()

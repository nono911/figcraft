"""Repository boundaries, route selection and UI mapping and browser geometry."""
from pathlib import Path
from tempfile import TemporaryDirectory
import json
import os
import unittest
from unittest.mock import Mock, patch

from live_files import Project, identify, digest
from live_repo import LiveRepo, StaleBundle, layers
from live_runtime import Runtime
from visual_edit import Conflict


class GeometryTest(unittest.TestCase):
    def test_finite_entry_animation_matches_screenshot_position(self):
        from playwright.sync_api import sync_playwright
        from live_repo import MEASURE
        with sync_playwright() as playwright:
            browser = playwright.chromium.launch()
            try:
                page = browser.new_page()
                page.set_content("""
                    <style>
                    @keyframes enter { from { translate: 0 16px } }
                    section { animation: enter 60s both }
                    </style>
                    <section><div data-fc-repo="1">Title</div></section>
                """)
                def measure():
                    data = page.evaluate(MEASURE, dict(keys=[], witnesses=None))
                    return data['rows'][0]['rect'][:2]
                first = measure()
                page.screenshot(animations='disabled')
                self.assertEqual(first, measure())
                page.locator('div').evaluate("""el => Object.assign(el.style, {
                    position:'relative', left:'7px', top:'4px'
                })""")
                self.assertEqual(measure(), [first[0]+7, first[1]+4])
            finally:
                browser.close()


class ProjectTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.pkg = json.dumps({'dependencies': {'next': '16', 'react': '19'}})
        (self.root / 'package.json').write_text(self.pkg)
        (self.root / 'src').mkdir()
        self.path = self.root / 'src/App.tsx'
        self.path.write_bytes(b'first\r\n')
        self.project = Project(self.root)

    def test_routers(self):
        for directory, filename, route in [('app', 'page.tsx', '/'), ('src/app/(user)/profile', 'page.jsx', '/profile'),
                                           ('pages', 'index.js', '/'), ('src/pages/profile', 'index.tsx', '/profile')]:
            name = f'{directory}/{filename}'
            _, routes = identify({'package.json': self.pkg, name: '', 'src/pages/api/user.js': '',
                                  'app/[id]/page.tsx': '', 'src/pages/_app.tsx': ''})
            self.assertEqual(routes, {route: name})
        with self.assertRaises(ValueError):
            identify({'package.json': self.pkg, 'app/page.tsx': '', 'pages/index.tsx': ''})
        vite = json.dumps({'dependencies': {'react': '19'}, 'devDependencies': {'vite': '7'}})
        self.assertEqual(identify({'package.json': vite, 'index.html': ''}), ('React + Vite', {'/': 'index.html'}))

    def test_source_boundary(self):
        for d in ['.git', '.next', 'node_modules', 'dist', '.env']:
            (self.root / d).mkdir()
            (self.root / d / 'skip.js').write_text('excluded')
        (self.root / 'link.js').symlink_to(self.path)
        (self.root / 'links').symlink_to(self.root / 'src')
        self.assertEqual(set(self.project.scan()), {'src/App.tsx', 'package.json'})
        for name in ['link.js', 'links/App.tsx', '../App.tsx', str(self.path)]:
            with self.assertRaises((ValueError, OSError)):
                self.project.read(name, 16384)
        os.link(self.path, self.root / 'other.js')
        with self.assertRaises(ValueError):
            self.project.scan()

    def test_changed_other_file_cancels_commit(self):
        saved = self.project.scan()
        (self.root / 'src/style.css').write_text('p {}')
        with self.assertRaises(Conflict):
            self.project.commit('src/App.tsx', 'first\r\n', 'updated', digest(saved))
        self.assertEqual(self.path.read_bytes(), b'first\r\n')
        self.assertFalse(list(self.path.parent.glob('.fc-*')))

    def test_preserves_crlf_and_mode(self):
        self.path.chmod(0o640)
        s = self.project.scan()
        self.assertEqual(s['src/App.tsx'], 'first\r\n')
        self.project.commit('src/App.tsx', s['src/App.tsx'], 'next\r\n', digest(s))
        self.assertEqual(self.path.read_bytes(), b'next\r\n')
        self.assertEqual(self.path.stat().st_mode & 0o777, 0o640)

    def test_startup_retry_uses_private_copy_once(self):
        repo = LiveRepo(Mock())
        repo.project, repo.framework = self.project, 'Next.js App Router'
        original = repo.runtime = Mock(readonly=True)
        original.start.side_effect = ValueError("server did not start")
        with patch('live_repo.Runtime') as runtime:
            repo.start_server({'a': 'b'}, {})
            original.close.assert_called_once()
            runtime.return_value.prepare.assert_called_once_with(self.project, repo.framework, readonly=False)
            runtime.return_value.sync.assert_called_once_with({'a': 'b'}, {})
            runtime.return_value.start.assert_called_once()
            repo.playwright.chromium.launch.assert_called_once()
        repo.runtime = Mock(readonly=False)
        repo.runtime.start.side_effect = ValueError("failed clone")
        with self.assertRaisesRegex(ValueError, "failed clone"):
            repo.start_server({}, {})

    @unittest.skipUnless(Path('/usr/bin/sandbox-exec').is_file(), 'macOS sandbox')
    @patch('live_runtime.subprocess.run')
    def test_internal_pnpm_store_and_reinstall(self, run):
        run.return_value.returncode = 0
        deps = self.root / 'node_modules'
        store = deps / '.pnpm'
        (store / 'example').mkdir(parents=True)
        for lock in [store / 'lock.yaml', deps / '.modules.yaml', self.root / 'pnpm-lock.yaml']:
            lock.write_text('first')
        (deps / 'example').symlink_to('.pnpm/example')
        runtime = Runtime()
        args = ('node', self.project, deps, self.root, {})
        self.assertTrue(runtime.readonly_prefix(*args))
        runtime.check_dependencies()
        (store / 'lock.yaml').write_text('second')
        with self.assertRaisesRegex(ValueError, 'dependencies changed'):
            runtime.check_dependencies()
        (store / 'example' / 'external').symlink_to(self.root / 'src')
        self.assertEqual(Runtime().readonly_prefix(*args), [])

    def test_stale_reload_is_bounded(self):
        repo = LiveRepo(Mock())
        repo.page = Mock()
        repo.framework = 'Next.js Pages Router'
        repo.navigate = Mock(side_effect=StaleBundle('old'))
        with self.assertRaises(StaleBundle):
            repo.load({}, changed=True, stamped=True, required=7)
        self.assertEqual(repo.navigate.call_count, 4)
        repo.navigate.assert_called_with({}, 7)

    def test_hot_refresh_requires_a_stamp_for_each_changed_mirror(self):
        repo = LiveRepo(Mock())
        repo.files = {'src/App.tsx': '<p>old</p>', 'src/styles.css': 'p {}'}
        repo.index = {'nodes': [{'id': 7, 'source': 'src/App.tsx', 'stamp': 'old'}]}
        repo.runtime.mirror = {**repo.files, 'src/App.tsx': 'instrumented old'}
        repo.visible_stamps = {7: 'old'}
        changed = {**repo.files, 'src/App.tsx': '<p>new</p>'}
        index = {'nodes': [{'id': 7, 'source': 'src/App.tsx', 'stamp': 'new'}],
                 'instrumented': {'src/App.tsx': 'instrumented new'}}
        self.assertEqual(repo.witnesses(changed, index)['expected'], {'7': 'src/App.tsx'})
        self.assertIsNone(repo.witnesses({**changed, 'src/styles.css': 'p{color:red}'}, index))
        self.assertIsNone(repo.witnesses(changed, {**index, 'nodes': repo.index['nodes']}))
        self.assertIsNone(repo.witnesses(changed, {**index, 'instrumented': {
            **index['instrumented'], 'src/Other.tsx': 'changed bridge'}}))
        repo.visible_stamps.clear()
        self.assertIsNone(repo.witnesses(changed, index))

    def test_batch_style_checks_all_targets_and_css(self):
        repo = LiveRepo(Mock())
        repo.runtime = Mock()
        repo.files = self.project.scan()
        repo.page = Mock()
        repo.allowed = {7, 8}
        action = {'kind': 'styles', 'id': 7, 'edits': [
            {'id': 7, 'values': {'left': '3px'}}, {'id': 9, 'values': {'top': '3px'}}]}
        with self.assertRaisesRegex(ValueError, 'visible'):
            repo.change(action)
        repo.runtime.ast.assert_not_called()
        action['edits'][1]['id'] = 8
        repo.page.evaluate.return_value = 'top'
        with self.assertRaisesRegex(ValueError, 'Invalid CSS value for top'):
            repo.change(action)
        repo.runtime.ast.assert_not_called()
        repo.page.evaluate.return_value = None
        repo.runtime.ast.return_value = dict(file='src/App.tsx', text='edited', selected=7, selection=[7, 8])
        self.assertEqual(repo.change(action), ('src/App.tsx', 'edited', 7, [7, 8], None))

    def test_mapping(self):
        index = {'nodes': [{'id': n, 'stamp': 'new', 'props': {}} for n in (1, 2, 3)]}
        rows = [dict(id=1, call=n, stamp='new', parent=None, label='press', rect=[n, 0, 24, 24], computed={}) for n in (2, 3)]
        shared, first, second = layers(index, rows)
        self.assertEqual(shared['scope'], 'shared')
        self.assertEqual(len(shared['rects']), 2)
        self.assertEqual([n['scope'] for n in (first, second)], ['instance', 'instance'])
        rows[0]['stamp'] = 'old'
        with self.assertRaises(StaleBundle):
            layers(index, rows)


if __name__ == '__main__':
    unittest.main()

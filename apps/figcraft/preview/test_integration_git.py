"""Synthetic Git history only. Never contact a remote or execute project scripts."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import integration_git as git


class GitTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.repo = self.base / 'project'
        self.repo.mkdir()
        self.file = self.repo / 'card.tsx'
        self.file.write_text('old\r\n')
        (self.repo / 'shortcut').symlink_to(self.file)
        (self.repo / '.gitignore').write_text('node_modules/\n')
        (self.repo / 'package.json').write_text(json.dumps({'scripts': {'test': 'unused'}}))
        git._git(self.repo, 'init', '-b', 'main')
        for key, value in [('user.name', 'Fixture'), ('user.email', 'fixture@example.invalid'),
                           ('commit.gpgsign', 'false'), ('core.autocrlf', 'false'),
                           ('core.hooksPath', '/dev/null')]:
            git._git(self.repo, 'config', key, value)
        git._git(self.repo, 'add', '.')
        git._git(self.repo, 'commit', '-m', 'test(ui): seed synthetic card')
        self.sha = git.main(str(self.repo))
        git._git(self.repo, 'remote', 'add', 'origin', 'https://github.com/example/synthetic.git')

    def prepare(self):
        return git.prepare(str(self.repo), self.sha, {'card.tsx': 'new\n'}, str(self.base / 'work'))

    def test_boundaries_and_conflicts(self):
        self.assertEqual(git.read(self.repo, self.sha, 'card.tsx'), 'old\r\n')
        for name in ('../card.tsx', '/card.tsx', 'shortcut', '.git/config', 'card*'):
            with self.assertRaises(ValueError):
                git.read(self.repo, self.sha, name)
        self.file.write_text('in progress')
        with self.assertRaisesRegex(ValueError, 'local changes'):
            self.prepare()
        self.assertFalse((self.base / 'work').exists())

    def test_isolation_and_publish_gates(self):
        prepared = self.prepare()
        root = Path(prepared['path'])
        self.assertIn('+new', prepared['diff'])
        self.assertEqual(self.file.read_bytes(), b'old\r\n')
        self.assertEqual(git._git(self.repo, 'status', '--porcelain'), '')
        (self.repo / 'node_modules').mkdir()
        module = self.repo / 'node_modules/tool'
        module.write_text('original')
        run = git._run

        def fake(cwd, *args, **kwargs):
            self.assertEqual(Path(cwd), root)
            if args[0] == 'npm':
                (root / 'node_modules/tool').write_text('changed')
                return ''
            if args[:2] == ('git', 'push') or args[0] == 'gh':
                self.fail('Unexpected publication')
            return run(cwd, *args, **kwargs)

        with self.assertRaises(ValueError):
            git.publish(self.repo, prepared, prepared['branch'])
        with patch.object(git, '_run', side_effect=lambda cwd, *a, **kw:
                          fake(cwd, *a, **kw) if Path(cwd) == root else run(cwd, *a, **kw)):
            self.assertTrue(git.checks(self.repo, prepared)['passed'])
            self.assertEqual(module.read_text(), 'original')
            with self.assertRaises(ValueError):
                git.publish(self.repo, prepared, 'main')
            (root / 'card.tsx').write_text('extra change')
            with self.assertRaisesRegex(ValueError, 'changed'):
                git.publish(self.repo, prepared, prepared['branch'])
            git._git(root, 'add', '.')
            with self.assertRaisesRegex(ValueError, 'changed'):
                git.publish(self.repo, prepared, prepared['branch'])

    def test_publish_only_reviewed_commit(self):
        prepared = self.prepare()
        run = git._run
        published = []
        head = "a" * 40

        def fake(cwd, *args, **kwargs):
            if args[0] == 'npm':
                return ''
            if args[:2] == ('git', 'ls-remote'):
                return head + '\trefs/heads/main\n'
            if args[:2] == ('git', 'push') or args[0] == 'gh':
                published.append(args)
                return 'mock'
            return run(cwd, *args, **kwargs)

        with patch.object(git, '_run', side_effect=fake):
            git.checks(self.repo, prepared)
            with self.assertRaisesRegex(ValueError, "Remote main"):
                git.publish(self.repo, prepared, prepared['branch'])
            self.assertFalse(published)
            head = self.sha
            result = git.publish(self.repo, prepared, prepared['branch'])
        push, pr = published
        self.assertEqual(push[-1], result['commit'] + ':refs/heads/' + prepared['branch'])
        self.assertIn(prepared['branch'], pr)
        self.assertEqual(git.main(self.repo), self.sha)
        self.assertEqual(git.read(self.repo, result['commit'], 'card.tsx'), 'new\n')

    def test_changed_origin_or_tracking_ref_blocks_before_commit(self):
        prepared = self.prepare()
        run = git._run

        def fake(cwd, *args, **kwargs):
            if args[0] == 'npm':
                return ''
            if args[:2] in (('git', 'push'), ('git', 'commit')) or args[0] == 'gh':
                self.fail('Unexpected publication')
            return run(cwd, *args, **kwargs)

        with patch.object(git, '_run', side_effect=fake):
            git.checks(self.repo, prepared)
            for url in ('https://github.com/example/other', 'file:///tmp/example'):
                git._git(self.repo, 'remote', 'set-url', 'origin', url)
                with self.assertRaisesRegex(ValueError, 'origin'):
                    git.publish(self.repo, prepared, prepared['branch'])
            git._git(self.repo, 'remote', 'set-url', 'origin', prepared['origin'])
            other = git._git(self.repo, 'commit-tree', prepared['tree'], '-m', 'test(ui): simulate upstream change')
            git._git(self.repo, 'update-ref', 'refs/remotes/origin/main', other)
            with self.assertRaisesRegex(ValueError, 'origin/main'):
                git.publish(self.repo, prepared, prepared['branch'])

    def test_failed_rerun_invalidates_pass(self):
        prepared = self.prepare()
        run = git._run

        def fake(cwd, *args, **kwargs):
            if args[0] == 'npm':
                if prepared.pop('fail', False):
                    raise ValueError('failed')
                return ''
            return run(cwd, *args, **kwargs)

        with patch.object(git, '_run', side_effect=fake):
            self.assertTrue(git.checks(self.repo, prepared)['passed'])
            prepared['fail'] = True
            self.assertFalse(git.checks(self.repo, prepared)['passed'])
            with self.assertRaises(ValueError):
                git.publish(self.repo, prepared, prepared['branch'])
        git._git(self.repo, 'commit', '--allow-empty', '-m', 'test(ui): advance main')
        with self.assertRaisesRegex(ValueError, 'main changed'):
            git.checks(self.repo, prepared)


if __name__ == '__main__':
    unittest.main()

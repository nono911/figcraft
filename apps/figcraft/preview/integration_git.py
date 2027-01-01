"""Trusted local Git integration. All prepared state is private to the server."""
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess


def _run(root, *args, timeout=60):
    env = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
    env.update(GIT_TERMINAL_PROMPT='0', GH_PROMPT_DISABLED='1', CI='true',
               GIT_LITERAL_PATHSPECS='1', GIT_OPTIONAL_LOCKS='0')
    try:
        result = subprocess.run(args, cwd=root, env=env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ValueError(f'{args[0]} {args[1]} unavailable or timed out') from exc
    if result.returncode:
        # Git errors can expose credentials from remote URLs.
        raise ValueError(f'{args[0]} {args[1]} failed (exit {result.returncode})')
    return result.stdout.decode('utf-8')


def _git(root, *args):
    return _run(root, 'git', *args).rstrip('\n')


def main(repo):
    if Path(_git(repo, 'rev-parse', '--show-toplevel')).resolve() != Path(repo).resolve():
        raise ValueError('Link the repository root')
    return _git(repo, 'rev-parse', '--verify', 'refs/heads/main^{commit}')


def read(repo, sha, path):
    if not re.fullmatch(r'[a-f0-9]{40}(?:[a-f0-9]{24})?', sha):
        raise ValueError('Expected a full commit ID')
    if (not path or any(ord(c) < 32 or c in ':\\' for c in path)
            or any(p.lower() in ('', '.', '..', '.git') for p in path.split('/'))):
        raise ValueError('Expected a relative source path')
    entry = _git(repo, 'ls-tree', '-z', sha, '--', path)
    if not entry.startswith(('100644 blob ', '100755 blob ')) or entry.split('\t', 1)[1] != path + '\0':
        raise ValueError('Expected a tracked regular source file')
    blob = entry.split()[2]
    if int(_git(repo, 'cat-file', '-s', blob)) > 4_000_000:
        raise ValueError('Source too large')
    source = _run(repo, 'git', 'cat-file', 'blob', blob)
    if '\0' in source:
        raise ValueError('Binary source')
    return source


def _fresh(repo, sha, files):
    if main(repo) != sha:
        raise ValueError('Local main changed. Refresh before preparing.')
    if _git(repo, 'status', '--porcelain', '--', *files):
        raise ValueError('Mapped source has local changes')


def _diff(root, sha):
    _git(root, 'diff', '--cached', '--check', sha)
    return _run(root, 'git', 'diff', '--cached', '--no-color', '--no-ext-diff',
                '--no-textconv', '--binary', sha)


def _origin(repo):
    if 'origin' not in _git(repo, 'remote').splitlines():
        return None
    fetch = _git(repo, 'remote', 'get-url', '--all', 'origin')
    push = _git(repo, 'remote', 'get-url', '--push', '--all', 'origin')
    if fetch != push or not re.fullmatch(
            r'(?:https://github\.com/|git@github\.com:|ssh://git@github\.com/)[A-Za-z0-9-]+/[A-Za-z0-9_.-]+', fetch):
        return None
    return fetch


def _verify_origin(root, prepared):
    if not prepared.get('origin') or _origin(root) != prepared['origin']:
        raise ValueError('Require an unchanged GitHub origin with a matching push URL')
    tracked = _git(root, 'for-each-ref', '--format=%(objectname)', 'refs/remotes/origin/main')
    if tracked and tracked != prepared['sha']:
        raise ValueError('Local origin/main differs from reviewed main')
    # Network access only after explicit confirmation. A local tracking ref
    # cannot tell us about a merge another developer just pushed.
    head = _git(root, 'ls-remote', '--exit-code', 'origin', 'refs/heads/main')
    if head != prepared['sha'] + '\trefs/heads/main':
        raise ValueError('Remote main changed. Update local main and review again.')


def prepare(repo, sha, changes, work_root):
    if not changes:
        raise ValueError('No approved changes')
    files = sorted(changes)
    for name in files:
        if read(repo, sha, name) == changes[name] or '\0' in changes[name]:
            raise ValueError('Expected changed source text')
    _fresh(repo, sha, files)
    base = Path(work_root).resolve()
    if Path(repo).resolve() in (base, *base.parents):
        raise ValueError('Choose a private worktree location outside the linked repository')
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    key = secrets.token_hex(12)
    branch = 'figcraft/' + key
    root = base / key
    root.mkdir(mode=0o700)
    _git(repo, 'worktree', 'add', '-b', branch, str(root), sha)
    for name, content in changes.items():
        target = root / name
        if target.resolve() != target or not target.is_file() or target.stat().st_nlink != 1:
            raise ValueError('Unsafe worktree file')
        target.write_bytes(content.encode('utf-8'))
    _git(root, 'add', '--', *files)
    changed = _git(root, 'diff', '--cached', '--name-only', '-z', sha).split('\0')[:-1]
    if sorted(changed) != files:
        raise ValueError('Staged files differ from approved changes')
    tree = _git(root, 'write-tree')
    if any(read(root, tree, name) != changes[name] for name in files):
        raise ValueError('Staged content differs from approved changes')
    prepared = dict(branch=branch, path=str(root), sha=sha, diff=_diff(root, sha),
                    files=files, tree=tree, repo=str(Path(repo).resolve()), origin=_origin(repo))
    _validate(repo, prepared)
    return prepared


def _validate(repo, p):
    root = Path(p['path'])
    branch = p['branch']
    _fresh(repo, p['sha'], p['files'])
    if (str(Path(repo).resolve()) != p['repo'] or root.resolve() != root
            or not re.fullmatch('figcraft/[0-9a-f]{24}', branch)
            or _git(root, 'symbolic-ref', 'HEAD') != 'refs/heads/' + branch
            or _git(root, 'rev-parse', 'HEAD') != p['sha']
            or _git(root, 'write-tree') != p['tree']
            or _git(root, 'diff', '--name-only')
            or _git(root, 'ls-files', '--others', '--exclude-standard')
            or _diff(root, p['sha']) != p['diff']):
        raise ValueError('Worktree or reviewed diff changed. Prepare again.')
    return root


def checks(repo, prepared):
    """Only call on explicit request. npm scripts execute trusted project code."""
    prepared.pop('checks', None)
    root = _validate(repo, prepared)
    scripts = json.loads(read(root, prepared['tree'], 'package.json')).get('scripts', {})
    # Keep caches and writes from toolchains out of the linked checkout.
    modules = Path(repo) / 'node_modules'
    local = root / 'node_modules'
    if modules.is_dir() and not modules.is_symlink() and not local.exists() and scripts:
        try:
            shutil.copytree(modules, local, symlinks=True)
        except OSError as error:
            raise ValueError('Unable to copy dependencies. Install in a new worktree.') from error
    if local.is_symlink() or (local.exists() and any(
            file.is_symlink() and local not in file.resolve().parents for file in local.rglob('*'))):
        raise ValueError('Install self-contained dependencies in the review worktree')
    _validate(repo, prepared)
    results = []
    for name in ('build', 'typecheck', 'lint', 'test'):
        if name not in scripts:
            continue
        try:
            _run(root, 'npm', 'run', name, timeout=300)
        except ValueError as error:
            results.append(dict(name=name, status='failed', output=str(error)))
        else:
            results.append(dict(name=name, status='passed', output=''))
        _validate(repo, prepared)
    passed = bool(results) and all(r['status'] == 'passed' for r in results)
    report = dict(passed=passed, results=results, tree=prepared['tree'])
    prepared['checks'] = report
    return report


def publish(repo, prepared, confirmation):
    branch = prepared['branch']
    report = prepared.get('checks', {})
    if confirmation != branch or not report.get('passed') or report.get('tree') != prepared['tree']:
        raise ValueError('Confirm the reviewed branch after passing checks')
    root = _validate(repo, prepared)
    _verify_origin(root, prepared)
    title = 'feat(ui): apply reviewed design changes'
    _git(root, 'commit', '-m', title)
    commit = _git(root, 'rev-parse', 'HEAD')
    if (_git(root, 'rev-parse', commit + '^{tree}') != prepared['tree']
            or _git(root, 'show', '-s', '--format=%P', commit) != prepared['sha']):
        raise ValueError('Commit differs from reviewed changes. Push blocked.')
    _fresh(repo, prepared['sha'], prepared['files'])
    _verify_origin(root, prepared)
    try:
        _git(root, 'push', 'origin', commit + ':refs/heads/' + branch)
    except ValueError as exc:
        raise ValueError(f'Committed {commit} on {branch}. Push unconfirmed. Check origin.') from exc
    slug = prepared['origin'].replace('git@github.com:', '').split('github.com/')[-1].removesuffix('.git')
    try:
        url = _run(root, 'gh', 'pr', 'create', '--repo', 'github.com/' + slug, '--head', branch, '--base', 'main',
                   '--title', title, '--body', 'Reviewed design changes from FigCraft.').strip()
    except ValueError as exc:
        raise ValueError(f'Pushed {branch}. PR creation unconfirmed. Check GitHub.') from exc
    return dict(branch=branch, commit=commit, url=url)

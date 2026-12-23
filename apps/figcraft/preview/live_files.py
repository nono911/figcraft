"""Files belonging to one explicitly trusted local Node project."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import secrets
import stat
from contextlib import contextmanager

from visual_edit import Conflict

CODE = {'.tsx', '.jsx', '.js', '.ts', '.css', '.mjs', '.cjs', '.json', '.html', '.scss', '.less', '.mts', '.cts'}
MEDIA = {'.svg', '.png', '.webp', '.jpeg', '.jpg', '.gif', '.avif', '.ico', '.woff', '.woff2', '.ttf', '.otf', '.webm', '.mp4', '.mdx', '.wasm', '.sass'}
IGNORE = {'node_modules', 'build', 'out', 'dist', 'coverage', 'vendor', 'target', '__pycache__'}
NOFOLLOW = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
DIR = NOFOLLOW | os.O_DIRECTORY


def digest(files):
    h = hashlib.sha256()
    for name in sorted(files):
        h.update(name.encode() + b'\0')
        h.update(hashlib.sha256(files[name].encode()).digest())
    return h.hexdigest()


def identify(files):
    pkg = json.loads(files['package.json'])
    deps = {**pkg.get('devDependencies', {}), **pkg.get('dependencies', {})}
    if 'react' not in deps:
        raise ValueError('Choose the app directory containing React and package.json')
    if 'next' not in deps:
        if 'vite' not in deps or 'index.html' not in files:
            raise ValueError('Expected React + Vite or Next.js')
        return 'React + Vite', {'/': 'index.html'}
    routes, kinds = {}, set()
    for name in sorted(files):
        path = Path(name)
        if path.suffix not in {'.jsx', '.tsx', '.js', '.ts'} or name.endswith('.d.ts'):
            continue
        parts = list(path.with_suffix('').parts)
        if parts[0] == 'src':
            parts.pop(0)
        if len(parts) < 2:
            continue
        directory, *parts = parts
        if any('[' in s or s.startswith(('_', '@')) for s in parts):
            continue
        if directory == 'app' and parts[-1] == 'page':
            kinds.add('App')
            parts = [s for s in parts[:-1] if not s.startswith('(')]
        elif directory == 'pages' and parts[0] != 'api':
            kinds.add('Pages')
            if parts[-1] == 'index':
                parts.pop()
        else:
            continue
        route = '/' + '/'.join(parts)
        if route in routes:
            raise ValueError('Ambiguous route ' + route)
        routes[route] = name
    if not routes:
        raise ValueError('No static App Router or Pages Router pages found')
    return 'Next.js ' + ' + '.join(sorted(kinds)) + ' Router', dict(sorted(routes.items()))


class Project:
    def __init__(self, path):
        if not Path(path).is_absolute() or Path(path).is_symlink():
            raise ValueError('Choose an absolute local project directory')
        self.root = Path(path).resolve(strict=True)
        if self.root == Path(self.root.anchor) or not (self.root / 'package.json').is_file():
            raise ValueError('Choose a project with package.json')
        self.identity = self.root.stat()
        self.assets = []

    @contextmanager
    def directory(self, name):
        path = Path(name)
        if path.is_absolute() or '..' in path.parts or not path.name:
            raise ValueError('Invalid relative path')
        fd = os.open(self.root, DIR)
        try:
            if not os.path.samestat(os.fstat(fd), self.identity):
                raise Conflict('The repository moved. Reopen the project.')
            for part in path.parts[:-1]:
                child = os.open(part, DIR, dir_fd=fd)
                os.close(fd)
                fd = child
            yield fd, path.name
        finally:
            os.close(fd)

    def read(self, name, limit):
        with self.directory(name) as (fd, leaf):
            with os.fdopen(os.open(leaf, NOFOLLOW, dir_fd=fd), 'rb') as src:
                info = os.fstat(src.fileno())
                if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size > limit:
                    raise ValueError('Expected a small, unlinked regular file: ' + name)
                data = src.read(limit + 1)
                if len(data) > limit:
                    raise ValueError('File too large: ' + name)
                return data

    def scan(self, initial=False):
        files, size = {}, 0
        for base, dirs, names in os.walk(self.root):
            dirs[:] = [d for d in dirs if not d.startswith('.') and d not in IGNORE and not (Path(base)/d).is_symlink()]
            for leaf in names:
                path = Path(base) / leaf
                if leaf.startswith('.') or leaf in {'package-lock.json', 'next-env.d.ts'} or path.is_symlink():
                    continue
                name = path.relative_to(self.root).as_posix()
                if path.suffix in CODE:
                    data = self.read(name, 4 << 20)
                    size += len(data)
                    if size > 32 << 20 or len(files) >= 4096:
                        raise ValueError('Open a smaller app (4096 files / 32 MiB source limit)')
                    files[name] = data.decode('utf-8')
                elif initial and path.suffix.lower() in MEDIA:
                    self.assets.append(name)
        return files

    def commit(self, name, before, after, revision):
        with self.directory(name) as (fd, leaf):
            with os.fdopen(os.open(leaf, NOFOLLOW, dir_fd=fd), 'rb') as src:
                info = os.fstat(src.fileno())
                if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
                    raise Conflict('Source file was replaced')
                try:
                    fcntl.flock(src, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    raise Conflict('Another editor is saving. Reload before editing.') from None
                tmp = '.fc-' + secrets.token_hex(16)
                handle = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=fd)
                try:
                    with os.fdopen(handle, 'wb') as out:
                        out.write(after.encode())
                        os.fchmod(handle, stat.S_IMODE(info.st_mode) & 0o777)
                        out.flush()
                        os.fsync(handle)
                    if (digest(self.scan()) != revision or src.read() != before.encode()
                            or not os.path.samestat(info, os.stat(leaf, dir_fd=fd, follow_symlinks=False))):
                        raise Conflict('Source changed during preview. Reload before editing.')
                    os.replace(tmp, leaf, src_dir_fd=fd, dst_dir_fd=fd)
                finally:
                    try:
                        os.unlink(tmp, dir_fd=fd)
                    except FileNotFoundError:
                        pass

"""One disposable instrumented workspace per trusted development server."""
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import tempfile
import time

HERE = Path(__file__).resolve().parent


class Runtime:
    def __init__(self):
        self.server = self.parser = self.log = self.temp = self.copy = None
        self.mirror = {}
        self.readonly = False
        self.dependency_locks = {}

    def readonly_prefix(self, node, project, deps, home, env):
        sandbox = Path('/usr/bin/sandbox-exec')
        pnpm = (project.root / 'pnpm-lock.yaml').is_file()
        if pnpm:
            locks = [project.root / 'pnpm-lock.yaml', deps / '.modules.yaml', deps / '.pnpm/lock.yaml']
        else:
            locks = [project.root / 'package-lock.json', deps / '.package-lock.json']
        if not sandbox.is_file() or any(p.is_symlink() or not p.is_file() for p in locks):
            return []
        # Accept pnpm's internal store links, including transitive links, but
        # never a workspace package or store outside this node_modules tree.
        pending = [deps]
        try:
            while pending:
                directory = pending.pop()
                with os.scandir(directory) as entries:
                    for entry in entries:
                        if entry.is_symlink():
                            if (not pnpm and directory != deps / '.bin') or not Path(entry.path).resolve(
                                    strict=True).is_relative_to(deps):
                                return []
                        elif entry.is_dir(follow_symlinks=False):
                            pending.append(Path(entry.path))
        except (OSError, RuntimeError):
            return []
        # The kernel enforces the write boundary even through symlinks. A
        # dependency package can only write into this one session's home.
        profile = ('(version 1) (allow default) (deny file-write*) '
                   '(allow file-write* (subpath ' + json.dumps(str(home)) + ')) '
                   '(allow file-write* (literal "/dev/null"))')
        if os.environ.get('FIGCRAFT_TEST_LOOPBACK_ONLY') == '1':
            profile += (' (deny network*) (allow network-inbound (local ip "localhost:*"))'
                        ' (allow network-outbound (remote ip "localhost:*"))')
        prefix = [str(sandbox), '-p', profile]
        try:
            probe = subprocess.run(prefix + [node, '--version'], cwd=home, env=env,
                                   stdout=self.log, stderr=self.log, timeout=5)
        except (OSError, subprocess.TimeoutExpired):
            return []
        if probe.returncode:
            return []
        self.dependency_locks = {p: p.stat() for p in [deps, *locks]}
        return prefix

    def check_dependencies(self):
        # Package installs replace local locks or change the module directory.
        for path, original in self.dependency_locks.items():
            try:
                current = path.stat()
            except OSError:
                current = None
            if current is None or not os.path.samestat(original, current) or (
                    original.st_mtime_ns, original.st_size) != (current.st_mtime_ns, current.st_size):
                raise ValueError('Installed dependencies changed. Reopen this repository.')

    def prepare(self, project, framework, readonly=True):
        node = shutil.which('node')
        deps = project.root / 'node_modules'
        vite = framework == 'React + Vite'
        binary = 'vite/bin/vite.js' if vite else 'next/dist/bin/next'
        if not node or deps.is_symlink() or not (deps / binary).is_file():
            raise ValueError('Install Node and project dependencies first. Choose the app folder with node_modules.')
        self.temp = tempfile.TemporaryDirectory(prefix='figcraft-live-')
        home = Path(self.temp.name).resolve()
        self.work = home / 'app'
        self.work.mkdir()
        env = dict(PATH=os.environ['PATH'], HOME=str(home), TMPDIR=str(home),
                   NEXT_TELEMETRY_DISABLED='1', NO_COLOR='1', LANG='en_US.UTF-8')
        self.log = (home / 'server.log').open('wb')
        # Keep framework caches, generated types and Vite prebundles off the actual checkout.
        prefix = self.readonly_prefix(node, project, deps, home, env) if readonly and not vite else []
        if not prefix and os.environ.get('FIGCRAFT_TEST_LOOPBACK_ONLY') == '1':
            raise ValueError('Loopback-only test requires a read-only sandbox.')
        if prefix:
            (self.work / 'node_modules').symlink_to(deps, target_is_directory=True)
            self.readonly = True
        else:
            self.copy = subprocess.Popen(['/bin/cp', '-cR', str(deps), str(self.work / 'node_modules')],
                                         stdout=self.log, stderr=self.log)
        size = 0
        for name in project.assets:
            data = project.read(name, 32 << 20)
            size += len(data)
            if size > 256 << 20:
                raise ValueError('Media exceeds 256 MiB')
            self.put(name, data)
        ts = HERE / 'typescript.js'
        if not ts.exists():
            self.wait_dependencies()
            ts = self.work / 'node_modules/typescript/lib/typescript.js'
        if not ts.exists():
            raise ValueError('Install TypeScript in this project or use the packaged app')
        self.parser = subprocess.Popen(prefix + [node, str(HERE / 'repo_ast.cjs'), str(ts)],
                                       stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                       stderr=self.log, cwd=home, env=env)
        with socket.socket() as s:
            s.bind(('127.0.0.1', 0))
            self.port = s.getsockname()[1]
        self.origin = 'http://127.0.0.1:' + str(self.port)
        if vite:
            args = ['--host', '127.0.0.1', '--strictPort']
        else:
            version = json.loads((deps / 'next/package.json').read_bytes())['version']
            args = ['dev', '--hostname', '127.0.0.1']
            if int(version.split('.')[0]) >= 16:
                args.append('--webpack')
        self.command = prefix + [node, str(self.work / 'node_modules' / binary), *args, '--port', str(self.port)]
        self.env = env

    def wait_dependencies(self):
        if self.copy:
            if self.copy.wait(timeout=60):
                raise ValueError('Unable to clone node_modules to a temporary workspace (requires APFS)')
            self.copy = None

    def launch(self):
        self.wait_dependencies()
        self.check_dependencies()
        self.server = subprocess.Popen(self.command, cwd=self.work, env=self.env,
                                       stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log,
                                       start_new_session=True)

    def start(self):
        deadline = time.monotonic() + 35
        while self.server.poll() is None and time.monotonic() < deadline:
            try:
                with socket.create_connection(('127.0.0.1', self.port), timeout=.25):
                    return
            except OSError:
                time.sleep(.06)
        raise ValueError('Server did not start. Check installed dependencies and framework configuration.')

    def ast(self, files, action=None):
        self.check_dependencies()
        code = {k: v for k, v in files.items() if k.endswith(('.js', '.jsx', '.ts', '.tsx', '.css'))}
        req = {'files': code}
        if action:
            req['action'] = action
        self.parser.stdin.write(json.dumps(req, ensure_ascii=False).encode() + b'\n')
        self.parser.stdin.flush()
        line = self.parser.stdout.readline(128 << 20)
        if not line.endswith(b'\n'):
            raise ValueError('JSX analysis worker stopped')
        result = json.loads(line)
        if not result.get('ok'):
            raise ValueError(result.get('error', 'Invalid edit'))
        return result

    def put(self, name, data):
        target = self.work / name
        if not target.is_relative_to(self.work) or target.resolve() != target:
            raise ValueError('Unexpected link in working directory')
        target.parent.mkdir(parents=True, exist_ok=True)
        if data is None:
            target.unlink(missing_ok=True)
        else:
            target.write_bytes(data)

    def sync(self, files, index):
        updated = {**files, **index['instrumented']}
        for name in self.mirror.keys() - updated.keys():
            self.put(name, None)
        for name, data in updated.items():
            if data != self.mirror.get(name):
                self.put(name, data.encode())
        self.mirror = updated

    def stop_server(self):
        if not self.server:
            return
        self.server.poll()
        try:
            os.killpg(self.server.pid, signal.SIGTERM)
            try:
                self.server.wait(timeout=3)
            except subprocess.TimeoutExpired:
                os.killpg(self.server.pid, signal.SIGKILL)
                self.server.wait()
        except ProcessLookupError:
            self.server.wait()
        except PermissionError:
            # When a sandboxed dev server exits during startup, macOS can
            # reject a signal to its now-dead process group. Verify that no
            # live descendants remain before proceeding to the clone fallback.
            if self.server.poll() is None:
                raise
            groups = subprocess.check_output(['/bin/ps', '-axo', 'pgid=,stat='], text=True)
            for row in groups.splitlines():
                group, status = row.split()
                if int(group) == self.server.pid and not status.startswith('Z'):
                    raise
        self.server = None

    def close(self):
        try:
            if self.copy:
                self.copy.kill()
                self.copy.wait()
                self.copy = None
            self.stop_server()
        finally:
            if self.parser:
                self.parser.stdin.close()
                self.parser.terminate()
                self.parser.wait()
                self.parser.stdout.close()
                self.parser = None
            if self.log:
                self.log.close()
                self.log = None
            if self.temp:
                self.temp.cleanup()
                self.temp = None

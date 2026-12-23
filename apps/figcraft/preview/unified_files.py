"""Commit a reviewed JSX edit, including the paired page + shared component case."""
from contextlib import ExitStack
import fcntl
import os
import secrets
import stat

from visual_edit import Conflict


def _discard(fd, name):
    try:
        os.unlink(name, dir_fd=fd)
    except FileNotFoundError:
        pass


def _prepared(stack, fd, data, mode):
    name = ".fc-" + secrets.token_hex(16)
    out = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=fd)
    stack.callback(_discard, fd, name)
    with os.fdopen(out, "wb") as stream:
        stream.write(data)
        stream.flush()
        os.fchmod(stream.fileno(), mode & 0o777)
        os.fsync(stream.fileno())
        info = os.fstat(stream.fileno())
    return name, info


def commit(editor, changes, expected):
    """Lock in stable order and stage all bytes before renaming any entry.

    Each replacement is atomic. The multi-file operation is rollback-capable,
    not a filesystem transaction across a crash. Never overwrite a newer save.
    """
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    with ExitStack() as handles:
        files = []
        for path, old, new in sorted(changes):
            first, second, leaf = path.split("/")
            parent = os.open(first, flags, dir_fd=editor.files.fd)
            handles.callback(os.close, parent)
            fd = os.open(second, flags, dir_fd=parent)
            handles.callback(os.close, fd)
            lock = os.open(leaf, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW, dir_fd=fd)
            handles.callback(os.close, lock)
            info = os.fstat(lock)
            if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
                raise Conflict("Source file changed type. Reconnect the original project.")
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise Conflict("Another editor is saving this project. Reload.") from None
            staged, replacement = _prepared(handles, fd, new.encode(), info.st_mode)
            backup, _ = _prepared(handles, fd, old.encode(), info.st_mode)
            files.append((path, fd, leaf, info, staged, replacement, backup, old, new))
        if editor.snapshot()[2] != expected:
            raise Conflict("The project changed during the edit. Reload before continuing.")
        replaced = []
        try:
            for path, fd, leaf, info, staged, replacement, backup, old, new in files:
                if (not os.path.samestat(info, os.stat(leaf, dir_fd=fd, follow_symlinks=False))
                        or editor.files.read_regular(path) != old.encode()):
                    raise Conflict("Concurrent edit detected. Reload the source.")
                os.replace(staged, leaf, src_dir_fd=fd, dst_dir_fd=fd)
                replaced.append((path, fd, leaf, replacement, backup, new))
        except (OSError, Conflict) as err:
            for path, fd, leaf, info, backup, new in reversed(replaced):
                if (os.path.samestat(info, os.stat(leaf, dir_fd=fd, follow_symlinks=False))
                        and editor.files.read_regular(path) == new.encode()):
                    os.replace(backup, leaf, src_dir_fd=fd, dst_dir_fd=fd)
            raise Conflict("Project save interrupted. Check the latest files and reload.") from err

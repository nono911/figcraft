"""Produce read-only reference images from a frozen design shell.

Only mapped literal properties are projected. Git sources never run in the
renderer. A failed projection keeps the last complete published generation.
"""
import base64
from hashlib import sha256
import struct
import zlib
import json
import os
from pathlib import Path
import re
import tempfile

from preview import BOARD_MANIFEST, FILE_MANIFEST, Preview, sync_playwright
from react_source import COMPONENTS, MANIFEST, SHEET
from unified_components import COMPONENT_FILE, SharedComponents
import integration_review as review

MIRROR = ".figcraft-production"


def digest(data):
    return sha256(data).hexdigest()


def atomic(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as output:
        try:
            output.write(data)
            output.flush()
            os.replace(output.name, path)
        finally:
            Path(output.name).unlink(missing_ok=True)


def freeze(files, shell):
    """Keep a private template. Do not copy package scripts, Git or team data."""
    names = set(files.files)
    names.update([FILE_MANIFEST, BOARD_MANIFEST, MANIFEST, COMPONENTS, SHEET, COMPONENT_FILE])
    names.update(files.react.path(name) for name in files.boards)
    if files.marker_exists(".figcraft-design-boards.json"):
        names.add(".figcraft-design-boards.json")
    total = 0
    shell.mkdir(mode=0o700)
    for name in sorted(names):
        data = files.read_regular(name)
        total += len(data)
        if total > 512 << 20:
            raise ValueError("Design exceeds preview capacity")
        target = shell / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)


def usage(files, module):
    definitions = SharedComponents(module).definitions
    result = {name: [] for name in definitions}
    for name in files.boards:
        page = files.read_regular(files.react.path(name)).decode()
        pending = set(re.findall(r"<([A-Z][A-Za-z0-9]{0,79})\b", page)) & definitions.keys()
        seen = set()
        while pending:
            tag = pending.pop()
            if tag in seen:
                continue
            seen.add(tag)
            result[tag].append(name)
            pending.update(n.component for n in definitions[tag].parser.nodes if n.component in definitions)
    return result


def png(data):
    """Keep only critical chunks from the renderer's own RGB screenshot."""
    if not data.startswith(b"\x89PNG\r\n\x1a\n") or len(data) > 16 << 20:
        raise ValueError("Invalid production screenshot")
    w, h, depth, kind, _, _, interlace = struct.unpack_from(">IIBBBBB", data, 16)
    if not 0 < w * h <= 24_000_000 or depth != 8 or kind not in (2, 6) or interlace:
        raise ValueError("Unsupported screenshot format")
    pos, chunks, payload = 8, [data[:8]], []
    while pos < len(data):
        size, tag = struct.unpack_from(">I4s", data, pos)
        end = pos + size + 12
        if end > len(data):
            raise ValueError("Truncated production screenshot")
        if tag in (b"IHDR", b"IDAT", b"IEND"):
            chunks.append(data[pos:end])
        if tag == b"IDAT":
            payload.append(data[pos+8:end-4])
        pos = end
    # A uniform scanline has one of five predictable filter encodings.
    # Reject blank captures without decoding arbitrary files from the team.
    channels = 3 if kind == 2 else 4
    stride = w * channels + 1
    pixels = zlib.decompressobj().decompress(b"".join(payload), stride * h + 1)
    if len(pixels) != stride * h:
        raise ValueError("Invalid screenshot data")
    color = pixels[1:1+channels]
    half = bytes((v+1)//2 for v in color)
    empty = bytes(channels * (w-1))
    solid = color * w
    left = color + empty
    first = [solid, left, solid, color + half * (w-1), left]
    rest = [solid, left, bytes(channels*w), half + empty, bytes(channels*w)]
    for i in range(0, len(pixels), stride):
        if pixels[i] > 4:
            raise ValueError("Invalid PNG filter")
        if pixels[i+1:i+stride] != (first if i == 0 else rest)[pixels[i]]:
            return b"".join(chunks)
    raise ValueError("Production preview is blank")


def render(shell, projected, boards, destination):
    """Never write into the editable project when rendering a code change."""
    destination.mkdir(mode=0o700, exist_ok=True)
    if destination.is_symlink():
        raise ValueError("Refusing linked preview directory")
    atomic(shell / COMPONENT_FILE, projected.encode())
    index = {}
    with sync_playwright() as pw:
        renderer = Preview(pw)
        try:
            for name in sorted(boards):
                frame = renderer.run(dict(op="open", root=str(shell), file=name, full=True, settled=True))
                if not frame["ok"] or frame["file"] != name:
                    raise ValueError("Preview changed page")
                data = png(base64.b64decode(frame["png"], validate=True))
                key = digest(data)
                atomic(destination / (key + ".png"), data)
                index[name] = key
        finally:
            renderer.close()
    return index


def publish(folder, old, images, updates=()):
    manifest = dict(version=1, boards=images)
    if updates:
        if len(updates) > 256:
            raise ValueError("Too many pending production updates")
        manifest["updates"] = updates
    raw = json.dumps(manifest, sort_keys=True).encode()
    if len(raw) > 1 << 20 or folder.is_symlink():
        raise ValueError("Invalid production manifest")
    atomic(folder / "manifest.json", raw)
    for key in set(old.values()) - set(images.values()):
        if re.fullmatch("[a-f0-9]{64}", key):
            (folder / (key + ".png")).unlink(missing_ok=True)


def projection(template, sources):
    result = template
    for name, code in sorted(sources.items()):
        result = review.project(result, code, name)
    return result


def compare(shell, source, name, folder, current, candidate):
    """Pixel heatmap for the selected board. Never distribute proposed work."""
    before = folder / (current + ".png")
    data = before.read_bytes()
    if digest(data) != current:
        raise ValueError("Production image changed")
    with tempfile.TemporaryDirectory(dir=shell.parent) as tmp:
        key = render(shell, source, [name], Path(tmp))[name]
        raw = (Path(tmp) / (key + ".png")).read_bytes()
    # The desktop worker computes the heatmap with Studio's image codec.
    return dict(board=name, images=[base64.b64encode(img).decode() for img in (data, raw)],
                candidate=candidate)

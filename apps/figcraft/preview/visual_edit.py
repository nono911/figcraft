"""One explicitly opened board per editing session. The page never sends edits.

Coordinates are observations only. The original template and permitted inputs
determine all source ranges. Render a candidate in memory before committing.
"""
import fcntl
import hashlib
import math
import os
import secrets
import stat

from visual_source import Document

MARKER = ".figcraft-code-preview-id"
MAX_FILE = 16 * 1024 * 1024
MAX_HISTORY = 32 * 1024 * 1024
MAX_STEPS = 60
MAX_NODES = 4096
PROPERTIES = """
display position top left right bottom width height min-width max-width min-height max-height
padding margin gap row-gap column-gap flex-direction flex-wrap flex-grow flex-shrink align-items
align-self justify-content grid-template-columns grid-template-rows grid-column grid-row
font-family font-size font-weight line-height text-align letter-spacing color background-color
background-image border border-width border-color border-radius border-style box-shadow opacity
transform box-sizing overflow
""".split()
MEASURE = """props => {
 const rows = [];
 for (const e of document.querySelectorAll('[data-fc-edit]')) {
   const id = Number(e.getAttribute('data-fc-edit'));
   const r = e.getBoundingClientRect();
   if (!Number.isInteger(id) || !r.width || !r.height) continue;
   const style = getComputedStyle(e);
   if (style.visibility !== 'visible' || style.display === 'none') continue;
   const computed = {};
   for (const key of props) computed[key] = style.getPropertyValue(key).slice(0,400);
   const label = e.getAttribute('aria-label') || e.getAttribute('placeholder') ||
       e.getAttribute('alt') || (e.textContent || '').trim().slice(0,80);
   rows.push({id, tag:e.localName, label:label.slice(0,80), computed,
      rect:[r.x,r.y,r.width,r.height].map(n=>Math.round(n*100)/100)});
   if (rows.length>4096) break;
 }
 return rows;
}"""


class Conflict(ValueError):
    pass


def digest(data, css):
    h = hashlib.sha256(data)
    for name in sorted(css):
        h.update(name.encode())
        h.update(hashlib.sha256(css[name]).digest())
    return h.hexdigest()


def trim(stack):
    size = sum(len(entry[0]) for entry in stack)
    while len(stack) > MAX_STEPS or size > MAX_HISTORY:
        size -= len(stack.pop(0)[0])


class Editor:
    def __init__(self, preview, source_id):
        self.view = preview
        self.files = preview.sources
        self.file = preview.file
        if not preview.full or self.file not in self.files.boards or "/" in self.file:
            raise ValueError("Select a full imported board to edit")
        if not isinstance(source_id, str) or len(source_id) != 32:
            raise ValueError("Reconnect the original source folder")
        self.marker = source_id.encode("ascii")
        self.css = sorted(name for name in self.files.files if name.endswith(".css"))
        self.revision = None
        self.document = None
        self.before, self.after = [], []
        self.current = None
        self.allowed = set()

    def snapshot(self):
        if (not os.path.samestat(os.stat(self.files.root, follow_symlinks=False), os.fstat(self.files.fd))
                or self.files.read_regular(MARKER) != self.marker):
            raise Conflict("The linked folder changed. Reconnect the original folder.")
        data = self.files.read(self.file)
        css = {}
        size = 0
        for name in self.css:
            sheet = self.files.read(name)
            size += len(sheet)
            if size > MAX_FILE:
                raise ValueError("Linked styles exceed the editor size limit")
            css[name] = sheet
        return data, css, digest(data, css)

    def commit(self, data):
        # Pin the imported directory and serialize cooperating editors. Validate
        # the revision again after previewing, immediately before replacement.
        self.replace_file(self.files.fd, self.file, data)

    def replace_file(self, fd, name_in_dir, data):
        lock = os.open(name_in_dir, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW, dir_fd=fd)
        try:
            info = os.fstat(lock)
            if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
                raise ValueError("Unsafe source file")
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise Conflict("Another editor is writing this board. Reload before editing.") from None
            name = ".fc-" + secrets.token_hex(16)
            tmp = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=fd)
            try:
                with os.fdopen(tmp, "wb") as output:
                    output.write(data)
                    output.flush()
                    os.fsync(output.fileno())
                if (self.snapshot()[2] != self.revision
                        or not os.path.samestat(info, os.stat(name_in_dir, dir_fd=fd, follow_symlinks=False))):
                    raise Conflict("Source changed during the edit. Reload to see the new version.")
                os.replace(name, name_in_dir, src_dir_fd=fd, dst_dir_fd=fd)
            finally:
                try:
                    os.unlink(name, dir_fd=fd)
                except FileNotFoundError:
                    pass
        finally:
            os.close(lock)

    def read_rows(self):
        return self.view.page.evaluate(MEASURE, PROPERTIES)

    def measure(self, document):
        rows = self.read_rows()
        if not isinstance(rows, list) or len(rows) > MAX_NODES:
            raise ValueError("Too many visible layers for this editor")
        nodes = {}
        for row in rows:
            key = row["id"]
            rect = row["rect"]
            if (type(key) is not int or not isinstance(rect, list) or len(rect) != 4
                    or any(type(x) not in (float, int) or not math.isfinite(x) or abs(x)>1e7 for x in rect)):
                raise ValueError("Invalid element geometry")
            if key in nodes:
                nodes[key]["rects"].append(rect)
                continue
            meta = document.describe(key)
            if meta["tag"].lower() != row["tag"].lower():
                raise ValueError("The rendered element no longer matches its template")
            nodes[key] = dict(meta, id=key, rect=rect, rects=[rect], computed=row["computed"], label=row["label"])
            if "geometry" in row:
                nodes[key]["geometry"] = row["geometry"]
        # Display the nearest measurable ancestor, retaining the actual template
        # parent separately for safe structural operations.
        for node in nodes.values():
            parent = node["parent"]
            node["sourceParent"] = parent
            seen = set()
            while parent is not None and parent not in nodes and parent not in seen:
                seen.add(parent)
                parent = document.describe(parent)["parent"]
            node["parent"] = parent if parent in nodes else None
        return list(nodes.values())

    def render(self, data, css):
        if len(data) > MAX_FILE:
            raise ValueError("Board exceeds the permitted file size")
        doc = Document(data.decode("utf-8"))
        return self.render_document(doc, css, doc.instrument().encode("utf-8"))

    def render_document(self, doc, css, markup):
        view = self.view
        view.overrides = {**css, self.file: markup}
        view.destination = None
        view.new_context()
        view.load()
        if view.errors or view.destination or not view.valid_page():
            raise ValueError("Unable to render the source. Check linked resources and scripts. " +
                             (view.errors[0][:200] if view.errors else ""))
        result = view.frame(settled=True)
        nodes = self.measure(doc)
        if not nodes and self.allowed:
            raise ValueError("The resulting board has no selectable elements")
        result["nodes"] = nodes
        return doc, result

    def change(self, action, data):
        kind = action["kind"]
        if kind in ("undo", "redo"):
            stack = self.before if kind == "undo" else self.after
            if not stack:
                raise ValueError("Nothing to " + kind)
            return stack[-1]
        if kind not in ("text", "style", "move", "duplicate", "delete"):
            raise ValueError("Unsupported edit")
        for field in (("id", "target") if kind == "move" else ("id",)):
            if type(action.get(field)) is not int or action[field] not in self.allowed:
                raise ValueError("Select a visible source element")
        if kind == "style":
            values = action.get("values")
            if not isinstance(values, dict) or not values or len(values) > 64:
                raise ValueError("Choose a style property")
            for key, value in values.items():
                if not isinstance(value, str) or len(value) > 2048:
                    raise ValueError("Invalid CSS value")
                if value.strip() and not self.view.page.evaluate(
                        "([k,v]) => CSS.supports(k,v)", [key, value.strip().removesuffix("!important").strip()]):
                    raise ValueError("Invalid CSS value for " + key)
        text, selection = self.document.edit(action)
        return text.encode("utf-8"), selection

    def handle(self, action):
        kind = action["kind"]
        try:
            data, css, revision = self.snapshot()
            write = kind not in ("reload", "watch")
            if kind == "watch":
                if revision == self.revision:
                    return {"ok": True, "unchanged": True}
                if action.get("dirty"):
                    raise Conflict("Source changed while you were editing. Copy your draft, then reload.")
            if write:
                if self.document is None or revision != self.revision or action.get("revision") != revision:
                    raise Conflict("Source changed. Your edit was not written. Reload before editing.")
                new, selected = self.change(action, data)
            else:
                new, selected = data, None
            doc, result = self.render(new, css)
            if write and new != data:
                self.commit(new)
                target = self.after if kind == "undo" else self.before
                if kind == "undo":
                    self.before.pop()
                elif kind == "redo":
                    self.after.pop()
                else:
                    self.after.clear()
                target.append((data, action.get("id", self.current)))
                trim(target)
            elif not write:
                if self.snapshot()[2] != revision:
                    raise Conflict("Source changed during refresh. Reload the latest version.")
                if revision != self.revision:
                    self.before.clear()
                    self.after.clear()
            self.revision = digest(new, css)
            self.current = selected
            self.document = doc
            self.allowed = {row["id"] for row in result["nodes"]}
            result.update(revision=self.revision, selected=selected, undo=bool(self.before),
                          redo=bool(self.after), conflict=False, external=kind == "watch",
                          written=write and new != data)
            return result
        except Conflict as error:
            return {"ok":False, "conflict":True, "error":str(error)}

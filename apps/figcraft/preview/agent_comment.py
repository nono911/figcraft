"""One-shot JSON worker for comments on managed React design drafts."""
import base64
from collections import Counter
from contextlib import closing
import json
from pathlib import Path
import re
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from preview import BOARD_MANIFEST, DESIGN_BOARDS, FILE_MANIFEST, Preview, sync_playwright
from react_source import MANIFEST, START, END, JsxDocument, assemble, component_defaults, parse_page
from unified_board import UnifiedEditor, packed
from unified_components import write_page_import
from visual_edit import MARKER, MAX_FILE, MAX_NODES, MEASURE, Conflict, digest
from visual_source import bound, splice

CSS = dict(color="color", backgroundColor="background-color", fontSize="font-size",
           fontWeight="font-weight", width="width", height="height",
           borderRadius="border-radius", opacity="opacity")


# Only adjust the editor's picking order. Never dismiss a dialog or alter its
# live hit testing. Dialog content keeps its normal precedence over the page.
BACKDROPS = """() => {
 const ids = new Set();
 for (const modal of document.querySelectorAll('[role="dialog"][aria-modal="true"]')) {
   const host = modal.parentElement;
   if (!host || !host.hasAttribute("data-fc-edit")) continue;
   const box = host.getBoundingClientRect();
   if (!box.width || !box.height) continue;
   for (const layer of host.children) {
     if (layer === modal || !layer.matches('div[data-fc-edit]:empty') ||
         layer.hasAttribute('role') || layer.hasAttribute('aria-label')) continue;
     const r = layer.getBoundingClientRect();
     if (["left", "top", "width", "height"].some(k => Math.abs(r[k]-box[k])>1)) continue;
     const translucent = element => {
       const style = getComputedStyle(element);
       return style.backgroundImage === "none" &&
         style.backgroundColor.startsWith("rgba(") &&
         Number.parseFloat(style.backgroundColor.split(",").pop()) < 1;
     };
     if (!translucent(layer) || !translucent(host)) continue;
     ids.add(Number(host.getAttribute('data-fc-edit')));
     ids.add(Number(layer.getAttribute('data-fc-edit')));
   }
 }
 return [...ids];
}"""


def validate(edits, allowed):
    if not isinstance(edits, dict) or not edits or not edits.keys() <= set(allowed):
        raise ValueError("Choose editable properties on this layer")
    for key, value in edits.items():
        if not isinstance(value, str) or not value or len(value) > 4096:
            raise ValueError("Enter a literal property value")
        if key == "text":
            continue
        pattern = {
            "color": "#[0-9a-fA-F]{6}", "backgroundColor": "#[0-9a-fA-F]{6}",
            "fontWeight": "[1-9]00", "opacity": r"(?:0(?:\.\d+)?|1(?:\.0+)?)",
        }.get(key, r"[0-9]{1,4}(?:\.\d+)?px")
        if not re.fullmatch(pattern, value):
            raise ValueError("Invalid value for " + key)


def revise(doc, node, edits):
    """Apply all requested literals to the same source node before rendering."""
    if "text" in edits:
        text, _ = doc.edit(dict(kind="text", id=node.identifier, value=edits["text"]))
        doc = doc.with_text(text)
        node = doc.node(doc.starts[node.start])
    styles = {CSS[k]: v for k, v in edits.items() if k in CSS}
    return doc.edit_style(node, styles) if styles else doc.text


def reach(pages, registry):
    # Only count opening tags inside marked JSX. Literal '<' is entity-encoded.
    calls = Counter()
    pattern = re.compile(r"<([A-Z][A-Za-z0-9]*)(?=[\s/>])")
    for page in pages:
        body = page.partition(START)[2].partition(END)[0]
        calls.update(pattern.findall(body))
    totals = Counter()

    def visit(name, n):
        if name in registry.definitions:
            totals[name] += n
            for node in registry.definitions[name].parser.nodes:
                visit(node.component, n)

    for name, count in calls.items():
        visit(name, count)
    return totals


class Draft(UnifiedEditor):
    def snapshot(self):
        check_root(self.files.root)
        data, css, _ = super().snapshot()
        self.pages = [json.loads(data)[0]]
        dependencies = {**css, MARKER: self.marker, MANIFEST: self.project.marker,
                        "draft": str(self.files.root).encode()}
        for manifest in (FILE_MANIFEST, BOARD_MANIFEST, DESIGN_BOARDS):
            if self.files.marker_exists(manifest):
                dependencies[manifest] = self.files.read_regular(manifest)
        size = 0
        for board in sorted(self.files.boards):
            if board != self.file:
                path = self.project.path(board)
                content = self.files.read_regular(path)
                size += len(content)
                if size > 8 * MAX_FILE:
                    raise ValueError("Draft exceeds the project size limit")
                dependencies[path] = content
                self.pages.append(content.decode())
        self.dependencies = dependencies
        return data, css, digest(data, dependencies)

    def render_expanded(self, data, css):
        page, sheet, module, shared = json.loads(data)
        registry = self.registry(shared)
        self.offset, self.raw = parse_page(page, registry)
        self.expansion = registry.expand(self.raw.text, parser=self.raw.parser)
        self.doc = JsxDocument(self.expansion.text)
        self.doc.defaults = component_defaults(module)[2]
        markup = assemble(css[self.file].decode(), self.doc, sheet, True)
        view = self.view
        view.overrides = {**css, self.file: markup}
        view.new_context()
        view.load()
        if view.errors or view.destination or not view.valid_page():
            raise ValueError("Cannot render this design draft")
        rows = view.page.evaluate(MEASURE, list(CSS.values()))
        if len(rows) > MAX_NODES:
            raise ValueError("Too many visible draft elements")
        counts = reach(self.pages, registry)
        repeats = Counter(row["id"] for row in rows)
        w, h = view.size["width"], view.size["height"]
        nodes = []
        for row in rows:
            key = row["id"]
            node = self.doc.node(key)
            if row["tag"].lower() != node.tag.lower():
                raise ValueError("Rendered target differs from its source")
            owner, _ = self.expansion.origin(node.start)
            meta = self.doc.describe(key)
            parent = meta["parent"]
            while parent is not None and parent not in repeats:
                parent = self.doc.parent_id(self.doc.node(parent))
            allowed = [k for k, prop in CSS.items()
                       if meta["canStyle"] and not bound(meta["style"].get(prop, ""))]
            if meta["canText"]:
                allowed.append("text")
            x, y, width, height = row["rect"]
            if x >= w or y >= h or x + width <= 0 or y + height <= 0:
                continue
            rect = [max(0, x)/w, max(0, y)/h,
                    (min(w, x+width)-max(0, x))/w, (min(h, y+height)-max(0, y))/h]
            nodes.append(dict(id=key, parent=parent, rect=rect, label=row["label"] or node.component,
                              text=meta["text"], style={k: row["computed"][v] for k, v in CSS.items()},
                              allowed=allowed if repeats[key] == 1 else [],
                              detaches=bool(owner and (not self.expansion.instance(node.start)
                                                        or meta["canText"])),
                              component=owner or node.component, count=counts[owner] if owner else 1))
        # The canvas picks in reverse order. Keep translucent scrims available
        # as a fallback without hiding the visible layers underneath them.
        backdrops = set(view.page.evaluate(BACKDROPS))
        if backdrops:
            nodes.sort(key=lambda item: item["id"] not in backdrops)
        return nodes

    def candidate(self, data, key, all_instances, edits):
        sources = json.loads(data)
        node = self.doc.node(key)
        owner, offset = self.expansion.origin(node.start)
        if not owner:
            target = self.raw.node(self.raw.starts[offset])
            updated = revise(self.raw, target, edits)
            sources[0] = splice(sources[0], [(self.offset, self.offset + len(self.raw.text), updated)])
        elif all_instances:
            definition = self.raw.components.definitions[owner]
            if offset == definition.start and edits.keys() & CSS.keys():
                # cloneElement replaces (never merges) the root style. Refuse
                # an "all" edit masked by an existing per-call style override.
                registry = self.raw.components
                for page in (sources[0], *self.pages[1:]):
                    if "<" + owner not in page:
                        continue
                    _, raw = parse_page(page, registry)
                    if any(n.component == owner and n.attr("style") for n in raw.parser.nodes):
                        raise ValueError("A page overrides this shared style. Edit one instance instead.")
                if any(n.component == owner and n.attr("style") for d in registry.definitions.values()
                       for n in d.parser.nodes):
                    raise ValueError("A component overrides this shared style. Edit one instance instead.")
            doc = JsxDocument("<Page>" + definition.body + "</Page>", self.raw.components)
            target = doc.node(doc.starts[offset - definition.start + len("<Page>")])
            body = revise(doc, target, edits)[len("<Page>"):-len("</Page>")]
            sources[3] = splice(sources[3], [(definition.start, definition.end, body)])
        else:
            root = node
            while root and not self.expansion.instance(root.start):
                root = root.parent
            if not root:
                raise ValueError("No page instance for this component")
            _, call = self.expansion.instance(root.start)
            target = self.raw.node(self.raw.starts[call])
            updated = revise(self.doc, node, edits)
            if updated == self.doc.text:
                raise ValueError("No change to preview")
            replacement = updated[root.start:root.end + len(updated) - len(self.doc.text)]
            localize = root is not node or "text" in edits
            if not localize:
                # A root style prop replaces the entire inherited style.
                parsed = JsxDocument("<Page>" + replacement + "</Page>")
                attr = parsed.parser.nodes[1].attr("style")[0]
                style = parsed.text[attr.start:attr.end]
                old = target.attr("style")
                at = self.raw.tag_insert(target)
                change = (old[0].start, old[0].end, style) if old else (at, at, " " + style)
                replacement = splice(self.raw.text, [change])
                start, end = 0, len(self.raw.text)
            else:
                # Descendants have no override prop. Localize this call only.
                start, end = target.start, target.end
            page = splice(sources[0], [(self.offset + start, self.offset + end, replacement)])
            if localize:
                for name in sorted({n.component for n in self.doc.parser.nodes
                                    if root.start <= n.start < root.end}):
                    page = write_page_import(page, name)
            sources[0] = page
        result = packed(sources)
        if result == data or len(result) > MAX_FILE:
            raise ValueError("No change or draft exceeds the size limit")
        return result

    def picture(self):
        image = self.view.page.screenshot(type="png", animations="disabled")
        return base64.b64encode(image).decode()

    def run_request(self, req):
        data, css, self.revision = self.snapshot()
        op = req["op"]
        if op == "undo":
            receipt = req["undo"]
            if self.revision != receipt["revision"]:
                raise Conflict("Draft changed since apply. Undo cancelled.")
            sources = json.loads(data)
            index = 3 if receipt["shared"] else 0
            sources[index] = receipt["original"]
            original = packed(sources)
            if digest(original, self.dependencies) != receipt["before"]:
                raise Conflict("Invalid undo receipt")
            rows = self.render_expanded(original, css)
            row = next((r for r in rows if r["id"] == receipt["id"]), None)
            if not row or type(receipt["all"]) is not bool:
                raise Conflict("Invalid undo target")
            validate(receipt["edits"], row["allowed"])
            if self.candidate(original, receipt["id"], receipt["all"], receipt["edits"]) != data:
                raise Conflict("Undo does not match this edit")
            self.commit(original)
            return {"ok": True}
        if op != "inspect" and req.get("revision") != self.revision:
            raise Conflict("Draft changed. Select the element again.")
        nodes = self.render_expanded(data, css)
        if op == "inspect":
            return dict(revision=self.revision, nodes=nodes)
        if op not in ("preview", "apply") or type(req.get("all")) is not bool:
            raise ValueError("Choose an edit scope")
        key, edits = req["id"], req["edits"]
        target = next((row for row in nodes if row["id"] == key), None)
        if not target:
            raise ValueError("Select a visible element")
        validate(edits, target["allowed"])
        candidate = self.candidate(data, key, req["all"], edits)
        before = self.picture() if op == "preview" else None
        self.render_expanded(candidate, css)
        if op == "preview":
            return dict(before=before, after=self.picture())
        path, original, _ = self.differences(data, candidate)[0]
        receipt = dict(revision=digest(candidate, self.dependencies), before=self.revision,
                       shared=path != self.path, original=original, id=key, all=req["all"], edits=edits)
        self.commit(candidate)
        return dict(undo=receipt, count=target["count"] if req["all"] else 1)


def check_root(root):
    if root.parent.name != "Designs" or root.resolve(strict=True) != root:
        raise ValueError("Select a managed draft directly under Designs")
    for folder in (root, *root.parents):
        try:
            (folder / ".git").lstat()
        except FileNotFoundError:
            continue
        raise ValueError("Design draft must be outside a Git repository")


def run(req):
    root = Path(req["root"])
    check_root(root)
    with sync_playwright() as playwright, closing(Preview(playwright)) as view:
        view.open(dict(root=str(root), file=req["file"], full=True), defer=True)
        if not view.sources.react or not view.sources.react.unified:
            raise ValueError("Only managed React design drafts are supported")
        return Draft(view, view.sources.read_regular(MARKER).decode()).run_request(req)


if __name__ == "__main__":
    try:
        response = run(json.load(sys.stdin))
    except Exception as error:
        response = {"error": str(error)[:512] or "Draft operation failed"}
    print(json.dumps(response, ensure_ascii=False, allow_nan=False))

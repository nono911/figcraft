"""Read-only draft captures and projected field geometry for a production notice."""
import base64
import json
import secrets
from difflib import SequenceMatcher
from html import unescape

from playwright.sync_api import Error as BrowserError

from integration_draft import entry
from integration_preview import COMPONENT_FILE, COMPONENTS, SHEET, digest, png
from integration_review import _snapshot, update_draft
from preview import Preview, Sources, sync_playwright
from react_source import JsxDocument, assemble, component_defaults, parse_page
from unified_components import SharedComponents


def marked(files, name, registry, row, marker):
    """Mark only instances whose literal comes from the offered definition."""
    page = files.read_regular(files.react.path(name)).decode()
    _, raw = parse_page(page, registry)
    expansion = registry.expand(raw.text, parser=raw.parser)
    doc = JsxDocument(expansion.text)
    doc.defaults = component_defaults(files.read_regular(COMPONENTS).decode())[2]
    index, kind, _ = row["field"]
    definition = registry.definitions[row["component"]]
    node = definition.parser.nodes[index]
    target = (definition.name, definition.start + node.start)
    for element in doc.parser.nodes:
        element.identifier = None
        if expansion.origin(element.start) != target:
            continue
        if kind == "style":
            # cloneElement can replace the whole root style at a call site.
            attrs = element.attr("style")
            if not attrs or expansion.origin(attrs[0].start) != (
                    definition.name, definition.start + node.attr("style")[0].start):
                continue
        element.identifier = marker
    return assemble(files.read(name).decode(), doc, files.read_regular(SHEET).decode(), True)


def text_changes(page, before, after):
    """Compare graphemes, keeping UTF-16 offsets for DOM Range boundaries."""
    old, new = page.evaluate("""values => {
        const segmenter = new Intl.Segmenter(undefined, {granularity:"grapheme"});
        return values.map(value => Array.from(segmenter.segment(value), s => s.segment));
    }""", [before, after])

    def offsets(parts):
        result = [0]
        for part in parts:
            result.append(result[-1] + len(part.encode("utf-16-le")) // 2)
        return result

    a, b = offsets(old), offsets(new)
    edits = []
    for op, i, j, k, l in SequenceMatcher(None, old, new, autojunk=False).get_opcodes():
        if op != "equal":
            kind = {"insert": "add", "delete": "remove", "replace": "text"}[op]
            edits.append((kind, "".join(old[i:j]), "".join(new[k:l]), [a[i], a[j]], [b[k], b[l]]))
    return edits


# Both snapshots use the same DOM objects. Project only the verified literal,
# never a selector or script from the notice. Keep layout reads separate from
# writes so a repeated component does not trigger a reflow for each instance.
PROJECT = """
(nodes, {text, prop, before, after, spans}) => {
    const targets = new Set(nodes);
    const others = Array.from(document.querySelectorAll("[data-fc-component]"))
        .filter(el => !targets.has(el));
    if (nodes.length + others.length > 4096 || nodes.length * spans.length > 4096)
        throw Error("Too many preview elements");
    const visible = el => el.checkVisibility({opacityProperty:true, visibilityProperty:true});
    function box(r) {
        const x = Math.max(0, r.left / innerWidth), y = Math.max(0, r.top / innerHeight);
        const w = Math.min(1, r.right / innerWidth) - x;
        const h = Math.min(1, r.bottom / innerHeight) - y;
        return w > 0 && h > 0 ? [x,y,w,h] : null;
    }
    function measure(side) {
        const rects = [], pieces = spans.map(() => []);
        let fragments = 0;
        for (const el of nodes) {
            if (!visible(el)) continue;
            const range = document.createRange();
            range.selectNodeContents(el);
            const rect = box((text ? range : el).getBoundingClientRect());
            if (!rect) continue;
            rects.push(rect);
            spans.forEach((pair, i) => {
                const [start,end] = pair[side];
                if (start === end) return;
                range.setStart(el.firstChild, start);
                range.setEnd(el.firstChild, end);
                for (const r of range.getClientRects()) {
                    const part = box(r);
                    if (!part) continue;
                    if (++fragments > 4096) throw Error("Too many preview fragments");
                    pieces[i].push(part);
                }
            });
        }
        const boxes = others.map(el => visible(el) ? box(el.getBoundingClientRect()) : null);
        return {rects, pieces, boxes};
    }
    const design = measure(0);
    if (before === after) return [design, design];
    for (const el of nodes) {
        if (text) {
            if (el.childNodes.length !== 1 || el.firstChild.data !== before)
                throw Error("Draft text changed");
            el.firstChild.data = after;
        } else el.style.setProperty(prop, after);
    }
    const production = measure(1);
    // A badge or card with nested content moves as one unit. Keep its outer
    // bounds unless an immediate child shifts independently inside it.
    const indices = new Map(others.map((el,i) => [el,i]));
    const shifts = others.map((el,i) => {
        const a = design.boxes[i], b = production.boxes[i];
        if (!a || !b) return a ? "out" : b ? "in" : "";
        return [Math.round((b[0]-a[0])*innerWidth), Math.round((b[1]-a[1])*innerHeight)].join();
    });
    others.forEach((el,i) => {
        if (shifts[i] === shifts[indices.get(el.parentElement)]) {
            design.boxes[i] = production.boxes[i] = null;
        }
    });
    return [design, production];
}
"""


def project(page, elements, row):
    _, kind, prop = row["field"]
    text = kind == "text"
    after = unescape(row["code"])
    before = unescape(row["design"])
    edits = text_changes(page, before, after) if text and before != after else []
    design, production = elements.evaluate_all(PROJECT, dict(
        text=text, prop=prop, before=before, after=after, spans=[e[3:] for e in edits]))
    changes = []

    def add(kind, key, old, new, left, right):
        if left or right:
            changes.append(dict(kind=kind, property=key, before=old, after=new,
                                design=left, production=right))

    if before != after and not text:
        add("style", prop, before, after, design["rects"], production["rects"])
    for i, (operation, old, new, _, _) in enumerate(edits):
        add(operation, "text", old, new, design["pieces"][i], production["pieces"][i])

    width, height = page.viewport_size["width"], page.viewport_size["height"]

    def position(rect):
        return f"{rect[0] * width:.1f}px, {rect[1] * height:.1f}px"

    for left, right in zip(design["boxes"], production["boxes"]):
        if left == right:
            continue
        if not left:
            add("add", "visibility", "", "Visible", [], [right])
        elif not right:
            add("remove", "visibility", "Visible", "", [left], [])
        elif abs(left[0] - right[0]) * width >= 0.5 or abs(left[1] - right[1]) * height >= 0.5:
            add("move", "position", position(left), position(right), [left], [right])
    return design["rects"], production["rects"], changes


def capture(renderer, root, name, registry, row):
    renderer.operation = "open"
    renderer.open(dict(root=str(root), file=name, full=True), defer=True)
    marker = secrets.token_hex(16)
    renderer.overrides = {name: marked(renderer.sources, name, registry, row, marker)}
    renderer.new_context()
    renderer.load()
    if renderer.errors or renderer.destination or not renderer.valid_page():
        raise ValueError("Cannot preview this board")
    frame = renderer.frame(settled=True)
    # Text uses its content range, which can be much narrower than a block.
    elements = renderer.page.locator('[data-fc-edit="' + marker + '"]')
    return frame["png"], *project(renderer.page, elements, row)


def render(root, boards, current, row):
    live = SharedComponents(current)
    field = _snapshot(current, row["component"]).fields[tuple(row["field"])]
    row = dict(row, design=field.value)
    result = dict(boards={}, draftHash=digest(current.encode()))
    remaining = (24 << 20) - 1024
    with sync_playwright() as pw:
        renderer = Preview(pw)
        try:
            for name in boards:
                image, rects, bounds, changes = capture(renderer, root, name, live, row)
                data = png(base64.b64decode(image, validate=True))
                item = dict(png=base64.b64encode(data).decode(), rects=rects,
                            productionRects=bounds, changes=changes)
                remaining -= len(json.dumps({name: item}))
                if remaining < 0:
                    raise ValueError("Preview too large. Request fewer boards.")
                result["boards"][name] = item
        finally:
            renderer.close()
    return result


def preview(root, req, approved):
    files = Sources(str(root))
    try:
        if not files.react or not files.react.unified or not isinstance(req.get("expected"), dict):
            raise ValueError("Review the latest shared component update")
        row = entry(files, req)
        boards = req.get("boards")
        if (not isinstance(boards, list) or not 1 <= len(boards) <= 6
                or any(not isinstance(n, str) or n not in row["reach"] for n in boards)
                or len(set(boards)) != len(boards)):
            raise ValueError("Choose up to six affected boards")
        original = approved(files, row["board"], row["ready"])[COMPONENT_FILE].decode()
        current = files.read_regular(COMPONENT_FILE).decode()
        args = original, current, row["component"], row["field"], row["design"], row["code"]
        try:
            update_draft(*args)
            value = row["design"]
        except ValueError:
            # Already updated. Verify the reverse edit without applying it.
            update_draft(*args, undo=True)
            value = row["code"]
        try:
            result = render(root, boards, current, row)
        except BrowserError as exc:
            raise ValueError("Unable to render the affected boards") from exc
        entry(files, req)
        approved(files, row["board"], row["ready"])
        if files.read_regular(COMPONENT_FILE) != current.encode():
            raise ValueError("Draft changed. Refresh the preview.")
        result["draftValue"] = value
        return result
    finally:
        files.close()

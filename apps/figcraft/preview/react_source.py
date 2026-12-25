"""React export bridge.

Compile the literal JSX island only. No imports, package managers, transpiler
plugins or JavaScript from a workspace run on the host. Ranges always refer to
the original UTF-8 source, never to a formatted or DOM-serialized substitute.
"""

import difflib
import hashlib
import json
import os
import re
from html import escape, unescape

from visual_edit import MAX_FILE, Conflict, Editor, digest
from visual_source import (
    VOID,
    Document,
    SourceParser,
    bound,
    check_value,
    declarations,
    splice,
)

MANIFEST = ".figcraft-react.json"
SHEET = "src/styles/tokens.css"
COMPONENTS = "src/components/index.tsx"
DEFAULTS = "/* @defaults */"
END_DEFAULTS = "/* @enddefaults */"
START, END = "/* @canvas */", "/* @endcanvas */"
SHARED = "/* @shared */"
TAG = {"Page": "x-dc", "ScIf": "sc-if", "ScFor": "sc-for", "TextInput": "input"}
TAGS = {
    "span",
    "div",
    "path",
    "svg",
    "p",
    "button",
    "strong",
    "a",
    "section",
    "rect",
    "h1",
    "h2",
    "h3",
    "h4",
    "li",
    "circle",
    "td",
    "img",
    "b",
    "small",
    "ul",
    "i",
    "label",
    "tr",
    "main",
    "header",
    "stop",
    "dt",
    "dd",
    "nav",
    "ol",
    "br",
    "th",
    "g",
    "text",
    "defs",
    "pattern",
    "linearGradient",
    "mask",
    "code",
    "option",
    "aside",
    "textarea",
    "dl",
    "select",
    "table",
    "thead",
    "tbody",
    "article",
    "ellipse",
    "fieldset",
    "legend",
    "footer",
    "em",
    "line",
    "details",
    "summary",
    "form",
    "style",
    "polygon",
    "polyline",
    "col",
    "caption",
    "tfoot",
    "colgroup",
    "hr",
    "mark",
    "output",
    "time",
    "u",
}
TAG.update({t[0].upper() + t[1:]: t for t in TAGS})
VARIANTS = {
    "variant": ("original", "primary", "secondary", "danger"),
    "size": ("original", "small", "medium", "large"),
}

TOKEN = re.compile(r"(?m)^[ \t]*(--[\w-]+)\s*:\s*([^;{}\n]+);")
RULE = re.compile(r'(?m)^\[data-fc-component="([A-Za-z0-9]+)"\] *\{([^{}]*)\} *$')


def component_defaults(source):
    if source.count(DEFAULTS) != 1 or source.count(END_DEFAULTS) != 1:
        raise ValueError("Restore the shared Button defaults before continuing")
    lo = source.index(DEFAULTS) + len(DEFAULTS)
    hi = source.index(END_DEFAULTS)
    values = json.loads(source[lo:hi])
    if not isinstance(values, dict) or any(
        k not in VARIANTS or v not in VARIANTS[k] for k, v in values.items()
    ):
        raise ValueError("Expected literal Button variant and size defaults")
    return lo, hi, values


def change_default(source, name, value):
    if name not in VARIANTS or value not in VARIANTS[name]:
        raise ValueError("Unsupported shared Button prop")
    lo, hi, values = component_defaults(source)
    if value == "original":
        values.pop(name, None)
    else:
        values[name] = value
    return splice(source, [(lo, hi, " " + json.dumps(values, sort_keys=True) + " ")])


def element(source, offset, tags=TAG):
    match = re.match(r"[A-Za-z][A-Za-z0-9]*", source[offset : offset + 80])
    if not match or match[0] not in tags:
        raise ValueError("Unsupported React component in canvas. Restore a supported element.")
    return match[0]


class JsxParser(SourceParser):
    """Interpret only imported component tags and literal JSX attributes."""

    def __init__(self, source, tags=TAG):
        self.tags = tags
        super().__init__(source)

    def start(self, tag, self_closing):
        component = element(self.source, self.source_offset() + 1, self.tags)
        if tag != component.lower():
            raise ValueError("Invalid JSX element name")
        mapped = self.tags[component].lower()
        super().start(mapped, self_closing)
        node = self.nodes[-1]
        node.component = component
        if node.attributes is None or any(not a.quote for a in node.attributes):
            raise ValueError("Dynamic JSX props are protected. Use quoted static values here.")
        if len({a.name for a in node.attributes}) != len(node.attributes):
            raise ValueError("Duplicate component prop")
        if mapped in VOID and not self_closing:
            raise ValueError("A void component must be self closing")
        for attr in node.attributes:
            if attr.name in ("data-fc-component", "data-fc-edit", "dangerouslysetinnerhtml", "ref", "key"):
                raise ValueError("Reserved React property")
            if component == "Button" and attr.name in VARIANTS and attr.value not in VARIANTS[attr.name]:
                raise ValueError("Unsupported button option")

    def handle_endtag(self, tag):
        name = element(self.source, self.source_offset() + 2, self.tags)
        if not self.stack or self.stack[-1].component != name or tag != name.lower():
            raise ValueError("Unbalanced JSX. Finish editing the file and reload.")
        super().handle_endtag(self.tags[name].lower())

    def handle_data(self, data):
        if any(ch in data for ch in "{}<"):
            raise ValueError("Dynamic JSX children cannot be safely mapped. Use literal text.")
        super().handle_data(data)


def literal(value):
    return (
        escape(value, quote=True)
        .replace("{", "&#123;")
        .replace("}", "&#125;")
        .replace("\n", "&#10;")
        .replace("\r", "&#13;")
    )


def jsx_text(raw):
    # TypeScript trims indentation on continuation lines, joins nonempty
    # source lines with one space, and only then decodes character references.
    lines = raw.split("\n")
    if len(lines) == 1:
        return raw
    lines[0] = lines[0].rstrip()
    lines[-1] = lines[-1].lstrip()
    lines[1:-1] = [line.strip() for line in lines[1:-1]]
    return " ".join(line for line in lines if line)


class JsxDocument(Document):
    parser_type = JsxParser

    def __init__(self, text, components=None):
        self.components = components
        if components is not None:
            tags = {**TAG, "Slot": "fc-slot"}
            for name, definition in components.definitions.items():
                if name in tags or definition.tag not in TAG:
                    raise ValueError("Shared component must use a supported root")
                tags[name] = TAG[definition.tag]
            self.parser_type = lambda source: JsxParser(source, tags)
        super().__init__(text)
        self.defaults = {}
        if (
            self.parser.stack
            or not self.parser.nodes
            or self.parser.nodes[0].component != "Page"
            or self.parser.nodes[0].end != len(text)
            or self.parser.nodes[0].start != 0
        ):
            raise ValueError("Expected one complete Page subtree")

    def with_text(self, text):
        doc = type(self)(text, self.components)
        doc.defaults = self.defaults
        doc.editing_shared = getattr(self, "editing_shared", None)
        return doc

    def button(self, node):
        if node.component == "Button":
            return True
        shared = self.components and self.components.definitions.get(node.component)
        return shared is not None and shared.tag == "Button"

    def props(self, node):
        names = ["title", "aria-label"]
        if node.tag == "img":
            names.append("alt")
        if node.tag in ("input", "textarea"):
            names.append("placeholder")
        if self.button(node):
            names.extend(VARIANTS)
        result = {}
        for name in names:
            attrs = node.attr(name)
            if not attrs:
                result[name] = "original" if name in VARIANTS else ""
            elif not bound(attrs[0].value):
                result[name] = attrs[0].value
        if self.button(node):
            result.update({"default " + k: self.defaults.get(k, "original") for k in VARIANTS})
            for k in VARIANTS:
                if not node.attr(k):
                    result[k] = "inherit"
        return result

    def describe(self, identifier):
        node = self.node(identifier)
        return dict(
            super().describe(identifier),
            component=node.component,
            line=self.text.count("\n", 0, node.start) + 1,
            props=self.props(node),
        )

    def edit(self, op):
        node = self.node(op.get("id"))
        kind = op["kind"]
        if kind in ("text", "prop"):
            value = op.get("value")
            if not isinstance(value, str) or len(value) > 65536 or "\0" in value or bound(value):
                raise ValueError("Only literal text is editable")
            if kind == "text":
                span = self.text_range(node)
                if span is None:
                    raise ValueError("This label is bound to runtime state")
                return splice(self.text, [(*span, literal(value))]), node.identifier
            name = op.get("name")
            if self.button(node) and name in VARIANTS and value == "inherit":
                attrs = node.attr(name)
                if not attrs:
                    return self.text, node.identifier
                attr = attrs[0]
                a = attr.start - 1 if self.text[attr.start - 1] == " " else attr.start
                return splice(self.text, [(a, attr.end, "")]), node.identifier
            if (
                not isinstance(name, str)
                or name not in self.props(node)
                or name.startswith("default ")
                or (name in VARIANTS and value not in VARIANTS[name])
            ):
                raise ValueError("Choose a supported static prop")
            attrs = node.attr(name)
            if attrs:
                a = attrs[0]
                patch = (a.value_start, a.value_end, literal(value))
            else:
                start = self.tag_insert(node)
                patch = (start, start, " " + name + '="' + literal(value) + '"')
            return splice(self.text, [patch]), node.identifier
        return super().edit(op)

    def markup(self, editing=False):
        edits = []
        for node in self.parser.nodes:
            component = node.component
            mapped = TAG[component]
            if mapped != "style":
                for a, b in node.texts:
                    # A physical source newline after an encoded newline is JSX
                    # formatting. Keep only the original, encoded line break.
                    fragment = jsx_text(self.text[a:b])
                    edits.append((a, b, escape(unescape(fragment), quote=False)))
            if component == "Page":
                edits += [(node.start, node.open_end, ""), (node.end_start, node.end, "")]
                continue
            if mapped == "style":
                body = unescape(self.text[node.open_end : node.end_start])
                if "</style" in body.lower():
                    raise ValueError("Unsafe embedded CSS")
                edits.append((node.open_end, node.end_start, body))
            attrs = []
            for attr in node.attributes:
                name = self.text[attr.start : attr.start + len(attr.name)]
                if component == "Button" and attr.name in VARIANTS:
                    continue
                attrs.append(" " + name + '="' + escape(attr.value, quote=False).replace('"', "&quot;") + '"')
            if component == "Button":
                for name in VARIANTS:
                    prop = node.attr(name)
                    value = prop[0].value if prop else self.defaults.get(name)
                    if value is not None:
                        attrs.append(" data-fc-" + name + '="' + value + '"')
            if not mapped.startswith("sc-") and mapped != "style":
                attrs.append(' data-fc-component="' + component + '"')
            if editing and node.identifier:
                attrs.append(' data-fc-edit="' + str(node.identifier) + '"')
            opening = "<" + mapped + "".join(attrs) + ">"
            if node.end == node.open_end and mapped not in VOID:
                opening += "</" + mapped + ">"
            edits.append((node.start, node.open_end, opening))
            if node.end > node.open_end:
                edits.append((node.end_start, node.end, "</" + mapped + ">"))
        return splice(self.text, edits)


def parse_page(page, components=None, document_type=JsxDocument):
    if page.count(START) != 1 or page.count(END) != 1:
        raise ValueError("Expected a single annotated React canvas")
    start = page.index(START) + len(START)
    end = page.index(END)
    fragment = page[start:end]
    start += len(fragment) - len(fragment.lstrip())
    return start, document_type(fragment.strip(), components)


def assemble(shell, doc, sheet, editing=False):
    if "</style" in sheet.lower() or "\0" in sheet:
        raise ValueError("Invalid project stylesheet")
    a = shell.index("</helmet>") + len("</helmet>")
    b = shell.index("</x-dc>", a)
    head = shell.index("</head>")
    if head >= a:
        raise ValueError("Invalid project shell")
    source = splice(
        shell,
        [(a, b, doc.markup(editing)), (head, head, "<style data-fc-react-styles>\n" + sheet + "</style>\n")],
    )
    result = source.encode()
    if len(result) > MAX_FILE:
        raise ValueError("The React page exceeds the preview size limit")
    return result


class ReactProject:
    def __init__(self, files):
        self.files = files
        self.marker = files.read_regular(MANIFEST)
        if json.loads(self.marker).get("version") != 1:
            raise ValueError("Incompatible React workspace version")
        self.unified = json.loads(self.marker).get("unified") is True
        self.cache = {}

    def path(self, name):
        if name not in self.files.boards or not name.endswith(".dc.html"):
            raise ValueError("No React binding for this board")
        stem = "src/pages/" + name[:-8]
        if self.files.marker_exists(stem + ".jsx"):
            if self.files.marker_exists(stem + ".tsx"):
                raise ValueError("Ambiguous page binding. Keep one JSX or TSX source per page")
            return stem + ".jsx"
        return stem + ".tsx"

    def receipt(self, name):
        return self.cache.get(name, (None, None, {}))[2]

    def compile(self, name):
        path = self.path(name)
        page = self.files.read_regular(path)
        css = self.files.read_regular(SHEET)
        shell = self.files.read(name)
        module = self.files.read_regular(COMPONENTS)
        sources = {SHEET: css, name: shell, COMPONENTS: module}
        if self.unified:
            from unified_components import COMPONENT_FILE, SharedComponents
            sources[COMPONENT_FILE] = self.files.read_regular(COMPONENT_FILE)
        key = digest(page, sources)
        if name not in self.cache or self.cache[name][0] != key:
            if self.unified:
                registry = SharedComponents(sources[COMPONENT_FILE].decode())
                _, raw = parse_page(page.decode(), registry)
                doc = JsxDocument(registry.expand(raw.text).text)
            else:
                _, doc = parse_page(page.decode())
            doc.defaults = component_defaults(module.decode())[2]
            data = assemble(shell.decode(), doc, css.decode())
            if len(self.cache) >= 12:
                del self.cache[next(iter(self.cache))]
            self.cache[name] = (
                key,
                data,
                {"reactSource": path, "reactSha256": hashlib.sha256(page).hexdigest()},
            )
        return self.cache[name][1]


def shared_rules(sheet):
    if sheet.count(SHARED) != 1:
        raise ValueError("Missing or duplicate shared CSS marker")
    out = {}
    tail = sheet.partition(SHARED)[2]
    for match in RULE.finditer(tail):
        key = match[1]
        if key in out:
            raise ValueError("Duplicate shared CSS rule for " + key)
        out[key] = {d.name: d.value.removesuffix("!important").strip() for d in declarations(match[2])}
    return out


def update_css(action, node, sheet, page):
    key = node.component
    if action["kind"] == "token":
        name, value = action.get("name"), action.get("value")
        matches = [m for m in TOKEN.finditer(sheet) if m[1] == name]
        if len(matches) != 1:
            raise ValueError("Select an existing unambiguous token")
        if not isinstance(value, str) or not value.strip() or len(value) > 2048:
            raise ValueError("Provide a CSS token value")
        check_value("color", value)
        if any(c in value for c in "{};<>!\n\r") or "url(" in value.lower():
            raise ValueError("Unsafe token value")
        match = matches[0]
        # Constrain existing colors and common physical dimensions to their type.
        old = match[2].strip()
        for prop in ["color", "width", "box-shadow"]:
            if page.evaluate("([p,v])=>CSS.supports(p,v)", [prop, old]) and "var(" not in old:
                if not page.evaluate("([p,v])=>CSS.supports(p,v)", [prop, value]):
                    raise ValueError("Expected a " + prop + " value for this token")
                break
        return splice(sheet, [(*match.span(2), value.strip())])
    values = action.get("values")
    if not isinstance(values, dict) or not values or len(values) > 64:
        raise ValueError("Choose shared CSS properties")
    rules = shared_rules(sheet).get(key, {})
    for prop, value in values.items():
        check_value(prop, value)
        if any(c in value for c in "{};<>!\n\r") or ("url(" in value.lower()):
            raise ValueError("Invalid shared style")
        if value.strip():
            if not page.evaluate("([k,v])=>CSS.supports(k,v)", [prop, value]):
                raise ValueError("Invalid shared style " + prop)
            rules[prop] = value.strip()
        else:
            rules.pop(prop, None)
    css = " ".join(k + ": " + v + " !important;" for k, v in rules.items())
    rule = '[data-fc-component="' + key + '"] { ' + css + " }" if css else ""
    at = sheet.index(SHARED) + len(SHARED)
    for match in RULE.finditer(sheet, at):
        if match[1] == key:
            return splice(sheet, [(*match.span(), rule)])
    return sheet.rstrip() + "\n" + rule + "\n"


def pack(page, sheet, module):
    return json.dumps([page, sheet, module], ensure_ascii=False, separators=(",", ":")).encode()


def source_diff(old, new, path):
    diff = difflib.unified_diff(
        old.splitlines(), new.splitlines(), fromfile="a/" + path, tofile="b/" + path, lineterm="", n=1
    )
    return "\n".join(diff)[:32768]


class ReactEditor(Editor):
    """One transaction edits exactly one source file, even for a global style."""

    def __init__(self, preview, source_id):
        super().__init__(preview, source_id)
        self.project = self.files.react
        self.path = self.project.path(self.file)
        self.last_diff = ""
        self.previous = None

    def snapshot(self):
        shell, css, _ = super().snapshot()
        if (
            self.files.read_regular(MANIFEST) != self.project.marker
            or self.project.path(self.file) != self.path
        ):
            raise Conflict("React project binding changed. Reopen the board.")
        css[self.file] = shell
        page = self.files.read_regular(self.path)
        sheet = self.files.read_regular(SHEET)
        module = self.files.read_regular(COMPONENTS)
        if len(page) + len(sheet) + len(module) > MAX_FILE:
            raise ValueError("React source exceeds the editor limit")
        data = pack(page.decode(), sheet.decode(), module.decode())
        return data, css, digest(data, css)

    def commit(self, data):
        current, _, rev = self.snapshot()
        if rev != self.revision:
            raise Conflict("The source changed during this edit. Reload before continuing.")
        changes = [
            (p, a, b)
            for p, a, b in zip((self.path, SHEET, COMPONENTS), json.loads(current), json.loads(data))
            if a != b
        ]
        if len(changes) != 1:
            raise ValueError("Only one source file can change per transaction")
        path, old, new = changes[0]
        # Only descend through the fixed approved subdirectories. Pin every component.
        first, second, leaf = path.split("/")
        flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
        parent = os.open(first, flags, dir_fd=self.files.fd)
        try:
            fd = os.open(second, flags, dir_fd=parent)
            try:
                self.replace_file(fd, leaf, new.encode())
            finally:
                os.close(fd)
        finally:
            os.close(parent)
        self.last_diff = source_diff(old, new, path)
        self.previous = data

    def change(self, action, data):
        kind = action["kind"]
        if kind in ("undo", "redo"):
            return super().change(action, data)
        page, sheet, module = json.loads(data)
        key = action.get("id")
        if type(key) is not int or key not in self.allowed:
            raise ValueError("Select a visible React element")
        if kind in ("shared", "token"):
            return pack(page, update_css(action, self.document.node(key), sheet, self.view.page), module), key
        if kind == "prop" and action.get("name") in ("default variant", "default size"):
            if self.document.node(key).component != "Button":
                raise ValueError("Choose a Button to change its default props")
            module = change_default(module, action["name"].removeprefix("default "), action.get("value"))
            return pack(page, sheet, module), key
        if kind == "prop":
            result, selected = self.document.edit(action)
        else:
            if (
                kind == "style"
                and isinstance(action.get("values"), dict)
                and any(
                    isinstance(v, str) and any(c in v for c in "<>{}")
                    for v in (action.get("values") or {}).values()
                )
            ):
                raise ValueError("Use static JSX style values")
            raw, selected = super().change(action, data)
            result = raw.decode()
        return pack(
            splice(page, [(self.start, self.start + len(self.document.text), result)]), sheet, module
        ), selected

    def render(self, data, css):
        page, sheet, module = json.loads(data)
        start, doc = parse_page(page)
        doc.defaults = component_defaults(module)[2]
        shared = shared_rules(sheet)
        markup = assemble(css[self.file].decode(), doc, sheet, True)
        _, result = self.render_document(doc, css, markup)
        offset = page.count("\n", 0, start)
        for row in result["nodes"]:
            row["line"] += offset
        result.update(
            react=True,
            source=self.path,
            reactSource=self.path,
            reactSha256=hashlib.sha256(page.encode()).hexdigest(),
            tokens=dict(TOKEN.findall(sheet)),
            shared=shared,
        )
        self.start = start
        self.rendered = data
        return doc, result

    def handle(self, action):
        result = super().handle(action)
        if result.get("ok") and not result.get("unchanged"):
            new = self.rendered
            if (
                self.previous is not None
                and self.previous != new
                and action.get("kind") in ("watch", "reload")
            ):
                self.last_diff = "\n".join(
                    source_diff(a, b, path)
                    for path, a, b in zip(
                        (self.path, SHEET, COMPONENTS), json.loads(self.previous), json.loads(new)
                    )
                    if a != b
                )
            self.previous = new
            result["diff"] = self.last_diff
        return result

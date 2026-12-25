"""Literal shared React components and a source-mapped, non-executing renderer.

The annotated JSX body is the editable definition. A component call is expanded
only from this body. JavaScript elsewhere in the module is never interpreted.
"""
from __future__ import annotations

from bisect import bisect_right
from dataclasses import dataclass
import re

from visual_source import SourceParser, VOID, bound, splice

COMPONENT_FILE = "src/components/shared.tsx"
PRIMITIVES = frozenset("""Page ScIf ScFor TextInput Button A Article Aside B Br Caption
Circle Code Col Colgroup Dd Defs Details Div Dl Dt Ellipse Em Fieldset Footer Form
G H1 H2 H3 H4 Header Hr I Img Label Legend Li Line LinearGradient Link Main Mark Mask Nav
Ol Option Output P Path Pattern Polygon Polyline Rect Section Select Small Span Stop
Strong Summary Svg Table Tbody Td Text Textarea Tfoot Th Thead Time Tr U Ul Style""".split())
TAGS = {name: name.lower() for name in PRIMITIVES}
TAGS.update(Page="x-dc", ScIf="sc-if", ScFor="sc-for", TextInput="input")
# Names already bound by the generated page and component modules.
RESERVED = PRIMITIVES | {"Slot", "Board", "ReactElement", "TemplateProps"}
NAME = re.compile(r"[A-Z][A-Za-z0-9]{0,79}\Z")
MARKER = re.compile(r"/\* @component ([A-Z][A-Za-z0-9]{0,79}) \*/")
END = "/* @endcomponent */"
EMPTY_MODULE = """import { cloneElement, type ReactElement } from "react";
import { type TemplateProps } from "./index";
"""
MAX_EXPANSION = 16 * 1024 * 1024
MAX_DEPTH = 32


def component_name(source, offset):
    match = re.match(r"[A-Za-z][A-Za-z0-9]*", source[offset:offset + 81])
    if not match or not NAME.fullmatch(match[0]):
        raise ValueError("Expected a supported literal React element")
    return match[0]


def literal_tag(component):
    # Custom React names may coincide with lower-case HTML void/protected
    # names (e.g. Input or Script). Use a neutral source-parser tag for calls.
    return TAGS.get(component, "fc-shared-" + component.lower())


class LiteralParser(SourceParser):
    CDATA_CONTENT_ELEMENTS = ()

    def start(self, tag, self_closing):
        component = component_name(self.source, self.source_offset() + 1)
        if tag != component.lower():
            raise ValueError("Invalid literal JSX tag")
        mapped = literal_tag(component)
        super().start(mapped, self_closing)
        node = self.nodes[-1]
        node.component = component
        if node.attributes is None or any(not attr.quote for attr in node.attributes):
            raise ValueError("Shared JSX requires quoted static attributes")
        if len({attr.name for attr in node.attributes}) != len(node.attributes):
            raise ValueError("Duplicate JSX property")
        if mapped in VOID and not self_closing:
            raise ValueError("A void component must be self closing")
        if component not in PRIMITIVES:
            node.unsafe = False
            node.binding = any(bound(attr.value) for attr in node.attributes)
        for attr in node.attributes:
            if attr.name in {"data-fc-component", "dangerouslysetinnerhtml", "ref", "key"}:
                raise ValueError("Reserved JSX property")

    def handle_endtag(self, tag):
        name = component_name(self.source, self.source_offset() + 2)
        if not self.stack or self.stack[-1].component != name or tag != name.lower():
            raise ValueError("Unbalanced literal JSX")
        super().handle_endtag(literal_tag(name))

    def handle_data(self, data):
        if any(ch in data for ch in "{}<"):
            raise ValueError("Shared JSX children must be literal text")
        super().handle_data(data)

    def handle_comment(self, data):
        raise ValueError("Comments are unavailable in literal JSX")


def parse_fragment(fragment):
    """Parse an exact source-range JSX island with one root (including custom tags)."""
    parser = LiteralParser(fragment)
    if (parser.stack or not parser.nodes or parser.nodes[0].start != 0
            or parser.nodes[0].end != len(fragment)):
        raise ValueError("Expected one complete literal JSX subtree")
    return parser


@dataclass
class Definition:
    name: str
    body: str
    start: int
    end: int
    slot: bool
    tag: str
    parser: LiteralParser


@dataclass
class Origin:
    start: int
    end: int
    name: str | None
    offset: int


@dataclass
class Expansion:
    text: str
    origins: list[Origin]
    instances: dict[int, tuple[str, int]]

    def __post_init__(self):
        self.starts = [origin.start for origin in self.origins]

    def origin(self, offset):
        """Map expanded source to (definition name or None, original char offset)."""
        index = bisect_right(self.starts, offset) - 1
        if index < 0 or offset >= self.origins[index].end:
            raise ValueError("Offset outside expanded source")
        span = self.origins[index]
        return span.name, span.offset + offset - span.start

    def instance(self, offset):
        """Return (component name, page JSX call offset) for a page-owned root."""
        return self.instances.get(offset)


def instance_props(tag):
    props = {"style", "title", "aria-label"}
    if tag == "Img":
        props.add("alt")
    if tag in {"TextInput", "Textarea"}:
        props.add("placeholder")
    if tag == "Button":
        props.update({"variant", "size"})
    return props


class SharedComponents:
    def __init__(self, module):
        self.module = module
        self.definitions = {}
        if len(module) > MAX_EXPANSION:
            raise ValueError("Shared component module exceeds the source limit")
        markers = list(MARKER.finditer(module))
        if len(markers) != module.count(END):
            raise ValueError("Incomplete shared component declaration")
        previous_end = 0
        for marker in markers:
            name = marker[1]
            if name in RESERVED or name in self.definitions or marker.start() < previous_end:
                raise ValueError("Duplicate or reserved shared component name")
            begin = marker.end()
            end = module.index(END, begin)
            previous_end = end + len(END)
            fragment = module[begin:end]
            start = begin + len(fragment) - len(fragment.lstrip())
            body = fragment.strip()
            parser = parse_fragment(body)
            root = parser.nodes[0]
            if root.component not in PRIMITIVES - {"Page", "ScIf", "ScFor", "Style"}:
                raise ValueError("A shared component requires an ordinary primitive root")
            slots = [node for node in parser.nodes if node.component == "Slot"]
            if len(slots) > 1 or any(node.end != node.open_end or node.attributes for node in slots):
                raise ValueError("A shared component may declare one empty Slot")
            self.definitions[name] = Definition(name, body, start, start + len(body), bool(slots), root.component, parser)
        for definition in self.definitions.values():
            self._validate(definition.parser, definition.slot)
        # Validate the graph independently of what a currently visible page uses.
        checked = set()
        def visit(name, ancestors):
            if name in ancestors or len(ancestors) >= MAX_DEPTH:
                raise ValueError("Shared component dependencies must be acyclic and bounded")
            if name in checked:
                return
            for node in self.definitions[name].parser.nodes:
                if node.component in self.definitions:
                    visit(node.component, ancestors + (name,))
            checked.add(name)
        for name in self.definitions:
            visit(name, ())

    def _validate(self, parser, allow_slot=False):
        for node in parser.nodes:
            name = node.component
            if name in PRIMITIVES or name == "Slot" and allow_slot:
                continue
            definition = self.definitions.get(name)
            if definition is None:
                raise ValueError(f"Unknown shared component {name}")
            allowed = instance_props(definition.tag) | {"data-fc-edit"}
            if any(attr.name not in allowed or bound(attr.value)
                   or parser.source[attr.start:attr.start + len(attr.name)] != attr.name
                   for attr in node.attributes):
                raise ValueError(f"Unsupported literal instance override on {name}")
            if not definition.slot and node.end != node.open_end:
                if node.children or any(parser.source[a:b].strip() for a, b in node.texts):
                    raise ValueError(f"{name} does not have a content slot")

    def expand(self, fragment, *, allow_slot=False, parser=None):
        if parser is None:
            parser = parse_fragment(fragment)
        elif parser.source != fragment:
            raise ValueError("Component parser does not match its source")
        self._validate(parser, allow_slot)
        parts, origins, instances = [], [], {}
        cursor = 0

        def append(value, origin_name, offset):
            nonlocal cursor
            if value:
                end = cursor + len(value)
                if end > MAX_EXPANSION:
                    raise ValueError("Expanded shared component tree exceeds the preview limit")
                parts.append(value)
                origins.append(Origin(cursor, end, origin_name, offset))
                cursor = end

        def emit_children(source, node, owner, base, slot, ancestry):
            at = node.open_end
            for child in node.children:
                append(source[at:child.start], owner, base + at)
                emit(source, child, owner, base, slot, ancestry)
                at = child.end
            append(source[at:node.end_start], owner, base + at)

        def emit(source, node, owner, base, slot, ancestry, overrides=(), call_source=None, call_owner=None, call_base=0):
            if node.component == "Slot":
                if slot:
                    slot()
                return
            definition = self.definitions.get(node.component)
            if definition is not None:
                if len(ancestry) >= MAX_DEPTH or node.component in ancestry:
                    raise ValueError("Invalid recursive shared component call")
                if owner is None:
                    instances[cursor] = (node.component, base + node.start)
                emit(definition.body, definition.parser.nodes[0], definition.name, definition.start,
                     lambda: emit_children(source, node, owner, base, slot, ancestry),
                     ancestry + (definition.name,), node.attributes, source, owner, base)
                return
            if overrides:
                # Same root prop semantics as cloneElement in the TypeScript component.
                edits = []
                for attr in overrides:
                    existing = node.attr(attr.name)
                    value = call_source[attr.start:attr.end]
                    if existing:
                        target = existing[0]
                        edits.append((target.start, target.end, value, call_base + attr.start))
                    else:
                        at = node.open_end - (2 if source[node.open_end - 2:node.open_end] == "/>" else 1)
                        edits.append((at, at, " " + value, call_base + attr.start - 1))
                at = node.start
                for start, end, value, origin in sorted(edits, key=lambda edit: (edit[0], edit[1])):
                    append(source[at:start], owner, base + at)
                    append(value, call_owner, origin)
                    at = end
                append(source[at:node.open_end], owner, base + at)
            else:
                append(source[node.start:node.open_end], owner, base + node.start)
            emit_children(source, node, owner, base, slot, ancestry)
            append(source[node.end_start:node.end], owner, base + node.end_start)

        emit(fragment, parser.nodes[0], None, 0, None, ())
        return Expansion("".join(parts), origins, instances)


IMPORT = re.compile(r"(?m)^import \{ ([^\n]*) \} from \"([^\n\"]+)\";\n")


def add_import(source, name, module):
    for match in IMPORT.finditer(source):
        if match[2] == module:
            names = [item.strip() for item in match[1].split(",") if item.strip()]
            if name in names:
                return source
            return splice(source, [(*match.span(1), ", ".join(sorted(names + [name])))])
    return f"import {{ {name} }} from \"{module}\";\n" + source


def write_page_import(page, name):
    if not NAME.fullmatch(name) or name == "Slot":
        raise ValueError("Invalid shared component import")
    return add_import(page, name, "../components" if name in PRIMITIVES else "../components/shared")


def add_definition(module, name, body):
    if not isinstance(name, str) or not NAME.fullmatch(name) or name in RESERVED:
        raise ValueError("Enter an unused PascalCase shared component name")
    registry = SharedComponents(module)
    if name in registry.definitions:
        raise ValueError("Shared component name already exists")
    parser = parse_fragment(body)
    slots = any(node.component == "Slot" for node in parser.nodes)
    for primitive in sorted({node.component for node in parser.nodes} & PRIMITIVES):
        module = add_import(module, primitive, "./index")
    slot = "  const Slot = (): ReactElement => <>{children}</>;\n" if slots else ""
    module += (f"\nexport function {name}({{ children, ...overrides }}: TemplateProps): ReactElement {{\n"
               f"{slot}  const root = (\n    /* @component {name} */\n    {body}\n"
               "    /* @endcomponent */\n  );\n  return cloneElement(root, overrides);\n}\n")
    SharedComponents(module)
    return module

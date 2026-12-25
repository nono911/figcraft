"""Source-range editing of HTML and x-dc templates.

HTMLParser supplies token positions. Edits splice original source ranges;
the browser and template runtime retain responsibility for rendering.
"""

from dataclasses import dataclass, field
from html import escape, unescape
from html.parser import HTMLParser
import re


MARKER = "data-fc-edit"
VOID = set("area base br col embed hr img input link meta param source track wbr".split())
PROTECTED = set("head helmet script style title template iframe object embed noscript xmp noembed noframes plaintext".split())
NONVISUAL = PROTECTED | {"html", "body", "x-dc", "meta", "link", "base", "param", "source", "track"}
FOREIGN = {"svg", "math"}
FLOW_CONTAINERS = set("div section article main aside header footer nav body".split())
FLOW_CHILDREN = set("div section article main aside header footer nav h1 h2 h3 h4 h5 h6 p span strong b i em small u time mark output a img svg ul ol dl table hr br button".split())
INTERACTIVE = {"a", "button", "input", "select", "textarea", "label", "summary", "details"}
CSS_PROPERTIES = frozenset("""
    display position top right bottom left inset z-index width height min-width
    min-height max-width max-height box-sizing aspect-ratio margin margin-top
    margin-right margin-bottom margin-left padding padding-top padding-right
    padding-bottom padding-left overflow overflow-x overflow-y opacity visibility
    background background-color background-image background-size background-position
    background-repeat color border border-color border-style border-width
    border-radius border-top border-right border-bottom border-left border-top-color
    border-bottom-color border-left-color border-right-color border-top-width
    border-right-width border-bottom-width border-left-width border-top-style
    border-right-style border-bottom-style border-left-style border-top-left-radius
    border-top-right-radius border-bottom-left-radius border-bottom-right-radius
    box-shadow outline outline-color outline-width outline-style outline-offset
    font font-family font-size font-weight font-style line-height letter-spacing
    text-align text-decoration text-transform text-overflow text-wrap white-space
    word-break overflow-wrap vertical-align font-variant-numeric text-underline-offset
    flex flex-grow flex-shrink flex-basis flex-direction flex-wrap align-content
    align-items align-self justify-content justify-items justify-self place-items
    place-content place-self gap row-gap column-gap order grid-template-columns
    grid-template-rows grid-auto-rows grid-auto-columns grid-auto-flow grid-column
    grid-row grid-area float clear object-fit object-position transform transform-origin
    list-style list-style-type border-collapse table-layout cursor pointer-events
    fill stroke stroke-width stroke-dasharray stroke-dashoffset stroke-opacity
    fill-opacity accent-color resize
""".split())


@dataclass
class Attribute:
    name: str
    start: int
    end: int
    value_start: int | None
    value_end: int | None
    quote: str
    value: str | None


def attributes(source, start, end):
    """Return exact attribute spans or None for unfamiliar tag syntax."""
    tag = re.match(r"<[^\s/>]+", source[start:end])
    if not tag:
        return None
    result = []
    cursor = start + tag.end()
    while cursor < end:
        before = cursor
        while cursor < end and source[cursor].isspace():
            cursor += 1
        if source[cursor:end] in (">", "/>"):
            return result
        if cursor == before:
            return None
        match = re.match(r"[^\s=/<>'\"]+", source[cursor:end])
        if not match:
            return None
        attr_start = cursor
        name = match.group().lower()
        cursor += len(match.group())
        name_end = cursor
        while cursor < end and source[cursor].isspace():
            cursor += 1
        value_start = value_end = None
        quote = ""
        value = None
        if cursor < end and source[cursor] == "=":
            cursor += 1
            while cursor < end and source[cursor].isspace():
                cursor += 1
            if cursor >= end:
                return None
            if source[cursor] in "\"'":
                quote = source[cursor]
                value_start = cursor + 1
                value_end = source.find(quote, value_start, end)
                if value_end == -1:
                    return None
                cursor = value_end + 1
            else:
                match = re.match(r"[^\s>]+", source[cursor:end])
                if not match:
                    return None
                value_start = cursor
                value_end = cursor + len(match.group())
                cursor = value_end
            value = unescape(source[value_start:value_end])
        else:
            cursor = name_end
        result.append(Attribute(name, attr_start, cursor, value_start, value_end, quote, value))
    return None


def bound(text):
    return bool(text and ("{{" in text or "}}" in text))


@dataclass
class Node:
    tag: str
    start: int
    open_end: int
    parent: "Node | None"
    attributes: list[Attribute] | None
    end_start: int | None = None
    end: int | None = None
    children: list["Node"] = field(default_factory=list)
    texts: list[tuple[int, int]] = field(default_factory=list)
    identifier: int | None = None
    protected: bool = False
    foreign: bool = False
    template: bool = False
    scope: bool = False
    unsafe: bool = False
    binding: bool = False
    subtree_unsafe: bool = False
    subtree_binding: bool = False
    subtree_interactive: bool = False
    has_comment: bool = False

    def attr(self, name):
        return [a for a in self.attributes or [] if a.name == name]


class SourceParser(HTMLParser):
    CDATA_CONTENT_ELEMENTS = ("script", "style", "title", "textarea", "iframe", "xmp", "noembed", "noframes")

    def __init__(self, source):
        super().__init__(convert_charrefs=False)
        self.source = source
        self.lines = [0] + [m.end() for m in re.finditer("\n", source)]
        self.nodes = []
        self.stack = []
        self.feed(source)
        self.close()
        for node in self.stack:
            node.unsafe = True
        for node in reversed(self.nodes):
            node.binding |= any(bound(unescape(source[a:b])) for a, b in node.texts)
            node.subtree_unsafe = node.unsafe or any(child.subtree_unsafe for child in node.children)
            node.subtree_binding = node.binding or any(child.subtree_binding for child in node.children)
            node.subtree_interactive = node.tag in INTERACTIVE or any(child.subtree_interactive for child in node.children)

    def source_offset(self):
        line, col = self.getpos()
        return self.lines[line - 1] + col

    def start(self, tag, self_closing):
        start = self.source_offset()
        end = start + len(self.get_starttag_text())
        parent = self.stack[-1] if self.stack else None
        attrs = attributes(self.source, start, end)
        node = Node(tag, start, end, parent, attrs)
        node.protected = tag in PROTECTED or bool(parent and (parent.protected or parent.tag == "textarea"))
        node.foreign = bool(parent and (parent.foreign or parent.tag in FOREIGN))
        node.template = tag == "x-dc" or bool(parent and parent.template)
        node.scope = tag.startswith("sc-") or bool(parent and parent.scope)
        node.unsafe = attrs is None or tag in PROTECTED
        node.binding = tag.startswith("sc-") or any(
            a.name == "id" or a.name.startswith("on") or bound(a.value)
            or a.name in {"name", "for", "aria-controls", "aria-labelledby",
                          "aria-describedby", "is", "data-dc-tpl"}
            for a in attrs or []
        )
        # A control can be connected to a form or script without bindings.
        node.binding |= tag in {"input", "textarea", "select", "option", "form"}
        if parent:
            parent.children.append(node)
        self.nodes.append(node)
        if tag in VOID or self_closing:
            node.end_start = node.end = end
            if self_closing and tag not in VOID | FOREIGN and not node.foreign:
                node.unsafe = True
        else:
            self.stack.append(node)

    def handle_starttag(self, tag, attrs):
        self.start(tag, False)

    def handle_startendtag(self, tag, attrs):
        self.start(tag, True)

    def handle_endtag(self, tag):
        start = self.source_offset()
        end = self.source.find(">", start) + 1
        for index in range(len(self.stack) - 1, -1, -1):
            node = self.stack[index]
            if node.tag == tag:
                node.end_start, node.end = start, end
                for child in self.stack[index + 1:]:
                    child.unsafe = True
                del self.stack[index:]
                return
        if self.stack:
            self.stack[-1].unsafe = True

    def add_text(self, start, end):
        if not self.stack or start == end:
            return
        node = self.stack[-1]
        if node.texts and node.texts[-1][1] == start:
            node.texts[-1] = (node.texts[-1][0], end)
        else:
            node.texts.append((start, end))

    def handle_data(self, data):
        start = self.source_offset()
        self.add_text(start, start + len(data))

    def entity(self, name):
        start = self.source_offset()
        end = start + len(name) + 1
        if self.source[end:end + 1] == ";":
            end += 1
        self.add_text(start, end)

    def handle_entityref(self, name):
        self.entity(name)

    def handle_charref(self, name):
        self.entity("#" + name)

    def handle_comment(self, data):
        if self.stack:
            self.stack[-1].has_comment = True

    def handle_pi(self, data):
        if self.stack:
            self.stack[-1].unsafe = True

    def unknown_decl(self, data):
        if self.stack:
            self.stack[-1].unsafe = True


# Keep raw HTML attribute offsets when CSS contains character entities.
ENTITY = re.compile(r"&(?:#[xX][0-9A-Fa-f]+;?|#[0-9]+;?|[A-Za-z][A-Za-z0-9]*;?)")


def decode_offsets(raw):
    decoded = []
    offsets = [0]
    cursor = 0
    for match in ENTITY.finditer(raw):
        start, end = match.span()
        decoded.append(raw[cursor:start])
        offsets.extend(range(cursor + 1, start + 1))
        value = unescape(match.group())
        decoded.append(value)
        if value == match.group():
            offsets.extend(range(start + 1, end + 1))
        else:
            offsets.extend([end] * len(value))
        cursor = end
    decoded.append(raw[cursor:])
    offsets.extend(range(cursor + 1, len(raw) + 1))
    return "".join(decoded), offsets


def top_level(text, delimiter):
    """Locate CSS delimiters outside strings, comments, functions and bindings."""
    stack = []
    quote = ""
    positions = []
    i = 0
    while i < len(text):
        c = text[i]
        if c == "\\":
            i += 2
            continue
        if quote:
            if c == quote:
                quote = ""
        elif c in "\"'":
            quote = c
        elif text.startswith("/*", i):
            ending = text.find("*/", i + 2)
            if ending < 0:
                raise ValueError("Unclosed CSS comment")
            i = ending + 2
            continue
        elif text.startswith("{{", i):
            ending = text.find("}}", i + 2)
            if ending < 0:
                raise ValueError("Unclosed template style expression")
            i = ending + 2
            continue
        elif c in "([":
            stack.append(c)
        elif c in ")]":
            if not stack or stack.pop() != {")": "(", "]": "["}[c]:
                raise ValueError("Unbalanced CSS value")
        elif c in "{}":
            raise ValueError("Unexpected CSS block")
        elif c == delimiter and not stack:
            positions.append(i)
        i += 1
    if quote or stack or i > len(text):
        raise ValueError("Unclosed CSS value")
    return positions


@dataclass
class Declaration:
    name: str
    value: str
    start: int
    end: int
    value_start: int
    value_end: int


def declarations(raw):
    decoded, offsets = decode_offsets(raw)
    result = []
    start = 0
    for end in top_level(decoded, ";") + [len(decoded)]:
        segment = decoded[start:end]
        if segment.strip():
            colons = top_level(segment, ":")
            if colons:
                colon = start + colons[0]
                name = decoded[start:colon].strip()
                name = re.sub(r"/\*.*?\*/", "", name, flags=re.S).strip()
                if re.fullmatch(r"[-a-zA-Z0-9_]+", name):
                    name = name if name.startswith("--") else name.lower()
                    value_start = colon + 1
                    while value_start < end and decoded[value_start].isspace():
                        value_start += 1
                    value_end = end
                    while value_end > value_start and decoded[value_end - 1].isspace():
                        value_end -= 1
                    # Exclude leading whitespace and comments from deletion.
                    name_start = start
                    leading = re.match(r"(?:\s+|/\*.*?\*/)*", decoded[start:colon], flags=re.S)
                    if leading:
                        name_start += leading.end()
                    result.append(Declaration(name, decoded[value_start:value_end], offsets[name_start],
                        offsets[min(end + 1, len(decoded))], offsets[value_start], offsets[value_end]))
                elif bound(segment):
                    raise ValueError("The style is controlled by a template expression")
            elif bound(segment):
                raise ValueError("The style is controlled by a template expression")
        start = end + 1
    return result


def check_value(name, value):
    if name not in CSS_PROPERTIES:
        raise ValueError(f"Unsupported visual style property: {name}")
    if not isinstance(value, str) or len(value) > 4096:
        raise ValueError("CSS value must be text of at most 4096 characters")
    if any(ord(c) < 32 and c not in "\t\n\r" for c in value) or bound(value):
        raise ValueError("CSS values cannot contain control characters or template expressions")
    if "/*" in value or "*/" in value or top_level(value, ";"):
        raise ValueError("Enter a CSS value without declarations or comments")
    # The renderer independently validates CSS grammar and routes resources
    # through the existing project-file capability.


def splice(source, changes):
    parts = []
    cursor = 0
    for start, end, replacement in sorted(changes):
        if start < cursor:
            raise ValueError("Overlapping source edits")
        parts.extend((source[cursor:start], replacement))
        cursor = end
    parts.append(source[cursor:])
    return "".join(parts)


class Document:
    parser_type = SourceParser

    def __init__(self, text: str):
        self.text = text
        self.parser = self.parser_type(text)
        self.nodes = {}
        self.starts = {}
        template = any(node.tag == "x-dc" for node in self.parser.nodes)
        for node in self.parser.nodes:
            if (node.protected or node.foreign or node.tag in NONVISUAL or node.tag.startswith("sc-")
                    or node.attributes is None or (template and not node.template)):
                continue
            node.identifier = len(self.nodes) + 1
            self.nodes[node.identifier] = node
            self.starts[node.start] = node.identifier

    def instrument(self) -> str:
        changes = []
        for node in self.parser.nodes:
            for marker in node.attr(MARKER):
                changes.append((marker.start, marker.end, ""))
            if node.identifier is not None:
                position = self.tag_insert(node)
                changes.append((position, position, f' {MARKER}="{node.identifier}"'))
        return splice(self.text, changes)

    def tag_insert(self, node):
        closing = node.open_end - 1
        # In an unquoted attribute the trailing slash belongs to the value.
        if (self.text[closing - 1:closing + 1] == "/>"
                and all(attr.end <= closing - 1 for attr in node.attributes or [])):
            closing -= 1
        return closing

    def node(self, identifier):
        if type(identifier) is not int or identifier not in self.nodes:
            raise ValueError("Select an editable source element")
        return self.nodes[identifier]

    def parent_id(self, node):
        parent = node.parent
        while parent:
            if parent.identifier is not None:
                return parent.identifier
            parent = parent.parent
        return None

    def text_range(self, node):
        if node.unsafe or node.tag in VOID | FOREIGN or node.end_start is None:
            return None
        if node.tag in {"textarea", "select"}:
            return None
        ranges = []
        for a, b in node.texts:
            raw = self.text[a:b]
            if bound(unescape(raw)):
                return None
            if unescape(raw).strip():
                start = a + len(raw) - len(raw.lstrip())
                end = a + len(raw.rstrip())
                ranges.append((start, end))
        if len(ranges) == 1:
            return ranges[0]
        if ranges or node.children or node.has_comment:
            return None
        if node.end_start == node.open_end or self.text[node.open_end:node.end_start].isspace():
            return (node.open_end, node.end_start)
        return None

    def style_info(self, node):
        attrs = node.attr("style")
        if len(attrs) > 1:
            raise ValueError("Element has multiple style attributes")
        if not attrs:
            return None, "", []
        attr = attrs[0]
        if attr.value_start is None:
            raise ValueError("The style attribute has no value")
        raw = self.text[attr.value_start:attr.value_end]
        return attr, raw, declarations(raw)

    def move_reason(self, node):
        if node.end is None or node.subtree_unsafe:
            return "Element contains protected markup or has incomplete source boundaries"
        if node.scope:
            return "Structural edits inside conditional or repeated templates are unavailable"
        if not node.parent or node.parent.tag in {"x-dc", "html"}:
            return "The board root cannot be moved"
        if node.parent.unsafe:
            return "The parent has incomplete source boundaries"
        if any(unescape(self.text[a:b]).strip() for a, b in node.parent.texts):
            return "Cannot reorder children mixed with direct text"
        return ""

    def duplication_reason(self, node):
        return self.move_reason(node) or ("Element contains IDs, event handlers, form controls or template bindings" if node.subtree_binding else "")

    def describe(self, identifier: int) -> dict:
        node = self.node(identifier)
        span = self.text_range(node)
        reason = self.move_reason(node)
        duplicate_reason = self.duplication_reason(node)
        style = {}
        style_reason = ""
        try:
            style = {d.name: d.value for d in self.style_info(node)[2]}
        except ValueError as error:
            style_reason = str(error)
        return {"tag": node.tag, "text": unescape(self.text[slice(*span)]) if span else None,
            "style": style, "parent": self.parent_id(node), "canMove": not reason,
            "canDuplicate": not duplicate_reason, "canDelete": not duplicate_reason,
            "canStyle": not style_reason, "canText": span is not None,
            "reason": reason or duplicate_reason or style_reason}

    def edit_style(self, node, values):
        if not isinstance(values, dict) or not all(isinstance(key, str) for key in values):
            raise ValueError("Style changes must be a property/value object")
        attr, raw, decls = self.style_info(node)
        changes = []
        additions = []
        for name, value in values.items():
            if isinstance(value, str):
                value = value.strip()
            check_value(name, value)
            existing = [d for d in decls if d.name == name]
            if any(bound(d.value) for d in existing):
                raise ValueError(f"The {name} property is controlled by a template expression")
            if not value:
                changes.extend((d.start, d.end, "") for d in existing)
            elif existing:
                selected = existing[-1]
                if selected.value != value:
                    changes.append((selected.value_start, selected.value_end, escape(value, quote=True)))
                    changes.extend((d.start, d.end, "") for d in existing[:-1])
            else:
                additions.append(f"{name}: {escape(value, quote=True)}")
        updated = splice(raw, changes)
        if additions:
            if updated.strip() and not updated.rstrip().endswith(";"):
                updated += ";"
            if updated and not updated[-1].isspace():
                updated += " "
            updated += "; ".join(additions)
        if updated == raw:
            return self.text
        if attr:
            replacement = updated if attr.quote else '"' + updated.replace('"', '&quot;') + '"'
            return splice(self.text, [(attr.value_start, attr.value_end, replacement)])
        position = self.tag_insert(node)
        return splice(self.text, [(position, position, f' style="{updated}"')])

    def edit(self, op: dict) -> tuple[str, int | None]:
        if not isinstance(op, dict):
            raise ValueError("A visual edit must be an object")
        node = self.node(op.get("id"))
        kind = op.get("kind")
        if kind == "text":
            value = op.get("value")
            span = self.text_range(node)
            if span is None:
                raise ValueError("Select a single static text label; template text is protected")
            if not isinstance(value, str) or len(value) > 65536 or "\x00" in value or bound(value):
                raise ValueError("Enter static text of at most 65536 characters, without template expressions")
            if unescape(self.text[slice(*span)]) == value:
                return self.text, node.identifier
            return splice(self.text, [(*span, escape(value, quote=False))]), node.identifier
        if kind == "style":
            return self.edit_style(node, op.get("values")), node.identifier
        if kind in ("duplicate", "delete"):
            reason = self.duplication_reason(node)
            if reason:
                raise ValueError(reason)
            if kind == "delete":
                return splice(self.text, [(node.start, node.end, "")]), self.parent_id(node)
            result = splice(self.text, [(node.end, node.end, self.text[node.start:node.end])])
            return result, type(self)(result).starts.get(node.end)
        if kind == "move":
            target = self.node(op.get("target"))
            return self.move(node, target, op.get("position"))
        raise ValueError("Unsupported visual edit")

    def move(self, node, target, position):
        reason = self.move_reason(node)
        if reason:
            raise ValueError(reason)
        if target.end is None or target.subtree_unsafe or target.scope:
            raise ValueError("The destination has protected markup or incomplete source boundaries")
        if node.start <= target.start < node.end:
            raise ValueError("An element cannot be moved into itself or its descendants")
        if position == "before":
            destination, parent = target.start, target.parent
        elif position == "after":
            destination, parent = target.end, target.parent
        elif position == "inside":
            if target.tag not in FLOW_CONTAINERS | {"ul", "ol", "dl"}:
                raise ValueError("Choose an ordinary layout container as the destination")
            destination, parent = target.end_start, target
        else:
            raise ValueError("Choose before, after or inside")
        if not parent or parent.unsafe or parent.tag in {"x-dc", "html"}:
            raise ValueError("The destination parent is protected")
        if parent is not node.parent:
            if node.subtree_binding or node.scope or parent.scope:
                raise ValueError("Reparenting elements with IDs or template bindings is unavailable")
            allowed = ((parent.tag in FLOW_CONTAINERS and node.tag in FLOW_CHILDREN)
                or (parent.tag in {"ul", "ol"} and node.tag == "li")
                or (parent.tag == "dl" and node.tag in {"dt", "dd"}))
            if not allowed:
                raise ValueError("The destination does not accept this element type")
            if node.subtree_interactive:
                ancestor = parent
                while ancestor:
                    if ancestor.tag in INTERACTIVE:
                        raise ValueError("Cannot nest interactive controls")
                    ancestor = ancestor.parent
        # Avoid changing text runs interleaved with element children.
        for ancestor in (node.parent, parent):
            if any(unescape(self.text[a:b]).strip() for a, b in ancestor.texts):
                raise ValueError("Cannot reorder children mixed with direct text")
        if node.start <= destination <= node.end:
            return self.text, node.identifier
        result = splice(self.text, [(node.start, node.end, ""),
            (destination, destination, self.text[node.start:node.end])])
        new_start = destination if destination < node.start else destination - (node.end - node.start)
        return result, type(self)(result).starts.get(new_start)

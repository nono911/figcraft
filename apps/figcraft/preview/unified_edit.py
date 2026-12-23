"""Source-range structural editing for the annotated React canvas.

Transfer operations copy original JSX ranges, never recreate them from the
rendered DOM. Only nodes from the current parsed source can be edited.
"""

import re
from html import escape, unescape

from unified_components import RESERVED

from visual_source import (
    FLOW_CHILDREN, FLOW_CONTAINERS, INTERACTIVE, VOID,
    bound, check_value, splice,
)

PRIMITIVES = "src/components/index.tsx"
SHARED = "src/components/shared.tsx"
STRUCTURAL_KINDS = {
    "styles", "style", "move", "duplicate", "copy", "paste", "delete",
    "group", "wrap", "ungroup", "insert", "swap",
}
MAX_SELECTION = 256

# Visible primitives that need no runtime bindings or additional props.
INSERT_CONTENT = {
    "Div": '<Div style="min-width: 80px; min-height: 32px;"></Div>',
    "Section": '<Section style="min-width: 80px; min-height: 32px;"></Section>',
    "P": "<P>Text</P>",
    "Span": "<Span>Text</Span>",
    "H1": "<H1>Heading</H1>",
    "H2": "<H2>Heading</H2>",
    "Button": "<Button>Button</Button>",
}


def definitions(doc):
    return getattr(getattr(doc, "components", None), "definitions", {})


def definition(doc, node):
    return definitions(doc).get(node.component)


def mixed_text(doc, node):
    return any(unescape(doc.text[a:b]).strip() for a, b in node.texts)


def complete(doc, node):
    if (
        node is None or node.end is None or node.end_start is None
        or node.attributes is None or node.protected or node.has_comment
        or node.component == "Slot"
    ):
        return False
    # The HTML parser marks non-void /> as unsafe. JSX supports this syntax.
    return not node.unsafe or (
        node.end == node.open_end and doc.text[node.open_end - 2:node.open_end] == "/>"
    )


def subtree_complete(doc, node):
    return complete(doc, node) and all(subtree_complete(doc, child) for child in node.children)


def effective_parent(doc, node):
    """Resolve a caller's children to the primitive container holding its slot."""
    shared = definition(doc, node)
    if shared is None:
        return node
    return slot_parent(doc, shared)


def slot_parent(doc, shared):
    if not shared.slot:
        return None
    slot = next(n for n in shared.parser.nodes if n.component == "Slot")
    parent = slot.parent
    if not parent or parent.scope or parent.foreign or parent.protected:
        return None
    # A nested slot routed through another shared component inherits that
    # component's actual slot container too.
    return effective_parent(doc, parent)


def valid_parent(doc, node):
    if not complete(doc, node) or node.scope or node.foreign or mixed_text(doc, node):
        return False
    return effective_parent(doc, node) is not None


def accepts_child(container, tag):
    if container.component == "Page" or container.tag in FLOW_CONTAINERS:
        return tag in FLOW_CHILDREN
    if container.tag in {"ul", "ol"}:
        return tag == "li"
    if container.tag == "dl":
        return tag in {"dt", "dd"}
    return False


def interactive_ancestor(node):
    while node:
        if node.tag in INTERACTIVE:
            return True
        node = node.parent
    return False


def accepts(doc, parent, tag, interactive=False):
    if not valid_parent(doc, parent):
        return False
    container = effective_parent(doc, parent)
    return accepts_child(container, tag) and (
        not interactive or not (interactive_ancestor(parent) or interactive_ancestor(container))
    )


def shared_root(doc, node):
    return bool(getattr(doc, "editing_shared", None) and node.parent
                and node.parent.component == "Page")


def move_reason(doc, node):
    if not subtree_complete(doc, node):
        return "Element contains protected content or incomplete source boundaries"
    if node.scope or node.foreign or node.component in {"Page", "Slot"}:
        return "Structural edits inside a runtime template or protected slot are unavailable"
    if not node.parent or not valid_parent(doc, node.parent) or shared_root(doc, node):
        return "The source parent is protected or has mixed text"
    return ""


def expanded_nodes(doc, node):
    """Walk source nodes and reachable shared definitions once."""
    pending = [node]
    visited = set()
    while pending:
        current = pending.pop()
        yield current
        shared = definition(doc, current)
        if shared is not None and shared.name not in visited:
            visited.add(shared.name)
            pending.append(shared.parser.nodes[0])
        pending.extend(current.children)


def subtree_binding(doc, node):
    return any(n.subtree_binding for n in expanded_nodes(doc, node))


def subtree_interactive(doc, node):
    return any(n.subtree_interactive for n in expanded_nodes(doc, node))


def shared_reusable(doc, node):
    """Calls must not multiply hidden IDs, handlers or protected markup."""
    return all(not n.subtree_binding and not n.protected for n in expanded_nodes(doc, node))


def copy_reason(doc, node):
    return move_reason(doc, node) or (
        "Element contains IDs, event handlers, form controls or runtime bindings"
        if not shared_reusable(doc, node) else ""
    )


def can_insert(doc, node):
    if not valid_parent(doc, node):
        return False
    container = effective_parent(doc, node)
    return container.component == "Page" or container.tag in FLOW_CONTAINERS | {"ul", "ol", "dl"}


def can_group(doc, node):
    return (
        not copy_reason(doc, node) and
        accepts(doc, node.parent, "div") and node.tag in FLOW_CHILDREN
    )


def can_ungroup(doc, node):
    return (
        not copy_reason(doc, node) and
        definition(doc, node) is None and node.tag in FLOW_CONTAINERS and
        not node.attributes and bool(node.children) and not mixed_text(doc, node) and
        all(accepts(doc, node.parent, child.tag, subtree_interactive(doc, child)) for child in node.children)
    )


def can_extract(doc, node):
    # Extracting a static primitive preserves its rendered root.
    return not copy_reason(doc, node) and definition(doc, node) is None and node.tag in FLOW_CHILDREN


def can_swap(doc, node):
    return not copy_reason(doc, node) and (
        definition(doc, node) is not None or node.component in INSERT_CONTENT
    )


def describe(doc, node):
    moving = move_reason(doc, node)
    copying = copy_reason(doc, node)
    shared = definition(doc, node)
    style_reason = ""
    try:
        doc.style_info(node)
    except ValueError as error:
        style_reason = str(error)
    if shared is not None and not node.attr("style") and any(
        bound(attr.value) for attr in shared.parser.nodes[0].attr("style")
    ):
        style_reason = "The inherited style is controlled by a runtime binding"
    return {
        "canMove": not moving,
        "canDuplicate": not copying,
        "canDelete": not copying,
        "canCopy": not copying,
        "canGroup": can_group(doc, node),
        "canUngroup": can_ungroup(doc, node),
        "canInsert": can_insert(doc, node),
        "canPlaceSibling": bool(node.parent and valid_parent(doc, node.parent)
                                and not node.scope and not node.foreign and not shared_root(doc, node)
                                and complete(doc, node)),
        "canExtract": can_extract(doc, node),
        "canSwap": can_swap(doc, node),
        "canEditShared": shared is not None,
        "canSharedStyle": shared is None and node.component not in {"Page", "Slot"},
        "canText": doc.text_range(node) is not None and (shared is None or shared.slot),
        "canStyle": not style_reason and node.component != "Slot",
        "canLayout": not style_reason and node.component != "Slot",
        "scope": "instance" if shared is not None else ("shared" if getattr(doc, "editing_shared", None) else "local"),
        "reason": moving or copying or style_reason,
    }


def library(doc):
    builtins = [{"name": name, "source": PRIMITIVES} for name in INSERT_CONTENT]
    custom = [{"name": name, "source": SHARED} for name, shared in sorted(definitions(doc).items())
              if shared_reusable(doc, shared.parser.nodes[0])]
    rows = builtins + custom
    return rows, rows[:]


def selection(doc, op, *, allow_nested=False):
    primary = doc.node(op.get("id"))
    ids = op.get("ids", [primary.identifier])
    if (
        not isinstance(ids, list) or not 1 <= len(ids) <= MAX_SELECTION
        or any(type(value) is not int for value in ids)
        or len(set(ids)) != len(ids) or primary.identifier not in ids
    ):
        raise ValueError("Choose a valid element selection")
    nodes = sorted((doc.node(value) for value in ids), key=lambda n: n.start)
    if not allow_nested and any(left.end is None or left.end > right.start for left, right in zip(nodes, nodes[1:])):
        raise ValueError("Select an element or its descendants, without overlap")
    return primary, nodes


def siblings(nodes):
    if any(node.parent is not nodes[0].parent for node in nodes):
        raise ValueError("Choose layers under the same source parent")
    return nodes[0].parent


def contiguous(doc, nodes):
    siblings(nodes)
    if any(unescape(doc.text[left.end:right.start]).strip() for left, right in zip(nodes, nodes[1:])):
        raise ValueError("Select contiguous siblings without intervening content")
    return nodes[0].start, nodes[-1].end


def require(nodes, reason, doc):
    for node in nodes:
        detail = reason(doc, node)
        if detail:
            raise ValueError(detail)


def reparsed(doc, text):
    return doc.with_text(text) if hasattr(doc, "with_text") else type(doc)(text)


def finish(doc, changes, offsets, primary=0):
    text = splice(doc.text, changes)
    revised = reparsed(doc, text)
    ids = [revised.starts[offset] for offset in offsets if offset in revised.starts]
    selected = revised.starts.get(offsets[primary]) if offsets else None
    doc.edit_selection = ids
    return text, selected if selected is not None else (ids[0] if ids else None)


def mapped(offset, changes):
    return offset + sum(len(value) - (end - start) for start, end, value in changes if start < offset)


def placement(doc, target, position):
    if position == "inside":
        if not can_insert(doc, target):
            raise ValueError("Choose a container or component with a safe children slot")
        if target.end == target.open_end:
            return target.open_end - 2, target.open_end, ">", f"</{target.component}>", target
        return target.end_start, target.end_start, "", "", target
    if position not in {"before", "after"}:
        raise ValueError("Choose before, after or inside")
    if not describe(doc, target)["canPlaceSibling"]:
        raise ValueError("Choose an element in a safe source parent")
    at = target.start if position == "before" else target.end
    return at, at, "", "", target.parent


def content_ranges(doc, nodes):
    content = ""
    offsets = []
    previous = None
    for node in nodes:
        if previous is not None:
            gap = doc.text[previous.end:node.start]
            if previous.parent is node.parent and not unescape(gap).strip():
                content += gap
        offsets.append(len(content))
        content += doc.text[node.start:node.end]
        previous = node
    return content, offsets


def transfer(doc, nodes, primary, target, position, moving):
    require(nodes, move_reason if moving else copy_reason, doc)
    start, end, prefix, suffix, parent = placement(doc, target, position)
    for node in nodes:
        if node.start <= target.start < node.end:
            if moving and len(nodes) == 1 and target is node and position in {"before", "after"}:
                return finish(doc, [], [node.start])
            if moving or target is not node or position == "inside":
                raise ValueError("Choose a destination outside the selected subtree")
        if node.parent is not parent:
            if subtree_binding(doc, node):
                raise ValueError("Cannot reparent elements with runtime or unique bindings")
            if not accepts(doc, parent, node.tag, subtree_interactive(doc, node)):
                raise ValueError("The destination cannot safely accept this element")
    removals = [(node.start, node.end, "") for node in nodes] if moving else []
    content, offsets = content_ranges(doc, nodes)
    anchor = mapped(start, removals) + len(prefix)
    changes = [*removals, (start, end, prefix + content + suffix)]
    return finish(doc, changes, [anchor + offset for offset in offsets], nodes.index(primary))


def style_change(doc, node, values):
    if not isinstance(values, dict) or not values or len(values) > 64:
        raise ValueError("Choose CSS properties")
    for name, value in values.items():
        check_value(name, value)
        if len(value) > 2048 or any(c in value for c in "<>{}"):
            raise ValueError("Use static JSX style values")
    working = doc
    # Instance style replaces the root style string. Preserve root declarations
    # when writing the first instance override.
    shared = definition(doc, node)
    if shared is not None and not node.attr("style"):
        root = shared.parser.nodes[0]
        inherited = root.attr("style")
        if inherited:
            attr = inherited[0]
            at = doc.tag_insert(node)
            raw = escape(attr.value, quote=True)
            working = reparsed(doc, splice(doc.text, [(at, at, f' style="{raw}"')]))
    target = working.node(node.identifier)
    changed = working.edit_style(target, values)
    if changed == working.text:
        return node.start, node.open_end, doc.text[node.start:node.open_end]
    delta = len(changed) - len(doc.text)
    if changed[:node.start] != doc.text[:node.start] or changed[node.open_end + delta:] != doc.text[node.open_end:]:
        raise ValueError("A style edit must stay within its opening element")
    return node.start, node.open_end, changed[node.start:node.open_end + delta]


def batch_styles(doc, op):
    primary = doc.node(op.get("id"))
    changes = []
    if op["kind"] == "style":
        edits = [{"id": primary.identifier, "values": op.get("values")}]
        nodes = [primary]
    else:
        edits = op.get("edits")
        if not isinstance(edits, list) or not 1 <= len(edits) <= MAX_SELECTION:
            raise ValueError("Choose a nonempty batch of style edits")
        if any(not isinstance(item, dict) or type(item.get("id")) is not int for item in edits):
            raise ValueError("Invalid batch style edit")
        edit_ids = [item["id"] for item in edits]
        if len(set(edit_ids)) != len(edit_ids) or primary.identifier not in edit_ids:
            raise ValueError("Choose unique style edit targets")
        _, nodes = selection(doc, op, allow_nested=True)
        if not set(edit_ids) <= {node.identifier for node in nodes}:
            raise ValueError("Style edits must match the current selection")
    for item in edits:
        node = doc.node(item["id"])
        if not describe(doc, node)["canLayout"]:
            raise ValueError("The layout style of this element is protected")
        changes.append(style_change(doc, node, item.get("values")))
    return finish(doc, changes, [mapped(node.start, changes) for node in nodes], nodes.index(primary))


def library_entry(doc, op):
    name, source = op.get("name"), op.get("source")
    if not isinstance(name, str):
        raise ValueError("Choose a component from the Library")
    shared = definitions(doc).get(name)
    if shared is not None and source == SHARED and shared_reusable(doc, shared.parser.nodes[0]):
        from react_source import TAG
        return name, TAG.get(shared.tag, shared.tag), shared
    if source == PRIMITIVES and name in INSERT_CONTENT:
        from react_source import TAG
        return name, TAG[name], None
    raise ValueError("Choose a known component from the Library")


def insert_component(doc, op, target):
    name, tag, shared = library_entry(doc, op)
    start, end, prefix, suffix, parent = placement(doc, target, op.get("position", "inside"))
    if not accepts(doc, parent, tag, tag in INTERACTIVE or (shared is not None and subtree_interactive(doc, shared.parser.nodes[0]))):
        raise ValueError("The destination cannot safely accept this component")
    content = f"<{name} />" if shared is not None else INSERT_CONTENT[name]
    return finish(doc, [(start, end, prefix + content + suffix)], [start + len(prefix)])


def swap_component(doc, node, op):
    if not can_swap(doc, node):
        raise ValueError("Choose an editable component instance")
    name, tag, shared = library_entry(doc, op)
    if node.component == name:
        return finish(doc, [], [node.start])
    if not accepts(doc, node.parent, tag, tag in INTERACTIVE or subtree_interactive(doc, node)
                   or (shared is not None and subtree_interactive(doc, shared.parser.nodes[0]))):
        raise ValueError("The parent cannot safely accept this component")
    allowed = {"style", "title", "aria-label"}
    if (shared.tag if shared else name) == "Button":
        allowed.update(("variant", "size"))
    if tag == "img":
        allowed.add("alt")
    if tag in {"input", "textarea"}:
        allowed.add("placeholder")
    if shared is None:
        allowed.update(("class", "classname"))
    if any(attr.name not in allowed or bound(attr.value) for attr in node.attributes):
        raise ValueError("Target component cannot accept the original props")
    has_children = bool(node.children or mixed_text(doc, node))
    if has_children:
        container = slot_parent(doc, shared) if shared is not None else None
        if (shared is not None and container is None) or tag in VOID:
            raise ValueError("Target component has no children slot")
        if node.children:
            accepts_children = (
                all(accepts_child(container, child.tag) for child in node.children)
                if container is not None else tag in FLOW_CONTAINERS
            )
            if not accepts_children:
                raise ValueError("Target component cannot safely contain these elements")
        if mixed_text(doc, node) and container is not None and container.tag in {"ul", "ol", "dl"}:
            raise ValueError("Target slot requires structured children")
        if (tag in INTERACTIVE or interactive_ancestor(container)) and any(
            subtree_interactive(doc, child) for child in node.children
        ):
            raise ValueError("Cannot nest interactive controls")
    start = node.start + 1
    changes = [(start, start + len(node.component), name)]
    if node.end > node.open_end:
        start = node.end_start + 2
        changes.append((start, start + len(node.component), name))
    return finish(doc, changes, [node.start])


def extract(doc, op):
    """Plan an atomic extraction; the caller updates module and page imports."""
    primary, nodes = selection(doc, op)
    name = op.get("name")
    if (
        not isinstance(name, str) or not re.fullmatch(r"[A-Z][A-Za-z0-9]{0,79}", name)
        or name in RESERVED or name in definitions(doc)
    ):
        raise ValueError("Choose an unused PascalCase component name")
    slot = op.get("slot", False)
    if type(slot) is not bool:
        raise ValueError("Expected a children slot option")
    require(nodes, copy_reason, doc)
    start, end = contiguous(doc, nodes)
    original = doc.text[start:end]
    if len(nodes) > 1:
        if any(not can_group(doc, node) for node in nodes):
            raise ValueError("Choose sibling layers in a safe container")
        opening, children, closing = "<Div>", original, "</Div>"
        original = opening + children + closing
    else:
        node = primary
        if not can_extract(doc, node):
            raise ValueError("Choose a static visual primitive for extraction")
        opening = doc.text[node.start:node.open_end]
        if node.end == node.open_end:
            opening = opening[:-2] + ">"
            children, closing = "", f"</{node.component}>"
        else:
            children = doc.text[node.open_end:node.end_start]
            closing = doc.text[node.end_start:node.end]
        if slot and node.tag not in FLOW_CONTAINERS:
            raise ValueError("Choose a container to keep its children in a slot")
    caller = f"<{name} />"
    body = original
    if slot:
        body = opening + "<Slot />" + closing
        caller = f"<{name}>" + children + f"</{name}>"
    return splice(doc.text, [(start, end, caller)]), start, name, body


def edit(doc, op):
    kind = op.get("kind")
    if kind in {"style", "styles"}:
        return batch_styles(doc, op)
    if kind == "insert":
        return insert_component(doc, op, doc.node(op.get("id")))
    if kind == "swap":
        return swap_component(doc, doc.node(op.get("id")), op)
    primary, nodes = selection(doc, op)
    if kind == "copy":
        require(nodes, copy_reason, doc)
        return finish(doc, [], [node.start for node in nodes], nodes.index(primary))
    if kind == "duplicate":
        siblings(nodes)
        require(nodes, copy_reason, doc)
        content, offsets = content_ranges(doc, nodes)
        at = nodes[-1].end
        return finish(doc, [(at, at, content)], [at + offset for offset in offsets], nodes.index(primary))
    if kind in {"move", "paste"}:
        return transfer(doc, nodes, primary, doc.node(op.get("target")), op.get("position", "inside"), kind == "move")
    if kind == "delete":
        require(nodes, copy_reason, doc)
        changes = [(node.start, node.end, "") for node in nodes]
        parent = primary.parent
        offsets = [mapped(parent.start, changes)] if parent.identifier is not None else []
        return finish(doc, changes, offsets)
    if kind == "group" or kind == "wrap":
        if kind == "group" and len(nodes) < 2:
            raise ValueError("Select two or more sibling layers")
        if any(not can_group(doc, node) for node in nodes):
            raise ValueError("Choose contiguous static layers in a safe container")
        if op.get("tag", "Div") not in {"Div", "div"}:
            raise ValueError("Only an ordinary layout wrapper is supported")
        start, end = contiguous(doc, nodes)
        return finish(doc, [(start, end, "<Div>" + doc.text[start:end] + "</Div>")], [start])
    if kind == "ungroup":
        if any(not can_ungroup(doc, node) for node in nodes):
            raise ValueError("Choose a plain wrapper without props or protected content")
        changes = [(node.start, node.end, doc.text[node.open_end:node.end_start]) for node in nodes]
        offsets = [mapped(node.start, changes) + child.start - node.open_end
                   for node in nodes for child in node.children]
        return finish(doc, changes, offsets)
    raise ValueError("Unsupported React visual edit")

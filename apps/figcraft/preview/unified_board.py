"""Visual editing for imported JSX islands. Project code never runs in the host."""
import hashlib
import json
import math
from contextlib import contextmanager

from live_repo import MEASURE, REPO_PROPERTIES
from react_source import (COMPONENTS, MANIFEST, SHEET, TOKEN, JsxDocument, ReactEditor,
                          assemble, change_default, component_defaults, parse_page,
                          shared_rules, source_diff, update_css)
from unified_components import (COMPONENT_FILE, PRIMITIVES, SharedComponents, add_definition,
                                add_import, parse_fragment, write_page_import)
import text_runs
import unified_edit
import unified_files
from visual_edit import Conflict, Editor, MAX_FILE, digest, trim
from visual_source import splice


def packed(values):
    return json.dumps(values, ensure_ascii=False, separators=(",", ":")).encode()


def edited_document(raw, editing):
    """Return measured primitives carrying the actual owner IDs, never expanded ordinals."""
    expanded = raw.components.expand(raw.text, allow_slot=editing, parser=raw.parser)
    doc = JsxDocument(expanded.text)
    doc.defaults = raw.defaults
    for node in doc.parser.nodes:
        instance = expanded.instance(node.start)
        owner, offset = expanded.origin(node.start)
        if instance:
            owner, offset = None, instance[1]
        node.identifier = raw.starts.get(offset) if owner is None else None
    return doc


class BoardDocument(JsxDocument):
    # Image replacement is restricted to literal images already in this
    # project's resource manifest. Dynamic template bindings stay intact.
    images = ()

    def props(self, node):
        props = super().props(node)
        if node.component == "Img":
            attrs = node.attr("src")
            if len(attrs) == 1 and attrs[0].value in self.images:
                props["src"] = attrs[0].value
        return props

    def edit(self, op):
        if op.get("kind") == "prop" and op.get("name") == "src" and op.get("value") not in self.images:
            raise ValueError("Choose an image from this project")
        return super().edit(op)

    def style_info(self, node):
        # The document is immutable for this render. Description, capability
        # checks and batch editing can share the same CSS parse.
        if not hasattr(node, "_parsed_style"):
            node._parsed_style = super().style_info(node)
        return node._parsed_style

    def describe(self, identifier):
        node = self.node(identifier)
        meta = super().describe(identifier)
        meta.update(unified_edit.describe(self, node))
        if "src" in meta["props"]:
            meta["propOptions"] = {"src": list(self.images)}
        if node.component in self.components.definitions:
            meta.update(canEditShared=True, canSharedStyle=False, scope="instance")
        return meta


def valid_style_values(page, action):
    batches = action.get("edits") if action["kind"] == "styles" else [action]
    if not isinstance(batches, list) or not batches or len(batches) > 4096:
        raise ValueError("Choose layers to edit")
    entries = []
    for batch in batches:
        values = batch.get("values") if isinstance(batch, dict) else None
        if not isinstance(values, dict) or not values or len(values)>64:
            raise ValueError("Choose a style property")
        for key, value in values.items():
            if not isinstance(value, str) or len(value)>2048 or any(c in value for c in "<>{}"):
                raise ValueError("Use literal CSS property values")
            if value.strip():
                entries.append([key, value.strip().removesuffix("!important").strip()])
    if entries and not page.evaluate("pairs => pairs.every(([k,v])=>CSS.supports(k,v))", entries):
        raise ValueError("One of the selected CSS values is invalid")


class UnifiedEditor(ReactEditor):
    """One active board, optionally focused on a definition in the shared module."""
    def __init__(self, preview, source_id):
        super().__init__(preview, source_id)
        self.focus = None
        self.boards = {self.file: self.path}
        self.paths = (self.path, SHEET, COMPONENTS, COMPONENT_FILE)
        self.registry_cache = None
        self.selection = None
        self.visible_rows = {}
        self.expected_span = None

    def registry(self, module):
        if self.registry_cache is None or module != self.registry_cache[0]:
            self.registry_cache = (module, SharedComponents(module))
        return self.registry_cache[1]

    def snapshot(self):
        shell, css, _ = Editor.snapshot(self)
        if self.files.read_regular(MANIFEST) != self.project.marker or self.project.path(self.file) != self.path:
            raise Conflict("React project binding changed. Reopen the board.")
        css[self.file] = shell
        for name, path in self.boards.items():
            if self.project.path(name) != path:
                raise Conflict("React project binding changed. Reopen the board.")
            if name != self.file:
                css[name] = self.files.read(name)
        sources = [self.files.read_regular(p) for p in self.paths]
        if sum(map(len, sources)) > MAX_FILE:
            raise ValueError("Page and shared sources exceed the editor size limit")
        data = packed([s.decode() for s in sources])
        return data, css, digest(data, css)

    def differences(self, old, new):
        return [(name, a, b) for name, a, b in zip(self.paths, json.loads(old), json.loads(new)) if a != b]

    def commit(self, data):
        current, _, revision = self.snapshot()
        if self.revision != revision:
            raise Conflict("Source changed while drawing. Your edit was not written.")
        changes = self.differences(current, data)
        paths = {x[0] for x in changes}
        paired_pages = len(paths) == 2 and self.path in paths and paths <= set(self.boards.values())
        if not changes or (len(changes)>1 and not paired_pages and paths != {self.path, COMPONENT_FILE}):
            raise ValueError("Unexpected set of source changes")
        unified_files.commit(self, changes, revision)
        self.last_diff = "\n".join(source_diff(a, b, path) for path, a, b in changes)
        self.previous = data

    def read_rows(self):
        # A single JSON string avoids the Playwright protocol wrapping every
        # CSS value and every geometry coordinate in nested handle metadata.
        script = "input => JSON.stringify((" + MEASURE + ")(input))"
        measured = json.loads(self.view.page.evaluate(script, dict(keys=REPO_PROPERTIES, board=True)))
        self.body = measured["body"]
        self.token_names = measured["tokens"]
        self.measured_rows = measured["rows"]
        return self.measured_rows

    def measure(self, document):
        self.measured_rows = []
        try:
            nodes = super().measure(document)
            text_runs.attach(document, nodes, self.measured_rows)
            return nodes
        finally:
            self.measured_rows = []

    def prepare_board(self, data, css):
        page, sheet, module, shared, *other_pages = json.loads(data)
        registry = self.registry(shared)
        if self.focus:
            definition = registry.definitions.get(self.focus)
            if not definition:
                raise Conflict("The shared component was removed. Return to the board.")
            fragment = "<Page>" + definition.body + "</Page>"
            start = definition.start - len("<Page>")
            raw = BoardDocument(fragment, registry)
            source, code = COMPONENT_FILE, shared
        else:
            start, raw = parse_page(page, registry, BoardDocument)
            source, code = self.path, page
        raw.editing_shared = self.focus
        raw.images = tuple(sorted(name for name in self.files.files
                                  if (resource := self.files.resource_type(name)) and resource[0] == "image"))
        raw.defaults = component_defaults(module)[2]
        expanded = edited_document(raw, bool(self.focus))
        markup = assemble(css[self.file].decode(), expanded, sheet, True)
        return raw, markup, source, code, start, page, sheet

    def render(self, data, css):
        raw, markup, source, code, start, page, sheet = self.prepare_board(data, css)
        old_allowed = self.allowed
        if not raw.parser.nodes[0].children:
            self.allowed = set()
        try:
            _, result = self.render_document(raw, css, markup)
        finally:
            self.allowed = old_allowed
        if self.expected_span is not None:
            # Confirm the guard matched exactly one visible occurrence before
            # committing a conditional edit. The runtime may have changed.
            edited_id = raw.starts.get(self.expected_span)
            if not any(row["id"] == edited_id and len(row["rects"]) == 1 for row in result["nodes"]):
                raise Conflict("The bound label changed or became ambiguous. Reload and select it again.")
        library, swaps = unified_edit.library(raw)
        offset = code.count("\n", 0, start)
        for row in result["nodes"]:
            row["line"] += offset
            row["source"] = source
            if len(row["rects"]) > 1:
                row.update(canLayout=False, canMove=False,
                           reason="Repeated template. Change shared styling or select another source.")
        result.update(react=True, unified=True, source=source, reactSource=self.path,
                      reactSha256=hashlib.sha256(page.encode()).hexdigest(),
                      componentEditing=self.focus, tokens=dict(TOKEN.findall(sheet)), tokenNames=self.token_names,
                      library=library, swapLibrary=swaps, shared=shared_rules(sheet), body=self.body)
        self.start = start
        self.rendered = data
        return raw, result

    def check_targets(self, action):
        ids = action.get("ids", [])
        if not isinstance(ids, list):
            raise ValueError("Invalid selection")
        values = [*ids, action.get("id")]
        if "target" in action:
            values.append(action["target"])
        if action["kind"] == "styles":
            edits = action.get("edits")
            if not isinstance(edits, list) or any(not isinstance(e, dict) for e in edits):
                raise ValueError("Invalid style selection")
            values.extend(e.get("id") for e in edits)
        if any(type(n) is not int or n not in self.allowed for n in values):
            raise ValueError("Select a visible source layer")

    def change(self, action, data):
        kind = action["kind"]
        if kind in ("undo", "redo"):
            return Editor.change(self, action, data)
        if kind == "moveAcross":
            return self.move_across(action, data)
        self.check_targets(action)
        page, sheet, module, shared, *other_pages = json.loads(data)
        doc, key = self.document, action["id"]
        node = doc.node(key)
        if kind in ("shared", "token"):
            if kind == "shared" and node.component in doc.components.definitions:
                raise ValueError("Use Edit shared to change this definition")
            sheet = update_css(action, node, sheet, self.view.page)
            return packed([page, sheet, module, shared, *other_pages]), key
        if kind == "prop" and action.get("name") in ("default variant", "default size"):
            if not doc.button(node):
                raise ValueError("Choose a Button to edit its defaults")
            module = change_default(module, action["name"].removeprefix("default "), action.get("value"))
            return packed([page, sheet, module, shared, *other_pages]), key
        if kind in ("styles", "style"):
            valid_style_values(self.view.page, action)
        doc.edit_selection = None
        conditional = None
        if kind == "text" and "run" in action:
            fragment, conditional = text_runs.edit(doc, action)
            self.expected_span = conditional
            selected = key
        elif kind in ("prop", "text"):
            fragment, selected = doc.edit(action)
        elif kind == "extract":
            fragment, anchor, name, definition = unified_edit.extract(doc, action)
            shared = add_definition(shared, name, definition)
            selected = BoardDocument(fragment, self.registry(shared)).starts.get(anchor)
        else:
            fragment, selected = unified_edit.edit(doc, action)
        self.selection = doc.edit_selection
        if self.focus:
            definition = self.registry(shared).definitions[self.focus]
            if not fragment.startswith("<Page>") or not fragment.endswith("</Page>"):
                raise ValueError("A shared definition requires one root")
            body = fragment[6:-7]
            parsed = parse_fragment(body)
            if definition.slot != any(n.component=="Slot" for n in parsed.nodes):
                raise ValueError("Keep the existing slot in the definition")
            shared = splice(shared, [(definition.start, definition.end, body)])
            for name in sorted({n.component for n in parsed.nodes} & PRIMITIVES):
                shared = add_import(shared, name, "./index")
        else:
            page = splice(page, [(self.start, self.start + len(doc.text), fragment)])
            if conditional is not None:
                for component in ("ScIf", "Span"):
                    page = write_page_import(page, component)
            if kind in ("group", "wrap"):
                page = write_page_import(page, "Div")
            if kind in ("insert", "swap", "extract"):
                page = write_page_import(page, name if kind=="extract" else action.get("name"))
        return packed([page, sheet, module, shared, *other_pages]), selected

    @contextmanager
    def destination_editor(self, name):
        if self.focus or name == self.file or name not in self.files.boards:
            raise ValueError("Choose a different board in the linked project")
        old_file, old_size = self.view.file, self.view.size
        self.view.file, self.view.size = name, self.view.board_size(name)
        try:
            yield UnifiedEditor(self.view, self.marker.decode())
        finally:
            self.view.file, self.view.size = old_file, old_size

    def cross_data(self, data, editor):
        values = dict(zip(self.paths, json.loads(data)))
        return packed([values[path] for path in editor.paths])

    def move_across(self, action, data):
        self.check_targets({key: value for key, value in action.items() if key != "target"})
        if self.focus:
            raise ValueError("Return to the board before moving layers")
        name = action.get("targetBoard")
        if not isinstance(name, str):
            raise ValueError("Choose a destination board")
        doc = self.document
        primary, nodes = unified_edit.selection(doc, action)
        unified_edit.require(nodes, unified_edit.copy_reason, doc)
        rows = self.visible_rows
        if any(node.identifier not in rows or len(rows[node.identifier]["rects"]) != 1 for node in nodes):
            raise ValueError("Choose individually visible static layers")
        freeform = action.get("mode") == "freeform"
        if freeform:
            point = action.get("targetPoint")
            self.validate_point(point)
            origin = rows[primary.identifier]["rect"]
        content, offsets = unified_edit.content_ranges(doc, nodes)
        source_page, *rest = json.loads(data)
        removed = splice(doc.text, [(node.start, node.end, "") for node in nodes])
        revised = splice(source_page, [(self.start, self.start + len(doc.text), removed)])
        with self.destination_editor(name) as destination:
            original, css, revision = destination.snapshot()
            if self.cross_data(data, destination) != original:
                raise Conflict("The destination changed. Reload the boards.")
            if action.get("targetRevision", revision) != revision:
                raise Conflict("The destination changed. Reload before moving.")
            target_doc, measured = destination.render(original, css)
            if action.get("targetPoint") is not None:
                point = action["targetPoint"]
                self.validate_point(point)
                if not (0 <= point[0] <= self.view.size["width"] and 0 <= point[1] <= self.view.size["height"]):
                    raise ValueError("Drop within the destination board")
            target, position = ((target_doc.parser.nodes[0], "inside") if freeform
                                else self.cross_target(action, target_doc, measured))
            start, end, prefix, suffix, parent = unified_edit.placement(target_doc, target, position)
            for node in nodes:
                if not unified_edit.accepts(target_doc, parent, node.tag, unified_edit.subtree_interactive(doc, node)):
                    raise ValueError("The destination cannot safely accept this element")
            fragment = splice(target_doc.text, [(start, end, prefix + content + suffix)])
            candidate = target_doc.with_text(fragment)
            ids = [candidate.starts[start + len(prefix) + offset] for offset in offsets]
            if freeform:
                changes = []
                for node, identifier in zip(nodes, ids):
                    rect = rows[node.identifier]["rect"]
                    x, y = point[0] + rect[0] - origin[0], point[1] + rect[1] - origin[1]
                    changes.append(unified_edit.style_change(candidate, candidate.node(identifier), {
                        "position": "absolute", "left": f"{x:.2f}px", "top": f"{y:.2f}px",
                        "right": "auto", "bottom": "auto",
                    }))
                fragment = splice(fragment, changes)
            page = json.loads(original)[0]
            page = splice(page, [(destination.start, destination.start + len(target_doc.text), fragment)])
            # Only names physically used in the transferred JSX require imports.
            names = {item.component for item in doc.parser.nodes
                     if any(node.start <= item.start < node.end for node in nodes)}
            for component in sorted(names):
                page = write_page_import(page, component)
            result_data = [revised, *rest]
            result_data[self.paths.index(destination.path)] = page
            new = packed(result_data)
            dest_new = self.cross_data(new, destination)
            _, result = destination.render(dest_new, css)
            visible = {row["id"] for row in result["nodes"] if len(row["rects"]) == 1}
            if not set(ids) <= visible:
                raise ValueError("Moved elements must be visible at the destination")
            self.cross_result = dict(destinationBoard=name, destinationSelected=ids[nodes.index(primary)],
                                     destinationSelection=ids, destinationRevision=digest(dest_new, css))
        return new, None

    @staticmethod
    def validate_point(point):
        if (not isinstance(point, list) or len(point) != 2 or
                any(type(v) not in (float, int) or not math.isfinite(v) or abs(v) > 1e7 for v in point)):
            raise ValueError("Choose a valid destination point")

    @staticmethod
    def cross_target(action, doc, measured):
        visible = {row["id"]: row for row in measured["nodes"] if len(row["rects"]) == 1}
        point = action.get("targetPoint")
        if point is not None:
            UnifiedEditor.validate_point(point)
            x, y = point
            candidates = []
            for key, row in visible.items():
                left, top, width, height = row["rect"]
                if left <= x <= left + width and top <= y <= top + height:
                    depth = 0
                    ancestor = doc.node(key).parent
                    while ancestor is not None:
                        depth += 1
                        ancestor = ancestor.parent
                    candidates.append((-depth, width * height, key))
            for _, _, key in sorted(candidates):
                node = doc.node(key)
                row = visible[key]
                left, top, width, height = row["rect"]
                parent = visible.get(row.get("parent"), {})
                style = parent.get("computed", {})
                horizontal = (style.get("display") in ("flex", "inline-flex") and
                              style.get("flex-direction", "").startswith("row"))
                fraction = (x - left) / width if horizontal else (y - top) / height
                if horizontal and style.get("flex-direction") == "row-reverse":
                    fraction = 1 - fraction
                if unified_edit.can_insert(doc, node) and 0.2 < fraction < 0.8:
                    return node, "inside"
                if unified_edit.describe(doc, node)["canPlaceSibling"]:
                    return node, "before" if fraction < 0.5 else "after"
            return doc.parser.nodes[0], "inside"
        key = action.get("target")
        position = action.get("position", "inside")
        if key is None and position == "inside":
            return doc.parser.nodes[0], position
        if type(key) is not int or key not in visible:
            raise ValueError("Select a visible destination layer")
        return doc.node(key), position

    def enroll_destination(self, action):
        name = action.get("targetBoard")
        if not isinstance(name, str) or name == self.file or name not in self.files.boards or self.focus:
            raise ValueError("Choose a different board in the linked project")
        if name in self.boards:
            return action
        current, current_css, revision = self.snapshot()
        if revision != self.revision or action.get("revision") != revision:
            raise Conflict("Source changed. Reload before moving.")
        path = self.project.path(name)
        value = self.files.read_regular(path).decode()
        self.boards[name] = path
        self.paths = (*self.paths, path)
        expanded, expanded_css, revised = self.snapshot()
        if (json.loads(expanded) != [*json.loads(current), value] or
                any(expanded_css.get(name) != contents for name, contents in current_css.items())):
            raise Conflict("Source changed during destination capture. Reload.")
        for stack in (self.before, self.after):
            stack[:] = [(packed([*json.loads(data), value]), selected) for data, selected in stack]
            trim(stack)
        if self.previous is not None:
            self.previous = packed([*json.loads(self.previous), value])
        self.revision = revised
        return dict(action, revision=revised)

    def handle(self, action):
        kind = action["kind"]
        self.selection = None
        self.cross_result = {}
        self.expected_span = None
        previous_focus = self.focus
        switching = kind in ("editShared", "backToBoard")
        if switching:
            if action.get("revision") != self.revision or self.snapshot()[2] != self.revision:
                return dict(ok=False, conflict=True, error="Source changed. Reload before switching.")
            if kind == "editShared":
                self.check_targets(action)
                name = self.document.node(action["id"]).component
                if name not in self.document.components.definitions:
                    raise ValueError("Select an extracted shared component")
                self.focus = name
            else:
                self.focus = None
            action = {"kind": "reload"}
        old_state = (self.boards.copy(), self.paths, self.revision, self.before[:], self.after[:], self.previous)
        try:
            if kind == "moveAcross":
                action = self.enroll_destination(action)
            result = Editor.handle(self, action)
        except Conflict as error:
            result = dict(ok=False, conflict=True, error=str(error))
        except Exception:
            self.boards, self.paths, self.revision, self.before, self.after, self.previous = old_state
            self.focus = previous_focus
            raise
        self.expected_span = None
        if not result.get("ok"):
            self.boards, self.paths, self.revision, self.before, self.after, self.previous = old_state
            self.focus = previous_focus
        if result.get("ok") and not result.get("unchanged"):
            self.visible_rows = {row["id"]: row for row in result["nodes"]}
            if switching:
                self.before.clear()
                self.after.clear()
                result.update(undo=False, redo=False)
            if self.previous is not None and self.previous != self.rendered and action["kind"] in ("watch", "reload"):
                self.last_diff = "\n".join(source_diff(a,b,p) for p,a,b in self.differences(self.previous, self.rendered))
            self.previous = self.rendered
            result.update(self.cross_result)
            result["diff"] = self.last_diff
            result["selection"] = self.selection or ([result["selected"]] if result.get("selected") else [])
        return result

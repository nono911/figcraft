"""Three-way review of literal FigCraft JSX islands and flat CSS rules.

No module loading, filesystem access or evaluation. Offsets belong to the
destination snapshot. Approval IDs expire when any input changes.
"""
from bisect import bisect_left
from collections import Counter
from dataclasses import dataclass
import hashlib
import json
import re

from unified_components import END, MARKER, MAX_EXPANSION, PRIMITIVES, parse_fragment
from visual_source import declarations, splice


_FUNCTION = re.compile(r"(?m)^export (?:default )?function ([A-Z]\w*)\s*\(")
_RULE = re.compile(r'(?m)^[ \t]*(?:\.([A-Za-z_]\w*)|\[data-fc-component="(\w+)"\])\s*\{([^{}]*)\}')
_INTERACTIVE = {"Form", "Button", "Nav", "A", "Link", "TextInput", "Textarea",
                "Select", "Option", "Label", "ScIf", "ScFor", "Style"}
_COPY = {"H1", "H2", "H3", "H4", "Span", "P", "B", "Strong", "Em", "Small", "Div"}
_COLOR = {"color", "background-color", "background", "border-color", "fill", "stroke"}
_SPACE = {"gap", "column-gap", "row-gap", "border-radius", "padding",
          "padding-left", "padding-top", "padding-bottom", "padding-right"}


def _ranges(source):
    if len(source) > MAX_EXPANSION:
        raise ValueError("Source exceeds the review limit")
    markers = list(MARKER.finditer(source))
    functions = list(_FUNCTION.finditer(source))
    if not markers and not functions:
        for rule in _RULE.finditer(source):
            yield rule[1] or rule[2], *rule.span(3), True
        return
    seen = set()
    previous_end = 0
    if len(markers) != source.count(END):
        raise ValueError("Mismatched component boundaries")
    function_names = Counter(fn[1] for fn in functions)
    for marker in markers:
        end = source.find(END, marker.end())
        if end < 0 or marker.start() < previous_end or function_names[marker[1]] > 1:
            raise ValueError("Incomplete component boundary")
        previous_end = end + len(END)
        seen.add(marker[1])
        yield marker[1], marker.end(), end, False
    for fn in functions:
        if fn[1] in seen:
            continue
        # Unmarked exports are supported only for one literal return.
        body = re.compile(r"[^()]*\)\s*(?::\s*\w+\s*)?\{\s*return\s*\(?\s*(<.*?>)\s*\)?\s*;?\s*\}").match(source, fn.end())
        if body:
            yield fn[1], *body.span(1), False


def components(source: str) -> list[str]:
    return [name for name, *_ in _ranges(source)]


@dataclass(frozen=True)
class Field:
    value: str
    start: int
    end: int
    tag: str
    sensitive: bool


@dataclass
class Snapshot:
    shape: list
    fields: dict
    insert: dict
    remove: dict
    blocked: set


def _snapshot(source, component):
    matches = [entry for entry in _ranges(source) if entry[0] == component]
    if len(matches) != 1:
        raise ValueError("Expected a single matching component")
    _, start, end, css = matches[0]
    result = Snapshot([], {}, {}, {}, set())

    def styles(index, tag, lo, hi, sensitive):
        raw = source[lo:hi]
        prefix = " " if raw.rstrip().endswith(";") else "; " if raw.strip() else ""
        result.insert[index] = (hi, prefix, ";" if css else "")
        if sensitive or any(c in raw for c in "{}\\") or "/*" in raw:
            result.blocked.add(index)
        for item in declarations(raw):
            key = (index, "style", item.name)
            if key in result.fields:
                raise ValueError("Ambiguous duplicate CSS property")
            result.remove[key] = (lo + item.start, lo + item.end)
            a, b = lo + item.value_start, lo + item.value_end
            result.fields[key] = Field(source[a:b], a, b, tag, sensitive or
                                       any(c in raw for c in "{}\\") or "/*" in raw)

    if css:
        result.shape.append((component, None, "css"))
        styles(0, component, start, end, False)
        return result
    raw = source[start:end]
    start += len(raw) - len(raw.lstrip())
    nodes = parse_fragment(raw.strip()).nodes
    positions = {}
    sensitive = {}
    for i, node in enumerate(nodes):
        tag = node.component
        parent = positions.get(id(node.parent))
        positions[id(node)] = i
        sensitive[i] = (sensitive.get(parent, False) or tag in _INTERACTIVE
                        or tag not in PRIMITIVES or node.binding
                        or any(a.name.startswith("on") or a.name in {"href", "role", "action"}
                               for a in node.attributes))
        if sensitive[i]:
            result.blocked.add(i)
        # Text before and after a child is not interchangeable.
        children = [child.start for child in node.children]
        slots = tuple(bisect_left(children, a) for a, _ in node.texts)
        result.shape.append((tag, parent, slots))
        result.insert[i] = (start + node.start + 1 + len(tag), ' style="', '"')
        for attr in node.attributes:
            lo, hi = start + attr.value_start, start + attr.value_end
            if attr.name == "style":
                styles(i, tag, lo, hi, sensitive[i])
            else:
                result.fields[i, "attribute", attr.name] = Field(source[lo:hi], lo, hi, tag, True)
        for j, (a, b) in enumerate(node.texts):
            result.fields[i, "text", str(j)] = Field(
                source[start+a:start+b], start+a, start+b, tag,
                sensitive[i] or tag not in _COPY or bool(node.children))
    return result


def _valid(kind, prop, value):
    if kind == "text":
        return (0 < len(value) <= 500 and not re.search(r"[<>{}\x00-\x1f]", value)
                and not re.search(r"&(?!amp;|gt;|lt;|quot;|apos;|#39;)", value))
    if kind != "style":
        return False
    if prop in _COLOR:
        return bool(re.fullmatch(r"#[a-fA-F0-9]{3}(?:[a-fA-F0-9]{3})?|black|white|red|blue|green", value))
    if prop == "font-weight":
        return bool(re.fullmatch("[1-9]00|normal|bold", value))
    if prop in _SPACE or prop == "font-size":
        return bool(re.fullmatch(r"(?:[1-9]\d?px|0)", value)) and (prop != "font-size" or 10 <= int(value[:-2] or 0) <= 72)
    return False


def _edits(destination, selected):
    changes, added = [], {}
    for key, value in selected:
        field = destination.fields.get(key)
        if value is None and key in destination.remove:
            changes.append((*destination.remove[key], ""))
        elif field:
            changes.append((field.start, field.end, value))
        elif key[1] == "style":
            added.setdefault(key[0], []).append(f"{key[2]}: {value}")
        else:
            raise ValueError("Cannot project missing content")
    for index, entries in added.items():
        pos, prefix, suffix = destination.insert[index]
        changes.append((pos, pos, prefix + "; ".join(entries) + suffix))
    return changes


def project(design: str, code: str, component: str) -> str:
    """Project only validated production literals into a trusted design shell."""
    target, source = (_snapshot(s, component) for s in (design, code))
    if source.shape != target.shape:
        raise ValueError("Different component structures")
    selected = []
    for key in target.fields.keys() | source.fields.keys():
        field = source.fields.get(key)
        if field and target.fields.get(key) and field.value == target.fields[key].value:
            continue
        if not field and key in target.remove:
            selected.append((key, None))
            continue
        if not field or not _valid(*key[1:], field.value):
            raise ValueError("Production changes require a separate preview")
        selected.append((key, field.value))
    output = splice(design, _edits(target, sorted(selected)))
    updated = _snapshot(output, component)
    if updated.shape != source.shape or any(
        k not in updated.fields or updated.fields[k].value != field.value
        for k, field in source.fields.items()
    ) or updated.fields.keys() != source.fields.keys():
        raise ValueError("Could not verify the projected component")
    return output


def _resolve(key, decision, wanted, actual):
    if not isinstance(decision, dict):
        raise ValueError("Expected a conflict decision")
    choice = decision.get("choice")
    if choice in ("design", "code") and set(decision) == {"choice"}:
        return choice, wanted if choice == "design" else actual
    if choice == "manual" and set(decision) == {"choice", "value"}:
        value = decision["value"]
        if (not isinstance(value, str) or not value.strip() or value == actual
                or not _valid(*key[1:], value) or MARKER.search(value) or END in value):
            raise ValueError("Enter a supported literal different from production")
        return choice, value
    raise ValueError("Invalid conflict decision")


def _review(base, design, code, component, reach, decisions):
    if decisions is not None and not isinstance(decisions, dict):
        raise ValueError("Expected decisions keyed by review ID")
    pending = {} if decisions is None else decisions.copy()
    snapshots = [_snapshot(s, component) for s in (base, design, code)]
    old, new, current = snapshots
    token = hashlib.sha256(json.dumps([base, design, code, component], ensure_ascii=False).encode()).hexdigest()
    rows, edits = [], {}

    def row(key, label, values, allowed, reason):
        before, wanted, actual = values
        if wanted == actual:
            return
        code_only = before == wanted
        conflict = not code_only and actual != before
        identifier = hashlib.sha256(f"{token}:{key}".encode()).hexdigest()[:24]
        resolvable = conflict and allowed
        resolution, proposed = "", wanted
        if identifier in pending:
            if not resolvable:
                raise ValueError("Only supported literal conflicts can be resolved")
            resolution, proposed = _resolve(key, pending.pop(identifier), wanted, actual)
            conflict = False
            if resolution == "code":
                reason = "Keeping production. No edit will be applied."
            elif resolution == "manual":
                reason = "Review the manual literal before applying."
        elif resolvable:
            reason = "Both sides changed this field. Choose design, code or a manual value."
        elif conflict:
            reason = "Both sides changed this field. " + reason
        elif code_only:
            reason = "Production changed independently. Keep this value or review it in reverse."
        safe = allowed and not conflict and not code_only and proposed != actual
        risk = ("medium" if reach > 1 or key[1] == "text" or key[2] in _SPACE else "low") if safe else "high"
        rows.append(dict(id=identifier, field=list(key), label=label, before=before, design=wanted, code=actual,
                         kind=key[1], risk=risk, safe=safe, conflict=conflict,
                         resolvable=resolvable, resolution=resolution, proposed=proposed,
                         code_only=code_only, reason=reason))
        if safe:
            edits[identifier] = key, proposed

    def result():
        if pending:
            raise ValueError("Unknown or expired conflict decision")
        return rows, edits, current

    if not old.shape == new.shape == current.shape:
        def signature(snapshot):
            data = (snapshot.shape, [(k, f.value) for k, f in sorted(snapshot.fields.items())])
            return hashlib.sha256(repr(data).encode()).hexdigest()[:12]
        values = [f"{len(s.shape)} elements · " + signature(s) for s in snapshots]
        row((0, "structure", ""), "Component structure", values, False,
            "Review layout, child order and interaction changes in code.")
        return result()
    for key in sorted(set().union(*(s.fields for s in snapshots))):
        i, kind, prop = key
        fields = [s.fields.get(key) for s in snapshots]
        values = [f.value if f else None for f in fields]
        if values[1] == values[2]:
            continue
        label = f"{old.shape[i][0]} {i+1} · " + ("Text" if kind == "text" else prop)
        allowed = (fields[1] is not None and _valid(kind, prop, values[1])
                   and all(i not in s.blocked for s in snapshots)
                   and all(not f.sensitive for f in fields if f)
                   and (fields[2] is not None or kind == "style"))
        reason = ("Literal visual change" if allowed else
                  "Review layout, interactive content or unsupported values in code.")
        if reach > 1:
            reason += f" Shared by {reach} instances."
        row(key, label, values, allowed, reason)
    return result()


def analyze(base: str, design: str, code: str, component: str, reach: int = 1, decisions=None) -> list[dict]:
    return _review(base, design, code, component, reach, decisions)[0]


def apply(base: str, design: str, code: str, component: str, ids: list[str], decisions=None, *, onto_base=False) -> str:
    _, edits, current = _review(base, design, code, component, 1, decisions)
    if (not isinstance(ids, list) or not ids or any(type(i) is not str or i not in edits for i in ids)
            or len(ids) != len(set(ids))):
        raise ValueError("Review expired or selection includes unsafe changes")
    selected = [edits[i] for i in ids]
    # Record only the approved fields as possible future common ancestors.
    # Other main-only fields must never become proposed design reversions.
    if onto_base:
        code, current = base, _snapshot(base, component)
    return _verified_edit(code, component, current, selected)


def _verified_edit(code, component, current, selected):
    output = splice(code, _edits(current, selected))
    updated = _snapshot(output, component)
    expected = {k: f.value for k, f in current.fields.items()}
    expected.update(selected)
    if updated.shape != current.shape or {k: f.value for k, f in updated.fields.items()} != expected:
        raise ValueError("Could not verify the selected changes")
    return output


def update_draft(approved: str, draft: str, component: str, field: list,
                 design: str, code: str, undo=False) -> str:
    """Apply or undo a reviewed production literal using fresh draft offsets."""
    if (not all(isinstance(v, str) for v in (approved, draft, component, design, code))
            or not isinstance(field, list) or len(field) != 3
            or type(field[0]) is not int or not all(isinstance(v, str) for v in field[1:])
            or type(undo) is not bool or design == code):
        raise ValueError("Invalid draft update")
    key = tuple(field)
    for value in (design, code):
        if (not value.strip() or not _valid(*key[1:], value)
                or MARKER.search(value) or END in value):
            raise ValueError("Expected a supported visual literal")

    original = _snapshot(approved, component)
    current = original if draft == approved else _snapshot(draft, component)
    if original.shape != current.shape:
        raise ValueError("Draft structure has changed")
    for snapshot, expected in ((original, design), (current, code if undo else design)):
        literal = snapshot.fields.get(key)
        if (not literal or literal.sensitive or key[0] in snapshot.blocked
                or literal.value != expected):
            raise ValueError("Draft field has changed or cannot be edited")
    return _verified_edit(draft, component, current, [(key, design if undo else code)])


def can_update(approved, component, field, design, code) -> bool:
    try:
        update_draft(approved, approved, component, field, design, code)
    except ValueError:
        return False
    return True


def reconcile(base: str, design: str, code: str, component: str) -> str:
    """Advance only agreed literals. Unresolved differences keep their ancestor."""
    old, new, current = (_snapshot(s, component) for s in (base, design, code))
    if not old.shape == new.shape == current.shape:
        return base
    selected = []
    for key in sorted(old.fields.keys() | new.fields.keys()):
        before, wanted, actual = (s.fields.get(key) for s in (old, new, current))
        if wanted is None and actual is None and key in old.remove:
            selected.append((key, None))
        elif (wanted and actual and wanted.value == actual.value
              and (not before or wanted.value != before.value)
              and _valid(*key[1:], wanted.value)):
            selected.append((key, wanted.value))
    return splice(base, _edits(old, selected))

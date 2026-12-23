"""Match rendered text to source ranges in an imported React board.

Only the current document owns the edit table. Neither source offsets nor
expressions supplied by a client or the preview are trusted for a write.
"""
from collections import Counter, defaultdict
from dataclasses import dataclass
from html import unescape
import math
import re

from react_source import jsx_text, literal
from visual_source import bound, splice


# The export emits decimal brace entities in JSX text. Keep the spelling of
# the original token, including whitespace, in the fallback branch.
TOKEN = re.compile(r"(?:&#123;|\{){2}\s*([a-zA-Z_$][\w$]*(?:\.[a-zA-Z_$][\w$]*)*)\s*(?:&#125;|\}){2}")


@dataclass(frozen=True)
class Target:
    start: int
    end: int
    path: str
    text: str


def direct_ranges(node):
    # A value-specific edit splits a binding into a literal and a fallback.
    # Other records still render that fallback directly under the original
    # parent. Keep the range available when editing another list item.
    ranges = list(node.texts)
    for child in node.children:
        if child.component == "ScIf" and child.attr("data-fc-text-fallback"):
            ranges.extend(direct_ranges(child))
    return sorted(ranges)


def segments(doc, node):
    """Walk direct text only. Never edit the flattened text of descendants."""
    for start, end in direct_ranges(node):
        for match in TOKEN.finditer(doc.text, start, end):
            yield Target(start, match.start(), "", unescape(jsx_text(doc.text[start:match.start()])))
            yield Target(match.start(), match.end(), match[1], "")
            start = match.end()
        yield Target(start, end, "", unescape(jsx_text(doc.text[start:end])))


def valid_rect(rect):
    return (isinstance(rect, list) and len(rect) == 4
            and all(type(v) in (int, float) and math.isfinite(v) and abs(v) <= 1e7 for v in rect)
            and rect[2] > 0 and rect[3] > 0)


def can_compare(value):
    # The template equality grammar has no escaping for nested operators.
    return (0 < len(value) <= 2048 and not bound(value)
            and not any(x in value for x in ("==", "!=", "\n", "\r", "\0"))
            and ("'" not in value or '"' not in value))


def match_runs(doc, node, instances):
    if (node.unsafe or node.foreign or node.protected or node.has_comment
            or node.tag in {"svg", "math", "select", "textarea", "option"}
            or node.component in doc.components.definitions):
        return
    parts = [p for p in segments(doc, node) if p.path or p.text.strip()]
    if not parts or any(bound(p.text) for p in parts):
        return
    candidates = []
    for runs in instances:
        if len(parts) != len(runs):
            continue
        items = []
        for part, run in zip(parts, runs):
            value, rects = run.get("text"), run.get("rects")
            if (not isinstance(value, str) or bool(part.path) != run.get("dynamic")
                    or (not part.path and part.text.strip() != value.strip())):
                break
            if not rects or len(rects) > 512 or not all(map(valid_rect, rects)):
                continue
            if part.path:
                if not can_compare(value):
                    continue
                target = Target(part.start, part.end, part.path, value)
            else:
                raw = doc.text[part.start:part.end]
                target = Target(part.start + len(raw) - len(raw.lstrip()),
                                part.start + len(raw.rstrip()), "", part.text.strip())
            items.append((target, rects))
        else:
            candidates.extend(items)
    counts = Counter(target for target, _ in candidates)
    for target, rects in candidates:
        # Repeated bindings with identical values cannot be distinguished by
        # value. Never silently rename several records with one click.
        if not target.path or counts[target] == 1:
            yield target, rects


def attach(doc, nodes, measured):
    groups = defaultdict(list)
    for row in measured:
        if row.get("runs"):
            groups[row["id"]].append(row["runs"])
    doc.run_targets = {}
    for row in nodes:
        key = row["id"]
        if key not in groups:
            continue
        runs = []
        for target, rects in match_runs(doc, doc.node(key), groups[key]):
            index = len(runs)
            doc.run_targets[key, index] = target
            runs.append(dict(index=index, text=target.text, bound=bool(target.path), rects=rects))
        if runs:
            row["textRuns"] = runs


def edit(doc, action):
    key, index, value = action["id"], action["run"], action.get("value")
    if type(index) is not int or (key, index) not in doc.run_targets:
        raise ValueError("Select a visible text fragment")
    if not isinstance(value, str) or len(value) > 65536 or "\0" in value or bound(value):
        raise ValueError("Enter literal text without template expressions")
    target = doc.run_targets[key, index]
    if value == target.text:
        return doc.text, None
    replacement = literal(value)
    expected = None
    if target.path:
        # Preserve the original interpolation and data producer. The override
        # applies only to this occurrence when the observed value matches.
        quote = "'" if "'" not in target.text else '"'
        rhs = quote + target.text + quote
        path = target.path
        eq, ne = ("==", "!=") if re.fullmatch(r"-?\d+(?:\.\d+)?", target.text) else ("===", "!==")
        yes = literal("{{" + path + " " + eq + " " + rhs + "}}")
        no = literal("{{" + path + " " + ne + " " + rhs + "}}")
        original = doc.text[target.start:target.end]
        opening = f'<ScIf value="{yes}">'
        expected = target.start + len(opening)
        replacement = (f'{opening}<Span class="sc-interp">{replacement}</Span></ScIf>'
                       f'<ScIf value="{no}" data-fc-text-fallback="true">{original}</ScIf>')
    return splice(doc.text, [(target.start, target.end, replacement)]), expected

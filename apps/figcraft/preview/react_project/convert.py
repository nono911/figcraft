#!/usr/bin/env python3
"""Convert exported x-dc page trees to an editable React + TypeScript project.

Original HTML, asset and runtime files survive byte-for-byte as inputs.
The React build replaces each registered page's canvas, retaining its
original document shell and behavior script.
"""
from __future__ import annotations

import argparse
from collections import defaultdict
import html
import json
import re
import shutil
import sys
from html.parser import HTMLParser
from pathlib import Path

# The native converter starts Python in isolated mode. Import only from the
# installed preview helper directory, never from the selected workspace.
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from unified_components import (
    COMPONENT_FILE, EMPTY_MODULE, PRIMITIVES, SharedComponents, add_definition,
    parse_fragment, splice,
)

TEMPLATES = Path(__file__).resolve().parent / "templates"
VOID = frozenset("area base br col embed hr img input link meta param source track wbr".split())
NAMES = {"sc-if": "ScIf", "sc-for": "ScFor", "input": "TextInput"}
ATTRS = re.compile(r"""\s+([^\s=/>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?""")
START_TAG = re.compile(r"<([A-Za-z][\w-]*)\b")
CANVAS = re.compile(r"(<x-dc\b[^>]*>\s*<helmet\b[^>]*>.*?</helmet>)(.*?)</x-dc>", re.DOTALL)


def component(tag: str) -> str:
    return NAMES.get(tag.lower(), tag[0].upper() + tag[1:])


def jsx_escape(value: str) -> str:
    # Numeric whitespace avoids JSX's line folding, including newline
    # characters in textarea/style content.
    return (
        html.escape(value, quote=True)
        .replace("{", "&#123;")
        .replace("}", "&#125;")
        .replace("\r", "&#13;")
        .replace("\n", "&#10;")
        .replace("\t", "&#9;")
    )


class CanvasParser(HTMLParser):
    def __init__(self) -> None:
        super().__init__(convert_charrefs=False)
        self.parts: list[str] = []
        self.stack: list[tuple[str, str]] = []
        self.components: set[str] = {"Page"}

    def start(self, tag: str, attrs: list[tuple[str, str | None]], explicit_close: bool) -> None:
        raw = self.get_starttag_text()
        match = START_TAG.match(raw)
        assert match is not None
        name = component(match[1])
        self.components.add(name)
        self.parts.append(f"<{name}")
        original_attrs = list(ATTRS.finditer(raw, match.end()))
        if len(original_attrs) != len(attrs):
            raise ValueError(f"Could not preserve attribute spelling in {tag}")
        for original, (normalized, value) in zip(original_attrs, attrs):
            attr_name = original[1]
            if attr_name.lower() != normalized:
                raise ValueError(f"Mismatched attribute {attr_name} in {tag}")
            if not re.fullmatch(r"[A-Za-z_][\w-]*", attr_name):
                raise ValueError(f"Cannot express attribute {attr_name} in static JSX")
            # JSX quoted attributes support literal braces.
            value = normalized if value is None else value
            escaped = jsx_escape(value).replace("&#123;", "{").replace("&#125;", "}")
            self.parts.append(f' {attr_name}="{escaped}"')
        if explicit_close or tag in VOID:
            self.parts.append(" />")
        else:
            self.parts.append(">")
            self.stack.append((tag, name))

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        self.start(tag, attrs, False)

    def handle_startendtag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        self.start(tag, attrs, True)

    def handle_endtag(self, tag: str) -> None:
        if not any(open_tag == tag for open_tag, _ in self.stack):
            raise ValueError(f"Unbalanced source template: closing {tag}")
        # HTML implicitly closes descendants when an enclosing element
        # closes. Make those end tags explicit in the JSX tree.
        while self.stack[-1][0] != tag:
            _, implicit = self.stack.pop()
            self.parts.append(f"</{implicit}>")
        _, name = self.stack.pop()
        self.parts.append(f"</{name}>")

    def handle_data(self, data: str) -> None:
        self.parts.append(jsx_escape(data))
        # Keep the export's original inter-tag line boundaries readable.
        # The entity above preserves the newline that JSX would otherwise
        # drop. This second, source-only newline is discarded by JSX.
        if "\n" in data and not data.strip():
            self.parts.append("\n")

    def handle_entityref(self, name: str) -> None:
        self.parts.append(jsx_escape(html.unescape(f"&{name};")))

    def handle_charref(self, name: str) -> None:
        self.parts.append(jsx_escape(html.unescape(f"&#{name};")))

    def finish(self) -> str:
        self.close()
        if self.stack:
            raise ValueError(f"Unclosed source template component: {self.stack[-1][0]}")
        return "".join(self.parts)


def page_fragment(source: Path) -> tuple[str, set[str]]:
    match = CANVAS.search(source.read_bytes().decode("utf-8"))
    if match is None:
        raise ValueError(f"{source.name} does not have an x-dc canvas with a helmet")
    parser = CanvasParser()
    parser.feed(match[2])
    return f"<Page>{parser.finish()}</Page>", parser.components


def write_page(destination: Path, fragment: str, components, shared=()) -> None:
    imports = ", ".join(sorted(components))
    all_shared = ", ".join(sorted(shared))
    shared_import = f'import {{ {all_shared} }} from "../components/shared";\n' if all_shared else ""
    destination.write_text(
        f'import type {{ ReactElement }} from "react";\n'
        f'import {{ {imports} }} from "../components";\n'
        f"{shared_import}\n"
        "export default function Board(): ReactElement {\n"
        "  return (\n"
        "    /* @canvas */\n"
        f"    {fragment}\n"
        "    /* @endcanvas */\n"
        "  );\n"
        "}\n",
        encoding="utf-8",
    )


def convert_page(source: Path, destination: Path) -> None:
    write_page(destination, *page_fragment(source))


SHARED_LIMIT = 64


def extract_shared(fragments: dict[str, str]):
    """Factor exact, static, noninteractive subtrees shared by distinct pages.

    Keep the larger or more frequently repeated subtrees where ranges overlap.
    The final literal expansion must match every original island exactly.
    """
    candidates = defaultdict(list)
    for page, fragment in fragments.items():
        parser = parse_fragment(fragment)
        for node in parser.nodes:
            if (node.component in {"Page", "ScIf", "ScFor", "Style"}
                    or node.scope or node.foreign or node.subtree_binding
                    or node.subtree_unsafe or node.subtree_interactive
                    or not node.children or node.end - node.start < 250):
                continue
            body = fragment[node.start:node.end]
            candidates[body].append((page, node.start, node.end, node.component))
    eligible = [(body, occurrences) for body, occurrences in candidates.items()
                if len({row[0] for row in occurrences}) > 1]
    eligible.sort(key=lambda item: (-len(item[0]) * (len(item[1]) - 1), item[0]))
    edits = defaultdict(list)
    names = defaultdict(int)
    module = EMPTY_MODULE
    selected = []
    for body, occurrences in eligible:
        available = [(page, start, end, tag) for page, start, end, tag in occurrences
                     if not any(start < b and a < end for a, b, _ in edits[page])]
        if len({row[0] for row in available}) < 2:
            continue
        tag = available[0][3]
        label = {"Svg": "Icon", "Div": "Panel", "Span": "Label", "P": "Text",
                 "Ol": "List", "Ul": "List", "Dl": "List"}.get(tag, tag)
        names[label] += 1
        name = f"Shared{label}{names[label]:02}"
        module = add_definition(module, name, body)
        selected.append({"name": name, "tag": tag, "slot": False,
                         "occurrences": sorted(row[0] for row in available)})
        for page, start, end, _ in available:
            edits[page].append((start, end, f"<{name} />"))
        if len(selected) >= SHARED_LIMIT:
            break
    registry = SharedComponents(module)
    compressed = {page: splice(fragment, edits.get(page, [])) for page, fragment in fragments.items()}
    for page, fragment in compressed.items():
        if registry.expand(fragment).text != fragments[page]:
            raise ValueError(f"Shared component extraction changed the JSX for {page}")
    return compressed, module, selected


def write_json(path: Path, data) -> None:
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def write_project_metadata(source, output, pages, selected):
    meta = output / ".figcraft"
    meta.mkdir()
    canvas = {}
    for name in ("canvas.json", ".figcraft-import.json"):
        path = source / name
        if path.is_file():
            canvas.update(json.loads(path.read_text(encoding="utf-8")))
    canvas.setdefault("artboards", [])
    canvas.setdefault("pages", [])
    # Native import reports an artboard count alongside its detailed frames.
    # Save those bindings by board while retaining the native identifiers.
    if isinstance(canvas["artboards"], int):
        canvas["artboardCount"] = canvas["artboards"]
        canvas["artboards"] = canvas.get("frames", [])
    if not isinstance(canvas["artboards"], list):
        raise ValueError("Expected a canvas artboard list")
    write_json(meta / "canvas.json", canvas)
    board_data = defaultdict(list)
    for board in canvas["artboards"]:
        if isinstance(board, dict) and isinstance(board.get("file"), str):
            board_data[board["file"]].append(board)
    mapping = {"version": 1, "pages": {}}
    identity = source / ".figcraft-code-preview-id"
    if identity.is_file():
        mapping["sourceId"] = identity.read_text(encoding="utf-8").strip()
    for page in pages:
        mapping["pages"][page] = {
            "source": "src/pages/" + page.removesuffix(".dc.html") + ".tsx",
            "shell": page,
            "artboards": board_data[page],
            "components": [row["name"] for row in selected if page in row["occurrences"]],
        }
    write_json(meta / "mapping.json", mapping)
    write_json(meta / "components.json", {"version": 1, "source": COMPONENT_FILE,
                                           "components": selected})


def write_tokens(source: Path, destination: Path) -> None:
    # The exporter already resolves typed token data to CSS declarations.
    # Reuse its exact values (fonts, shadows, spacing, colors, etc.).
    match = re.search(
        r"<style data-dc-design-system-vars>\s*@layer\s*\{\s*:root\s*\{([^{}]*)\}",
        source.read_bytes().decode("utf-8"),
    )
    if match is None:
        declarations = ""
    else:
        declarations = "".join(
            f"  {value.strip()};\n" for value in match[1].split(";") if value.strip()
        )
    styles = (TEMPLATES / "src/styles/variants.css").read_text(encoding="utf-8")
    destination.write_text(f":root {{\n{declarations}}}\n\n{styles}", encoding="utf-8")


def convert(source: Path, output: Path, requested: list[str], *, unified: bool = True) -> None:
    if source.is_symlink():
        raise ValueError("Source folder must not be a symbolic link")
    if output.exists() or output.is_symlink():
        raise ValueError("Output folder must not exist")
    source, output = source.resolve(), output.resolve()
    if not source.is_dir():
        raise ValueError("Source folder does not exist")
    if output.exists():
        raise ValueError("Output folder must not exist")
    if source in output.parents:
        raise ValueError("Output cannot be created within the source")
    all_pages = sorted(p.name for p in source.glob("*.dc.html") if p.is_file())
    if any(not re.fullmatch(r"[A-Za-z0-9_-]+\.dc\.html", name) for name in all_pages):
        raise ValueError("Page names may contain only ASCII letters, digits, hyphens and underscores")
    pages = sorted(set(requested)) if requested else all_pages
    if not pages or not set(pages).issubset(all_pages):
        raise ValueError("Requested pages must be existing .dc.html files")
    generated_roots = (
        "src", "package.json", "package-lock.json", "tsconfig.json",
        ".figcraft-react.json", ".figcraft", "dist", ".build", "node_modules",
    )
    if any((source / name).exists() for name in generated_roots):
        raise ValueError("An original source file conflicts with a generated project path")
    resources = []
    for path in source.rglob("*"):
        if path.is_symlink():
            raise ValueError("Symbolic links are not supported in project sources")
        if path.is_file():
            relative = path.relative_to(source).as_posix()
            if relative != ".figcraft-import.json":
                resources.append(relative)
        elif not path.is_dir():
            raise ValueError("Project sources must contain regular files and directories only")
    resources.sort()
    shutil.copytree(source, output, ignore=lambda directory, names: {".figcraft-import.json"}
                    if Path(directory) == source else set())
    try:
        shutil.copytree(TEMPLATES, output, dirs_exist_ok=True)
        (output / "src/styles/variants.css").unlink()
        pages_dir = output / "src/pages"
        pages_dir.mkdir()
        source_fragments = {filename: page_fragment(source / filename) for filename in pages}
        selected = []
        if unified:
            compressed, module, selected = extract_shared({name: row[0] for name, row in source_fragments.items()})
            (output / COMPONENT_FILE).write_text(module, encoding="utf-8")
            write_project_metadata(source, output, pages, selected)
        imports, entries = [], []
        for index, filename in enumerate(pages):
            stem = filename.removesuffix(".dc.html")
            destination = pages_dir / f"{stem}.tsx"
            if unified:
                write_page(destination, compressed[filename], PRIMITIVES, (row["name"] for row in selected))
            else:
                write_page(destination, *source_fragments[filename])
            imports.append(f'import Board{index} from {json.dumps(f"./pages/{stem}")};')
            entries.append(f"  [{json.dumps(filename)}, Board{index}],")
        (output / "src/pageIndex.ts").write_text(
            'import type { ComponentType } from "react";\n'
            + "\n".join(imports)
            + "\n\nexport const pages: ReadonlyArray<readonly [string, ComponentType]> = [\n"
            + "\n".join(entries)
            + "\n];\n",
            encoding="utf-8",
        )
        write_tokens(source / pages[0], output / "src/styles/tokens.css")
        manifest = {"version": 1, "pages": pages, "originalFiles": resources}
        if unified:
            manifest.update(unified=True, mapping=".figcraft/mapping.json", canvas=".figcraft/canvas.json",
                            components=".figcraft/components.json")
        write_json(output / ".figcraft-react.json", manifest)
    except BaseException:
        shutil.rmtree(output)
        raise


def main() -> None:
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("source", type=Path)
    cli.add_argument("output", type=Path)
    cli.add_argument("pages", nargs="*")
    cli.add_argument("--legacy", action="store_true", help="Create a project without shared component extraction.")
    args = cli.parse_args()
    convert(args.source, args.output, args.pages, unified=not args.legacy)
    print(f"Created React project with {len(args.pages) or len(list(args.source.glob('*.dc.html')))} JSX pages")


if __name__ == "__main__":
    main()

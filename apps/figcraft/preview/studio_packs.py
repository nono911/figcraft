"""Build a private catalog from user-supplied Open Design style data.

The importer supports only local Markdown labels and literal CSS custom property
values. No supplied instructions, executable templates, fonts or assets are copied
or run. The catalog is intended for opt-in local reference use, outside the repo.
Source labels and token values carry provenance; the descriptions and curated
reference entries below are original FigCraft descriptions.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import tempfile


MAX_FILE = 256 * 1024
MAX_ITEMS = 256
ID = re.compile(r"[a-z0-9][a-z0-9-]{0,63}\Z")
LABEL = re.compile(r"[A-Za-z0-9][A-Za-z0-9 /&+._'-]{0,75}\Z")
HEX = re.compile(r"#[0-9a-fA-F]{6}\Z")
NUMBER = re.compile(r"-?\d{1,5}(?:\.\d{1,4})?(?:px|em|rem|ms|s|%)?\Z")
FONT = re.compile(r'''(?:[A-Za-z0-9][A-Za-z0-9 -]*|"[A-Za-z0-9][A-Za-z0-9 -]*"|'[A-Za-z0-9][A-Za-z0-9 -]*')(?:,\s*(?:[A-Za-z0-9][A-Za-z0-9 -]*|"[A-Za-z0-9][A-Za-z0-9 -]*"|'[A-Za-z0-9][A-Za-z0-9 -]*')){0,8}\Z''')
RGBA = re.compile(r"rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})(?:\s*,\s*(0(?:\.\d+)?|1(?:\.0+)?|\.\d+))?\s*\)\Z")
COLOR_KEYS = frozenset({"bg", "surface", "surface-warm", "fg", "fg-2", "muted", "meta", "border", "border-soft", "accent", "accent-on", "accent-hover", "accent-active", "success", "warn", "danger"})
FONT_KEYS = frozenset({"font-display", "font-body", "font-mono"})
MEASURE = re.compile(r"(?:text-(?:xs|sm|base|lg|xl|[2345]xl)|space-\d{1,2}|leading-(?:body|tight)|tracking-display|radius-(?:sm|md|lg|pill)|section-y-(?:desktop|tablet|phone)|container-(?:max|gutter-(?:desktop|tablet|phone))|motion-(?:fast|base))\Z")

# Original summaries; these are reference types, not copied skill instructions.
SKILLS = {
    "design-brief": ("Project brief", "Define audience, goals and design constraints before building.", ["planning", "requirements"]),
    "design-consultation": ("Design consultation", "Explore design directions and explain visual trade-offs.", ["planning", "exploration"]),
    "design-review": ("Design critique", "Review hierarchy, alignment, legibility and visual consistency.", ["review", "accessibility"]),
    "color-expert": ("Color planning", "Create appropriate palette roles and check contrast.", ["color", "accessibility"]),
    "brandkit": ("Brand foundations", "Plan a coherent type, palette and identity system.", ["brand", "typography"]),
    "canvas-design": ("Graphic composition", "Arrange image, type and visual elements for still graphics.", ["poster", "composition"]),
    "frontend-design": ("Interface composition", "Plan polished, implementable interfaces for the web.", ["web", "interface"]),
    "platform-design": ("Platform patterns", "Adapt interaction hierarchy to the selected device context.", ["mobile", "interface"]),
    "web-design-guidelines": ("Web usability", "Audit everyday interaction and accessibility patterns.", ["web", "review"]),
    "minimalist-skill": ("Minimal composition", "Use spacing, restrained details and strong type hierarchy.", ["minimal", "composition"]),
    "brutalist-skill": ("Expressive composition", "Explore bold type, high contrast and geometric structure.", ["brutalism", "composition"]),
    "poster-hero": ("Poster planning", "Arrange hero artwork and headline in a single visual.", ["poster", "marketing"]),
    "d3-visualization": ("Data graphics", "Plan readable graphic encodings for quantitative information.", ["data", "visualization"]),
    "imagegen-frontend-mobile": ("Mobile visual exploration", "Develop a visual concept for a phone-sized interface.", ["mobile", "imagery"]),
    "imagegen-frontend-web": ("Web visual exploration", "Develop visual concepts suited to a desktop or responsive page.", ["web", "imagery"]),
    "impeccable-design-polish": ("Visual refinement", "Review interface rhythm, surface detail and spacing.", ["review", "interface"]),
}
TEMPLATES = {
    "dashboard": ("Analytics dashboard", "A frame for metrics, charts and activity modules.", ["dashboard", "data"]),
    "kanban-board": ("Workflow board", "A frame for tasks grouped by workflow stage.", ["dashboard", "productivity"]),
    "mobile-app": ("Mobile interface", "A compact app screen with primary navigation and actions.", ["mobile", "interface"]),
    "mobile-onboarding": ("Mobile onboarding", "A focused introduction sequence with a forward action.", ["mobile", "onboarding"]),
    "saas-landing": ("Product landing", "An opening product message with benefit sections and action.", ["web", "marketing"]),
    "pricing-page": ("Pricing page", "A comparison layout for plans, features and purchase choices.", ["web", "commerce"]),
    "waitlist-page": ("Waitlist page", "A single product proposition with a signup action.", ["web", "marketing"]),
    "docs-page": ("Documentation page", "Reference content with navigation and structured reading areas.", ["web", "documentation"]),
    "blog-post": ("Article", "Long-form reading layout with headline, media and prose.", ["editorial", "web"]),
    "magazine-poster": ("Editorial poster", "Expressive cover-style typography and imagery.", ["editorial", "poster"]),
    "image-poster": ("Image poster", "Large artwork with concise headline and supporting text.", ["poster", "imagery"]),
    "social-carousel": ("Social carousel", "A short sequence of coordinated informational cards.", ["social", "marketing"]),
    "simple-deck": ("Presentation deck", "Slides for a concise narrative with room for illustrations.", ["presentation", "editorial"]),
    "wireframe-sketch": ("Wireframe", "Low-detail screen structure for early interaction planning.", ["interface", "planning"]),
}


def read_data(path):
    """Read only regular, bounded, non-symlink files."""
    try:
        if not stat.S_ISREG(path.lstat().st_mode):
            return None
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as stream:
            if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
                return None
            data = stream.read(MAX_FILE + 1)
        if len(data) > MAX_FILE:
            return None
        return data.decode("utf-8")
    except (OSError, UnicodeError):
        return None


def regular_directory(path):
    return path.is_dir() and not path.is_symlink()


def safe_value(name, value):
    if len(value) > 180:
        return None
    if name in COLOR_KEYS:
        if HEX.fullmatch(value):
            return value.lower()
        rgb = RGBA.fullmatch(value)
        if rgb and all(0 <= int(channel) <= 255 for channel in rgb.groups()[:3]):
            return value
    if name in FONT_KEYS and FONT.fullmatch(value):
        return value
    if MEASURE.fullmatch(name) and NUMBER.fullmatch(value):
        magnitude = float(re.match(r"-?\d+(?:\.\d+)?", value).group())
        if -1 <= magnitude <= 10000 and (magnitude >= 0 or name == "tracking-display"):
            return value
    return None


def parse_tokens(css):
    css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
    match = re.search(r"(?:^|\n)\s*:root\s*\{([^{}]*)\}", css)
    if not match:
        return {}
    result = {}
    for declaration in match.group(1).split(";"):
        key, separator, value = declaration.partition(":")
        key = key.strip()
        if separator and key.startswith("--"):
            name = key[2:]
            safe = safe_value(name, value.strip())
            if safe is not None:
                result[name] = safe
    return result


def metadata(markdown, item_id):
    title = item_id.replace("-", " ").title()
    category = ""
    styles = []
    for line in markdown.splitlines()[:160]:
        if line.startswith("# "):
            candidate = line[2:].removeprefix("Design System Inspired by ").strip()
            if LABEL.fullmatch(candidate):
                title = candidate
        if line.startswith("> Category:"):
            candidate = line.partition(":")[2].strip()
            if LABEL.fullmatch(candidate):
                category = candidate
        if line.startswith("- **Visual style:**"):
            styles = [tag.lower() for part in line.partition("**Visual style:**")[2].split(",")[:12]
                      if LABEL.fullmatch(tag := part.strip()) and len(tag) <= 32]
    return title, category, styles


def source_details(paths, texts, source_license):
    return {"source": "User-supplied local Open Design directory", "license": source_license,
            "files": [str(path) for path in paths],
            "sha256": {str(path): hashlib.sha256(data.encode("utf-8")).hexdigest()
                       for path, data in zip(paths, texts)}}


def system_entry(source, folder, source_license):
    markdown = read_data(folder / "DESIGN.md")
    css = read_data(folder / "tokens.css")
    if markdown is None or css is None:
        return None
    tokens = parse_tokens(css)
    if not HEX.fullmatch(tokens.get("bg", "")):
        return None
    background = [int(tokens["bg"][i:i + 2], 16) for i in (1, 3, 5)]
    translucent = {}
    for key, value in tokens.items():
        color = RGBA.fullmatch(value) if key in COLOR_KEYS else None
        if color:
            # The preview uses solid colors. Composite translucent literals over the imported canvas.
            red, green, blue, alpha = color.groups()
            opacity = float(alpha) if alpha is not None else 1.0
            channels = [round(int(channel) * opacity + base * (1 - opacity))
                        for channel, base in zip((red, green, blue), background)]
            translucent[key] = value
            tokens[key] = "#" + "".join(f"{channel:02x}" for channel in channels)
    if any(not HEX.fullmatch(tokens.get(key, "")) for key in ("fg", "accent")):
        return None
    title, category, styles = metadata(markdown, folder.name)
    colors = list(dict.fromkeys(tokens[key] for key in (
        "bg", "surface", "surface-warm", "fg", "accent", "muted", "border", "success", "warn", "danger"
    ) if key in tokens and HEX.fullmatch(tokens[key])))
    typography = {role: tokens[name].split(",")[0].strip("\"' ") for role, name in (
        ("display", "font-display"), ("body", "font-body"), ("mono", "font-mono")
    ) if name in tokens}
    spacing = sorted({float(value[:-2]) for name, value in tokens.items()
                      if name.startswith("space-") and value.endswith("px") and float(value[:-2]) >= 0})
    background = tokens["bg"][1:]
    rgb = [int(background[i:i+2], 16) for i in (0, 2, 4)]
    tone = "light" if sum(c * weight for c, weight in zip(rgb, (.2126, .7152, .0722))) >= 128 else "dark"
    tags = list(dict.fromkeys([folder.name, category.lower(), tone, *styles]))
    tags = [tag for tag in tags if tag]
    style_phrase = ", ".join(styles[:5]) if styles else folder.name.replace("-", " ")
    description = f"{tone.capitalize()} palette with {style_phrase} styling and {typography.get('display', 'flexible')} display typography."
    imagery = "Use original imagery adapted to the composition and palette."
    if any(tag in styles for tag in ("editorial", "artistic")):
        imagery = "Favor cohesive photographic or illustrated storytelling with deliberate cropping."
    elif any(tag in styles for tag in ("minimal", "clean")):
        imagery = "Use selective imagery and allow generous negative space."
    paths = [folder.relative_to(source) / name for name in ("DESIGN.md", "tokens.css")]
    return {"id": folder.name, "title": title, "description": description, "category": category,
            "colors": colors, "tokens": tokens, "translucent_colors": translucent,
            "typography": typography, "spacing": spacing,
            "imagery": imagery, "tags": tags, "provenance": source_details(paths, [markdown, css], source_license)}


def reference_entries(source, directory, references, source_license):
    root = source / directory
    if not regular_directory(root):
        return []
    return [{"id": item_id, "title": title, "description": description, "tags": tags,
             "provenance": {"source": "Local Open Design directory name; original summary",
                            "license": source_license, "files": [f"{directory}/{item_id}"]},
             "mode": "reference-metadata"}
            for item_id, (title, description, tags) in references.items()
            if regular_directory(root / item_id)]


def build_catalog(source):
    source = source.resolve(strict=True)
    root = source / "design-systems"
    if not regular_directory(root):
        raise ValueError("Expected a regular local design-systems directory")
    license_text = read_data(source / "LICENSE") or ""
    source_license = "Repository declares Apache-2.0; individual entries may have other rights" if "Apache License" in license_text[:300] and "Version 2.0" in license_text[:300] else "Unverified source license"
    entries = []
    skipped = []
    candidates = []
    for directory in root.iterdir():
        if ID.fullmatch(directory.name) and regular_directory(directory):
            candidates.append(directory)
            if len(candidates) > MAX_ITEMS:
                raise ValueError("Design system directory exceeds catalog limit")
    for folder in sorted(candidates):
        entry = system_entry(source, folder, source_license)
        if entry:
            entries.append(entry)
        else:
            skipped.append(folder.name)
    if not entries:
        raise ValueError("No usable systems with safe literal background, foreground and accent tokens")
    return {"schema_version": 1, "scope": "private-local-reference", "systems": entries,
            "skills": reference_entries(source, "skills", SKILLS, source_license),
            "templates": reference_entries(source, "design-templates", TEMPLATES, source_license),
            "skipped_systems": skipped,
            "usage": "Local reference data only. Review the source rights before redistributing or publishing imported material."}


def import_catalog(source, destination):
    source = source.resolve(strict=True)
    destination = destination.resolve()
    if destination == source or source in destination.parents:
        raise ValueError("Catalog destination must be outside the input directory")
    catalog = build_catalog(source)
    destination.mkdir(parents=True, exist_ok=True)
    output = destination / "catalog.json"
    # Atomically publish a complete local catalog, never partially replace a previous import.
    fd, temporary = tempfile.mkstemp(prefix=".catalog-", suffix=".json", dir=destination)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as stream:
            json.dump(catalog, stream, ensure_ascii=False, indent=2)
            stream.write("\n")
        os.replace(temporary, output)
    finally:
        Path(temporary).unlink(missing_ok=True)
    return catalog


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    try:
        catalog = import_catalog(args.source, args.destination)
    except (OSError, ValueError) as error:
        parser.exit(1, f"Import failed: {error}\n")
    print(f"Imported {len(catalog['systems'])} systems, {len(catalog['skills'])} skill references, "
          f"{len(catalog['templates'])} template references; skipped {len(catalog['skipped_systems'])} systems.")


if __name__ == "__main__":
    main()

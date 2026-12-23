#!/usr/bin/env python3
"""Build a private, offline snapshot from the operator's installed skills.

This is a personal packaging input. Do not distribute the generated local
directory. The normal application distribution uses the original fallback
guidance instead. No installed skill code is copied or executed.
"""

import argparse
import hashlib
import json
import re
import shutil
import tempfile
from pathlib import Path


# Include only design-related sections of the installed Markdown. References
# are explicit so a skill update cannot introduce an arbitrary file traversal.
SKILL_SOURCES = {
    "minimalist-ui": {"SKILL.md": r"Typographic Architecture|Color Palette|Component Specifications|Bento Box|Primary Call|Table|Navigation"},
    "ui-ux-pro-max": {"SKILL.md": r"Quick Reference|Pre-Delivery|Common Rules|Accessibility|Touch & Interaction|Style Selection|Layout & Responsive|Typography & Color|Forms & Feedback|Navigation Patterns|Charts & Data|Visual Quality|Interaction|Contrast|Layout & Spacing|Icons & Visual Elements"},
    "design-taste-frontend": {"SKILL.md": r"BRIEF INFERENCE|signals first|Anti-Default|DIALS|Dial Inference|Use-Case Presets|Dials Drive|DESIGN SYSTEM MAP|aesthetic, not a system|Typography|Color Calibration|Layout Diversification|Materiality|Interactive UI States|Data & Form|Layout Discipline|Image & Visual|Content Density|Quotes|Theme Lock|Reduced Motion|DIAL DEFINITIONS|DESIGN_VARIANCE|MOTION_INTENSITY|VISUAL_DENSITY|AI TELLS|Visual & CSS|Layout & Spacing|Content & Data|REFERENCE VOCABULARY|Hero Paradigms|Navigation & Menus|Layout & Grids|Cards & Containers|Galleries|Micro-Interactions|Redesign|Audit Before|Preservation Rules|Modernisation Levers|FINAL PRE-FLIGHT"},
    "high-end-visual-design": {"SKILL.md": r"ABSOLUTE ZERO|Vibe & Texture|Layout Archetypes|HAPTIC|Nested Architecture|Island.*Button|Spatial Rhythm|MOTION CHOREOGRAPHY|Fluid Island|Magnetic Button|Scroll Interpolation|PERFORMANCE GUARDRAILS|PRE-OUTPUT CHECKLIST"},
    "frontend-design": {"SKILL.md": r"Ground your designs|Design principles|Process: plan|Restraint and self-critique|writing in design"},
    "gpt-taste": {"SKILL.md": r"AIDA|HERO ARCHITECTURE|GAPLESS BENTO|MOTION & HOVER|COMPONENT ARSENAL|CONTENT, ASSETS"},
    "stitch-design-taste": {"SKILL.md": r"Define the Atmosphere|Map the Color Palette|Establish Typography|Define the Hero|Describe Component|Define Layout|Define Responsive|Encode Motion|List Anti-Patterns|Best Practices|Common Pitfalls", "DESIGN.md": r".*"},
    "unslop": {"references/core-contract.md": r".*", "references/edit-library.md": r".*", "references/fact-preservation.md": r".*", "references/rubric.md": r".*", "presets/crisp-human.md": r".*"},
    "brandkit": {"SKILL.md": r"REFERENCE STYLE DNA|CORE PRINCIPLE|BRAND STRATEGY|LOGO GENERATION|LOGO CONCEPT|Monogram|Product Action|Metaphor Fusion|Negative Space|Construction Geometry|BOARD COMPOSITION|PANEL SYSTEM|Logo Cover|Logo Construction|Digital Application|Brand Essence|Color System|Typography|Physical Application|Image Direction|System Detail|VISUAL MODES|Dark Developer|Dark Product|Dark Nature|Dark Security|Light Editorial|Luxury|Voice / Communication|Cultural|PREMIUM DETAIL|TEXT RULES|TAGLINE STYLE|MOCKUP DIRECTION|COLOR DISCIPLINE|ANTI-GENERIC RULES"},
    "design-system": {"SKILL.md": r"Token Architecture|Three-Layer Structure|Component Spec Pattern|Best Practices|Slide Requirements", "references/token-architecture.md": r".*", "references/primitive-tokens.md": r".*", "references/semantic-tokens.md": r".*", "references/component-tokens.md": r".*", "references/component-specs.md": r".*", "references/states-and-variants.md": r".*"},
    "imagegen-frontend-web": {"SKILL.md": r"HERO COMPOSITION|Brief-to-direction|Theme Paradigm|Background Character|Typography Character|Hero Architecture|Section System|Signature Component|Motion-Implied|Composition Anchor|Background Mode|CTA Variation|Hero Scale|Concept Spine|Second-Read|HERO MINIMALISM|Headline Rule|Typography Execution|Graphic Restraint|CREATIVITY ESCALATION|IMAGE-FIRST|ANTI-AI-SLOP|slop|TYPOGRAPHY-FIRST|SECTION RHYTHM|COMPONENT EXECUTION|Masonry|Card Deck|Accordion|Bento|Polaroid|Editorial Layout|Panel Stack|Rhythm Lines|DENSITY & SPACING|COLOR & MATERIAL|Palette Discipline|Background-image|Gradient Discipline|Materiality|IMAGE / MEDIA|CONSISTENCY RULE|Cross-section|CTA specificity|Image variety|Data-viz|Cultural / tonal|Mobile-implied|Conversion focus|Composition variety"},
    "imagegen-frontend-mobile": {"SKILL.md": r"PLATFORM MODE|iOS-native|Android-native|Cross-platform|APP DESIGN BIBLE|MULTI-SCREEN CONSISTENCY|LOGICAL FLOW|ONBOARDING|FIRST SCREEN|SAFE AREA|NAVIGATION|CLEAN LAYOUT|CREATIVE IMAGE|BACKGROUND TEXTURE|IMAGE-BEHIND-TEXT|CREATIVE ASSET|ICONOGRAPHY|ANTI-AI-TELLS|AI tells|UI clutter|Theme Paradigm|Typography Character|Structure Bias|Image Art Direction|Texture / Surface|Palette Logic|Signature Component|Decorative Asset|Motion-Implied|COLOR PALETTE|NON-GENERICITY|NOT ALWAYS SIMPLE|IMAGE SYSTEM|MEDIA FRAME|TEXT RULE|READABILITY|TYPOGRAPHY RULE|SPACING AND DENSITY|Fintech|Health / Fitness|Productivity|Social|Commerce|Wellness|QUALITY CHECK"},
    "figcraft-design": {"SKILL.md": r"Decide what the screen|Resolve the design kit|Build and evaluate|Paired designs", "references/art-direction.md": r".*", "references/critique.md": r".*", "references/directions.md": r".*", "references/kit-editorial.md": r".*", "references/kit-learnspace.md": r".*", "references/kit-operations.md": r".*", "references/studio14/Taste.md": r".*", "kits/studio-controls/Guidelines.md": r".*"},
}

UI_CATALOG_FILES = (
    "products.csv", "colors.csv", "ui-reasoning.csv", "styles.csv",
    "typography.csv", "ux-guidelines.csv", "charts.csv", "icons.csv",
    "landing.csv", "app-interface.csv", "motion.csv", "google-fonts.csv",
    "catalog-summary.json", "data-provenance.json", "google-font-licenses.json",
)

COMMAND = re.compile(
    r"(?:^\s*(?:\$\s|(?:python3?|node|npm|npx|pnpm|yarn|bash|sh|curl|git|pip3?)\s)"
    r"|`(?:python3?|node|npm|npx|pnpm|yarn|bash|sh|curl|git|pip3?)\s"
    r"|(?:\.py|\.cjs|\.sh)`|https?://[^\s]+\.(?:git|zip)\b)", re.I | re.M,
)


def sections(text, headings, source):
    """Return substantive sections, omitting fenced code and CLI paragraphs."""
    heading_re = re.compile(headings, re.I)
    lines = text.splitlines()
    if lines and lines[0] == "---":
        end = next((i for i, line in enumerate(lines[1:], 1) if line == "---"), 0)
        lines = lines[end + 1:]
    blocks = []
    heading, body, fence = Path(source).stem, [], None

    def flush():
        if not heading_re.search(heading):
            return
        paragraphs = [p.strip() for p in re.split(r"\n\s*\n", "\n".join(body))]
        prose = "\n\n".join(p for p in paragraphs if p and not COMMAND.search(p))
        if len(prose) >= 35:
            blocks.append({"source": source, "heading": heading, "text": prose})

    for line in lines:
        marker = re.match(r"^\s*(`{3,}|~{3,})", line)
        if marker:
            if fence is None:
                fence = marker.group(1)[0]
            elif marker.group(1)[0] == fence:
                fence = None
            continue
        if fence:
            continue
        match = re.match(r"^#{1,6}\s+(.+?)\s*$", line)
        if match:
            flush()
            heading, body = match.group(1), []
        elif line.strip() != "---":
            body.append(line)
    flush()
    return blocks


def file_hash(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def pack(preview, sources):
    destination = preview / "studio17"
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".local-", dir=destination) as temp:
        snapshot = Path(temp)
        library = {"version": 1, "skills": {}}
        for skill, documents in SKILL_SOURCES.items():
            source_root = sources / skill
            info_file = source_root / "SKILL.md"
            if not info_file.is_file():
                continue
            raw = info_file.read_text(encoding="utf-8")
            license_line = re.search(r"^license:\s*(.*)$", raw, re.M)
            entry = {
                "license": license_line.group(1) if license_line else "Unspecified; private local use only.",
                "files": {}, "sections": [],
            }
            for source, headings in documents.items():
                path = source_root / source
                if path.is_file():
                    entry["sections"].extend(sections(path.read_text(encoding="utf-8"), headings, source))
                    entry["files"][source] = file_hash(path)
            entry["files"]["SKILL.md"] = file_hash(info_file)
            for name in ("LICENSE", "LICENSE.txt", "LICENSE.md", "NOTICE"):
                path = source_root / name
                if path.is_file():
                    target = snapshot / skill / name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(path, target)
                    entry["files"][name] = file_hash(path)
            if skill == "ui-ux-pro-max":
                for name in UI_CATALOG_FILES:
                    path = source_root / "data" / name
                    if path.is_file():
                        target = snapshot / skill / "data" / name
                        target.parent.mkdir(parents=True, exist_ok=True)
                        shutil.copyfile(path, target)
                        entry["files"][f"data/{name}"] = file_hash(path)
            if entry["sections"]:
                library["skills"][skill] = entry
        (snapshot / "library.json").write_text(json.dumps(library, ensure_ascii=False), encoding="utf-8")
        local = destination / "local"
        # Only replace the generated snapshot, never the original skill files.
        if local.exists():
            if local.is_symlink() or not (local / "library.json").is_file():
                raise ValueError("Refusing to replace a directory without a Studio skills manifest")
            shutil.rmtree(local)
        snapshot.rename(local)
    return library


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("preview", type=Path)
    parser.add_argument("--sources", type=Path, default=Path.home() / ".agents" / "skills")
    args = parser.parse_args()
    library = pack(args.preview, args.sources)
    print(json.dumps({"embedded": list(library["skills"]), "missing": list(SKILL_SOURCES.keys() - library["skills"].keys())}))


if __name__ == "__main__":
    main()

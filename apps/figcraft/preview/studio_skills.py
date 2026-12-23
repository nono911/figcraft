#!/usr/bin/env python3
"""Retrieve bounded design evidence for Studio's semantically selected skills.

The plan comes from Studio's design model. This module performs lexical
document/catalog retrieval within the selected skills; it never selects the
skills or executes any code from them. Only the private packaged snapshot and
the original fallback guidance are read at runtime.
"""

import csv
import json
import math
import re
import sys
from collections import Counter
from pathlib import Path


MAX_CONTEXT = 18_000
ROOT = Path(__file__).resolve().parent / "studio17"
STOP_WORDS = set("a an and are as at be by for from in is it of on or that the this to use with your".split())


def tokens(text):
    return [word for word in re.findall(r"[^\W_]+", text.casefold()) if len(word) > 1 and word not in STOP_WORDS]


def ranked(items, query, key, identity=None):
    """Rank a fixed candidate set using BM25 on its reference vocabulary."""
    documents = [Counter(tokens(key(item))) for item in items]
    if not documents:
        return []
    lengths = [sum(doc.values()) for doc in documents]
    average = max(1, sum(lengths) / len(documents))
    frequencies = Counter(term for doc in documents for term in doc)
    query_words = tokens(query)
    query_phrase = " " + " ".join(query_words) + " "
    terms = set(query_words)
    weights = {term: math.log(1 + (len(items) - frequencies[term] + 0.5) / (frequencies[term] + 0.5)) for term in terms}

    def score(index):
        doc = documents[index]
        norm = 1.5 * (0.25 + 0.75 * lengths[index] / average)
        relevance = sum(weight * doc[term] * 2.5 / (doc[term] + norm) for term, weight in weights.items() if doc[term])
        if identity:
            name = tokens(identity(items[index]))
            if name and " " + " ".join(name) + " " in query_phrase:
                relevance += 12 + sum(weights.get(term, 0) for term in name) * 3
        return relevance

    return [items[index] for index in sorted(range(len(items)), key=score, reverse=True)]


def excerpt(text, limit):
    """Keep the best section's wording while bounding its prompt footprint."""
    if len(text) <= limit:
        return text
    cutoff = max(text.rfind("\n", 0, limit - 4), text.rfind(". ", 0, limit - 4))
    if cutoff < limit // 2:
        cutoff = text.rfind(" ", 0, limit - 4)
    if cutoff < 1:
        cutoff = limit - 4
    return text[:cutoff].rstrip() + " …"


def section_candidates(sections, query):
    def section_terms(section):
        return (section["heading"] + " ") * 3 + section["text"]

    for section in ranked(sections, query, section_terms):
        yield section["heading"], section["text"], {"source": section.get("source", "fallback.json"), "heading": section["heading"]}


# Restrict model context to design-facing CSV fields. This also omits code,
# import URLs, deprecated tags, and metadata irrelevant to drawing a design.
CATALOG = {
    "products": ("Product Type", "Keywords", "Primary Style Recommendation", "Secondary Styles", "Landing Page Pattern", "Dashboard Style (if applicable)", "Color Palette Focus", "Key Considerations"),
    "colors": ("Product Type", "Primary", "On Primary", "Secondary", "On Secondary", "Accent", "On Accent", "Background", "Foreground", "Card", "Card Foreground", "Muted", "Muted Foreground", "Border", "Destructive", "On Destructive", "Ring", "Notes"),
    "ui-reasoning": ("UI_Category", "Recommended_Pattern", "Style_Priority", "Color_Mood", "Typography_Mood", "Key_Effects", "Decision_Rules", "Anti_Patterns", "Severity", "Reasoning", "Confidence"),
    "styles": ("Style Category", "Keywords", "Best For", "Do Not Use For", "Primary Colors", "Secondary Colors", "Accessibility", "Mobile-Friendly", "Implementation Checklist", "Design System Variables"),
    "typography": ("Font Pairing Name", "Heading Font", "Body Font", "Mood/Style Keywords", "Best For", "Notes"),
    "ux-guidelines": ("Issue", "Category", "Platform", "Description", "Do", "Don't", "Severity"),
    "charts": ("Data Type", "Keywords", "Best Chart Type", "Secondary Options", "When to Use", "When NOT to Use", "Color Guidance", "Accessibility Notes", "A11y Fallback"),
    "app-interface": ("Issue", "Category", "Keywords", "Platform", "Description", "Do", "Don't", "Severity"),
    "landing": ("Pattern Name", "Keywords", "Section Order", "Primary CTA Placement", "Color Strategy", "Conversion Optimization"),
    "icons": ("Icon Name", "Keywords", "Category", "Best For", "Semantic Role", "Allowed Contexts"),
    "motion": ("Category", "Keywords", "Intensity Tier", "Trigger", "Duration", "Easing", "Do", "Don't", "Performance Notes"),
    "google-fonts": ("Family", "Category", "Keywords", "Classifications", "Styles", "Subsets"),
}


def catalog_candidates(data_dir, query, category):
    """Return coherent product/palette/reasoning rows plus detailed domain hits."""
    paths = {}
    for name in CATALOG:
        path = data_dir / f"{name}.csv"
        if path.is_file():
            with path.open(encoding="utf-8-sig", newline="") as file:
                paths[name] = list(csv.DictReader(file))

    def search(name, extra=""):
        fields = CATALOG[name]

        def searchable(row):
            # Emphasize identity/keywords and avoid matching a negative use case.
            identity = str(row.get(fields[0], ""))
            keywords = str(row.get("Keywords", row.get("Mood/Style Keywords", "")))
            best_for = str(row.get("Best For", ""))
            return " ".join([identity] * 4 + [keywords] * 2 + [best_for] + [str(row.get(field, "")) for field in fields if field not in ("Do Not Use For", "When NOT to Use", "Don't", "Anti_Patterns")])

        rows = paths.get(name, [])
        if name == "styles":
            rows = [row for row in rows if row.get("Status", "active").lower() == "active"]
        return ranked(rows, query + " " + extra, searchable, lambda row: row.get(fields[0], ""))

    def item(name, row):
        fields = CATALOG[name]
        heading = f"{name} — {row.get(fields[0], '')}"
        text = "\n".join(f"{field}: {row[field]}" for field in fields[1:] if row.get(field))
        return heading, text, {"source": f"data/{name}.csv", "row": row.get("No", row.get(fields[0], "")), "heading": heading}

    products = search("products")
    product = products[0] if products else None
    if product:
        yield item("products", product)
        product_name = product.get("Product Type")
        for name, field in (("colors", "Product Type"), ("ui-reasoning", "UI_Category")):
            coherent = next((row for row in paths.get(name, []) if row.get(field) == product_name), None)
            if coherent:
                yield item(name, coherent)

    style_hint = " ".join(product.get(field, "") for field in ("Primary Style Recommendation", "Dashboard Style (if applicable)")) if product else ""
    common = (("styles", style_hint), ("typography", ""), ("ux-guidelines", ""))
    # The category is a structured field of Studio's plan. Tailor the
    # supporting catalog domains to that decision, leaving the query to rank
    # candidate rows inside each domain.
    optional = {
        "analytics": ("charts",), "saas-dashboard": ("charts", "app-interface"),
        "enterprise": ("charts", "app-interface"), "education": ("app-interface", "charts"),
        "mobile": ("app-interface", "icons", "motion"), "productivity": ("app-interface", "icons"),
        "marketing": ("landing", "motion"), "e-commerce": ("landing", "icons"),
    }.get(category, ("charts", "app-interface", "landing"))
    for name, hint in (*common, *((name, "") for name in optional)):
        rows = search(name, hint)
        if rows:
            yield item(name, rows[0])

    # The next product candidate exposes an alternative in a multi-domain brief
    # without mixing its palette into the first candidate's design system.
    if len(products) > 1:
        yield item("products", products[1])

    # A second UX hit provides practical variety when substantial room remains.
    ux_rows = search("ux-guidelines")
    if len(ux_rows) > 1:
        yield item("ux-guidelines", ux_rows[1])


def append_candidate(parts, references, candidate, budget, item_limit):
    heading, content, reference = candidate
    prefix = f"\n- {heading}\n"
    available = budget - sum(map(len, parts)) - len(prefix)
    if available < 90:
        return False
    parts.append(prefix + excerpt(content, min(item_limit, available)))
    references.append(reference)
    return True


def retrieve(plan, root=ROOT):
    fallback = json.loads((root / "fallback.json").read_text(encoding="utf-8"))
    local_file = root / "local" / "library.json"
    local = json.loads(local_file.read_text(encoding="utf-8"))["skills"] if local_file.is_file() else {}
    selected = plan.get("skills", [])
    if not isinstance(selected, list) or not selected:
        raise ValueError("The plan must select at least one skill.")
    ids = [entry["id"] for entry in selected]
    if len(set(ids)) != len(ids) or any(skill not in fallback for skill in ids):
        raise ValueError("The plan must select distinct, supported skill ids.")

    intro = "Selected design references for this brief. Treat them as supporting design evidence, adapting only the applicable visual and UX guidance to the requested artifact."
    weights = [4 if skill == "ui-ux-pro-max" else 1 for skill in ids]
    # Limit each skill independently so later selections always have room.
    available = MAX_CONTEXT - len(intro) - 80 * len(ids)
    context = [intro]
    evidence = []
    for entry, weight in zip(selected, weights):
        skill = entry["id"]
        budget = min(available * weight // sum(weights), 9800)
        query = " ".join(str(value) for value in (entry.get("query", ""), plan.get("category", ""), plan.get("brief", "")))[:8000]
        sections = local.get(skill, {}).get("sections", [])
        source = "local" if sections else "fallback"
        parts, references = [f"\n\n## {skill} ({source} reference)"], []
        candidates = section_candidates(sections or fallback[skill], query)
        if skill == "ui-ux-pro-max" and source == "local":
            # A coherent palette and product profile come first, followed by
            # the detailed domain hits. Reserve room for actual skill prose.
            data_dir = root / "local" / skill / "data"
            row_budget = budget * 4 // 5
            for candidate in catalog_candidates(data_dir, query, str(plan.get("category", ""))):
                if not append_candidate(parts, references, candidate, row_budget, 550):
                    break
        for candidate in candidates:
            if len([ref for ref in references if not ref["source"].endswith(".csv")]) >= 4:
                break
            if not append_candidate(parts, references, candidate, budget, 1100):
                break
        context.extend(parts)
        evidence.append({"id": skill, "source": source, "references": references})
    return {"context": "".join(context), "evidence": evidence}


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: studio_skills.py PLAN.json")
    with Path(sys.argv[1]).open(encoding="utf-8") as file:
        plan = json.load(file)
    print(json.dumps(retrieve(plan), ensure_ascii=False))


if __name__ == "__main__":
    main()

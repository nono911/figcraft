"""Anonymous responsive studies, peer-only ballots and component synthesis."""
from copy import deepcopy
import json
from random import SystemRandom

import studio16 as ui
import studio_skills
import studio_visual as visual

LENSES = [
    ('ui-ux-pro-max', 'Prioritize the next task, touch targets and accessibility. Lead with actionable content and compact rows, using an 8+4 split.'),
    ('minimalist-ui', 'Use restraint and generous breathing room. A wide editorial heading followed by simple flat sections with clear dividers.'),
    ('high-end-visual-design', 'Lead with a large immersive feature or a sculpted data visualization. Art-direct materials and contrast, then a triplet.'),
    ('design-taste-frontend', 'Avoid predictable UI. Use a distinctive asymmetric 5+7 composition, purposeful density and surprising reading order.'),
    ('frontend-design', 'Build an original identity tied to the audience and context. Use a vertical desktop rail and a 9+3 lead.'),
]
IDS = range(len(LENSES))


def read(root, name):
    return json.loads((root / name).read_text())


def save(root, name, data):
    with (root / name).open('x') as out:
        json.dump(data, out, ensure_ascii=False)


def panel(plan):
    rng = SystemRandom()
    # Domain retrieval and visual assignments serve different purposes.
    # In particular, asking a catalog for “touch targets” biases it towards
    # assistive products even for an ordinary management dashboard.
    queries = {v['id']: v['query'] for v in plan.get('skills', [])}
    people = []
    for i, (skill, assignment) in enumerate(LENSES):
        query = queries.get(skill, plan['category'] if skill == 'ui-ux-pro-max' else assignment)
        info = studio_skills.retrieve(dict(plan, skills=[dict(id=skill, query=query)]))
        order = [j for j in IDS if j != i]
        rng.shuffle(order)
        people.append(dict(skill=skill, assignment=assignment, order=order,
                           lens=info['context'], evidence=info['evidence']))
    return people


def prepare(data, category):
    # Study geometry is bounded by the same renderer as the ordinary Studio path.
    study = data['studies'][0]
    data['category'] = category
    data['brand'] = str(data.get('brand') or category.title())[:96]
    study['name'] = 'Responsive study'
    study['direction'] = 'anonymous'
    if study.get('type') not in ui.TYPES:
        study['type'] = 'modern'
    if not isinstance(study.get('palette'), dict):
        study['palette'] = {}
    if not isinstance(study.get('nav'), list):
        study['nav'] = []
    for block in study['blocks']:
        if block.get('kind') not in visual.KINDS or (
                block['kind'] in ('photo', 'split') and block.get('photo') not in tuple(visual.PHOTOS)):
            block['kind'] = 'narrative'
        for key in ('items', 'values'):
            if not isinstance(block.get(key), list):
                block[key] = []
    return visual.parse(json.dumps(data), category, count=1)


def sheet(browser, data):
    study = data['studies'][0]
    markup = visual.document(data, study)
    screens = [ui.capture(browser, markup, w, h, screenshot_type='jpeg') for w, h in ((1280, 1130), (390, 1190))]
    return ui.sheet(browser, data, study, screens)


def tally(people, ballots):
    if len(people) != len(IDS) or len(ballots) != len(IDS):
        raise ValueError('Five independent reviews required')
    totals = [[0] * 5 for _ in IDS]
    votes = [0 for _ in IDS]
    winners = []
    for i, person in enumerate(people):
        order = person['order']
        rows = ballots[i]['scores']
        if sorted(order) != [j for j in IDS if j != i] or len(rows) != len(order):
            raise ValueError('Invalid candidate list')
        for j, row in zip(order, rows):
            if len(row) != 5 or any(type(n) is not int or not 0 <= n <= 10 for n in row):
                raise ValueError('Invalid scores')
            totals[j] = [a + b for a, b in zip(totals[j], row)]
        overall = [row[0] for row in rows]
        if overall.count(max(overall)) != 1:
            raise ValueError('Each reviewer must choose one peer')
        winner = order[overall.index(max(overall))]
        votes[winner] += 1
        winners.append(winner)
    scores = [[n / (len(IDS)-1) for n in row] for row in totals]
    best = max(IDS, key=lambda j: (votes[j], totals[j][0], sum(totals[j][1:])))
    return dict(winner=best, votes=votes, peerChoices=winners, averages=scores,
                columns=['overall', 'layout', 'typography', 'palette', 'action'])


class NoContribution(ValueError):
    """The jury could not form a distinct alternative."""


def mix(studies, result):
    best = result['winner']
    scores = result['averages']

    def ranked(col):
        return sorted(IDS, key=lambda j: (scores[j][col], j == best, scores[j][0]), reverse=True)

    sources = {'layout': ranked(1)[0], 'type': ranked(2)[0], 'palette': ranked(3)[0]}
    layout = sources['layout']
    merged = deepcopy(studies[layout])
    merged['name'] = 'Studio blend'
    merged['direction'] = 'jury-blend'
    for key in ('type', 'palette'):
        merged[key] = studies[sources[key]][key]
    # Keep brand vocabulary and navigation from the overall winner.
    if studies[best]['nav']:
        merged['nav'] = studies[best]['nav']
        sources['nav'] = best
    # Keep the layout grid while adopting one compatible peer module.
    # An identical title or primary action anchors its semantics. Never splice
    # partial field lists, photos or numeric data from unrelated modules.
    component = None
    for j in ranked(4):
        if j == layout:
            continue
        matches = []
        for di, dst in enumerate(merged['blocks']):
            for si, src in enumerate(studies[j]['blocks']):
                same_action = bool(dst.get('action')) and dst.get('action') == src.get('action')
                same_title = bool(dst.get('title')) and dst.get('title') == src.get('title')
                if not (same_action or same_title) or (dst.get('action') and not src.get('action')):
                    continue
                if dst['kind'] != src['kind'] and not (
                        {src['kind'], dst['kind']} <= {'headline','narrative','photo','split'}
                        and same_action and same_title and dst['span'] >= 6):
                    continue
                if dst['kind'] in ('form','list','tags','trend','metric') and not same_title:
                    continue
                module = dict(src, span=dst['span'], order=dst.get('order', di + 1))
                if dst.get('tone') != 'accent' and module.get('tone') == 'accent':
                    module['tone'] = dst.get('tone', 'plain')
                if visual.module(module, di) == visual.module(dst, di):
                    continue
                weight = (same_action + same_title, bool(src.get('action')), bool(src.get('photo')))
                matches.append((weight, di, si, module))
        if matches:
            _, di, si, module = max(matches, key=lambda v: v[0])
            merged['blocks'][di] = module
            sources['component'] = j
            component = dict(layoutSlot=di, sourceSlot=si, source=j, kind=module['kind'])
            break
    # If every preferred contribution is visually identical, mix in the
    # highest-rated distinct surface treatment instead of copying the winner.
    if not any(merged.get(k) != studies[layout].get(k) for k in ('type','palette','nav','blocks')):
        for key, col in [('palette',3),('type',2),('radius',1),('gap',1)]:
            alt = next((j for j in ranked(col) if key in studies[j] and studies[j][key] != merged.get(key)), None)
            if alt is not None:
                merged[key] = studies[alt][key]
                sources[key] = alt
                break
        else:
            raise NoContribution('No distinct contribution available')
    action = ranked(4)[0]
    return dict(result, study=merged, sources=sources, component=component, actionReference=action,
                actionExamples=[b for b in studies[action]['blocks'] if b.get('action')][:3])


def finalists(browser, entries, result, winner_png):
    """Render both with anonymous captions. Styling alone is ineligible."""
    studies = [entry['studies'][0] for entry in entries]
    winner = result['winner']
    fallback = dict(result, study=studies[winner], sources={'layout': winner},
                    component=None, eligible=False)
    try:
        blend = mix(studies, result)
    except NoContribution:
        return fallback, winner_png
    if not blend['component']:
        return fallback, winner_png
    anonymous = dict(blend['study'], name=studies[winner]['name'], direction=studies[winner]['direction'])
    image = sheet(browser, dict(entries[winner], studies=[anonymous]))
    if image == winner_png:
        return fallback, winner_png
    rng = SystemRandom()
    first = [False, True, False, True, rng.choice([True, False])]
    rng.shuffle(first)
    return dict(blend, eligible=True, blendFirst=first), image


def run(root, step):
    plan = read(root, 'plan.json')
    if step == 'Panel':
        save(root, 'panel19.json', panel(plan))
        return
    people = read(root, 'panel19.json')
    entries = [prepare(read(root, f'Proposal{i}.json'), plan['category']) for i in IDS]
    studies = [entry['studies'][0] for entry in entries]
    from playwright.sync_api import sync_playwright
    with sync_playwright() as pw:
        browser = pw.chromium.launch(chromium_sandbox=True)
        try:
            if step == 'Candidates':
                rendered = set()
                for i, entry in enumerate(entries):
                    content = sheet(browser, entry)
                    if content in rendered:
                        raise ValueError('Duplicate study render')
                    rendered.add(content)
                    (root / f'Study{i+1}.png').write_bytes(content)
                    save(root, f'Study{i+1}.json', studies[i])
            elif step == 'Blend':
                result = tally(people, [read(root, f'Ballot{i}.json') for i in IDS])
                original = (root / f"Study{result['winner']+1}.png").read_bytes()
                blend, image = finalists(browser, entries, result, original)
                (root / 'Blend.png').write_bytes(image)
                save(root, 'blend.json', blend)
            else:
                raise ValueError('Invalid jury stage')
        finally:
            browser.close()

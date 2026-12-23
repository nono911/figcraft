"""Visual exploration from portable data. Imported CSS and markup never run."""
import json
import re
import sys
from pathlib import Path

sys.dont_write_bytecode = True
HOME = Path(__file__).resolve().parent
if __name__ == '__main__':
    sys.path.insert(0, str(HOME))
import studio16 as ui

STORE = HOME / 'studio18'
PHOTOS = {i['file'][:-4]: i['label'] for i in json.loads((ui.LIB / 'media/catalog.json').read_text())}
FALLBACK = dict(analytics='dashboard', learning='minimal', hospitality='luxury',
                members='corporate', profile='minimal', commerce='editorial', general='minimal')
COLORS = dict(background='#f5f7f6', surface='#ffffff', ink='#183634',
              muted='#506560', accent='#155c53', accentSoft='#def2e7')


def menu(store):
    db = json.loads((store / 'catalog.json').read_text())
    groups = {}
    for s in db['systems']:
        groups.setdefault(s['category'], []).append(s['id'])
    index = dict(systems=groups, photos=PHOTOS, **{k: [x['id'] for x in db[k]] for k in ('skills','templates')})
    (store / 'menu.json').write_text(json.dumps(index, ensure_ascii=False))


def safe_color(value, default):
    return value if isinstance(value, str) and re.fullmatch('#[0-9a-fA-F]{6}', value) else default


def select(plan, db):
    art = plan.get('visual')
    art = art if isinstance(art, dict) else {}
    category = plan['category']
    if category not in ui.CATEGORIES:
        raise ValueError('Unknown category')
    pool = {x['id']: x for x in db.get('systems', [])}
    preferred = str(art.get('system',''))
    system = pool.get(preferred) or pool.get(FALLBACK[category]) or {}
    def ids(field):
        raw = art.get(field, [])
        if isinstance(raw, str):
            raw = [raw]
        return [v for v in raw if isinstance(v,str)] if isinstance(raw,list) else []
    def subset(field, cap):
        choices = {x['id']:x for x in db.get(field, [])}
        return [choices[k] for k in dict.fromkeys(ids(field)) if k in choices][:cap]
    photos = [k for k in dict.fromkeys(ids('photos')) if k in PHOTOS][:3]
    if 'photos' not in art:
        photos = {'hospitality':['summit','suite','villa'], 'learning':['workspace','safety']}.get(category,[])
    return dict(category=category, system=system, source='intake' if preferred in pool else 'category default',
                photos=photos, skills=subset('skills',2), templates=subset('templates',1),
                rationale=str(art.get('rationale',''))[:550],
                references=['active kit',category+'/reference.png','Reference.png'])


def references(browser, root, store=STORE):
    plan = json.loads((root/'plan.json').read_text())
    file = store/'catalog.json'
    data = select(plan, json.loads(file.read_text()) if file.is_file() else {})
    system = data['system']
    tokens = system.get('tokens', {})
    bg, ink, accent, surface = [safe_color(tokens.get(k), COLORS[v]) for k,v in
                                [('bg','background'),('fg','ink'),('accent','accent'),('surface','surface')]]
    swatches = ''.join('<i style="background:'+safe_color(c,ink)+'"></i>' for c in system.get('colors', [bg,ink,accent,surface])[:8])
    css = ui.font_css('modern')+ui.font_css('editorial').replace('family:Display','family:Serif')
    css += '''*{box-sizing:border-box}body{margin:0;padding:44px;font:18px/1.6 Body,sans-serif}
    header,section,aside{display:flex;gap:22px;justify-content:space-between;align-items:center}
    header{padding-bottom:18px;border-bottom:1px solid currentColor}b{font:600 33px/1.5 Display}
    article{flex:1;min-width:0}section{margin:30px 0}p{font-size:20px;max-height:96px;overflow:hidden}
    aside{gap:0}i{height:48px;flex:1}img{height:200px;min-width:0;flex:1;object-fit:cover}
    small{opacity:.8}figure{margin:22px 0 0;display:flex;gap:12px}'''
    context = ui.e(str(plan.get('idea',''))[:128])
    title = 'เรื่องสำคัญวันนี้' if re.search('[ก-๙]',context) else 'Today at a glance'
    content = f'<body style="background:{bg};color:{ink}"><header><strong>{ui.e(system.get("title","Studio"))}</strong><small>{ui.e(data["category"])} / 01</small></header>'
    content += f'<section><article><b>{title}</b><p>{context}</p></article><article><b style="font-family:Serif">{title}</b><p>{context}</p></article></section><aside>{swatches}</aside>'
    if data['photos']:
        content += '<figure>'+''.join(ui.img(p, PHOTOS[p]) for p in data['photos'])+'</figure>'
        if 'team' in data['photos']:
            content += '<small>Photo: ESO/M.Zamani</small>'
    else:
        content += f'<section style="background:{surface};padding:24px"><article><small>14 / 20</small><b style="display:block">70%</b></article><article>{trend([8,11,10,17,19,16,24],accent)}</article></section>'
    (root/'Reference.png').write_bytes(ui.capture(browser,ui.page_head('Material',css)+content,1100,694))
    (root/'references.json').write_text(json.dumps(data,ensure_ascii=False))


def trend(values, color):
    nums = [max(-1000000,min(1000000,x)) for x in values[:12] if type(x) in (int,float)]
    if len(nums)<2:
        return ''
    pts = [(7+386*i/(len(nums)-1),100-(n-min(nums))*90/(max(nums)-min(nums) or 1)) for i,n in enumerate(nums)]
    line = ' '.join(f'{x:.1f},{y:.1f}' for x,y in pts)
    dots = ''.join(f'<circle cx="{x}" cy="{y}" r="4"/>' for x,y in pts)
    return f'<svg viewBox="0 0 400 116" fill="{color}"><polygon points="7,116 {line} 393,116" opacity=".09"/><polyline points="{line}" fill="none" stroke="{color}" stroke-width="3"/>{dots}</svg>'


KINDS = ('headline','metric','trend','list','form','tags','photo','split','narrative')
TONES = ('plain','soft','ink','accent','paper')


def bounded(value, lo, hi, default):
    return max(lo,min(hi,int(value))) if type(value) is int else default


def parse(source, category, count=3):
    data = json.loads(re.sub(r'^\s*```(?:json)?\s*|\s*```\s*$', '', source))
    if data['category'] != category or category not in ui.CATEGORIES:
        raise ValueError('Match the intake category '+category)
    data['brand'] = ui.label(data.get('brand'), 100)
    if data.get('locale') not in ('th','en'):
        data['locale'] = 'th'
    if len(data['studies']) != count:
        raise ValueError(f'Supply {count} studies')
    shapes = set()
    for s in data['studies']:
        ui.label(s.get('name'),125)
        ui.label(s.get('direction'),90)
        if s.get('type') not in ui.TYPES or not 3 <= len(s['blocks']) <= 7:
            raise ValueError('Use a valid type and 3–7 blocks per study')
        s['palette'] = {k:safe_color(s['palette'].get(k),v) for k,v in COLORS.items()}
        for block in s['blocks']:
            if block['kind'] not in KINDS or block['kind'] in ('photo','split') and block.get('photo') not in PHOTOS:
                raise ValueError('Select a listed block kind and valid photo ID for split or photo blocks')
            block['span'] = bounded(block.get('span'),3,12,12)
        shapes.add(tuple((b['kind'], b['span']) for b in s['blocks']))
    if len(shapes)!=count:
        raise ValueError('Repeated structure. Vary module order, kinds or grid widths, not just palette.')
    return data


def module(block, index):
    kind = block['kind']
    tone = block.get('tone')
    if tone not in TONES:
        tone='plain'
    order = bounded(block.get('order'),0,20,index+1)
    photo = block.get('photo')
    image = ui.img(photo, PHOTOS[photo]) if kind in ('photo','split') else ''
    def text(key, tag):
        value = block.get(key)
        return f'<{tag}>{ui.e(str(value)[:160])}</{tag}>' if value else ''
    desc = text('label','small')+text('title','h2')+text('detail','p')
    if kind == 'trend':
        desc += trend(block.get('values',[]),'currentColor')
    for item in (block.get('items') or [])[:6]:
        name, _, value = str(item)[:124].partition('|')
        desc += f'<div class="item"><span>{ui.e(name)}</span><strong>{ui.e(value)}</strong></div>'
    desc += text('action','button')
    if image and photo=='team':
        desc += '<small>Photo: ESO/M.Zamani</small>'
    return f'<section class="{kind} {tone}" style="grid-column:span {block["span"]};--order:{order}">{image}<article>{desc}</article></section>'


def document(data,s):
    gap = bounded(s.get('gap'),8,40,20)
    radius = bounded(s.get('radius'),0,28,14)
    css = ui.font_css(s['type'])+':root{'+''.join(f'--{k}:{v};' for k,v in s['palette'].items())+f'--gap:{gap}px;--radius:{radius}px'+'}'
    css += (HOME/'studio_visual.css').read_text()
    nav = ''.join('<span>'+ui.e(name)+'</span>' for name in (s.get('nav') or [])[:5])
    main = ''.join(module(b,i) for i,b in enumerate(s['blocks']))
    shell = 'rail' if s.get('rail') is True else 'wide'
    return ui.page_head(s['name'],css,data['locale'])+f'<body class="{shell}"><header><b>{ui.e(data["brand"])}</b>{nav}</header><main>{main}</main></body>'


def compose(browser, root, key):
    category = json.loads((root/'plan.json').read_text())['category']
    data = parse((root/(key+'.md')).read_text(), category)
    sheets = []
    for i, study in enumerate(data['studies'],1):
        raw = document(data,study)
        screens = [ui.capture(browser,raw,w,h,screenshot_type='jpeg') for w,h in ((1280,1130),(390,1190))]
        out = ui.sheet(browser,data,study,screens)
        sheets.append(out)
        (root/f'Study{i}.png').write_bytes(out)
        (root/f'Study{i}.json').write_text(json.dumps(study,ensure_ascii=False))
    (root/'Studies.png').write_bytes(ui.triptych(browser,sheets))


def compare(root):
    """Expose selected renders and evidence, without running generated code."""
    def read(name):
        path = root/name
        if path.is_symlink() or path.stat().st_size > 1024*1024:
            raise ValueError('Invalid review record')
        return json.loads(path.read_text())
    def round_number(name):
        n = read(name)['round']
        if type(n) is not int or not 0 <= n <= 3:
            raise ValueError('Invalid review round')
        return n
    native, web = round_number('canvas-best.json'), round_number('react-best.json')
    metrics = read(f'Web{web}.metrics.json')
    controls = read('controls.json')
    selection = read('selection.json')
    css = '''*{box-sizing:border-box}body{font:16px/1.55 system-ui,sans-serif;color:#1f3932;background:#f5f6f3;margin:auto;padding:24px;max-width:1800px}
    h1{font-size:26px;margin:0}main{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:18px}
    img{width:100%;display:block;background:white;border:1px solid #cad3cd}h2{font-size:16px;margin:15px 0 8px}
    p{margin:8px 0;color:#50635c}a{color:inherit}main.mobile{max-width:860px;margin:auto}
    @media(max-width:640px){main{grid-template-columns:1fr}body{padding:12px}}'''
    body = ui.page_head('Canvas + React',css).replace("img-src data:", "img-src 'self' data:")
    body += '<body><h1>'+ui.e(selection['direction'])+'</h1><p>ตรวจตำแหน่งงานหลัก ข้อความ ปุ่ม และรูปภาพ กดภาพเพื่อดูขนาดจริง</p>'
    audit = {'scope':'Selected entry screens only. Counts describe evidence and do not prove equivalent behavior.',
             'canvasRound':native,'reactRound':web}
    for i,device in enumerate(('desktop','mobile')):
        row = metrics[device]
        a = {'nativeActionLayers':len(controls[device]['native']), 'webControls':len(controls[device]['react'])}
        a.update({key:row.get(key) for key in ('brokenImages','overflow','unnamed','clippedThai','libraryIcons')})
        audit[device] = a
        body += f'<main class="{device}">'
        for target, name in [('Native',f'Canvas{native}-{i}.png'),('React',f'Web{web}-{device}.png')]:
            if not (root/name).is_file() or (root/name).is_symlink():
                raise ValueError('Missing selected comparison image')
            body += f'<section><h2>{target} · {device.title()}</h2><a href="{name}"><img alt="{target} {device}" src="{name}"></a></section>'
        body += '</main>'
    body += '<p><a href="pair.json">ข้อมูลการตรวจหน้าจอ</a> · <a href="controls.json">รายการปุ่มและการโต้ตอบ</a></p>'
    (root/'pair.json').write_text(json.dumps(audit,ensure_ascii=False,indent=2))
    (root/'Compare.html').write_text(body+'</body></html>')


if __name__ == '__main__':
    menu(Path(sys.argv[1]))

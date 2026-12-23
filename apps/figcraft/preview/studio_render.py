"""Render structured studies or sandboxed TSX for the paired Studio workflow."""
import base64
import html
import json
import re
import signal
import subprocess
import sys
from pathlib import Path

APP = Path(__file__).resolve().parent
CSP = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; worker-src 'none'"
HEAD = f'<!doctype html><html lang="th"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="{CSP}">'


def font(name):
    return 'data:font/ttf;base64,' + base64.b64encode((APP/'design-fonts'/name).read_bytes()).decode()


def color(s):
    if not isinstance(s, str) or not re.fullmatch(r'#[0-9a-fA-F]{3,8}', s):
        return '#dae2ea'
    return s


def block(values):
    x, y, w, h, bg, fg, label, kind = values
    x, y, w, h = (max(0, min(float(n), 100)) for n in (x, y, w, h))
    graphic = ''
    if kind in ('chart', 'image'):
        graphic = '<svg viewBox="0 0 160 48" preserveAspectRatio="none"><path d="M0 42L35 26L65 32L110 8L132 14L160 2V48H0Z" fill="currentColor" opacity=".2"/><path d="M0 42L35 26L65 32L110 8L132 14L160 2" fill="none" stroke="currentColor" stroke-width="2"/></svg>'
    elif kind == 'rows':
        graphic = '<i></i>'*3
    size = 21 if kind == 'metric' else 13
    return f'<div style="left:{x}%;top:{y}%;width:{w}%;height:{h}%;background:{color(bg)};color:{color(fg)};font-size:{size}px">{html.escape(str(label)[:80])}{graphic}</div>'


def study_html(source):
    body = source.split('```json')[-1].split('```')[0].strip()
    drafts = json.loads(body[body.index('['):body.rindex(']')+1])
    if len(drafts) != 3:
        raise ValueError('Three compositions required')
    page = HEAD+'<style>@font-face{font-family:P;src:url('+font('Medium.ttf')+''')}*{box-sizing:border-box}body{font:16px P,sans-serif;color:#12283e;background:#e0e5ea;margin:0;padding:18px;display:flex;gap:16px}section{width:476px;overflow:hidden}header{height:40px;white-space:nowrap}article{position:relative;height:360px;overflow:hidden;border-radius:9px}div{position:absolute;padding:5px 8px;border-radius:6px;overflow:hidden}svg{display:block;width:100%;height:60%}i{display:block;width:85%;height:6px;background:currentColor;opacity:.22;margin:9px 0}</style>'''
    for i, item in enumerate(drafts):
        contents = ''.join(block(v) for v in item['blocks'][:14])
        page += f'<section><header>{i+1} · {html.escape(str(item["name"]))}</header><article style="background:{color(item["bg"])}">{contents}</article></section>'
    return page


def compile_tsx(src):
    # Only transform source. Never run a user build, package installer, import resolver or config file.
    deps = APP/'design-deps/node_modules'
    esbuild = deps/'esbuild/bin/esbuild'
    result = subprocess.run([str(esbuild), '--loader=tsx', '--format=cjs', '--jsx=transform', '--target=es2020'],
                            input=src, text=True, capture_output=True, cwd=APP, timeout=12)
    if result.returncode:
        raise ValueError(result.stderr[:320])
    libs = [deps/'react/umd/react.production.min.js', deps/'react-dom/umd/react-dom.production.min.js']
    script = ''.join('<script>'+f.read_text()+'</script>' for f in libs)
    wrapped = '''(function(){const module={exports:{}},exports=module.exports;function require(id){if(id==="react")return React;throw Error("React only")}
''' + result.stdout + '''
ReactDOM.createRoot(document.getElementById("root")).render(React.createElement(module.exports.default))})();'''
    return script+'<script>'+re.sub('</script',r'<\\/script',wrapped,flags=re.I)+'</script>'


def stylesheet(root, key):
    text = (root/'R14/src/style.css').read_text()
    for i in range(1, int(key[3:])+1):
        text += '\n'+(root/f'Web{i}.css').read_text()
    return text


def page_html(src, css):
    for file in ['Regular.ttf','Medium.ttf','SemiBold.ttf','Bold.ttf']:
        css = css.replace('./fonts/'+file,font(file))
    css = re.sub('</style',r'<\\/style',css,flags=re.I)
    doc = HEAD+'<style>'+css+'</style><body><div id="root"></div>'+compile_tsx(src)+'</body></html>'
    # Resolve only bundled files. No URLs or paths from generated code are opened.
    for directory, extension, prefix, mime in (('media', '*.jpg', '/studio/', 'image/jpeg'),
                                               ('fonts', '*.ttf', './fonts/', 'font/ttf')):
        for path in (APP/'studio16'/directory).glob(extension):
            token = prefix + path.name
            if token in doc:
                url = 'data:'+mime+';base64,'+base64.b64encode(path.read_bytes()).decode()
                doc = doc.replace(token, url)
    return doc


def preview(browser, root, key):
    source = (root/'R14/src/App.tsx').read_text()
    doc = page_html(source,stylesheet(root,key))
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(APP))
    import studio_freeform as freeform
    metrics, composition = {}, {}
    media = freeform.media_index(APP/'studio16/media')
    for name,w,h in freeform.DEVICES:
        page = browser.new_page(viewport=dict(width=w,height=h),reduced_motion='reduce',service_workers='block',accept_downloads=False)
        page.set_default_timeout(6500)
        page.route('**/*',lambda r:r.abort())
        page.set_content(doc, wait_until='domcontentloaded')
        freeform.settle(page)
        data = page.evaluate("""()=>({width:document.documentElement.scrollWidth,height:document.documentElement.scrollHeight,buttons:document.querySelectorAll('button').length,unnamed:Array.from(document.querySelectorAll('button')).filter(b=>!b.textContent.trim()&&!b.getAttribute('aria-label')&&!b.getAttribute('aria-labelledby')).length,fontSizes:[...new Set(Array.from(document.querySelectorAll('#root *')).filter(n=>n.childNodes[0]?.nodeType===3).map(n=>getComputedStyle(n).fontSize))].slice(0,25)})""")
        data['controls'] = page.evaluate("""() => [...document.querySelectorAll('button,input,select,textarea,a[href],[role=button]')]
          .filter(el => el.getClientRects().length && getComputedStyle(el).visibility !== 'hidden')
          .slice(0, 160).map(el => ({
            kind: el.getAttribute('role') || el.tagName.toLowerCase(),
            name: (el.getAttribute('aria-label') || el.labels?.[0]?.innerText || el.innerText || el.placeholder || el.title || '').trim().slice(0, 100),
            disabled: el.matches(':disabled')
          }))""")
        data['brokenImages'] = page.evaluate("Array.from(document.images).filter(i=>!i.complete || !i.naturalWidth).length")
        data['clippedThai'] = page.evaluate('''() => [...document.querySelectorAll('#root *')].filter(e =>
          e.clientHeight && !(e.clientWidth <= 1 && e.clientHeight <= 1 &&
              (getComputedStyle(e).clipPath === 'inset(50%)' || getComputedStyle(e).clip !== 'auto'))
          && [...e.childNodes].some(n=>n.nodeType===3 && /[ก-๙]/.test(n.textContent))
          && ['clip','hidden'].includes(getComputedStyle(e).overflowY) && e.scrollHeight>e.clientHeight+2).length''')
        data['libraryIcons'] = page.evaluate('''() => [...new Set([...document.querySelectorAll('svg[data-icon]')].map(s=>s.dataset.icon))].slice(0,100)''')
        data['overflow'] = max(0,data['width']-w)
        cap = min(freeform.CAPTURE_HEIGHT, max(h, data['height']))
        composition[name] = freeform.measure(page,w,h,cap,media)
        data['freeform'] = composition[name]['metrics']
        metrics[name] = data
        page.screenshot(path=root/f'{key}-{name}.png',clip=dict(x=0,y=0,width=w,height=cap),full_page=True,animations='disabled',timeout=6500)
        page.close()
    (root/f'{key}.metrics.json').write_text(json.dumps(metrics))
    (root/f'{key}.composition.json').write_text(freeform.compact_json(freeform.bounded_composition(composition)))
    freeform.sheet(browser,root,key)


def main(op, root, key):
    if op == 'jury' and key in ('Panel', 'Candidates', 'Blend'):
        sys.dont_write_bytecode = True
        sys.path.insert(0, str(APP))
        import studio_jury
        studio_jury.run(root, key)
        return
    if op=='studies' and key=='Studies':
        doc = study_html((root/'Studies.md').read_text())
    elif op=='pair' and key=='Selected':
        sys.dont_write_bytecode = True
        sys.path.insert(0, str(APP))
        if (root/'freeform.json').is_file():
            import studio_freeform
            studio_freeform.compare(root)
        else:
            import studio_visual
            studio_visual.compare(root)
        return
    elif (op in ('directions','references') and key=='Studies') or (op=='compose' and key in ('Studies','StudiesRepair')):
        # Importing a helper must not add bytecode to the signed application.
        sys.dont_write_bytecode = True
        sys.path.insert(0, str(APP))
        import studio16
        if op in ("references","compose"):
            import studio_visual
    elif op not in ('preview','select') or not re.fullmatch('Web[0-3]',key):
        raise ValueError('Unknown operation')
    if op=='select':
        source=root/'R14/src/style.css'
        css=stylesheet(root,key)
        if key!='Web0':
            temp=root/'style.best.tmp'
            with temp.open('x') as f:
                f.write(css)
            temp.replace(source)
        return
    from playwright.sync_api import sync_playwright
    with sync_playwright() as pw:
        browser=pw.chromium.launch(chromium_sandbox=True)
        if op=='references':
            studio_visual.references(browser, root)
        elif op=='compose':
            studio_visual.compose(browser, root, key)
        elif op=='directions':
            studio16.render_studies(browser, root)
        elif op=='studies':
            page=browser.new_page(viewport=dict(width=1496,height=436))
            page.set_content(doc)
            page.evaluate('document.fonts.ready')
            page.screenshot(path=root/'Studies.png')
        else:
            preview(browser,root,key)
        browser.close()


if __name__=='__main__':
    try:
        if sys.argv[1]=='preview' and hasattr(signal,'alarm'):
            # The browser can be running arbitrary generated JS. A process-level
            # deadline also covers an unresponsive renderer/evaluate call.
            signal.alarm(55)
        main(sys.argv[1],Path(sys.argv[2]),sys.argv[3])
    except Exception as error:
        print(str(error)[:460],file=sys.stderr)
        sys.exit(1)

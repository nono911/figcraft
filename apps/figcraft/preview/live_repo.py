"""Native Canvas ↔ trusted React checkout. Never used by import or Present."""
import base64
import difflib
import math
import struct
from urllib.parse import urlsplit

from live_files import Project, identify, digest
from live_runtime import Runtime
from visual_edit import Conflict, PROPERTIES, MAX_STEPS, MAX_HISTORY

REPO_PROPERTIES = PROPERTIES + """
padding-top padding-right padding-bottom padding-left margin-top margin-right margin-bottom margin-left
border-top-width border-right-width border-bottom-width border-left-width
flex-basis align-content justify-items justify-self grid-auto-flow grid-auto-columns grid-auto-rows
font-style text-decoration text-transform white-space object-fit object-position direction writing-mode
background background-size background-position z-index visibility filter cursor aspect-ratio translate rotate scale
""".split()

# A source stamp is only evidence of a fresh render when every changed
# instrumented file has a witness in the DOM. Never use HMR as evidence for
# an unstamped stylesheet, config edit or unrendered dependency.
FRESH = """({stamps, expected, required}) => {
 const seen=new Set(), ids=new Set();
 for(const el of document.querySelectorAll('[data-fc-repo]')) {
   const id=el.dataset.fcRepo;
   if(!Object.hasOwn(stamps,id)||stamps[id]!==el.dataset.fcStamp)return false;
   if(expected[id])seen.add(expected[id]);
   ids.add(Number(id));
   if(el.dataset.fcInstance){
     if(!Object.hasOwn(stamps,el.dataset.fcInstance))return false;
     ids.add(Number(el.dataset.fcInstance));
   }
 }
 return seen.size===new Set(Object.values(expected)).size && required.every(id=>ids.has(id));
}"""


MEASURE = """({keys,witnesses,board=false}) => {
 scrollTo({left:0,top:0,behavior:'instant'});
 if (!board && !document.getElementById('figcraft-hide-dev-indicator')) {
   const style=document.createElement('style');
   style.id='figcraft-hide-dev-indicator';
   style.textContent='nextjs-portal { display:none!important }';
   document.head.appendChild(style);
 }
 if(witnesses&&!(""" + FRESH + """)(witnesses))return {stale:true};
 // Playwright finishes finite animations during the screenshot. Do this
 // before measuring too, so hit targets match the rendered pixels.
 for(const anim of document.getAnimations()){
   if(anim.playState!=='running'||!anim.playbackRate)continue;
   const end=anim.effect?.getComputedTiming().endTime;
   if(Number.isFinite(end)){
     try{anim.finish()}catch{ /* Inactive timelines have no finish time. */ }
   }
 }
 const rows=[], tokens=new Set(), styles=new WeakMap(), blocks=new WeakMap(), axes=new WeakMap();
 const styleOf=el=>{
   if(!styles.has(el))styles.set(el,getComputedStyle(el));
   return styles.get(el);
 };
 const round=n=>Math.round(n*100)/100;
 const rect=el=>{
   if(!el)return null;
   const r=el.getBoundingClientRect();
   return [r.x+scrollX,r.y+scrollY,r.width,r.height].map(round);
 };
 const marker=board?'data-fc-edit':'data-fc-repo';
 const selector='['+marker+']';
 const id=el=>el?.hasAttribute(marker)?Number(el.getAttribute(marker)):null;
 const border=el=>el?['top','right','bottom','left'].map(k=>parseFloat(styleOf(el).getPropertyValue('border-'+k+'-width'))||0):[0,0,0,0];
 const scroll=el=>el?[el.scrollLeft,el.scrollTop]:[0,0];
 const establishesBlock=el=>{
   const s=styleOf(el);
   return s.display!=='contents'&&(s.position!=='static'||s.transform!=='none'||s.perspective!=='none'||
      s.filter!=='none'||s.backdropFilter!=='none'||s.translate!=='none'||s.rotate!=='none'||s.scale!=='none'||
      /(^| )(layout|paint|strict|content)( |$)/.test(s.contain)||s.containerType!=='normal'||
      s.contentVisibility==='auto'||/transform|perspective|filter|contain/.test(s.willChange));
 };
 const containingBlock=el=>{
   const parent=el.parentElement;
   if(!parent)return null;
   if(!blocks.has(parent))blocks.set(parent,establishesBlock(parent)?parent:containingBlock(parent));
   return blocks.get(parent);
 };
 const axisAlignedPixels=el=>{
   if(!el)return true;
   if(axes.has(el))return axes.get(el);
   const s=styleOf(el);
   let aligned=s.perspective==='none'&&Number(s.zoom||1)===1&&s.offsetPath==='none'&&
      (s.rotate==='none'||s.rotate==='0deg')&&
      (s.scale==='none'||s.scale.split(' ').every(n=>Number(n)===1));
   if(aligned&&s.transform!=='none'){
     const m=new DOMMatrixReadOnly(s.transform);
     aligned=m.is2D&&m.a===1&&m.b===0&&m.c===0&&m.d===1;
   }
   aligned=aligned&&axisAlignedPixels(el.parentElement);
   axes.set(el,aligned);
   return aligned;
 };
 const addTokens=style=>{
   for(const k of style){
     if(tokens.size>=512)break;
     if(k.startsWith('--') && k.length<=400)tokens.add(k);
   }
 };
 addTokens(styleOf(document.documentElement));
 // Measure direct text without inserting wrappers into the layout. Imported
 // templates render interpolations as anonymous spans alongside literal text.
 const range=board?document.createRange():null;
 let remainingRunRects=16384, remainingRunChars=1048576;
 const runsOf=el=>{
   if(!el.childElementCount || remainingRunRects<=0 || remainingRunChars<=0)return;
   const runs=[];
   for(const child of el.childNodes){
     const dynamic=child.nodeType===1 && child.matches('span.sc-interp:not([data-fc-edit]):not([data-fc-component])');
     if(!dynamic && child.nodeType!==3)continue;
     const text=child.textContent;
     if(!text.trim())continue;
     if(text.length>65536 || text.length>remainingRunChars || runs.length>=128)return;
     remainingRunChars-=text.length;
     range.selectNodeContents(child);
     const boxes=range.getClientRects();
     if(boxes.length>512 || boxes.length>remainingRunRects)return;
     remainingRunRects-=boxes.length;
     const rects=Array.from(boxes).filter(r=>r.width>0 && r.height>0)
       .map(r=>[r.x+scrollX,r.y+scrollY,r.width,r.height].map(round));
     runs.push({text,dynamic,rects});
   }
   return runs.length?runs:undefined;
 };
 for(const el of document.querySelectorAll(selector)) {
   const r=rect(el), style=styleOf(el);
   if(!r[2] || !r[3] || style.visibility!=='visible')continue;
   addTokens(style);
   const computed=Object.fromEntries(keys.map(k=>[k,style.getPropertyValue(k).slice(0,400)]));
   const parentEl=el.parentElement, offsetParent=el.offsetParent, block=containingBlock(el);
   const parent=id(parentEl?.closest(selector));
   const label=(el.getAttribute('aria-label')||el.getAttribute('placeholder')||
      el.getAttribute('alt')||el.textContent||el.localName).trim().slice(0,80);
   const geometry={parent:rect(parentEl),parentId:id(parentEl),parentBorder:border(parentEl),
      parentScroll:scroll(parentEl),offsetParent:rect(offsetParent),offsetParentId:id(offsetParent),
      offsetParentBorder:border(offsetParent),offsetParentScroll:scroll(offsetParent),
      containingBlock:rect(block)||[0,0,document.documentElement.clientWidth,document.documentElement.clientHeight],
      containingBlockId:id(block),containingBlockBorder:border(block),containingBlockScroll:scroll(block),
      client:[el.clientWidth,el.clientHeight],axisAlignedPixels:axisAlignedPixels(el)};
   rows.push({id:id(el),tag:el.localName,stamp:el.dataset.fcStamp,call:el.dataset.fcInstance?Number(el.dataset.fcInstance):null,
      parent, label, computed, geometry, rect:r, runs:board?runsOf(el):undefined});
   if(rows.length>4096)break;
 }
 const paths=Array.from(document.links)
     .filter(a=>a.origin===location.origin && /^\\/[a-zA-Z0-9_/-]+$/.test(a.pathname))
     .slice(0,100).map(a=>a.pathname);
 return {rows, tokens:Array.from(tokens).sort(), paths, body:document.body.innerText.slice(0,8000),
    size:[document.documentElement.scrollWidth,document.documentElement.scrollHeight]};
}"""


class StaleBundle(ValueError):
    """A framework may still serve its previous compilation during refresh."""


def layers(index, rows):
    if len(rows) > 4096:
        raise ValueError('More than 4096 visible elements. Open a smaller page.')
    metadata = {n['id']: n for n in index['nodes']}
    visible = {}
    counts = {}
    for row in rows:
        source = metadata.get(row['id'])
        if not source or source['stamp'] != row.get('stamp'):
            raise StaleBundle('The dev server is still serving an older JSX bundle. Reload this route.')
        counts[row['id']] = counts.get(row['id'], 0) + 1
    for row in rows:
        # Keep one shared source node and one separate layer per call site.
        for key in ('id', 'call'):
            ident = row[key]
            if ident not in metadata:
                continue
            if ident not in visible:
                node = metadata[ident].copy()
                scope = 'instance' if key == 'call' else (
                    'shared' if row['call'] or counts[row['id']] > 1 else 'element')
                node.update(label=row['label'], computed=row['computed'], rect=row['rect'], rects=[],
                            parent=row['id'] if key == 'call' else row['parent'], scope=scope,
                            geometry=row.get('geometry', {}))
                if not node.get('canClass'):
                    node['className'] = None
                if not node.get('canModule'):
                    node['module'] = None
                node['props'] = {k: node['props'].get(k, '') for k in node.get('editableProps', [])}
                visible[ident] = node
            visible[ident]['rects'].append(row['rect'])
    for node in visible.values():
        seen = {node['id']}
        current = node
        while current['parent'] is not None:
            if current['parent'] not in visible or current['parent'] in seen:
                node['parent'] = None
                break
            seen.add(current['parent'])
            current = visible[current['parent']]
    return list(visible.values())


def diff(name, old, new):
    return ''.join(difflib.unified_diff(old.splitlines(True), new.splitlines(True),
                                        'a/' + name, 'b/' + name, n=3))[:32000]


class LiveRepo:
    def __init__(self, playwright):
        self.playwright = playwright
        self.runtime = Runtime()
        self.browser = None
        self.revision = self.index = None
        self.undo, self.redo = [], []
        self.allowed = set()

    def close(self):
        try:
            if self.browser:
                self.browser.close()
        finally:
            self.runtime.close()

    def viewport(self, action):
        width, height = action.get('width', 1280), action.get('height', 900)
        if type(width) != int or type(height) != int or not 240 <= width <= 2560 or not 240 <= height <= 1600:
            raise ValueError('Invalid viewport')
        return dict(width=width, height=height)

    def open(self, req):
        self.project = Project(req['root'])
        self.size = self.viewport(req)
        files = self.project.scan(initial=True)
        self.framework, self.routes = identify(files)
        self.route = next(iter(self.routes))
        self.runtime.prepare(self.project, self.framework)
        index = self.runtime.ast(files)
        self.runtime.sync(files, index)
        self.start_server(files, index)
        context = self.browser.new_context(viewport=self.size, accept_downloads=False, service_workers='block')
        origin = self.runtime.origin
        context.route('**/*', lambda r: r.continue_() if r.request.url.startswith(origin + '/') else r.abort())
        context.route_web_socket('**/*', lambda ws: ws.connect_to_server()
                                 if ws.url.startswith('ws' + origin[4:] + '/') else ws.close())
        self.errors = []
        self.page = context.new_page()
        self.page.on('pageerror', lambda error: self.errors.append(str(error)[:240]))
        context.on('page', lambda tab: tab.close() if tab != self.page else None)
        self.page.set_default_timeout(15000)
        self.index = index
        result = self.load(index)
        self.files = files
        self.revision = digest(files)
        return self.finish(result)

    def start_server(self, files, index):
        for attempt in range(2):
            try:
                self.runtime.launch()
                if self.browser is None:
                    self.browser = self.playwright.chromium.launch(chromium_sandbox=True, args=[
                        '--disable-background-networking', '--disable-sync', '--disable-component-update',
                        '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1'])
                self.runtime.start()
                return
            except (OSError, ValueError):
                if attempt or not self.runtime.readonly:
                    raise
                # Retry only during startup, before the first navigation or edit.
                # Never run the shared dependency link outside its sandbox.
                self.runtime.check_dependencies()
                self.runtime.close()
                self.runtime = Runtime()
                self.runtime.prepare(self.project, self.framework, readonly=False)
                self.runtime.sync(files, index)

    def witnesses(self, files, index):
        sources = {name for name in files.keys() | self.files.keys() if files.get(name) != self.files.get(name)}
        # Instrumentation can also change across modules when a component bridge
        # is added. Only use HMR when every changed mirror file has a new stamp.
        mirrors = {**files, **index['instrumented']}
        mirror_changes = {name for name in mirrors.keys() | self.runtime.mirror.keys()
                          if mirrors.get(name) != self.runtime.mirror.get(name)}
        visible_sources = {n['source']: self.visible_stamps[n['id']] for n in self.index['nodes']
                           if n['id'] in self.visible_stamps}
        if not sources or mirror_changes != sources or not sources <= visible_sources.keys():
            return None
        expected = {str(n['id']): n['source'] for n in index['nodes'] if n['source'] in sources
                    and n['stamp'] != visible_sources[n['source']]}
        if not sources <= set(expected.values()):
            return None
        stamps = {str(n['id']): n['stamp'] for n in index['nodes']}
        return dict(stamps=stamps, expected=expected, required=[])

    def load(self, index, changed=False, stamped=False, required=None, witnesses=None, hot=True):
        if witnesses:
            witnesses['required'] = required if isinstance(required, list) else ([required] if required is not None else [])
        if witnesses:
            from playwright.sync_api import Error as BrowserError
            try:
                # Observe the real compiler before using an updated page.
                # For logic changes, wait here before navigating so a page
                # loaded from an older bundle cannot retain its stale state.
                self.page.wait_for_function(FRESH, arg=witnesses, polling='raf', timeout=650).dispose()
                if hot:
                    self.page.evaluate("""async () => {
                        await document.fonts.ready;
                        await new Promise(resolve=>requestAnimationFrame(resolve));
                    }""")
                    return self.capture(index, witnesses)
            except (BrowserError, StaleBundle):
                pass
        # A source stamp detects an old visible JSX compilation. A stylesheet,
        # configuration or invisible source edit still needs the watcher delay.
        if changed and (not witnesses or not hot):
            delay = 140 if self.framework == 'React + Vite' else (60 if stamped else 350)
            self.page.wait_for_timeout(delay)
        retries = 4 if stamped else 3
        for attempt in range(retries):
            try:
                return self.navigate(index, required, witnesses) if witnesses else self.navigate(index, required)
            except StaleBundle:
                if attempt == retries - 1:
                    raise
                self.page.wait_for_timeout((80, 240, 800)[attempt] if stamped else 400 * (attempt + 1))

    def navigate(self, index, required=None, witnesses=None):
        self.errors.clear()
        response = self.page.goto(self.runtime.origin + self.route, wait_until='domcontentloaded', timeout=45000)
        if not response or not response.ok:
            raise ValueError('Route failed to compile or load. Check the app in its own dev server.')
        self.page.locator('[data-fc-repo]').first.wait_for(state='attached')
        # A lazy route can mount its spinner and outer layout well before the
        # editable content. Wait for targets or for actual content.
        ids = required if isinstance(required, list) else ([required] if required is not None else [])
        for ident in ids:
            self.page.locator(f'[data-fc-repo="{ident}"],[data-fc-instance="{ident}"]').first.wait_for(
                state='attached', timeout=6000)
        self.page.evaluate("""async () => {
            const started=performance.now();
            const ready=()=>document.body.innerText.trim().length>0 ||
                Array.from(document.querySelectorAll('input,textarea,select,canvas,img,video'))
                    .some(el=>el.getClientRects().length>0);
            while (!ready() && performance.now()-started<3000)
                await new Promise(resolve=>setTimeout(resolve,50));
            await document.fonts.ready;
        }""")
        if witnesses:
            from playwright.sync_api import Error as BrowserError
            try:
                self.page.wait_for_function(FRESH, arg=witnesses, polling='raf', timeout=650).dispose()
            except BrowserError:
                # A structural edit or fresh application state may remove the
                # last DOM witness from a file. Navigation has already waited
                # for the watcher, route and required elements. The full
                # capture still rejects every stale visible source stamp.
                self.page.wait_for_timeout(100)
                return self.capture(index)
            self.page.evaluate("() => new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)))")
        else:
            self.page.wait_for_timeout(100)
        return self.capture(index, witnesses)

    def capture(self, index, witnesses=None):
        self.runtime.check_dependencies()
        if not self.page.url.startswith(self.runtime.origin + '/'):
            raise ValueError('Only this local development server is available')
        if self.errors:
            raise ValueError('Runtime error: ' + self.errors[0])
        if self.page.locator('vite-error-overlay, nextjs-portal [data-nextjs-dialog-overlay]').count():
            raise ValueError('Framework reported a compile or runtime error')
        measured = self.page.evaluate(MEASURE, dict(keys=REPO_PROPERTIES, witnesses=witnesses))
        if measured.get('stale'):
            raise StaleBundle('The dev server is still serving an older JSX bundle. Reload this route.')
        if self.framework == 'React + Vite':
            for path in measured['paths']:
                self.routes[path.rstrip('/') or '/'] = 'index.html'
        size = measured['size']
        if max(size) > 8192 or size[0] * size[1] > 8 << 20:
            raise ValueError('Canvas exceeds 8192 px or 8 megapixels. Choose a smaller viewport.')
        nodes = layers(index, measured['rows'])
        if not nodes:
            raise ValueError('No mapped JSX elements visible on this page')
        png = self.page.screenshot(full_page=True, animations='disabled')
        if self.errors:
            raise ValueError('Runtime error: ' + self.errors[0])
        if not self.page.url.startswith(self.runtime.origin + '/'):
            raise ValueError('Only this local development server is available')
        if witnesses and not self.page.evaluate(FRESH, witnesses):
            raise StaleBundle('The source changed while capturing the canvas')
        width, height = struct.unpack('>II', png[16:24])
        if max(width, height) > 8192 or width * height > 8 << 20:
            raise ValueError('Canvas exceeds 8192 px or 8 megapixels. Choose a smaller viewport.')
        route = urlsplit(self.page.url).path.rstrip('/') or '/'
        if route in self.routes:
            self.route = route
        entry = self.routes[self.route]
        entries = set(self.routes.values())
        visible_sources = {n['source'] for n in nodes}
        definitions = [c for c in index['library']
                       if (c['source'] in visible_sources if c.get('localOnly') else
                           not (c['source'] in entries and c.get('defaultExport', True))
                           and not c['source'].split('/')[-1].startswith('_'))]
        library = [c for c in definitions if c['canInsert']]
        swaps = [c for c in definitions if c.get('canSwap', c['canInsert'])]
        return dict(ok=True, repository=True, react=True, framework=self.framework, route=self.route,
                    routes=list(self.routes), file=entry, source=nodes[0]['source'] if entry == 'index.html' else entry,
                    nodes=nodes, library=library, swapLibrary=swaps, tokens=measured['tokens'],
                    width=width, height=height, viewport=self.size, png=base64.b64encode(png).decode(),
                    body=measured['body'])

    def finish(self, result, selected=None, written=False, external=False, patch='', selection=None):
        self.allowed = {n['id'] for n in result['nodes']}
        self.visible_stamps = {n['id']: n['stamp'] for n in result['nodes'] if n['scope'] != 'instance'}
        result.update(dependencyMode='read-only' if self.runtime.readonly else 'clone',
                      revision=self.revision, selected=selected, selection=selection or ([selected] if selected else []),
                      undo=bool(self.undo), redo=bool(self.redo),
                      conflict=False, external=external, written=written, diff=patch)
        return result

    def interact(self, action):
        kind = action['kind']
        if kind == 'click':
            x, y = action['x'], action['y']
            if not all(isinstance(p, (int, float)) and math.isfinite(p) and 0 <= p <= 8192 for p in (x, y)):
                raise ValueError('Invalid click')
            sx, sy = self.page.evaluate('([x,y])=>{scrollTo({left:x<innerWidth?0:x-innerWidth/2,top:y<innerHeight?0:y-innerHeight/2,behavior:"instant"});return [scrollX,scrollY]}', [x,y])
            self.page.mouse.click(x-sx, y-sy)
        elif kind == 'fill':
            value = action['value']
            if not isinstance(value, str) or len(value) > 4096:
                raise ValueError('Invalid text')
            self.page.locator('input:focus, textarea:focus, [contenteditable=true]:focus').first.fill(value, timeout=1500)
        self.page.wait_for_timeout(220)
        return self.finish(self.capture(self.index))

    def validate_ids(self, identifiers):
        if not isinstance(identifiers, list) or not 0 < len(identifiers) <= 256:
            raise ValueError('Select between 1 and 256 visible source elements')
        for ident in identifiers:
            if type(ident) != int or ident not in self.allowed:
                raise ValueError('Select a visible source element')
        if len(set(identifiers)) != len(identifiers):
            raise ValueError('Duplicate selected element')

    def validate_values(self, patches):
        checks = []
        for values in patches:
            if not isinstance(values, dict) or not 0 < len(values) <= 64:
                raise ValueError('Choose a style property')
            for key, value in values.items():
                if value is None or value == '':
                    values[key] = None
                elif not isinstance(value, str) or len(value) > 2048:
                    raise ValueError('Invalid CSS value for ' + str(key))
                else:
                    checks.append([key, value])
        if checks:
            invalid = self.page.evaluate('pairs=>pairs.find(([k,v])=>!CSS.supports(k,v))?.[0] ?? null', checks)
            if invalid is not None:
                raise ValueError('Invalid CSS value for ' + invalid)

    def change(self, action):
        kind = action['kind']
        if kind in ('undo', 'redo'):
            history = self.undo if kind == 'undo' else self.redo
            if not history:
                raise ValueError('Nothing to ' + kind)
            return (*history[-1][:4], None)
        self.validate_ids([action.get('id')])
        if kind in ('move', 'paste'):
            self.validate_ids([action.get('target')])
        if 'ids' in action:
            self.validate_ids(action['ids'])
            if action['id'] not in action['ids']:
                raise ValueError('Primary selection must be included in selected elements')
        if kind in ('style', 'module'):
            self.validate_values([action.get('values')])
        elif kind == 'styles':
            edits = action.get('edits')
            if not isinstance(edits, list) or not all(isinstance(edit, dict) for edit in edits):
                raise ValueError('Choose style properties for selected elements')
            self.validate_ids([edit.get('id') for edit in edits])
            self.validate_values([edit.get('values') for edit in edits])
        edit = self.runtime.ast(self.files, action)
        return edit['file'], edit['text'], edit.get('selected'), edit.get('selection'), edit.get('index')

    def handle(self, action):
        try:
            return self.apply(action)
        except Conflict as error:
            return dict(ok=False, error=str(error), conflict=True)

    def apply(self, action):
        self.runtime.check_dependencies()
        kind = action['kind']
        files = self.project.scan()
        rev = digest(files)
        refresh = kind in ('watch', 'reload')
        if kind == 'watch':
            if rev == self.revision:
                return dict(ok=True, unchanged=True)
            if action.get('dirty'):
                raise Conflict('External edit while drafting. Copy your draft, then reload.')
        if not refresh and (rev != self.revision or action.get('revision') != rev):
            raise Conflict('Source changed. Reload before editing.')
        if kind in ('click', 'fill', 'observe'):
            return self.interact(action)
        old_route, old_size, old_routes = self.route, self.size, self.routes
        selected, selection, name, patch, revised = None, None, None, '', None
        if kind == 'viewport':
            self.size = self.viewport(action)
            self.page.set_viewport_size(self.size)
        elif kind == 'route':
            if action['route'] not in self.routes:
                raise ValueError('Choose a listed route')
            self.route = action['route']
        elif refresh:
            framework, routes = identify(files)
            if framework != self.framework or files['package.json'] != self.files['package.json']:
                raise Conflict('Project configuration changed. Reopen this repository.')
            self.routes = routes
            if self.route not in routes:
                self.route = next(iter(routes))
        else:
            name, text, selected, selection, revised = self.change(action)
            if name not in files or not name.endswith(('.js', '.jsx', '.tsx', '.ts', '.css')):
                raise ValueError('Unsupported source')
            before = files[name]
            if before == text:
                raise ValueError('Edit has no effect')
            if len(text.encode()) > 4 << 20:
                raise ValueError('Source exceeds size limit')
            files[name] = text
            patch = diff(name, before, text)
        changed = files != self.files
        try:
            index = (revised or self.runtime.ast(files)) if changed else self.index
            witnesses = self.witnesses(files, index) if changed and self.route == old_route else None
            if changed:
                self.runtime.sync(files, index)
            # For one visible file with a new JSX stamp, layers() rejects the
            # previous bundle. Keep the existing delay for other source changes.
            stamped = False
            if changed and name is not None and self.framework != 'React + Vite':
                expected = {n['id']: n['stamp'] for n in index['nodes']}
                stamped = any(n['source'] == name and n['id'] in self.visible_stamps
                              and self.visible_stamps[n['id']] != expected.get(n['id'])
                              for n in self.index['nodes'])
            required = action.get('id') if kind in ('text', 'style', 'prop', 'class', 'module') else None
            if kind in ('style', 'styles') and selection:
                required = selection
            elif kind == 'styles':
                required = [edit['id'] for edit in action['edits']]
            # Explicit reloads and edits to application logic reinitialize
            # state. Class changes can cause deferred Tailwind CSS updates.
            hot = kind not in ('watch', 'reload', 'class') and not self.errors
            if kind == 'watch' and witnesses and not self.errors:
                old = self.index.get('hotSignatures', {})
                new = index.get('hotSignatures', {})
                hot = all(source in old and old[source] == new.get(source)
                          for source in witnesses['expected'].values())
            if kind in ('undo', 'redo'):
                old_classes = {n.get('className') for n in self.index['nodes']}
                new_classes = {n.get('className') for n in index['nodes']}
                hot &= old_classes == new_classes
            result = self.load(index, changed, stamped or bool(witnesses), required, witnesses, hot)
            if name:
                self.runtime.check_dependencies()
                self.project.commit(name, before, text, rev)
            elif digest(self.project.scan()) != rev:
                raise Conflict('Source changed during refresh. Reload again.')
        except Exception:
            self.route, self.size, self.routes = old_route, old_size, old_routes
            self.page.set_viewport_size(self.size)
            self.runtime.sync(self.files, self.index)
            raise
        if name:
            if kind in ('undo', 'redo'):
                history = self.undo if kind == 'undo' else self.redo
                entry = history.pop()
                prior, prior_selection = entry[4:]
            else:
                self.redo.clear()
                prior = action.get('id')
                prior_selection = action.get('ids')
            stack = self.redo if kind == 'undo' else self.undo
            stack.append((name, before, prior, prior_selection, selected, selection))
            while len(stack) > MAX_STEPS or sum(len(h[1].encode()) for h in stack) > MAX_HISTORY:
                stack.pop(0)
        elif refresh and changed:
            self.undo.clear()
            self.redo.clear()
        self.files, self.index, self.revision = files, index, digest(files)
        return self.finish(result, selected, bool(name), kind == 'watch', patch, selection)

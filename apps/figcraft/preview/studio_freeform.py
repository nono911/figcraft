"""Measure authored React screens in the existing offline preview browser."""
import base64
import json
import time

DEVICES = (("desktop", 1440, 1000), ("mobile", 390, 844))
CAPTURE_HEIGHT = 2600
COMPOSITION_LIMIT = 28000


def settle(page):
    """Allow React effects, fonts and images to settle with a finite wait."""
    start = time.monotonic()
    page.wait_for_selector("#root > *", state="attached", timeout=4500)
    signature = None
    changed = time.monotonic()
    while time.monotonic() - start < 4.5:
        current = page.evaluate("""() => {
          const root = document.getElementById("root");
          return [document.fonts.status, document.images.length,
            [...document.images].filter(i => !i.complete).length,
            root.innerText.slice(0, 12000), root.scrollWidth, root.scrollHeight,
            [...root.querySelectorAll("*")].slice(0, 150).map(e => {
              const r=e.getBoundingClientRect(); return [r.x,r.y,r.width,r.height];
            })];
        }""")
        now = time.monotonic()
        if signature != current:
            signature = current
            changed = now
        if now-start >= 1.0 and now-changed >= .45 and current[0] == "loaded" and not current[2]:
            break
        page.wait_for_timeout(120)


# Coordinates are document CSS pixels, measured after responsive layout.
MEASURE = r"""({width, height, cap, media}) => {
  const nodes=[], controls=[], texts=[], surfaces=new Map(), siblings=new Map();
  const round = n => Math.round(n*10)/10;
  const box = r => [r.x+scrollX,r.y+scrollY,r.width,r.height].map(round);
  const intersects = (r,y) => r[0]<width && r[0]+r[2]>0 && r[1]<y && r[1]+r[3]>0;
  const intersect = (a,b) => {
    const x=Math.max(a[0],b[0]), y=Math.max(a[1],b[1]);
    return [x,y,Math.max(0,Math.min(a[0]+a[2],b[0]+b[2])-x),
                 Math.max(0,Math.min(a[1]+a[3],b[1]+b[3])-y)];
  };
  const paint = v => v && !["none","transparent","rgba(0, 0, 0, 0)"].includes(v);
  const clip = (s,l=180) => String(s || "").trim().slice(0,l);
  const mediaKey=s=>media[s.length+":"+s.slice(-96)] || (s.startsWith("data:")?s.slice(0,s.indexOf(";")):clip(s));
  const styles=[], styleMap=new Map();
  const saveStyle = obj => {
    const key=JSON.stringify(obj);
    if(!styleMap.has(key)) {styleMap.set(key,styles.length); styles.push(obj);}
    return styleMap.get(key);
  };
  const selector="button,input,select,textarea,a[href],[role=button],[role=checkbox],[role=tab],[role=switch]";
  const named = e => clip(e.getAttribute("aria-label") || e.labels?.[0]?.innerText || e.innerText || e.placeholder || e.title,140);
  const svgData=e=>{
    const fields=["d","points","x","y","x1","x2","y1","y2","cx","cy","r","rx","ry","width","height","transform","fill","stroke","stroke-width","stroke-linecap"];
    const paths=[...e.querySelectorAll("path,circle,ellipse,rect,polyline,polygon,line,text")].slice(0,22).map(p=>{
      const attrs={};
      for(const a of fields) if(p.hasAttribute(a)) attrs[a]=clip(p.getAttribute(a),460);
      if(p.localName==="text") attrs.text=clip(p.textContent,60);
      return [p.localName,attrs];
    });
    return {icon:clip(e.dataset.icon || e.getAttribute("aria-label")),viewBox:clip(e.getAttribute("viewBox")),paths};
  };
  const walk=(e,parent,depth,region)=>{
    if(nodes.length>=1500 || depth>60) return;
    const s=getComputedStyle(e), r=box(e.getBoundingClientRect()), tag=e.localName;
    if(s.display==="none" || s.opacity==="0" || ["script","style","template"].includes(tag)) return;
    const visible=intersect(r,region);
    if(s.visibility!=="visible" || visible[2]<=1 || visible[3]<=1 || !intersects(r,cap)) {
      if(tag!=="svg" && s.overflow==="visible") for(const c of e.children) walk(c,parent,depth+1,region);
      return;
    }
    const own=[...e.childNodes].filter(n=>n.nodeType===Node.TEXT_NODE && n.textContent.trim());
    const text=own.map(n=>n.textContent.trim()).join(" ").replace(/\s+/g," ").slice(0,320);
    const isControl=e.matches(selector), isImage=tag==="img", isSvg=tag==="svg";
    const style={display:s.display};
    const bg=paint(s.backgroundColor) || paint(s.backgroundImage);
    const border=[s.borderTopWidth,s.borderRightWidth,s.borderBottomWidth,s.borderLeftWidth].some(v=>parseFloat(v)>0);
    if(bg) style.background=s.backgroundColor;
    if(paint(s.backgroundImage)) style.gradient=clip(s.backgroundImage.replace(/url\(["']?(.*?)["']?\)/g,(_,src)=>"url("+mediaKey(src)+")"),240);
    if(border) style.border=[s.borderWidth,s.borderStyle,s.borderColor];
    if(parseFloat(s.borderRadius)) style.radius=s.borderRadius;
    if(paint(s.boxShadow)) style.shadow=clip(s.boxShadow);
    if(s.opacity!=="1") style.opacity=s.opacity;
    if(s.position!=="static") style.position=s.position;
    if(s.overflow!=="visible") style.overflow=s.overflow;
    if(s.transform!=="none") style.transform=clip(s.transform);
    if(s.padding!=="0px") style.padding=s.padding;
    if(s.margin!=="0px") style.margin=s.margin;
    if(s.display.includes("flex")) style.flex=[s.flexDirection,s.justifyContent,s.alignItems,s.flexWrap,s.gap];
    if(s.display.includes("grid")) style.grid=[clip(s.gridTemplateColumns),clip(s.gridTemplateRows),s.gap,s.justifyItems,s.alignItems];
    if(text || isControl || isSvg) style.font=[clip(s.fontFamily,100),s.fontSize,s.fontWeight,s.lineHeight,s.letterSpacing,s.fontStyle,s.color,s.textAlign];
    if(isImage) style.image=[s.objectFit,s.objectPosition];
    const node={id:nodes.length+1,p:parent,tag,box:r,s:saveStyle(style)};
    const cls=clip(e.getAttribute("class"),100); if(cls) node.class=cls;
    if(text) {
      node.text=text;
      const boxes=[];
      for(const n of own) {const range=document.createRange(); range.selectNode(n);
        for(const tr of range.getClientRects()) if(boxes.length<8) boxes.push(box(tr));}
      if(boxes.length) node.textBoxes=boxes;
    }
    if(isControl) node.control=named(e);
    if(isImage) {
      const src=e.currentSrc || e.getAttribute("src") || "";
      node.image={alt:clip(e.alt),src:mediaKey(src),
                  intrinsic:[e.naturalWidth || 0,e.naturalHeight || 0]};
    }
    if(isSvg) node.svg=svgData(e);
    const fold=intersects(visible,height);
    if(text) texts.push({text,fold,small:parseFloat(s.fontSize)<12,
      boxes:(node.textBoxes || [r]).map(b=>intersect(b,region))});
    if(isControl) controls.push({name:node.control,fold,box:r});
    if((bg || border || paint(s.boxShadow)) && r[2]>=80 && r[3]>=40) {
      const sig=[tag,Math.round(r[2]/12),Math.round(r[3]/12),style.background,style.border?.join("|"),style.radius,style.shadow].join("|");
      let item=surfaces.get(sig)||{count:0,tag,box:r.slice(2),radius:style.radius||"0px"};
      item.count++; surfaces.set(sig,item);
    }
    const children=[...e.children], groups=new Map();
    for(const child of children) {
      const rect=child.getBoundingClientRect(),cs=getComputedStyle(child);
      if(rect.width<60 || rect.height<32 || cs.visibility!=="visible" || cs.display==="none") continue;
      const sig=[child.localName,clip(child.getAttribute("class"),80),Math.round(rect.width/12),Math.round(rect.height/12)].join("|");
      groups.set(sig,(groups.get(sig)||0)+1);
    }
    for(const [sig,count] of groups) if(count>=3) siblings.set(sig,Math.max(siblings.get(sig)||0,count));
    nodes.push(node);
    const clipX=["auto","hidden","clip","scroll"].includes(s.overflowX);
    const clipY=["auto","hidden","clip","scroll"].includes(s.overflowY);
    const childRegion=intersect(region,[clipX?r[0]:0,clipY?r[1]:0,clipX?r[2]:width,clipY?r[3]:cap]);
    if(!isSvg && childRegion[2]>0 && childRegion[3]>0)
      for(const c of children) walk(c,node.id,depth+1,childRegion);
  };
  walk(document.body,0,0,[0,0,width,cap]);
  const count=(items,key)=>{
    const groups=new Map();
    for(const item of items) {const t=key(item); if(t) groups.set(t,1+(groups.get(t)||0));}
    return [...groups].filter(([t,n])=>n>1).sort((a,b)=>b[1]-a[1]).slice(0,12).map(([label,count])=>({label,count}));
  };
  const lit=texts.filter(t=>t.fold);
  const area=lit.flatMap(t=>t.boxes).reduce((sum,b)=>{const r=intersect(b,[0,0,width,height]);return sum+r[2]*r[3];},0);
  return {nodes,styles,viewport:[width,height],captureHeight:cap,
    metrics:{visibleNodes:nodes.length,aboveFold:{textElements:lit.length,characters:lit.reduce((s,t)=>s+t.text.length,0),
      textBoxCoveragePercent:round(Math.min(1,area/(width*height))*100),controls:controls.filter(c=>c.fold).length},
      repeatedSurfaces:[...surfaces.values()].filter(e=>e.count>=3).sort((a,b)=>b.count-a.count).slice(0,10),
      repeatedSiblingGroups:[...siblings].sort((a,b)=>b[1]-a[1]).slice(0,10).map(([signature,count])=>({signature,count})),
      repeatedLabels:count(texts,t=>t.text),repeatedControlNames:count(controls,t=>t.name),smallText:texts.filter(t=>t.small).length,
      tinyControls:controls.filter(c=>c.box[2]<32 || c.box[3]<32).slice(0,20).map(c=>({name:c.name,box:c.box})),
      controlsUnder44:controls.filter(c=>c.box[2]<44 || c.box[3]<44).length}};
}"""


def media_index(directory):
    """Map embedded data URLs back to their known bundled image ids."""
    result = {}
    for path in directory.glob("*.jpg"):
        uri = "data:image/jpeg;base64," + base64.b64encode(path.read_bytes()).decode()
        result[f"{len(uri)}:{uri[-96:]}"] = "/studio/"+path.name
    return result


def measure(page, width, height, capture_height, media=None):
    return page.evaluate(MEASURE, {"width": width, "height": height, "cap": capture_height,
                                   "media": media or {}})


def compact_json(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def byte_size(value):
    return len(compact_json(value).encode("utf-8"))


def bounded_composition(data):
    """Retain meaningful layers and their parents, with space for both responsive layouts."""
    result = {"format": 1, "units": "document CSS px; box=[x,y,w,h]; p=parent id; s=style index",
              "desktop": {}, "mobile": {}}
    for name, device in data.items():
        nodes, styles = device["nodes"], device["styles"]
        view = {"viewport": device["viewport"], "captureHeight": device["captureHeight"],
                "originalNodes": len(nodes), "nodes": [], "styles": []}
        result[name] = view
        ids = {n["id"]: n for n in nodes}
        selected, style_index = {}, {}
        def priority(n):
            meaningful = any(k in n for k in ("text", "control", "image", "svg"))
            prominent = n["tag"] in ("body", "main", "header", "nav", "section", "article", "aside", "h1", "h2")
            painted = any(k in styles[n["s"]] for k in ("background", "border", "shadow"))
            return (not (meaningful or prominent), not (meaningful or painted), n["box"][1]>=device["viewport"][1], n["id"])
        # Keep the actual photo references even when a long DOM exhausts
        # the general layer budget before the first below-fold course.
        photos=[{"box":n["box"],"src":n["image"]["src"]} for n in nodes
                if n.get("image",{}).get("src","").startswith("/studio/")]
        view["photos"]=[p for p in photos[:32] if len(p["src"])<=80]
        budget = (COMPOSITION_LIMIT-500)//2
        for candidate in sorted(nodes,key=priority):
            if candidate["id"] in selected:
                continue
            chain = []
            current = candidate
            while current and current["id"] not in selected:
                chain.append(current)
                current = ids.get(current["p"])
            copied=[]
            new_styles=dict(style_index)
            for node in reversed(chain):
                source_index=node["s"]
                if source_index not in new_styles:
                    new_styles[source_index]=len(new_styles)
                copied.append(dict(node,s=new_styles[source_index]))
            new_table=[styles[k] for k in new_styles]
            if byte_size({**view,"nodes":[*selected.values(),*copied],"styles":new_table})>budget:
                continue
            selected.update({n["id"]:n for n in copied})
            style_index=new_styles
        view["nodes"]=sorted(selected.values(),key=lambda n:n["id"])
        view["styles"]=[styles[k] for k in style_index]
        view["truncated"]=len(selected)<len(nodes)
    if byte_size(result)>COMPOSITION_LIMIT:
        raise ValueError("Composition exceeds bounded evidence size")
    return result


def sheet(browser, root, key):
    """Neutral blind-review PNG of both measured screenshots."""
    images=[]
    for name,_,_ in DEVICES:
        encoded=base64.b64encode((root/f"{key}-{name}.png").read_bytes()).decode()
        images.append(f'<img alt="{name}" src="data:image/png;base64,{encoded}">')
    doc="""<!doctype html><meta charset=utf-8><meta http-equiv=Content-Security-Policy content="default-src 'none';style-src 'unsafe-inline';img-src data:"><style>
      *{box-sizing:border-box}body{margin:0;background:#e9e9e9;display:flex;align-items:flex-start;justify-content:center;gap:18px;padding:18px}
      img{display:block;max-height:1500px;max-width:1120px;object-fit:contain;height:auto;width:auto}
      img+img{max-width:390px}
      </style>"""+"".join(images)
    page=browser.new_page(viewport={"width":1564,"height":1536},service_workers="block",accept_downloads=False)
    try:
        page.route("**/*",lambda route:route.abort())
        page.set_content(doc,wait_until="load",timeout=6500)
        bounds=page.evaluate("Math.min(1536,Math.ceil(Math.max(...Array.from(document.images).map(i=>i.getBoundingClientRect().bottom))+18))")
        page.screenshot(path=root/f"{key}-sheet.png",clip={"x":0,"y":0,"width":1564,"height":bounds},timeout=6500)
    finally:
        page.close()


def compare(root):
    """Pair the chosen native round and rendered React round without study metadata."""
    def read(name):
        path=root/name
        if path.is_symlink() or path.stat().st_size>1024*1024:
            raise ValueError("Invalid review record")
        return json.loads(path.read_text())
    def round_number(name):
        n=read(name)["round"]
        if type(n) is not int or not 0<=n<=3:
            raise ValueError("Invalid review round")
        return n
    native,web=round_number("canvas-best.json"),round_number("react-best.json")
    metrics=read(f"Web{web}.metrics.json")
    controls=read("controls.json")
    audit={"scope":"Selected entry screens. Counts describe evidence and do not prove equivalent behavior.",
           "canvasRound":native,"reactRound":web}
    doc="""<!doctype html><html><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1">
    <meta http-equiv=Content-Security-Policy content="default-src 'none';style-src 'unsafe-inline';img-src 'self' data:">
    <style>*{box-sizing:border-box}body{font:16px/1.55 system-ui,sans-serif;color:#1f3932;background:#f5f6f3;margin:auto;padding:24px;max-width:1800px}
    main{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:18px}
    img{width:100%;display:block;background:white;border:1px solid #cad3cd}h2{font-size:16px;margin:15px 0 8px}
    main.mobile{max-width:860px;margin:auto}@media(max-width:640px){main{grid-template-columns:1fr}body{padding:12px}}</style>
    <body><h1>Canvas + React</h1>"""
    for index,device in enumerate(("desktop","mobile")):
        row=metrics[device]
        detail={"nativeActionLayers":len(controls[device]["native"]),"webControls":len(controls[device]["react"])}
        detail.update({k:row.get(k) for k in ("brokenImages","overflow","unnamed","clippedThai","libraryIcons","freeform")})
        audit[device]=detail
        doc+=f'<main class="{device}">'
        for target,name in (("Native",f"Canvas{native}-{index}.png"),("React",f"Web{web}-{device}.png")):
            if not (root/name).is_file() or (root/name).is_symlink():
                raise ValueError("Missing selected comparison image")
            doc+=f'<section><h2>{target} · {device.title()}</h2><a href="{name}"><img alt="{target} {device}" src="{name}"></a></section>'
        doc+="</main>"
    doc+='<p><a href="pair.json">Screen evidence</a> · <a href="controls.json">Controls</a></p></body></html>'
    (root/"pair.json").write_text(json.dumps(audit,ensure_ascii=False,indent=2))
    (root/"Compare.html").write_text(doc)

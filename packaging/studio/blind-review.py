"""Generate an offline A/B sheet from two paired Studio Pro runs of the same brief."""
import argparse
import base64
import json
from pathlib import Path
import struct


def screenshot(path):
    if path.stat().st_size > 12_000_000:
        raise ValueError(f"Oversized screenshot: {path.name}")
    content = path.read_bytes()
    if content[:8] != b'\x89PNG\r\n\x1a\n':
        raise ValueError(f"Expected a PNG: {path.name}")
    width = struct.unpack(">I", content[16:20])[0]
    return width, "data:image/png;base64," + base64.b64encode(content).decode()


def read_run(root):
    def winner(key):
        review = json.loads((root / f"{key}-best.json").read_text())
        index = review["round"]
        if type(index) is not int or index not in range(4):
            raise ValueError("Invalid round")
        return index
    native, web = winner("canvas"), winner("react")
    canvas = sorted((screenshot(root/f"Canvas{native}-{i}.png") for i in range(2)), reverse=True)
    if canvas[0][0] == canvas[1][0]:
        raise ValueError("Indistinguishable native viewport widths")
    images = [entry[1] for entry in canvas]
    images.extend(screenshot(root/f"Web{web}-{size}.png")[1] for size in ("desktop", "mobile"))
    return (root/"request.txt").read_text().strip(), images


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("first", type=Path)
    parser.add_argument("second", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    prompt, first = read_run(args.first)
    other, second = read_run(args.second)
    if not prompt or prompt != other:
        parser.error("The prompts must match")
    data = json.dumps([prompt, first, second], ensure_ascii=False).replace("<", r"\u003c")
    with args.output.open("x", encoding="utf-8") as dest:
        dest.write(TEMPLATE.replace("__DATA__", data))


TEMPLATE = """<!doctype html><html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Studio · A/B</title><style>
body{margin:3%;font:17px/1.6 system-ui;color:#193e33;background:#f6f6f2}
section{display:flex;gap:12px;align-items:flex-start}img{max-width:100%;display:block;margin:auto}
a{flex:1;text-align:center;font-weight:600}button{font:inherit;cursor:pointer;padding:9px 24px;border:1px solid #b7c8bf;border-radius:10px;background:white;margin:4px}
button[aria-pressed=true]{background:#193e33;color:white}button:disabled{opacity:.55;cursor:default}
@media(max-width:700px){section{display:block}}</style>
<h1>Studio · A/B</h1><p id="brief"></p><main></main><button id="show" disabled>Reveal first / second</button><pre></pre><script>
const [brief,first,second]=__DATA__,names=['Native Desktop','Native Mobile','React Desktop','React Mobile'],votes=[],order=[0,1,0,1];
for(let i=3;i>0;i--){const j=crypto.getRandomValues(new Uint32Array(1))[0]%(i+1);[order[i],order[j]]=[order[j],order[i]]}
const show=document.getElementById('show');
document.getElementById('brief').textContent=brief;
names.forEach((name,i)=>{
 const group=document.createElement('article');group.innerHTML='<h2>'+name+'</h2><section></section>';
 const s=group.querySelector('section');
 [0,1].forEach(n=>{const a=document.createElement('a'),img=new Image();img.alt=n?'B':'A';img.src=(n===order[i]?first:second)[i];a.textContent=img.alt;a.append(img);s.append(a)});
 ['A','B','Tie'].forEach((label,n)=>{const b=document.createElement('button');b.textContent=label;
 b.onclick=()=>{votes[i]=n;group.querySelectorAll('button').forEach(t=>t.setAttribute('aria-pressed',t===b));show.disabled=Object.keys(votes).length!==4};group.append(b)});
 document.querySelector('main').append(group)
});
show.onclick=()=>{document.querySelectorAll('button').forEach(b=>b.disabled=true);
 document.querySelector('pre').textContent=names.map((name,i)=>name+' · A = '+(order[i]?'second':'first')+' · '+(votes[i]===2?'tie':votes[i]===order[i]?'first preferred':'second preferred')).join('\\n')};
</script></html>"""


if __name__ == "__main__":
    main()

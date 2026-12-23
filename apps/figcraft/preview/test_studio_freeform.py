import json
from pathlib import Path
import tempfile
import unittest

from playwright.sync_api import sync_playwright

import studio_freeform as freeform


class TestFreeform(unittest.TestCase):
    def test_real_responsive_measurement_after_async_update(self):
        with sync_playwright() as pw:
            browser=pw.chromium.launch(chromium_sandbox=True)
            measured={}
            with tempfile.TemporaryDirectory() as folder:
                root=Path(folder)
                for name,w,h in freeform.DEVICES:
                    page=browser.new_page(viewport={"width":w,"height":h})
                    page.set_content("""<style>
                    body{margin:0;color:#314151;font:16px Arial}
                    main{display:grid;grid-template-columns:repeat(3,1fr);gap:12px}
                    section{background:#eee;border-radius:8px;padding:18px}
                    button{width:24px;height:24px}
                    @media(max-width:500px){main{grid-template-columns:1fr}}
                    </style><div id=root><main></main></div>
                    <script>
                    setTimeout(()=>{document.querySelector('main').innerHTML=
                    Array.from({length:3},(_,i)=>'<section><h2>Heading '+i+'</h2><p>Duplicate</p><button aria-label="Open"><svg data-icon="custom" viewBox="0 0 24 24"><path d="M2 4L10 10"/></svg></button></section>').join('')},650)
                    </script>""")
                    freeform.settle(page)
                    data=freeform.measure(page,w,h,h)
                    measured[name]=data
                    self.assertEqual(data["metrics"]["aboveFold"]["controls"],3)
                    self.assertEqual(data["metrics"]["repeatedLabels"][0]["label"],"Duplicate")
                    self.assertEqual(len(data["metrics"]["tinyControls"]),3)
                    self.assertTrue(data["metrics"]["repeatedSurfaces"])
                    self.assertTrue(any(n.get("svg",{}).get("icon")=="custom" for n in data["nodes"]))
                    page.screenshot(path=root/f"Web0-{name}.png")
                    page.close()
                freeform.sheet(browser,root,"Web0")
                self.assertEqual((root/"Web0-sheet.png").read_bytes()[:8],b"\x89PNG\r\n\x1a\n")
            browser.close()
        composition=freeform.bounded_composition(measured)
        cards=[[n["box"] for n in composition[name]["nodes"] if n["tag"]=="section"] for name in ("desktop","mobile")]
        self.assertEqual(cards[0][0][1],cards[0][1][1])
        self.assertGreater(cards[1][1][1],cards[1][0][1])

    def test_below_fold_media_survive_bounded_measurement(self):
        nodes=[{"id":1,"p":0,"tag":"main","box":[0,0,390,844],"s":0}]
        nodes.extend({"id":i,"p":1,"tag":"p","box":[0,i,390,15],"s":0,"text":"ภาษาไทย"*40} for i in range(2,260))
        nodes.append({"id":260,"p":1,"tag":"img","box":[4,1012,112,70],"s":0,
                      "image":{"src":"/studio/workspace.jpg","alt":"Time management"}})
        screen={"nodes":nodes,"styles":[{"display":"block"}],"viewport":[390,844],"captureHeight":1800}
        data=freeform.bounded_composition(dict(desktop=screen,mobile=screen))
        self.assertLessEqual(freeform.byte_size(data),freeform.COMPOSITION_LIMIT)
        for key in ("desktop","mobile"):
            self.assertTrue(data[key]["truncated"])
            self.assertEqual(data[key]["photos"],[{"box":[4,1012,112,70],"src":"/studio/workspace.jpg"}])

    def test_composition_limit_and_retained_parents(self):
        nodes=[{"id":1,"p":0,"tag":"main","box":[0,0,390,844],"s":0}]
        nodes.extend({"id":i,"p":1,"tag":"p","box":[0,i,390,15],"s":0,"text":"ภาษาไทย"*40} for i in range(2,300))
        screen={"nodes":nodes,"styles":[{"display":"block"}],"viewport":[390,844],"captureHeight":844}
        data=freeform.bounded_composition(dict(desktop=screen,mobile=screen))
        self.assertLessEqual(freeform.byte_size(data),freeform.COMPOSITION_LIMIT)
        for name in ("desktop","mobile"):
            view=data[name]
            self.assertTrue(view["truncated"])
            ids={n["id"] for n in view["nodes"]}|{0}
            self.assertTrue(all(n["p"] in ids for n in view["nodes"]))
            self.assertGreater(len(ids),5)

    def test_pair_without_studies(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder)
            for name in ("canvas-best.json","react-best.json"):
                (root/name).write_text('{"round":0}')
            (root/"Web0.metrics.json").write_text(json.dumps({d:{"freeform":{"visibleNodes":6}} for d in ("desktop","mobile")}))
            (root/"controls.json").write_text(json.dumps({d:dict(native=[],react=[]) for d in ("desktop","mobile")}))
            for name in ("Canvas0-0.png","Canvas0-1.png","Web0-desktop.png","Web0-mobile.png"):
                (root/name).touch()
            freeform.compare(root)
            self.assertIn("Canvas0-1.png",(root/"Compare.html").read_text())
            self.assertEqual(json.loads((root/"pair.json").read_text())["desktop"]["freeform"]["visibleNodes"],6)

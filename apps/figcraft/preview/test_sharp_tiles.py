"""Sharp tile rendering against an original synthetic React preview."""
import base64
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
import time
import unittest

from preview import BOARD_MANIFEST, FILE_MANIFEST, Preview, Sources, sync_playwright
from react_source import COMPONENTS, MANIFEST, SHEET
from sharp_tiles import SharpTiles


class SharpTileTest(unittest.TestCase):
    file = "sample.dc.html"
    source_id = "4" * 32
    html = """<!doctype html><html><head><style>
body { margin: 0; background: white; }
svg { display: none; position: absolute; left: 440px; top: 330px; }
@media (min-width: 600px) { svg { display: block; } }
#timer { position: absolute; left: 440px; top: 390px; }
</style></head><body><x-dc><helmet></helmet>old</x-dc>
<script>let ticks = 0;
setInterval(() => document.getElementById("timer").textContent = ++ticks, 25);
</script></body></html>"""
    jsx = """export default function Board(){ return (/* @canvas */
<Page>
  <Svg width="90" height="54"><Path d="M2 2 L85 42" stroke="red" stroke-width="0.3" fill="none" /></Svg>
  <Div id="timer">0</Div>
</Page>
/* @endcanvas */); }"""

    @classmethod
    def setUpClass(cls):
        cls.playwright = sync_playwright().start()
        cls.addClassCleanup(cls.playwright.stop)

    def setUp(self):
        fixture = TemporaryDirectory()
        self.addCleanup(fixture.cleanup)
        self.root = Path(fixture.name)
        for file, data in {
            MANIFEST: json.dumps(dict(version=1)),
            FILE_MANIFEST: json.dumps([self.file]),
            BOARD_MANIFEST: json.dumps({self.file: [640, 420]}),
            ".figcraft-code-preview-id": self.source_id,
            COMPONENTS: "export const defaults = /* @defaults */ {} /* @enddefaults */;",
            SHEET: "/* @shared */",
            self.file: self.html,
            "src/pages/sample.tsx": self.jsx,
        }.items():
            path = self.root / file
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(data)
        self.worker = SharpTiles(Preview, Sources)
        self.addCleanup(self.worker.close)
        self.req = dict(root=fixture.name, sourceId=self.source_id, file=self.file,
                        x=430, y=325, width=100, height=90, scale=1, key="")

    def render(self, **changes):
        reply = self.worker.step(self.playwright, dict(self.req, **changes))
        self.assertTrue(reply["ok"])
        png = base64.b64decode(reply["png"])
        self.assertEqual(struct.unpack(">II", png[16:24]), (reply["width"], reply["height"]))
        return reply

    def test_subpixel_detail_at_high_scale_uses_full_board_viewport(self):
        low = self.render()
        high = self.render(scale=8)
        self.assertEqual((high["width"], high["height"]), (800, 720))
        # A subpixel SVG stroke has no fully saturated red at 1×, but is wider
        # than two device pixels at 8×. Enlargement of low cannot create red
        # pixels this saturated. A wide-viewport media query reveals the SVG.
        decoder = self.worker.renderer.browser.new_page()
        self.addCleanup(decoder.close)
        pure_red_count = """async data => {
          const img = new Image();
          img.src = "data:image/png;base64," + data;
          await img.decode();
          const c = document.createElement("canvas");
          c.width = img.width;
          c.height = img.height;
          const ctx = c.getContext("2d");
          ctx.drawImage(img, 0, 0);
          const d = ctx.getImageData(0, 0, c.width, c.height).data;
          let red = 0;
          for (let i = 0; i < d.length; i += 4) {
            if (d[i] > 250 && d[i+1] < 4 && d[i+2] < 4) red++;
          }
          return red;
        }"""
        self.assertEqual(decoder.evaluate(pure_red_count, low["png"]), 0)
        self.assertGreater(decoder.evaluate(pure_red_count, high["png"]), 100)

    def test_reuses_frozen_page_and_reloads_changed_key(self):
        first = self.render(scale=4)
        page = self.worker.renderer.page
        time.sleep(0.15)
        self.assertEqual(self.render(scale=4)["png"], first["png"])
        self.assertIs(self.worker.renderer.page, page)
        (self.root / "src/pages/sample.tsx").write_text(self.jsx.replace("red", "blue"))
        self.assertNotEqual(self.render(scale=4, key="changed")["png"], first["png"])
        self.assertIsNot(self.worker.renderer.page, page)

    def test_fractional_text_baseline_and_adjoining_tiles(self):
        # A fractional line box used to shift by a CSS pixel as soon as
        # Chromium switched its capture mode, even inside the viewport.
        html = self.html.replace("</style>", """
        #sample { position:absolute; top:53.375px; left:12px; line-height:1.35;
                  font-family:sans-serif; font-size:32px; font-weight:700 }
        </style>""")
        (self.root / self.file).write_text(html)
        (self.root / "src/pages/sample.tsx").write_text(
            self.jsx.replace("<Page>", '<Page><Div id="sample">ทดสอบ Pixel</Div>'))
        clip = dict(x=8, y=48, width=184, height=60)
        preview = Preview(self.playwright)
        self.addCleanup(preview.close)
        preview.open(dict(root=str(self.root), file=self.file, full=True))
        control = preview.page.screenshot(clip=clip, animations="disabled")
        scene = self.render(**clip)
        full = self.render(**clip, scale=8)
        left = self.render(**dict(clip, width=92), scale=8)
        right = self.render(**dict(clip, x=100, width=92), scale=8)
        decoder = self.worker.renderer.browser.new_page()
        self.addCleanup(decoder.close)
        equal = """async samples => {
            const decode = async data => {
                const im = new Image();
                im.src = "data:image/png;base64," + data;
                await im.decode();
                return im;
            };
            const [reference, ...tiles] = await Promise.all(samples.map(decode));
            const c = document.createElement("canvas");
            c.width = reference.width;
            c.height = reference.height;
            const ctx = c.getContext("2d");
            ctx.drawImage(reference, 0, 0);
            const original = ctx.getImageData(0,0,c.width,c.height).data;
            ctx.clearRect(0,0,c.width,c.height);
            let x = 0;
            for (const tile of tiles) {ctx.drawImage(tile,x,0); x += tile.width;}
            const joined = ctx.getImageData(0,0,c.width,c.height).data;
            return original.some(v=>v<160) && original.every((v,i)=>v===joined[i]);
        }"""
        self.assertTrue(decoder.evaluate(equal, [base64.b64encode(control).decode(), scene["png"]]))
        self.assertTrue(decoder.evaluate(equal, [full["png"], left["png"], right["png"]]))

    def test_external_svg_is_still_on_fresh_tile_pages(self):
        # SVG image animations do not share the document animation timeline.
        svg = self.root / "assets" / "mark.svg"
        svg.parent.mkdir()
        original = ('<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">'
                    '<style>@keyframes shift{from{transform:translateX(0)}to{transform:translateX(40px)}}'
                    'rect{animation:shift .4s linear infinite}</style>'
                    '<rect width="12" height="38" fill="red"/></svg>')
        svg.write_text(original)
        (self.root / FILE_MANIFEST).write_text(json.dumps([self.file, "assets/mark.svg"]))
        (self.root / self.file).write_text(
            self.html.replace("<body>", '<body><img src="assets/mark.svg" alt="">'))
        req = dict(x=0, y=0, width=64, height=64, scale=4)
        first = self.render(**req)
        time.sleep(.09)
        self.assertEqual(first["png"], self.render(**req)["png"])
        self.assertEqual(first["png"], self.render(key="reopen", **req)["png"])
        self.assertEqual(svg.read_text(), original)
        self.assertEqual(self.worker.renderer.page.locator("img").evaluate("el => el.naturalWidth"), 64)

    def test_refuses_invalid_source_or_tile(self):
        for changes in (
            dict(file="../sample.dc.html"), dict(sourceId="wrong"),
            dict(scale=0), dict(scale=9), dict(scale=True), dict(scale=8, width=193),
            dict(x=-1), dict(y=400), dict(width=0), dict(height=1.5),
            dict(root="relative"), dict(key=None),
        ):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.worker.step(self.playwright, dict(self.req, **changes))
        page_source = self.root / "src/pages/sample.tsx"
        page_source.unlink()
        page_source.symlink_to(self.root / self.file)
        with self.assertRaises(ValueError):
            self.worker.step(self.playwright, self.req)


if __name__ == "__main__":
    unittest.main()

"""Bounded high-density captures of the full-board React preview."""
import base64
import os
import struct
from urllib.parse import urlsplit

from unified_board import UnifiedEditor

MAX_SCALE = 8
MAX_TILE_EDGE = 1536

# Match the overview screenshot's treatment of finite and infinite animations.
# After settling, the worker also pauses Chromium's clock so every tile sees
# the same script and animation state.
SETTLE = """
async () => {
  await Promise.race([document.fonts.ready, new Promise(resolve => setTimeout(resolve, 1500))]);
  for (const animation of document.getAnimations()) {
    if (!animation.effect) continue;
    try {
      if (Number.isFinite(animation.effect.getComputedTiming().endTime)) animation.finish();
      else animation.cancel();
    } catch {}
  }
  const style = document.createElement("style");
  style.textContent = "* { caret-color: transparent !important; }";
  document.documentElement.append(style);
}
"""


class SharpTiles:
    def __init__(self, renderer_type, sources_type):
        self.renderer_type = renderer_type
        self.sources_type = sources_type
        self.renderer = None
        self.cdp = None
        self.identity = None

    def close(self):
        if self.renderer:
            self.renderer.close()
            self.renderer = None
        self.cdp = self.identity = None

    def discard_page(self):
        self.cdp = self.identity = None
        if not self.renderer:
            return
        if self.renderer.context:
            self.renderer.context.close()
            self.renderer.context = self.renderer.page = None
        if self.renderer.sources:
            self.renderer.sources.close()
            self.renderer.sources = None

    @staticmethod
    def clip(req):
        scale, x, y, width, height = (req.get(field) for field in ("scale", "x", "y", "width", "height"))
        if any(type(value) is not int for value in (scale, x, y, width, height)):
            raise ValueError("Invalid sharp tile coordinates")
        if (not 1 <= scale <= MAX_SCALE or x < 0 or y < 0
                or not 1 <= width * scale <= MAX_TILE_EDGE
                or not 1 <= height * scale <= MAX_TILE_EDGE):
            raise ValueError("Invalid sharp tile dimensions")
        return dict(scale=scale, x=x, y=y, width=width, height=height)

    def step(self, playwright, req):
        clip = self.clip(req)
        file, marker, key = (req.get(field) for field in ("file", "sourceId", "key"))
        if (not isinstance(file, str) or not isinstance(marker, str)
                or not isinstance(key, str) or len(key) > 512):
            raise ValueError("Invalid sharp tile source")
        component = req.get("component")
        if component is not None and (not isinstance(component, str) or not 1 <= len(component) <= 128):
            raise ValueError("Invalid component name")
        sources = self.sources_type(req.get("root"))
        try:
            if not sources.react or sources.read_regular(".figcraft-code-preview-id").decode() != marker:
                raise ValueError("React project disconnected")
            if file not in sources.boards:
                raise ValueError("Board is outside imported source permissions")
            width, height = sources.boards[file]
            if clip["x"] + clip["width"] > width or clip["y"] + clip["height"] > height:
                raise ValueError("Sharp tile is outside the board")
            sources.read(file)
            sources.read_regular(sources.react.path(file))
            root_info = os.fstat(sources.fd)
            identity = (sources.root, root_info.st_dev, root_info.st_ino, marker, file, key, width, height, component)
            if self.identity != identity or not self.renderer.valid_page():
                if self.renderer is None:
                    self.renderer = self.renderer_type(playwright)
                self.discard_page()
                self.renderer.sources, sources = sources, None
                self.renderer.operation = "open"
                self.renderer.open(dict(root=str(self.renderer.sources.root), file=file, full=True), defer=True)
                self.renderer.static_svg = True
                self.renderer.overrides.clear()
                if component is not None:
                    # Build only the named definition from this project's checked
                    # registry. Never accept markup or a file path from the canvas.
                    if not self.renderer.sources.react.unified:
                        raise ValueError("Not a linked shared component")
                    editor = UnifiedEditor(self.renderer, marker)
                    editor.focus = component
                    data, css, _ = editor.snapshot()
                    _, markup, *_ = editor.prepare_board(data, css)
                    self.renderer.overrides = {**css, file: markup}
                self.renderer.new_context()
                self.renderer.page.clock.install()
                self.renderer.load()
                if not self.renderer.valid_page() or urlsplit(self.renderer.page.url).path.lstrip("/") != file:
                    raise ValueError("Navigation left the requested board")
                page = self.renderer.page
                page.evaluate(SETTLE)
                page.wait_for_timeout(35)
                self.cdp = self.renderer.context.new_cdp_session(page)
                # Pause JavaScript's clock without pausing the browser's
                # compositor. It must still be able to repaint at each scale.
                page.clock.pause_at(page.evaluate("Date.now() + 200"))
                self.cdp.send("Animation.setPlaybackRate", {"playbackRate": 0})
                self.identity = identity
            if self.renderer.errors:
                raise ValueError(self.renderer.errors[-1])
            # Chromium repaints the requested device-pixel clip directly. The
            # page retains its CSS viewport and the output is bounded by the tile,
            # even when the board itself is thousands of CSS pixels wide.
            # Every clip lies inside the CSS viewport. Capturing beyond it can
            # change Chromium text baseline rounding, even for in-bounds clips.
            png = self.cdp.send("Page.captureScreenshot", {
                "format": "png", "fromSurface": True, "captureBeyondViewport": False,
                "clip": clip,
            })["data"]
            output = (clip["width"] * clip["scale"], clip["height"] * clip["scale"])
            header = base64.b64decode(png[:32])
            if header[:8] != b"\x89PNG\r\n\x1a\n" or struct.unpack(">II", header[16:24]) != output:
                raise ValueError("Unexpected sharp tile size")
            return dict(ok=True, png=png, width=output[0], height=output[1])
        except Exception:
            self.discard_page()
            raise
        finally:
            if sources is not None:
                sources.close()

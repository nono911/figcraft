#!/usr/bin/env python3
"""Local, process-isolated renderer for imported code-preview boards."""

import base64
import hashlib
import json
import os
import re
from pathlib import Path
import stat
import sys
import time
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright


# Isolated Python only imports editor code from this application.
sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
try:
    from react_source import ReactProject, ReactEditor, COMPONENTS, SHEET
    from unified_components import COMPONENT_FILE, SharedComponents
    from live_repo import LiveRepo
    from unified_board import UnifiedEditor
    from sharp_tiles import SharpTiles
finally:
    del sys.path[0]

ORIGIN = "https://preview.figcraft.invalid"
BOARDS = {"V2Home.dc.html", "V2Desktop.dc.html"}
SCRIPTS = {"_runtime/react.js", "_runtime/react-dom.js", "_runtime/support.js"}
SOURCE_LIMIT = 16 * 1024 * 1024
MAX_LINE = 1024 * 1024
MAX_TEXT = 256 * 1024
MAX_EDGE = 8192
MAX_PIXELS = 8 * 1024 * 1024
TIMEOUT_MS = 5000
FILE_MANIFEST = ".figcraft-code-preview-files.json"
BOARD_MANIFEST = ".figcraft-code-preview-boards.json"
DESIGN_BOARDS = ".figcraft-design-boards.json"
MAX_FILES = 4096
MAX_BATCH = 100

# Only the explicitly routed local files can provide executable content.
# Inline scripts/styles are part of the exported boards. The sandbox forbids
# popup, form, download, device and embedded document capabilities.
CSP = "; ".join([
    "default-src 'none'",
    "script-src 'self' 'unsafe-inline' 'unsafe-eval'",
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data: blob:",
    "font-src 'self' data:",
    "connect-src 'self'",
    "object-src 'none'",
    "frame-src 'none'",
    "worker-src 'none'",
    "base-uri 'none'",
    "form-action 'self'",
    "sandbox allow-scripts allow-same-origin allow-forms",
])
PERMISSIONS = ", ".join(
    f"{feature}=()" for feature in (
        "camera", "microphone", "geolocation", "payment", "usb", "serial",
        "bluetooth", "clipboard-read", "clipboard-write", "display-capture",
    )
)

# Fixed host-side inspection. No expressions, selectors or paths supplied
# by the document or protocol caller are evaluated.
OBSERVE = r"""
() => {
  const controls = [];
  function describe(el) {
    const r = el.getBoundingClientRect(), css = getComputedStyle(el);
    const x = r.x + r.width / 2, y = r.y + r.height / 2;
    const top = document.elementFromPoint(x, y);
    return {
      tag: el.tagName.toLowerCase(), id: el.id,
      template: el.getAttribute("data-dc-tpl"), role: el.getAttribute("role"),
      text: (el.innerText || el.getAttribute("aria-label") || "").slice(0, 250),
      label: el.getAttribute("aria-label") ||
        (el.labels ? [...el.labels].map(label => label.innerText).join(" ") : ""),
      placeholder: el.getAttribute("placeholder"), href: el.getAttribute("href"),
      type: el.getAttribute("type"),
      value: el.type === "password" ? null : (el.value ?? null),
      checked: el.checked ?? null, pressed: el.getAttribute("aria-pressed"),
      expanded: el.getAttribute("aria-expanded"),
      selected: el.getAttribute("aria-selected"), disabled: !!el.disabled ||
        el.getAttribute("aria-disabled") === "true",
      rect: {x:r.x, y:r.y, width:r.width, height:r.height},
      visible: !!r.width && !!r.height && css.visibility !== "hidden" &&
        css.display !== "none",
      hit: !!top && (top === el || el.contains(top))
    };
  }
  for (const el of document.querySelectorAll(
      "[data-dc-tpl],button,a,input,textarea,select,[role=button],[role=checkbox]," +
      "[role=radio],[role=tab],[contenteditable=true],[tabindex]")) {
    if (controls.length >= 4096) break;
    controls.push(describe(el));
  }
  return {
    body: (document.body?.innerText || "").slice(0, 50000),
    controls, dialogs: [...document.querySelectorAll("[role=dialog],dialog")]
      .filter(el => el.getClientRects().length && getComputedStyle(el).visibility !== "hidden")
      .map(el => el.innerText.slice(0, 10000)),
    active: document.activeElement ? describe(document.activeElement) : null,
    scroll: {x: scrollX, y: scrollY}, url: location.pathname + location.hash
  };
}
"""
FOCUS = r"""
() => {
  const el = document.activeElement;
  return !!el && (el.isContentEditable ||
    (["INPUT", "TEXTAREA", "SELECT"].includes(el.tagName) && !el.disabled));
}
"""
SELECTION = r"""
() => {
  const el = document.activeElement;
  if (el?.type === "password") return {text: "", editable: false};
  if (el && typeof el.selectionStart === "number") {
    return {text: el.value.slice(el.selectionStart, el.selectionEnd),
            editable: !el.readOnly && !el.disabled};
  }
  return {text: getSelection()?.toString() || "", editable: !!el?.isContentEditable};
}
"""
PASTE = r"""
text => {
  // The native app supplies only the clipboard text explicitly pasted here.
  // Document clipboard permission stays denied.
  const el = document.activeElement;
  if (!el) return false;
  const data = new DataTransfer();
  data.setData("text/plain", text);
  const event = new ClipboardEvent("paste", {
    bubbles: true, cancelable: true, clipboardData: data
  });
  return el.dispatchEvent(event);
}
"""

# Fixed generic state extraction for source-vs-Present comparisons. The
# template lookup takes only an attribute value and occurrence index.
BATCH_STATE = r"""
() => {
  const tpl = el => el.getAttribute('data-dc-tpl');
  const field = el => [tpl(el), el.tagName.toLowerCase(), el.type || null,
    el.type === 'password' ? null : (el.value ?? null), el.checked ?? null,
    el.selectedIndex ?? null, !!el.disabled];
  const active = document.activeElement;
  return {
    body: (document.body?.innerText || '').slice(0, 50000),
    fields: [...document.querySelectorAll('input,textarea,select')].slice(0, 4096).map(field),
    marked: [...document.querySelectorAll('[aria-selected],[aria-pressed],[aria-expanded],[aria-checked],[aria-disabled],details')]
      .slice(0, 4096).map(el => [tpl(el), el.tagName.toLowerCase(),
        el.getAttribute('aria-selected'), el.getAttribute('aria-pressed'),
        el.getAttribute('aria-expanded'), el.getAttribute('aria-checked'),
        el.getAttribute('aria-disabled'), el.open ?? null]),
    dialogs: [...document.querySelectorAll('[role=dialog],dialog')]
      .filter(el => el.getClientRects().length && getComputedStyle(el).visibility !== 'hidden')
      .map(el => el.innerText.slice(0, 10000)),
    active: active ? field(active) : null,
    scroll: {x: scrollX, y: scrollY}, url: location.pathname + location.hash
  };
}
"""
BATCH_TARGET = r"""
({template, nth, scroll, fallback}) => {
  const el = [...document.querySelectorAll('[data-dc-tpl]')]
    .filter(el => {
      const r = el.getBoundingClientRect(), css = getComputedStyle(el);
      return el.getAttribute('data-dc-tpl') === template && r.width > 0 &&
        r.height > 0 && css.visibility !== 'hidden' && css.display !== 'none';
    })[nth];
  if (!el) return null;
  if (scroll) el.scrollIntoView({block:'center',inline:'center'});
  const r = el.getBoundingClientRect(), css = getComputedStyle(el);
  const left = Math.max(0, r.left), right = Math.min(innerWidth, r.right);
  const top = Math.max(0, r.top), bottom = Math.min(innerHeight, r.bottom);
  let x = (left + right) / 2, y = (top + bottom) / 2;
  const visible = !!el.getClientRects().length && r.width > 0 && r.height > 0 &&
    css.visibility !== 'hidden' && css.display !== 'none';
  const inViewport = right > left && bottom > top;
  const hitsTarget = (px, py) => {
    const hit = document.elementFromPoint(px, py);
    return !!hit && (hit === el || el.contains(hit));
  };
  let hit = inViewport && hitsTarget(x, y), alternate = false;
  if (fallback && visible && !hit) {
    const fractions = [0.5, 0.25, 0.75, 0.1, 0.9];
    search: for (const box of el.getClientRects()) {
      const l = Math.max(0, box.left), r = Math.min(innerWidth, box.right);
      const t = Math.max(0, box.top), b = Math.min(innerHeight, box.bottom);
      if (r <= l || b <= t) continue;
      for (const fy of fractions) for (const fx of fractions) {
        const px = l + fx * (r-l), py = t + fy * (b-t);
        if (hitsTarget(px, py)) {
          x = px; y = py; hit = true; alternate = true;
          break search;
        }
      }
    }
  }
  const disabled = el.matches(':disabled') || !!el.closest('[aria-disabled="true"]');
  return {x,y,visible,inViewport,hit,alternate,
    disabled,readOnly: !!el.readOnly,tag:el.tagName.toLowerCase(), type:el.type || null,
    template, href:el.getAttribute('href'),
    value:el.type === 'password' ? null : (el.value ?? null),
    checked:el.checked ?? null, options:el.options?.length ?? null,
    pressed:el.getAttribute('aria-pressed'), expanded:el.getAttribute('aria-expanded'),
    selected:el.getAttribute('aria-selected')};
}
"""


def normalized(text):
    return " ".join(text.split())


def digest(value):
    data = json.dumps(value, ensure_ascii=False, separators=(",", ":"))
    return hashlib.sha256(data.encode("utf-8")).hexdigest()


def compact_state(raw):
    return {
        "body_hash": digest(normalized(raw["body"])),
        "fields_hash": digest(raw["fields"]),
        "marked_hash": digest(raw["marked"]),
        "dialogs": [normalized(text) for text in raw["dialogs"]],
        "active": raw["active"], "scroll": raw["scroll"],
        "url": raw["url"].lstrip("/"),
    }


def public_url(value):
    """Describe attempted destinations without returning URL credentials or queries."""
    parts = urlsplit(value)
    if f"{parts.scheme}://{parts.netloc}" == ORIGIN:
        return (parts.path.lstrip("/") or "/") + ("#" + parts.fragment if parts.fragment else "")
    if parts.scheme in ("http", "https", "ws", "wss"):
        host = parts.hostname or "unknown"
        if ":" in host:
            host = f"[{host}]"
        try:
            if parts.port:
                host += f":{parts.port}"
        except ValueError:
            pass
        return f"{parts.scheme}://{host}{parts.path}" + ("#" + parts.fragment if parts.fragment else "")
    return f"{parts.scheme or 'unknown'}: blocked"


def viewport(req, old=None):
    fallback = old or {}
    width = req.get("width", fallback.get("width"))
    height = req.get("height", fallback.get("height"))
    if (
        type(width) is not int or type(height) is not int
        or not 1 <= width <= MAX_EDGE or not 1 <= height <= MAX_EDGE
        or width * height > MAX_PIXELS
    ):
        raise ValueError("Invalid preview dimensions")
    return {"width": width, "height": height}


def number(req, field):
    value = req.get(field)
    if type(value) not in (int, float) or not -100_000 <= value <= 100_000:
        raise ValueError(f"Invalid {field}")
    return value


def input_text(req, field, limit=MAX_TEXT):
    value = req.get(field)
    if not isinstance(value, str) or len(value) > limit:
        raise ValueError(f"Invalid {field}")
    return value


class Sources:
    def __init__(self, root):
        if not isinstance(root, str) or not Path(root).is_absolute():
            raise ValueError("Imported source root must be absolute")
        directory = Path(root)
        if directory.is_symlink():
            raise ValueError("Imported source root may not be a symbolic link")
        self.latest = 0
        self.root = directory.resolve(strict=True)
        self.fd = os.open(self.root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            self.load_manifests()
            self.react = ReactProject(self) if self.marker_exists(".figcraft-react.json") else None
        except Exception:
            self.close()
            raise

    @staticmethod
    def safe_name(name):
        return (
            isinstance(name, str) and len(name) <= 512
            and all(part not in ("", ".", "..") and re.fullmatch(r"[A-Za-z0-9_.-]+", part)
                    for part in name.split("/"))
        )

    @staticmethod
    def resource_type(name):
        if name in SCRIPTS:
            return "script", "text/javascript; charset=utf-8"
        if name.startswith("assets/") and name.endswith(".svg"):
            return "image", "image/svg+xml"
        if name.startswith("assets/") and name.endswith(".webp"):
            return "image", "image/webp"
        if name.startswith("ds/") and name.endswith(".css"):
            return "stylesheet", "text/css; charset=utf-8"
        if name.startswith("ds/") and name.endswith(".json"):
            return "fetch", "application/json; charset=utf-8"
        return None

    def marker_exists(self, name):
        try:
            os.stat(name, dir_fd=self.fd, follow_symlinks=False)
            return True
        except FileNotFoundError:
            return False

    def load_manifests(self):
        have_files = self.marker_exists(FILE_MANIFEST)
        have_boards = self.marker_exists(BOARD_MANIFEST)
        if not have_files and not have_boards:
            # Goal 01 folders predate the generated source manifests.
            self.files = BOARDS | SCRIPTS
            self.boards = {"V2Home.dc.html": [390, 1552], "V2Desktop.dc.html": [1280, 1395]}
            return
        if have_files != have_boards:
            raise ValueError("Imported source permission manifests are incomplete")
        files = json.loads(self.read_regular(FILE_MANIFEST))
        boards = json.loads(self.read_regular(BOARD_MANIFEST))
        if (not isinstance(files, list) or len(files) > MAX_FILES or not files
                or not all(self.safe_name(name) for name in files)
                or len(set(files)) != len(files) or not isinstance(boards, dict) or not boards):
            raise ValueError("Invalid imported source permissions")
        # Only generated draft pages may extend the original permissions.
        # Never grant access to additional scripts, assets or nested paths.
        if self.marker_exists(DESIGN_BOARDS):
            extra = json.loads(self.read_regular(DESIGN_BOARDS))
            if (not isinstance(extra, dict) or len(files) + len(extra) > MAX_FILES
                    or any(not re.fullmatch(r"DesignCopy[0-9]+_[0-9]+[.]dc[.]html", name)
                           or name in boards for name in extra)):
                raise ValueError("Invalid design copy manifest")
            files.extend(extra)
            boards.update(extra)
        self.files = set(files)
        self.boards = boards
        if set(boards) != {name for name in files if name.endswith(".html") and "/" not in name and not name.startswith(".")}:
            raise ValueError("Imported board permissions do not match the file manifest")
        for name, dimensions in boards.items():
            if not isinstance(dimensions, list) or len(dimensions) != 2:
                raise ValueError("Invalid imported board dimensions")
            viewport({"width": dimensions[0], "height": dimensions[1]})
        if not all(name in boards or self.resource_type(name) for name in files):
            raise ValueError("Unsupported file in imported source permissions")

    def close(self):
        os.close(self.fd)

    def read(self, name):
        if name not in self.files:
            raise ValueError("Source file is not allowed for this preview")
        return self.read_regular(name)

    def read_regular(self, name):
        if not self.safe_name(name):
            raise ValueError("Unsafe imported source path")
        directory = self.fd
        try:
            parts = name.split("/")
            for part in parts[:-1]:
                child = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=directory)
                if directory != self.fd:
                    os.close(directory)
                directory = child
            fd = os.open(
                parts[-1],
                os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                dir_fd=directory,
            )
            with os.fdopen(fd, "rb") as source:
                info = os.fstat(source.fileno())
                if (
                    not stat.S_ISREG(info.st_mode) or info.st_nlink != 1
                    or info.st_size > SOURCE_LIMIT
                ):
                    raise ValueError(f"Invalid imported source file: {name}")
                self.latest = max(self.latest, info.st_mtime_ns)
                data = source.read(SOURCE_LIMIT + 1)
                if len(data) > SOURCE_LIMIT:
                    raise ValueError(f"Imported source file exceeds limit: {name}")
                return data
        except OSError:
            raise ValueError(f"Missing or unsafe imported source file: {name}") from None
        finally:
            if directory != self.fd:
                os.close(directory)


class Preview:
    def __init__(self, playwright):
        self.browser = playwright.chromium.launch(
            headless=True,
            chromium_sandbox=True,
            args=[
                "--host-resolver-rules=MAP * ~NOTFOUND",
                "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
                "--disable-background-networking",
                "--disable-sync",
                "--no-pings",
            ],
        )
        self.sources = None
        self.editor = None
        self.saved_editors = {}
        self.overrides = {}
        self.static_svg = False
        self.context = None
        self.page = None
        self.file = None
        self.size = None
        self.denied = []
        self.attempted = None
        self.errors = []
        self.operation = None
        self.history = []
        self.full = True
        self.destination = None

    def close(self):
        try:
            if self.context:
                self.context.close()
        finally:
            try:
                if self.sources:
                    self.sources.close()
            finally:
                self.browser.close()

    def deny(self, value, reason):
        entry = {"url": public_url(value), "reason": reason}
        if entry not in self.denied and len(self.denied) < 100:
            self.denied.append(entry)

    def route(self, route):
        request = route.request
        parsed = urlsplit(request.url)
        name = parsed.path.lstrip("/")
        same_origin = f"{parsed.scheme}://{parsed.netloc}" == ORIGIN
        navigation = request.is_navigation_request()
        main_navigation = navigation and request.frame == self.page.main_frame
        board = same_origin and name in self.sources.boards and main_navigation
        if main_navigation and self.operation not in ("open", "reset", "reload", "back"):
            self.attempted = public_url(request.url)
        resource = self.sources.resource_type(name) if name in self.sources.files else None
        allowed_resource = resource and (
            request.resource_type == resource[0]
            or resource[0] == "fetch" and request.resource_type == "xhr"
        )
        if not (same_origin and request.method == "GET" and (board or allowed_resource)):
            self.deny(request.url, "Outside allowed sources")
            if main_navigation:
                self.attempted = public_url(request.url)
                # A 204 navigation response leaves the existing document in
                # place. No bytes from the attempted destination are loaded.
                route.fulfill(status=204, body="")
            else:
                route.abort("blockedbyclient")
            return
        if board and name != self.file:
            # Defer cross-board navigation until the current user action is
            # complete, so the next document starts at its own viewport size.
            self.destination = request.url
            route.fulfill(status=204, body="")
            return
        try:
            if board and self.sources.react and name not in self.overrides:
                data = self.sources.react.compile(name)
            else:
                data = self.overrides[name] if name in self.overrides else self.sources.read(name)
        except (ValueError, OSError) as error:
            self.errors.append(str(error))
            route.abort("failed")
            return
        mime = "text/html; charset=utf-8" if board else resource[1]
        # External SVG images run on an independent animation timeline.
        # Keep their CSS still across design tiles, leaving playback alone.
        if self.static_svg and mime == "image/svg+xml" and b"animation" in data:
            body, end, tail = data.rpartition(b"</svg>")
            if end and not tail.strip():
                data = body + b"<style>*{animation:none!important;transition:none!important}</style>" + end + tail
        route.fulfill(
            status=200, body=data, content_type=mime,
            headers={
                "content-security-policy": CSP,
                "permissions-policy": PERMISSIONS,
                "x-content-type-options": "nosniff",
                "cache-control": "no-store",
            },
        )

    def websocket(self, route):
        self.deny(route.url, "WebSocket blocked")
        # A routed socket is a disconnected mock unless connect_to_server()
        # is called. Never call it. Closing here in sync Playwright can stall
        # Chromium navigation; an inert mock cannot send or receive network data.

    def console(self, msg):
        # CSP violations may be stopped before a Playwright request exists.
        # Record only the blocked origin, never console content from a board.
        if msg.type == "error" and "Content Security Policy" in msg.text:
            # Chromium reports the denied resource URL in its diagnostic.
            # Keep only the origin (or local relative name), not the message.
            match = re.search(r"""https?://[^\s'"<>]+""", msg.text)
            url = match.group().rstrip(".,;)") if match else ""
            if url and public_url(url) not in self.sources.boards:
                self.deny(url, "Content Security Policy blocked a resource")
            elif len(self.denied) < 100:
                entry = {"url": "blocked", "reason": "Content Security Policy blocked a resource"}
                if entry not in self.denied:
                    self.denied.append(entry)

    def new_context(self):
        if self.context:
            self.context.close()
        self.errors.clear()
        self.denied.clear()
        self.context = self.browser.new_context(
            viewport=self.size, device_scale_factor=1, offline=True,
            accept_downloads=False, service_workers="block", permissions=[],
            java_script_enabled=True,
        )
        self.context.set_default_timeout(TIMEOUT_MS)
        self.context.set_default_navigation_timeout(TIMEOUT_MS)
        self.context.route("**/*", self.route)
        self.context.route_web_socket("**/*", self.websocket)
        self.page = self.context.new_page()
        self.page.on("pageerror", lambda error: self.errors.append(str(error)[:400]))
        self.page.on("console", self.console)
        # No browser dialogs or extra windows escape the preview surface.
        self.page.on("dialog", lambda dialog: dialog.dismiss())
        self.page.on("filechooser", lambda chooser: chooser.set_files([]))
        self.context.on("page", lambda page: page.close() if page != self.page else None)

    def board_size(self, file):
        width, height = self.sources.boards[file]
        if not self.full:
            height = min(height, 844 if width <= 600 else 900)
        return viewport({"width": width, "height": height})

    def load(self, url=None, settle=80):
        # A missing board is a recoverable error before Chromium navigates.
        self.sources.read(self.file)
        self.page.goto(url or f"{ORIGIN}/{self.file}", wait_until="load")
        self.page.wait_for_timeout(settle)

    def follow_navigation(self, settle=80):
        for _ in range(8):
            if not self.destination:
                return
            url, self.destination = self.destination, None
            file = urlsplit(url).path.lstrip("/")
            if file not in self.sources.boards:
                raise ValueError("Invalid board navigation")
            self.history.append((self.file, self.size.copy(), self.page.url))
            if len(self.history) > 256:
                self.history.pop(0)
            self.file = file
            self.size = self.board_size(file)
            self.page.set_viewport_size(self.size)
            self.load(url, settle=settle)
        raise ValueError("Too many consecutive board navigations")

    def open(self, req, *, defer=False):
        if self.context:
            self.context.close()
            self.context = None
            self.page = None
        root = req.get("root")
        if not isinstance(root, str) or not Path(root).is_absolute():
            raise ValueError("Imported source root must be absolute")
        if self.sources is None or not isinstance(root, str) or self.sources.root != Path(root).resolve():
            sources = Sources(root)
            if self.sources is not None:
                self.sources.close()
            self.sources = sources
        file = req.get("file")
        if isinstance(file, str) and file not in self.sources.boards and file.startswith("DesignCopy"):
            self.sources.load_manifests()
        if file not in self.sources.boards:
            raise ValueError("Board is outside imported source permissions")
        self.file = file
        self.full = req.get("full", True) is True
        self.size = viewport(req, self.board_size(file))
        self.full = req.get("full", self.size == self.board_size(file)) is True
        self.history.clear()
        self.destination = None
        if not defer:
            self.new_context()
            self.load()

    def back(self):
        if not self.history:
            raise ValueError("No previous board")
        self.file, self.size, url = self.history.pop()
        self.destination = None
        self.errors.clear()
        self.page.set_viewport_size(self.size)
        self.load(url)

    def reset(self, req):
        self.size = viewport(req, self.size)
        self.full = req.get("full", self.size["height"] == self.sources.boards[self.file][1]) is True
        self.history.clear()
        self.destination = None
        self.new_context()
        self.load()

    def valid_page(self):
        if not self.page:
            return False
        location = urlsplit(self.page.url)
        return (
            f"{location.scheme}://{location.netloc}" == ORIGIN
            and location.path.lstrip("/") in self.sources.boards
        )

    def clean_batch_board(self, file, size):
        self.file = file
        self.size = size.copy()
        self.destination = None
        self.attempted = None
        self.history.clear()
        self.errors.clear()
        if self.valid_page():
            self.page.evaluate("() => { localStorage.clear(); sessionStorage.clear(); }")
        self.context.clear_cookies()
        if self.page.viewport_size != self.size:
            self.page.set_viewport_size(self.size)
        self.load(settle=35)
        # The clean-state navigation is setup, not the tested point.
        self.attempted = None

    @staticmethod
    def validate_points(req):
        points = req.get("points")
        if not isinstance(points, list) or not 1 <= len(points) <= MAX_BATCH:
            raise ValueError("Batch must contain between 1 and 100 points")
        for point in points:
            if not isinstance(point, dict):
                raise ValueError("Invalid batch point")
            template = point.get("template")
            nth = point.get("nth", 0)
            if (not isinstance(template, (int, str)) or type(template) is bool
                    or not re.fullmatch(r"[A-Za-z0-9_-]{1,128}", str(template))
                    or type(nth) is not int or not 0 <= nth <= 4095
                    or not isinstance(point.get("kind"), str)):
                raise ValueError("Invalid batch target")
        return points

    def batch_point(self, point, fallback=False):
        started = time.monotonic()
        template = str(point["template"])
        nth = point.get("nth", 0)
        kind = point["kind"]
        target_args = {"template": template, "nth": nth, "scroll": False}
        result = {"id": point.get("id"), "template": template, "nth": nth, "kind": kind}
        try:
            if self.errors:
                raise ValueError(self.errors[-1])
            target = self.page.evaluate(BATCH_TARGET, target_args)
            if target and target["visible"] and (not target["inViewport"] or fallback and not target["hit"]):
                if fallback:
                    result["initial_target"] = target
                self.page.evaluate(BATCH_TARGET, {**target_args, "scroll": True})
                target = self.page.evaluate(BATCH_TARGET, {**target_args, "fallback": fallback})
            result["target"] = target
            result["hit"] = bool(target and target["hit"])
            result["disabled"] = bool(target and target["disabled"])
            if not target or not target["visible"]:
                result.update(classification="unreachable", reason="Target missing or hidden")
                return result
            if target["disabled"]:
                result.update(classification="disabled", reason="Control disabled")
                return result
            if not target["hit"]:
                result.update(classification="blocked", reason="Target covered or outside viewport")
                return result
            before = compact_state(self.page.evaluate(BATCH_STATE))
            result["before"] = before
            if target["tag"] == "select":
                if target["options"] and target["options"] > 1:
                    # Chromium's headless native picker has no usable OS list.
                    # Selection is a fixed browser control operation only.
                    selector = f'[data-dc-tpl="{template}"]:visible'
                    self.page.locator(selector).nth(nth).select_option(index=1, timeout=TIMEOUT_MS)
                else:
                    self.page.mouse.click(target["x"], target["y"])
            else:
                self.page.mouse.click(target["x"], target["y"])
                if (kind in ("text", "textarea", "search", "tel") and not target["readOnly"]
                        and target["tag"] in ("input", "textarea")):
                    self.page.keyboard.press("Meta+a")
                    self.page.keyboard.insert_text("0812345678" if kind == "tel" else "ทดสอบ")
            self.page.wait_for_timeout(60)
            self.follow_navigation(settle=35)
            if not self.valid_page():
                raise ValueError("Navigation left imported board permissions")
            if self.errors:
                raise ValueError(self.errors[-1])
            after = compact_state(self.page.evaluate(BATCH_STATE))
            result["after"] = after
            result["attempted_url"] = self.attempted
            if self.attempted is not None or before["url"] != after["url"]:
                classification = "navigation"
            elif after["dialogs"] != before["dialogs"]:
                classification = "dialog"
            elif any(before[key] != after[key] for key in ("body_hash", "fields_hash", "marked_hash")):
                classification = "state"
            else:
                classification = "unchanged"
            result["classification"] = classification
            if before["url"] == after["url"]:
                result["target_after"] = self.page.evaluate(BATCH_TARGET, target_args)
            return result
        except Exception as error:
            result.update(classification="error", reason=str(error)[:400])
            return result
        finally:
            result["timing_ms"] = round((time.monotonic() - started) * 1000, 1)

    def batch(self, req):
        points = self.validate_points(req)
        started = time.monotonic()
        file, size, full = self.file, self.size.copy(), self.full
        results = []
        for point in points:
            try:
                self.clean_batch_board(file, size)
                results.append(self.batch_point(point, fallback=req.get("fallback") is True))
            except Exception as error:
                results.append({"id": point.get("id"), "template": str(point["template"]),
                                "nth": point.get("nth", 0), "kind": point["kind"],
                                "classification": "error", "reason": str(error)[:400]})
        self.full = full
        self.clean_batch_board(file, size)
        reply = self.frame(capture=req.get("capture") is True)
        reply["results"] = results
        reply["timing_ms"] = round((time.monotonic() - started) * 1000, 1)
        return reply

    def frame(self, capture=True, settled=False):
        reply = {
            "ok": True, "file": self.file, "url": public_url(self.page.url),
            "width": self.size["width"], "height": self.size["height"],
            "can_back": bool(self.history), "focus": self.page.evaluate(FOCUS),
            "denied": self.denied,
        }
        if self.sources.react:
            reply.update(self.sources.react.receipt(self.file))
        if capture:
            png = self.page.screenshot(type="png", animations="disabled" if settled else "allow", timeout=TIMEOUT_MS)
            reply["png"] = base64.b64encode(png).decode("ascii")
        if self.attempted:
            reply["attempted_url"] = self.attempted
        return reply

    def run(self, req):
        op = req.get("op")
        self.operation = op
        self.attempted = None
        selection = None
        if op == "open" and req.get("editor") is True:
            # Isolated Python ignores the script directory. Load only the bundled
            # siblings of this helper, never modules from the linked project.
            # Never add generated files to the signed application bundle.
            sys.dont_write_bytecode = True
            sys.path.insert(0, str(Path(__file__).resolve().parent))
            try:
                from visual_edit import Editor
            finally:
                del sys.path[0]
            if (self.sources is not None and isinstance(req.get("root"), str)
                    and self.sources.root == Path(req["root"]).resolve()):
                if isinstance(self.editor, UnifiedEditor) and self.editor.focus is None:
                    self.saved_editors[self.editor.file] = self.editor
                    if len(self.saved_editors) > 2:
                        self.saved_editors.pop(next(iter(self.saved_editors)))
            else:
                self.saved_editors.clear()
            self.editor = None
            self.overrides.clear()
            self.open(req, defer=True)
            editor = ReactEditor if self.sources.react else Editor
            if self.sources.react and self.sources.react.unified:
                editor = UnifiedEditor
            saved = self.saved_editors.pop(self.file, None)
            if (saved is not None and self.full and saved.files is self.sources
                    and saved.marker.decode() == req.get("sourceId")):
                try:
                    if saved.snapshot()[2] == saved.revision:
                        self.editor = saved
                except (OSError, ValueError):
                    # The retained history is invalid when any enrolled source changed.
                    pass
            if self.editor is None:
                self.editor = editor(self, req.get("sourceId"))
            return self.editor.handle({"kind": "reload"})
        if op == "design" and self.editor is not None:
            return self.editor.handle(req["action"])
        if op == "open":
            self.editor = None
            self.saved_editors.clear()
            self.overrides.clear()
        elif self.editor is not None:
            raise ValueError("This is an editor session")
        if op == "open":
            self.open(req)
        elif not self.page:
            raise ValueError("Open a preview first")
        elif op == "reset":
            self.reset(req)
        elif op == "back":
            self.back()
        elif op == "reload":
            self.errors.clear()
            self.denied.clear()
            self.load()
        elif not self.valid_page():
            raise ValueError("The preview has left its allowed board; Reload to recover")
        elif op == "batch":
            return self.batch(req)
        elif op == "click":
            self.page.mouse.click(number(req, "x"), number(req, "y"))
        elif op == "wheel":
            self.page.mouse.move(number(req, "x"), number(req, "y"))
            self.page.mouse.wheel(number(req, "dx"), number(req, "dy"))
        elif op == "text":
            self.page.keyboard.insert_text(input_text(req, "text"))
        elif op == "key":
            self.page.keyboard.press(input_text(req, "key", 100))
        elif op == "paste":
            value = input_text(req, "text")
            if self.page.evaluate(PASTE, value):
                self.page.keyboard.insert_text(value)
        elif op in ("copy", "cut"):
            selected = self.page.evaluate(SELECTION)
            selection = selected["text"][:MAX_TEXT]
            if op == "cut" and selection and selected["editable"]:
                self.page.keyboard.press("Backspace")
        elif op not in ("frame", "observe"):
            raise ValueError("Unknown preview operation")

        # Wait for the UI to settle after scroll or a DOM event.
        if op in ("click", "wheel", "text", "key", "paste", "cut"):
            self.page.wait_for_timeout(80)
        self.follow_navigation()
        if not self.valid_page():
            destination = public_url(self.page.url)
            self.attempted = self.attempted or destination
            # Non-HTTP page navigations cannot be intercepted by URL routes.
            # Destroy this context and re-open the board to fail closed.
            denied = self.denied.copy()
            self.reset({})
            for entry in denied:
                if entry not in self.denied and len(self.denied) < 100:
                    self.denied.append(entry)
        if self.errors:
            raise ValueError(self.errors[-1])
        cover = op == "open" and req.get("cover") is True
        reply = self.frame(capture=not cover and req.get("capture", True) is not False,
                           settled=req.get("settled", op == "open") is True)
        if cover:
            jpeg = self.page.screenshot(type="jpeg", quality=85, animations="disabled", timeout=TIMEOUT_MS)
            reply["cover"] = base64.b64encode(jpeg).decode("ascii")
        if selection is not None:
            reply["selection"] = selection
        if op == "observe":
            reply["observation"] = self.page.evaluate(OBSERVE)
        return reply


class CoverSync:
    """One linked React project. Never use the live editor or its form state."""

    def __init__(self):
        self.module_hash = None
        self.components = {}
        self.renderer = None
        self.last_render = 0

    def close(self):
        if self.renderer:
            self.renderer.close()
            self.renderer = None

    def definitions(self, module):
        key = hashlib.sha256(module).digest()
        if key == self.module_hash:
            return self.components
        definitions = SharedComponents(module.decode()).definitions
        result = {}

        def visit(name):
            if name not in result:
                item = definitions[name]
                children = [visit(n.component) for n in item.parser.nodes if n.component in definitions]
                result[name] = digest([item.body, children])
            return result[name]

        for name in definitions:
            visit(name)
        self.module_hash, self.components = key, result
        return result

    def scan(self, req, names):
        files = Sources(req["root"])
        try:
            if not files.react or files.read_regular(".figcraft-code-preview-id").decode() != req["sourceId"]:
                raise ValueError("React project disconnected")
            files.latest = 0
            common = [hashlib.sha256(files.read_regular(path)).hexdigest() for path in (COMPONENTS, SHEET)]
            components = self.definitions(files.read_regular(COMPONENT_FILE)) if files.react.unified else {}
            latest = files.latest
            result = {}
            for name in names:
                files.latest = latest
                path = files.react.path(name)
                page = files.read_regular(path)
                # Only literal JSX tags are executable in an imported board. Imports
                # can list unused components; changes to those do not invalidate it.
                tags = set(re.findall(r"<([A-Z][A-Za-z0-9]{0,79})\b", page.decode()))
                used = [(tag, components[tag]) for tag in sorted(tags & components.keys())]
                key = digest([common, used, path, hashlib.sha256(page).hexdigest(),
                              hashlib.sha256(files.read(name)).hexdigest(), files.boards[name]])
                result[name] = (key, files.latest, files.boards[name])
            return result
        finally:
            files.close()

    def step(self, playwright, req):
        # Re-evaluate before every capture: rapid saves coalesce and a later
        # edit cannot be overwritten by the completion of a stale capture.
        known = req["known"]
        current = self.scan(req, known)
        baseline = {}
        pending = []
        for name, (key, modified, size) in current.items():
            if known[name] is None and (not req["saved"] or modified <= req["saved"]):
                baseline[name] = key
            elif known[name] != key:
                pending.append(name)
        reply = dict(ok=True, baseline=baseline, more=bool(pending))
        if not pending:
            if time.monotonic() - self.last_render > 10:
                self.close()
            return reply
        name = pending[0]
        key, _, (width, height) = current[name]
        if self.renderer is None:
            self.renderer = Preview(playwright)
        try:
            frame = self.renderer.run(dict(op="open", root=req["root"], file=name,
                                           width=width, height=height, full=True, cover=True))
            if frame["file"] == name and self.scan(req, [name])[name][0] == key:
                reply.update(file=name, key=key, cover=frame["cover"])
        finally:
            self.last_render = time.monotonic()
            # Do not leave scripts, audio or timers running in an idle worker.
            if self.renderer.context:
                self.renderer.context.close()
                self.renderer.context = self.renderer.page = None
            if self.renderer.sources:
                self.renderer.sources.close()
                self.renderer.sources = None
        return reply


def serve():
    # A protocol caller can request only the operations implemented above.
    # The document is rendered in a distinct Chromium process with its own
    # sandbox and context and has no access to these stdin/stdout pipes.
    with sync_playwright() as playwright:
        preview = repo = None
        covers = CoverSync()
        sharp = SharpTiles(Preview, Sources)
        try:
            while True:
                line = sys.stdin.buffer.readline(MAX_LINE + 1)
                if not line:
                    break
                if len(line) > MAX_LINE or not line.endswith(b"\n"):
                    print(json.dumps({"ok": False, "error": "Invalid request line"}), flush=True)
                    break
                try:
                    req = json.loads(line)
                    if not isinstance(req, dict):
                        raise ValueError("Expected an object")
                    if req.get("op") == "close":
                        print(json.dumps({"ok": True, "url": "", "focus": False}), flush=True)
                        break
                    if req.get("op") == "coverSync" and preview is None and repo is None:
                        reply = covers.step(playwright, req)
                    elif req.get("op") == "sharpTile" and preview is None and repo is None:
                        reply = sharp.step(playwright, req)
                    elif req.get("op") == "repoOpen" and preview is None and repo is None:
                        repo = LiveRepo(playwright)
                        try:
                            reply = repo.open(req)
                        except Exception:
                            repo.close()
                            repo = None
                            raise
                    elif repo is not None:
                        if req.get("op") != "design":
                            raise ValueError("Expected a repository action")
                        reply = repo.handle(req["action"])
                    else:
                        if preview is None:
                            if req.get("op") != "open":
                                raise ValueError("Open a preview first")
                            preview = Preview(playwright)
                        reply = preview.run(req)
                except Exception as error:
                    reply = {"ok": False, "error": str(error)[:500]}
                    if preview:
                        reply["denied"] = preview.denied
                        if preview.file is not None and preview.size is not None:
                            reply.update(file=preview.file, width=preview.size["width"],
                                         height=preview.size["height"], can_back=bool(preview.history))
                        if preview.attempted:
                            reply["attempted_url"] = preview.attempted
                try:
                    print(json.dumps(reply, ensure_ascii=True), flush=True)
                except BrokenPipeError:
                    # The closing canvas no longer needs the pending response.
                    break
        finally:
            covers.close()
            sharp.close()
            if repo is not None:
                repo.close()
            if preview is not None:
                preview.close()


if __name__ == "__main__":
    serve()

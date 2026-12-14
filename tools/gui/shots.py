"""The GUI's screenshots and page checks.

    tools/gui/shots.sh run [--only a,b] [--smoke c,d] [--quick] [--workers N] [--keep] [--report R] [--reuse]
                           [--no-throttle] [--timed all|plan|none] [--no-warm]
    RIG_NS=gui rig/in.sh ~/tools/pw/bin/python -I tools/gui/shots.py run [...]
    python3 -I tools/gui/shots.py accept [--only a,b]               # current shots become the baseline

Screens come from tools/gui/screens.json (see its "_doc"): each a path of the GUI, the data scenario
it needs (tools/gui/fixture.py; "down" for dredgr stopped), a `ready` selector meaning "data on
screen", optional setup `steps`, measured `interact` steps, allowed console lines and statuses, and
budgets. Each screen is loaded in a fresh browser context per viewport (desktop 1440x900, mobile
390x844 as a phone) and theme (prefers-color-scheme light and dark), served by the scenario's dredgr
itself (built into its binary; a warm instance's through `Relay`). Checked on every page (a
failure fails the run):
- console: no error or warning (but the screen's `allow_console` patterns); exception: no uncaught
  one; csp: no violation; request-failed, status: no failed request, no status >= 400 (but
  `allow_failed`, `allow_status`); external: nothing but the GUI's own origin;
- openapi: every request to a dredgr route (DREDGR_ROUTES, what api.rs routes before the GUI) is a
  method and path of crates/dredgr-server/src/openapi.json: the feeds, the grabs, /ping,
  Prowlarr's API and its backup files are not the GUI's; any other path is a GUI file (a missing
  one fails `status`);
- viewport: laid out at the device's width (the viewport meta); overflow: no horizontal overflow;
  cls: layout shift 0; rows: no list or table above 200 rows; truncated: no text cut short (an
  ellipsis, a line clamp, a clip) without a title on it, around it or in it to read it whole;
  row-min: each shown child of an element with `data-row-min` (px) is at least that tall (a list that
  draws one window of rows first sizes the window by it); large-read: none of LARGE_READS (the API's
  answers that are large whatever the data) is asked before the screen's data is on screen (`ready`;
  without one, the first contentful paint), but the screen's `large_reads`;
- axe: no axe-core violation (WCAG 2.0 to 2.2 A and AA, best practice; a target-size one beside a
  sticky or fixed bar judged again in view); focus: every element Tab
  reaches shows a visible change when focused; ready: the `ready` selector appears in 10 s;
- budgets: first-load (HTML, CSS, JS as sent, gzipped, before ready) <= 50 KB on every page; per
  screen `budget`: `ready_ms` (unthrottled), `ready_ms_throttled` (4x CPU), `ready_ms_rtt` (every
  answer RTT_MS late, Chromium's emulated network latency; desktop, light, the median of
  READY_RUNS fresh loads), `render_ms` (ready minus
  the end of the last `render_after` API answer, a path or a list); `interact` steps under 4x CPU: the longest event of an
  interaction <= 100 ms (INP). The 4x CPU budgets hold for the median of THROTTLED_RUNS fresh loads
  (one run swings by a third under the emulated throttle); `ready_ms` for the median of
  READY_RUNS fresh loads of each page (one run is no verdict either).
Pages of quiet screens (no steps, only waits, or `parallel`) are checked WORKERS at once, each
worker its own Chromium; every timing budget (`ready_ms`, `render_ms`, the 4x CPU runs) is measured
afterwards with nothing else running, so its numbers are not shared with other pages. The
time to data on screen of a page checked beside others is reported as ready_busy_ms, never judged.
`--smoke`: those screens get the smoke pass only (one page: the screen's first viewport and theme,
desktop and light unless it has only others; every page check above but the
shot, ARIA, axe, focus and the timing budgets): tools/gui/check.sh's targeted mode (target.py).
`--quick` (tools/gui/check.sh's default while building): every screen run by the quick pass:
each viewport in one theme (light unless it has only dark), the page loads (ready), console,
exception, csp, request-failed, status, external, openapi, and a shot with no baseline compared;
no first-load, overflow, CLS, rows, truncated, row-min, large-read, ARIA, axe, focus, timing,
whole-GUI size or contrast.
Once per run: gui-size (every file of the GUI gzipped -9, summed) <= WHOLE_GUI (243 KB); contrast: each
`@contrast --fg on --bg <ratio>` line of tools/gui/contrast.txt (or in a comment of a GUI stylesheet)
holds in light and dark.
Flagged, not failed (to be looked at): a pixel difference from the baseline screenshot, an ARIA
snapshot differing from the baseline's. Shots, ARIA snapshots, diff images and report.json in
.rig/gui/shots/current/, baselines in .rig/gui/shots/baseline/ (`accept`). Browser time is set to
the scenario's fill time plus 10 min, so relative times read the same each run; UTC, en-US.

Scenarios: tools/gui/shots.sh lends each run warm instances (tools/gui/warm.py, `--warm`: the
scenario live in a namespace of its own, reached through a unix socket), one per bring-up this run
makes (`bringups`), in the order it makes them; an instance older than WARM_MAX_S, or none left, and
the scenario is brought up fresh here as before. A scenario is brought up when a screen first needs
it; a `fresh` screen gets one per viewport and theme, the screen after it one of its own. Each
instance's report (`<manifest>.usage`): "changed" once anything but a read reached its dredgr
(`changes_dredgr`: a search, a feed or a grab count as changes), so warm.py never lends it again.
`--untimed a,b`: those screens' timing budgets (the 5 loads alone, the 4x CPU runs) are not measured;
shots.sh passes the screens nothing changed since the last passing check can affect (`prep`,
tools/gui/target.py's plan; `--timed all` there measures every one, as tools/gui/check.sh does;
`--timed none`, none: a look at the page checks alone).

Refuses `run` outside a rig namespace. tools/gui/shots_test.py proves each check fails on a planted
fault and a clean page passes.
"""

import argparse
import base64
import concurrent.futures
import dataclasses
import datetime
import difflib
import functools
import gzip
import json
import os
import pathlib
import queue
import re
import shutil
import socket
import socketserver
import statistics
import subprocess
import sys
import threading
import time
import urllib.parse

sys.dont_write_bytecode = True

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCREENS = ROOT / "tools/gui/screens.json"
CONTRAST = ROOT / "tools/gui/contrast.txt"
OUT = ROOT / ".rig/gui/shots"
OPENAPI = ROOT / "crates/dredgr-server/src/openapi.json"
STATE = ROOT / ".rig/gui"
DREDGR = ("127.0.0.1", 9696)


def pin(name):
    """A version pinned in rig/pins.env."""
    return next(l.split("=", 1)[1].strip() for l in (ROOT / "rig/pins.env").read_text().splitlines()
                if l.startswith(name + "="))


SCENARIOS = ("empty", "imported", "stress", "failing", "apps", "login", "down")


def dredgr_routes(src=ROOT / "crates/dredgr-server/src"):
    """The paths dredgr answers before the GUI, as api.rs's `handle_from` routes them: the native
    API's prefix, the paths it compares whole, then the arms of its match on the path's segments
    but the last (the GUI's). Raises when that code no longer reads as expected."""
    api = (src / "api.rs").read_text()
    m = re.search(r"pub async fn handle_from\b(.*?)\n}\n", api, re.S)
    body = m and m.group(1)
    prefix = re.search(r'^pub const PREFIX: &str = "(/[^"]+)";$', (src / "native.rs").read_text(), re.M)
    segments = body and re.search(r"let segments: Vec<&str> = path\.trim_matches\('/'\)\.split\('/'\)\.collect\(\);"
                                  r"(.*?)\n\s*_ => \{?\s*return crate::gui::serve\(", body, re.S)
    if not (body and prefix and "path.strip_prefix(crate::native::PREFIX)" in body and segments):
        raise SystemExit("shots.py: api.rs's handle_from no longer routes as dredgr_routes reads it")
    alts = [re.escape(prefix.group(1)) + "(/.*)?", *(re.escape(w) for w in re.findall(r'if path == "(/[^"]*)"', body))]
    for arm in re.findall(r"^\s*\[([^\]]*)\] =>", segments.group(1), re.M):
        part = ""
        for seg in (x.strip() for x in arm.split(",")):
            if seg == "..":
                part += "(/.*)?"
            elif re.fullmatch(r'"[^"/]+"', seg):
                part += "/" + re.escape(seg[1:-1])
            elif re.fullmatch(r"[a-z_]+", seg):
                part += "/[^/]+"
            else:
                raise SystemExit(f"shots.py: dredgr_routes cannot read api.rs's route [{arm}]")
        alts.append(part)
    return re.compile("^(" + "|".join(alts) + ")/*$")


DREDGR_ROUTES = dredgr_routes()
DOWN = re.compile(r"/dredgr/v1/")

VIEWPORTS = {"desktop": {"viewport": {"width": 1440, "height": 900}},
             "mobile": {"viewport": {"width": 390, "height": 844}, "is_mobile": True, "has_touch": True}}
THEMES = ("light", "dark")
FIRST_LOAD = 50 * 1024
WHOLE_GUI = 243 * 1024
INP_MS = 100
# One run under Chromium's emulated 4x CPU throttle swings by a third (64 to 152 ms for one click):
# a budget holds for the median of these runs.
THROTTLED_RUNS = 5
# The round trip `ready_ms_rtt` is measured under: on loopback a request after main.js costs
# nothing, so only a latency tells a screen that fetches its files in one round from one that
# needs two.
RTT_MS = 50
READY_RUNS = 5
WORKERS = 3
WARM_MAX_S = 540
CLOCK_AHEAD_S = 600
SITE_GETS = {"/dredgr/v1/search"}
QUIET_STEPS = {"wait", "hover", "sleep"}
MAX_ROWS = 200
LARGE_READS = ("/dredgr/v1/openapi.json", "/dredgr/v1/definitions")
PAST_SKELETON_MS = 400
READY_TIMEOUT = 10_000
PRESSURE = pathlib.Path("/proc/pressure")
SHOT_MAX_HEIGHT = 6000
TABS = 60
AXE_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"]

INIT_JS = r"""
(() => {
  const g = window.__gui = {cls: 0, shifts: [], events: [], csp: [], ready: null};
  const describe = n => !n ? '?' : n.nodeType !== 1 ? '#text' :
    n.localName + (n.id ? '#' + n.id : '') + (n.classList.length ? '.' + [...n.classList].join('.') : '');
  try {
    new PerformanceObserver(l => { for (const e of l.getEntries()) if (!e.hadRecentInput) {
      g.cls += e.value;
      g.shifts.push({value: +e.value.toFixed(4), at: Math.round(e.startTime),
                     nodes: (e.sources || []).map(s => describe(s.node))});
    } }).observe({type: 'layout-shift', buffered: true});
    new PerformanceObserver(l => { for (const e of l.getEntries()) if (e.interactionId)
      g.events.push({name: e.name, duration: e.duration, id: e.interactionId});
    }).observe({type: 'event', durationThreshold: 16, buffered: true});
  } catch (e) {}
  document.addEventListener('securitypolicyviolation', e => g.csp.push(
    `${e.violatedDirective} ${e.blockedURI || 'inline'} at ${e.sourceFile || '?'}:${e.lineNumber}`));
  const sel = READY;
  if (sel && window === window.top) {
    const t = () => {
      if (g.ready === null && document.querySelector(sel)) {
        g.ready = -1; obs.disconnect();
        requestAnimationFrame(() => { g.ready = performance.now(); });
      }
    };
    const obs = new MutationObserver(t);
    obs.observe(document, {childList: true, subtree: true, attributes: true, characterData: true});
  }
})();
"""

# Only Date is shifted: Playwright's clock also fakes performance.now() and breaks resource timing.
CLOCK_JS = r"""
(() => {
  const D = Date, off = START - D.now();
  class Shifted extends D {
    constructor(...a) { if (a.length) super(...a); else super(D.now() + off); }
    static now() { return D.now() + off; }
  }
  window.Date = Shifted;
})();
"""

RESOURCES_JS = "() => performance.getEntriesByType('resource').map(r => ({name: r.name, end: r.responseEnd}))"

COLLECT_JS = r"""
([maxRows, readyAt]) => {
  const describe = n => n.localName + (n.id ? '#' + n.id : '') +
    (n.classList.length ? '.' + [...n.classList].join('.') : '');
  const de = document.documentElement, g = window.__gui;
  const rows = [];
  for (const el of document.querySelectorAll('*')) {
    let n = 0;
    for (const c of el.children) if (c.matches('tr, li, [role=row], [role=option], [role=listitem]')) n++;
    if (n > maxRows) rows.push(`${describe(el)}: ${n}`);
  }
  const short = [];
  for (const el of document.querySelectorAll('[data-row-min]')) {
    const min = Number(el.dataset.rowMin);
    for (const c of el.children) {
      const height = c.getBoundingClientRect().height;
      if (c.getClientRects().length && height < min) short.push(`${describe(c)} in ${describe(el)}: ${height} px < ${min} px`);
    }
  }
  const cut = [];
  for (const el of document.body.querySelectorAll('*')) {
    if (cut.length >= 8 || el.closest('svg, input, select, textarea, .visually-hidden')) continue;
    const cs = getComputedStyle(el), hides = v => v === 'hidden' || v === 'clip';
    const wide = hides(cs.overflowX) && el.scrollWidth > el.clientWidth + 1;
    const tall = cs.webkitLineClamp !== 'none' && hides(cs.overflowY) && el.scrollHeight > el.clientHeight + 1;
    if (!(wide || tall) || el.clientWidth < 2 || !el.getClientRects().length || !el.textContent.trim()) continue;
    if (el.closest('[title]') || el.querySelector('[title]')) continue;
    cut.push(`${describe(el)} "${el.textContent.trim().replace(/\s+/g, ' ').slice(0, 60)}"`);
  }
  const fcp = performance.getEntriesByName('first-contentful-paint')[0];
  const nav = performance.getEntriesByType('navigation')[0];
  const until = readyAt > 0 ? readyAt : Infinity;
  const first = nav ? [[nav.name, nav.encodedBodySize]] : [];
  const resources = [];
  for (const r of performance.getEntriesByType('resource')) {
    resources.push({name: r.name, type: r.initiatorType, start: r.startTime, end: r.responseEnd});
    if (!['fetch', 'xmlhttprequest', 'beacon'].includes(r.initiatorType) && r.startTime <= until)
      first.push([r.name, r.encodedBodySize]);
  }
  return {overflow: Math.max(0, de.scrollWidth - de.clientWidth), layout: de.clientWidth, height: de.scrollHeight, rows, short, cut, first,
          resources, fcp: fcp ? fcp.startTime : null, cls: g.cls, shifts: g.shifts, csp: g.csp, ready: g.ready, events: g.events};
}
"""

FOCUS_SIG = r"""
() => { window.__focusSig = el => {
  const cs = getComputedStyle(el);
  const clear = c => /^(transparent|rgba\(.*,\s*0\)|.*\/\s*0\))$/.test(c.trim());
  const line = (style, width, color, extra) =>
    style === 'none' || style === 'hidden' || !(parseFloat(width) > 0) || clear(color) ? 'none' : [style, width, color, extra].join(' ');
  const sides = ['top', 'right', 'bottom', 'left'].map(s => line(cs.getPropertyValue(`border-${s}-style`),
    cs.getPropertyValue(`border-${s}-width`), cs.getPropertyValue(`border-${s}-color`), ''));
  return [line(cs.outlineStyle, cs.outlineWidth, cs.outlineColor, cs.outlineOffset), cs.boxShadow, ...sides,
          cs.backgroundColor, cs.backgroundImage, cs.color, cs.textDecorationLine].join('|');
}; }
"""
FOCUS_BEFORE_JS = r"""
() => {
  if (document.activeElement && document.activeElement !== document.body) document.activeElement.blur();
  const sel = 'a[href], button, input, select, textarea, summary, [tabindex], [contenteditable]';
  window.__unfocused = new Map();
  for (const el of document.querySelectorAll(sel)) window.__unfocused.set(el, window.__focusSig(el));
}
"""
FOCUS_NOW_JS = r"""
() => {
  const el = document.activeElement;
  if (!el || el === document.body || el === document.documentElement) return null;
  if (!window.__seen) window.__seen = new Set();
  const describe = n => n.localName + (n.id ? '#' + n.id : '') +
    (n.classList.length ? '.' + [...n.classList].join('.') : '') +
    (n.textContent.trim() ? ` "${n.textContent.trim().slice(0, 30)}"` : '');
  if (window.__seen.has(el)) return {again: true, what: describe(el)};
  window.__seen.add(el);
  const before = window.__unfocused.get(el), now = window.__focusSig(el);
  const visible = before === undefined ? !now.startsWith('none|none|') : before !== now;
  return {again: false, what: describe(el), visible};
}
"""

CONTRAST_JS = r"""
(pairs) => {
  const cv = document.createElement('canvas'); cv.width = cv.height = 1;
  const cx = cv.getContext('2d', {willReadFrequently: true});
  const probe = document.createElement('div'); document.body.append(probe);
  const resolve = name => { probe.style.color = `var(${name})`; return getComputedStyle(probe).color; };
  const paint = (c, under) => {
    cx.clearRect(0, 0, 1, 1);
    if (under) { cx.fillStyle = under; cx.fillRect(0, 0, 1, 1); }
    cx.fillStyle = '#000'; cx.fillStyle = c; cx.fillRect(0, 0, 1, 1);
    return Array.from(cx.getImageData(0, 0, 1, 1).data);
  };
  const lin = v => (v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  const lum = ([r, g, b]) => 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
  const root = getComputedStyle(document.documentElement);
  return pairs.map(([fg, bg, min]) => {
    if (!root.getPropertyValue(fg).trim() || !root.getPropertyValue(bg).trim())
      return {fg, bg, min, error: 'token not defined'};
    const cb = resolve(bg), b = paint(cb);
    if (b[3] < 255) return {fg, bg, min, error: `background ${cb} is not opaque`};
    const f = paint(resolve(fg), cb);
    const l1 = lum(f), l2 = lum(b);
    return {fg, bg, min, ratio: Math.round((Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05) * 100) / 100};
  });
}
"""

DIFF_JS = r"""
async ([a, b]) => {
  const load = async s => createImageBitmap(await (await fetch('data:image/png;base64,' + s)).blob());
  const [A, B] = [await load(a), await load(b)];
  if (A.width !== B.width || A.height !== B.height)
    return {size: `${B.width}x${B.height} -> ${A.width}x${A.height}`};
  const c = new OffscreenCanvas(A.width, A.height), x = c.getContext('2d', {willReadFrequently: true});
  x.drawImage(A, 0, 0); const da = x.getImageData(0, 0, A.width, A.height).data;
  x.drawImage(B, 0, 0); const db = x.getImageData(0, 0, A.width, A.height).data;
  const out = x.createImageData(A.width, A.height), o = out.data;
  let n = 0;
  for (let i = 0; i < da.length; i += 4) {
    const d = Math.max(Math.abs(da[i] - db[i]), Math.abs(da[i + 1] - db[i + 1]), Math.abs(da[i + 2] - db[i + 2]));
    if (d > 8) { n++; o[i] = 255; o[i + 1] = 0; o[i + 2] = 0; }
    else { const g = 255 - (255 - (da[i] + da[i + 1] + da[i + 2]) / 3) / 4; o[i] = o[i + 1] = o[i + 2] = g; }
    o[i + 3] = 255;
  }
  if (!n) return {changed: 0, total: da.length / 4};
  x.putImageData(out, 0, 0);
  const blob = await c.convertToBlob({type: 'image/png'});
  const url = await new Promise(r => { const f = new FileReader(); f.onload = () => r(f.result); f.readAsDataURL(blob); });
  return {changed: n, total: da.length / 4, png: url.split(',')[1]};
}
"""


def gui_size(root):
    """Every file of the GUI gzipped -9: (total bytes, [(path, bytes)])."""
    root = pathlib.Path(root)
    files = [] if not root.is_dir() else sorted(
        p for p in root.rglob("*") if p.is_file() and not any(s.startswith(".") for s in p.relative_to(root).parts))
    sizes = [(str(p.relative_to(root)), len(gzip.compress(p.read_bytes(), 9, mtime=0))) for p in files]
    return sum(s for _, s in sizes), sizes


CONTRAST_LINE = re.compile(r"@contrast\s+(--[\w-]+)\s+on\s+(--[\w-]+)\s+(\d+(?:\.\d+)?)")


def contrast_pairs(root, listed=None):
    """The `@contrast` pairs declared in a stylesheet's comment or in the file `listed` (the GUI's:
    CONTRAST), and the stylesheets declaring pairs or custom properties: (css text, pairs)."""
    root = pathlib.Path(root)
    css, pairs = [], []
    for p in sorted(root.rglob("*.css")) if root.is_dir() else []:
        text = p.read_text()
        found = [(fg, bg, float(r)) for fg, bg, r in CONTRAST_LINE.findall(text)]
        if found or re.search(r"--[\w-]+\s*:", text):
            css.append(text)
            pairs += found
    if listed:
        pairs += [(fg, bg, float(r)) for fg, bg, r in CONTRAST_LINE.findall(pathlib.Path(listed).read_text())]
    return "\n".join(css), pairs


def contrast(browser, css, pairs):
    """Failures of the declared pairs in each theme: [(check, detail)], and the measured ratios."""
    failures, measured = [], {}
    if not pairs:
        return failures, measured
    for theme in THEMES:
        ctx = browser.new_context(color_scheme=theme)
        page = ctx.new_page()
        page.set_content("<!doctype html><html><head><style></style></head><body></body></html>")
        page.eval_on_selector("style", "(s, css) => { s.textContent = css; }", css)
        for r in page.evaluate(CONTRAST_JS, [list(p) for p in pairs]):
            key = f"{r['fg']} on {r['bg']} ({theme})"
            if "error" in r:
                failures.append(("contrast", f"{key}: {r['error']}"))
            else:
                measured[key] = r["ratio"]
                if r["ratio"] < r["min"]:
                    failures.append(("contrast", f"{key}: {r['ratio']} < {r['min']}"))
        ctx.close()
    return failures, measured


class OpenApi:
    """The documented operations: method and path template, under the spec's server URL."""

    def __init__(self, path=OPENAPI):
        spec = json.loads(pathlib.Path(path).read_text())
        self.prefix = spec["servers"][0]["url"].rstrip("/")
        self.ops = []
        for tpl, item in spec["paths"].items():
            rx = re.compile("^" + re.sub(r"\\\{[^}]+\\\}", "[^/]+", re.escape(tpl)) + "$")
            self.ops.append((rx, {m.upper() for m in item if m in
                                  ("get", "put", "post", "delete", "patch", "head", "options")}))

    def documented(self, method, path):
        if not path.startswith(self.prefix + "/") and path != self.prefix:
            return False
        rest = path[len(self.prefix):] or "/"
        return any(rx.match(rest) and (method in ms or (method == "HEAD" and "GET" in ms)) for rx, ms in self.ops)


def matches_any(patterns, text):
    return any(re.search(p, text) for p in patterns)


def run_steps(page, steps):
    for s in steps:
        (k, v), = s.items()
        if k == "click":
            page.click(v)
        elif k == "fill":
            page.fill(v[0], v[1])
        elif k == "press":
            page.keyboard.press(v)
        elif k == "hover":
            page.hover(v)
        elif k == "wait":
            page.wait_for_selector(v[0], timeout=v[1]) if isinstance(v, list) else page.wait_for_selector(v)
        elif k == "sleep":
            page.wait_for_timeout(v)
        elif k == "upload":
            page.set_input_files(v[0], str(ROOT / v[1].format(PROWLARR_VERSION=pin("PROWLARR_VERSION"))))
        else:
            raise ValueError(f"unknown step {k!r}")


class Run:
    def __init__(self, browser, base, url_base, out, openapi, clock=None, alone=True, inst=None):
        self.browser, self.base, self.url_base, self.out = browser, base, url_base, out
        self.openapi, self.clock = openapi, clock
        self.inst = inst
        self.alone = alone
        self.origin = "{0.scheme}://{0.netloc}".format(urllib.parse.urlsplit(base))
        self.axe = axe_source()

    def context(self, viewport, theme, storage):
        ctx = self.browser.new_context(
            **VIEWPORTS[viewport], color_scheme=theme, locale="en-US", timezone_id="UTC", device_scale_factor=1,
            storage_state={"cookies": [], "origins": [{"origin": self.origin, "localStorage": [
                {"name": k, "value": v} for k, v in storage.items()]}]})
        ctx.set_default_timeout(5000)
        return ctx

    def open(self, ctx, screen, failures, cpu=1, rtt=0):
        """A page of `ctx` loading the screen (`cpu` times slower, every answer `rtt` ms late), its
        requests watched; failures appended as found."""
        page = ctx.new_page()
        if screen.get("scenario") == "down":
            page.route(DOWN, lambda route: route.abort("connectionrefused"))
        if cpu > 1:
            ctx.new_cdp_session(page).send("Emulation.setCPUThrottlingRate", {"rate": cpu})
        if rtt:
            cdp = ctx.new_cdp_session(page)
            cdp.send("Network.enable")
            cdp.send("Network.emulateNetworkConditions",
                     {"offline": False, "latency": rtt, "downloadThroughput": -1, "uploadThroughput": -1})
        if self.clock:
            page.add_init_script(CLOCK_JS.replace("START", str(int(self.clock.timestamp() * 1000))))
        page.add_init_script(INIT_JS.replace("READY", json.dumps(screen.get("ready"))))
        allow_console = screen.get("allow_console", [])
        allow_status = screen.get("allow_status", [])
        allow_failed = screen.get("allow_failed", [])
        api = []

        def console(m):
            if m.type in ("error", "warning") and not matches_any(allow_console, m.text):
                failures.append(("console", f"{m.type}: {m.text[:300]}"))

        def request(r):
            u = urllib.parse.urlsplit(r.url)
            if u.scheme in ("data", "blob", "about"):
                return
            if f"{u.scheme}://{u.netloc}" != self.origin:
                failures.append(("external", f"{r.method} {r.url[:200]}"))
                return
            path = u.path
            rel = path[len(self.url_base):] if path.startswith(self.url_base) else None
            if rel is not None and DREDGR_ROUTES.match(rel):
                api.append(f"{r.method} {path}")
                if self.inst is not None and changes_dredgr(r.method, rel):
                    self.inst.changed = True
                if not self.openapi.documented(r.method, rel):
                    failures.append(("openapi", f"{r.method} {path} is not in openapi.json"))

        def failed(r):
            u = urllib.parse.urlsplit(r.url)
            if f"{u.scheme}://{u.netloc}" != self.origin or matches_any(allow_failed, r.url):
                return
            failures.append(("request-failed", f"{r.method} {u.path}: {r.failure}"))

        def response(r):
            if r.status >= 400 and r.status not in allow_status:
                failures.append(("status", f"{r.request.method} {urllib.parse.urlsplit(r.url).path}: {r.status}"))

        page.on("console", console)
        page.on("pageerror", lambda e: failures.append(("exception", str(e)[:300])))
        page.on("request", request)
        page.on("requestfailed", failed)
        page.on("response", response)
        page.goto(self.base + screen["path"].lstrip("/"), wait_until="load")
        if screen.get("ready"):
            # Polled from here: wait_for_function evaluates a string in the page, which the CSP refuses.
            deadline = time.monotonic() + READY_TIMEOUT / 1000
            while not page.evaluate("(window.__gui && window.__gui.ready) > 0"):
                if time.monotonic() > deadline:
                    failures.append(("ready", f"{screen['ready']!r} not on screen within {READY_TIMEOUT} ms"))
                    break
                page.wait_for_timeout(20)
        return page, api

    def settle(self, page):
        try:
            page.wait_for_load_state("networkidle", timeout=5000)
        except Exception:
            pass
        page.wait_for_timeout(PAST_SKELETON_MS)

    def page(self, screen, viewport, theme, storage, smoke=False, quick=False):
        """Loads and checks one screen in one viewport and theme. `smoke`: the page checks only (no
        shot, ARIA, axe or focus). `quick` (the check while building): the page loads, no console
        error, exception, CSP violation or failed or undocumented request; its shot, no baseline. Timing budgets are not judged here but by `timed`, alone; the time
        to data on screen is reported as ready_ms when this page ran alone, else as ready_busy_ms.
        A failure that timed out also says how long the machine stalled meanwhile (`with_stalls`)."""
        before, t0 = stalls(), time.monotonic()
        res = self.check_page(screen, viewport, theme, storage, smoke, quick)
        return with_stalls(res, before, stalls(), time.monotonic() - t0)

    def check_page(self, screen, viewport, theme, storage, smoke, quick):
        name = f"{screen['name']}.{viewport}.{theme}"
        failures, flags, metrics = [], [], {}
        ctx = self.context(viewport, theme, storage)
        try:
            page, api = self.open(ctx, screen, failures)
            if screen.get("steps"):
                try:
                    run_steps(page, screen["steps"])
                except Exception as e:
                    failures.append(("steps", str(e).splitlines()[0][:300]))
            self.settle(page)
            m = page.evaluate(COLLECT_JS, [MAX_ROWS, -1])
            ready = m["ready"] if (m["ready"] or 0) > 0 else None
            first = page.evaluate(COLLECT_JS, [MAX_ROWS, ready or -1])["first"]
            metrics["first_load"] = sum(s for _, s in first)
            metrics["ready_ms" if self.alone else "ready_busy_ms"] = round(ready) if ready else None
            metrics["cls"] = round(m["cls"], 4)
            metrics["api"] = sorted(set(api))
            if m["events"]:
                metrics["longest_event_ms"] = max(e["duration"] for e in m["events"])
            for c in m["csp"]:
                failures.append(("csp", c))
            if quick:
                self.shoot(page, name, m["height"], VIEWPORTS[viewport]["viewport"]["width"], flags, compare=False)
                return {"page": name, "failures": failures, "flags": flags, "metrics": metrics, "quick": True}
            if metrics["first_load"] > FIRST_LOAD:
                failures.append(("first-load", f"{metrics['first_load']} B > {FIRST_LOAD} B: " +
                                 ", ".join(f"{urllib.parse.urlsplit(n).path} {s}" for n, s in first)))
            vw = VIEWPORTS[viewport]["viewport"]["width"]
            if m["layout"] > vw:
                failures.append(("viewport", f"laid out {m['layout']} px wide on a {vw} px screen "
                                 "(no width=device-width viewport meta)"))
            if m["overflow"]:
                failures.append(("overflow", f"the page is {m['overflow']} px wider than the viewport"))
            if m["cls"] > 0:
                failures.append(("cls", f"{m['cls']:.4f}: " + "; ".join(
                    f"{s['value']} at {s['at']} ms {','.join(s['nodes'])}" for s in m["shifts"][:5])))
            for r in m["rows"]:
                failures.append(("rows", f"{r} rows rendered (> {MAX_ROWS}: page them on the server)"))
            allowed = screen.get("large_reads", [])
            shows, at = ("data on screen", ready) if ready else ("first contentful paint", m["fcp"])
            for r in m["resources"]:
                path = urllib.parse.urlsplit(r["name"]).path
                if (r["type"] in ("fetch", "xmlhttprequest") and path.endswith(LARGE_READS) and
                        (at is None or r["start"] < at) and not path.endswith(tuple(allowed))):
                    when = "none yet" if at is None else f"at {at:.0f} ms"
                    failures.append(("large-read", f"{path} asked at {r['start']:.0f} ms, before the {shows} ({when})"))
            for r in m["short"][:5]:
                failures.append(("row-min", r))
            for c in m["cut"]:
                failures.append(("truncated", f"{c}: cut short with no title to read it whole"))
            if not smoke:
                # Before axe and Tab change the page.
                self.shoot(page, name, m["height"], VIEWPORTS[viewport]["viewport"]["width"], flags)
                if theme == "light":
                    self.aria(page, f"{screen['name']}.{viewport}", flags)
                self.check_axe(page, failures)
                self.check_focus(page, failures)
        except Exception as e:
            failures.append(("harness", f"{type(e).__name__}: {str(e).splitlines()[0][:300] if str(e) else ''}"))
        finally:
            ctx.close()
        return {"page": name, "failures": failures, "flags": flags, "metrics": metrics, "smoke": smoke}

    def timed(self, screen, viewport, theme, storage, res):
        """The unthrottled budgets of one checked page `res`, measured alone (no other page loads):
        `ready_ms` over READY_RUNS fresh loads (the median judged), `render_ms` (desktop, light)
        on the first. Failures and metrics go into `res`; none when its load already failed."""
        b = screen.get("budget", {})
        render = b.get("render_ms") and viewport == "desktop" and theme == "light"
        if not (b.get("ready_ms") or render) or any(c in ("harness", "ready") for c, _ in res["failures"]):
            return
        runs, failures = [], []
        for i in range(READY_RUNS if b.get("ready_ms") else 1):
            ctx = self.context(viewport, theme, storage)
            seen = []
            try:
                page, _ = self.open(ctx, screen, seen)
                ready = page.evaluate("window.__gui.ready")
                ready = ready if ready and ready > 0 else None
                if ready:
                    runs.append(ready)
                if render and i == 0:
                    after = b["render_after"] if isinstance(b["render_after"], list) else [b["render_after"]]
                    ends = [r["end"] for r in page.evaluate(RESOURCES_JS)
                            if any(a in urllib.parse.urlsplit(r["name"]).path for a in after) and r["end"] <= (ready or 0)]
                    if not ready or not ends:
                        failures.append(("budget-render", f"no answer of {b['render_after']} before the data showed"))
                    else:
                        res["metrics"]["render_ms"] = round(ready - max(ends))
                        if res["metrics"]["render_ms"] > b["render_ms"]:
                            failures.append(("budget-render", f"{res['metrics']['render_ms']} ms from the answer of "
                                             f"{b['render_after']} to the data on screen > {b['render_ms']} ms"))
            except Exception as e:
                seen.append(("harness", f"{type(e).__name__}: {str(e).splitlines()[0][:300] if str(e) else ''}"))
            finally:
                ctx.close()
            bad = [f for f in seen if f[0] in ("harness", "ready")]
            if bad:
                failures += bad
                break
        if b.get("ready_ms"):
            m, verdict = ready_verdict(runs, b["ready_ms"], "")
            res["metrics"].update(m)
            failures += verdict
        res["failures"] += failures

    def throttled(self, screen, storage):
        """Desktop, light, 4x CPU, THROTTLED_RUNS fresh loads: time to data on screen and the `interact`
        steps' longest event, each budget held by the median of the runs."""
        name = f"{screen['name']}.desktop.light.cpu4"
        failures, runs = [], []
        for _ in range(THROTTLED_RUNS):
            ctx = self.context("desktop", "light", storage)
            try:
                page, _ = self.open(ctx, screen, failures, cpu=4)
                if screen.get("steps"):
                    run_steps(page, screen["steps"])
                self.settle(page)
                ready = page.evaluate("window.__gui.ready")
                events = None
                if screen.get("interact"):
                    page.evaluate("window.__gui.events = []")
                    run_steps(page, screen["interact"])
                    page.wait_for_timeout(300)
                    events = page.evaluate("window.__gui.events")
                runs.append((ready, events))
            except Exception as e:
                failures.append(("harness", f"{type(e).__name__}: {str(e).splitlines()[0][:300] if str(e) else ''}"))
            finally:
                ctx.close()
            if any(f[0] in ("harness", "ready") for f in failures):
                break
        metrics, verdict = throttled_verdict(runs, screen.get("budget", {}))
        return {"page": name, "failures": verdict + [f for f in failures if f[0].startswith(("harness", "ready"))],
                "flags": [], "metrics": metrics}

    def latent(self, screen, storage):
        """Desktop, light, every answer RTT_MS ms late, READY_RUNS fresh loads: time to data on
        screen, the median held to the screen's `ready_ms_rtt`."""
        name = f"{screen['name']}.desktop.light.rtt{RTT_MS}"
        failures, runs = [], []
        for _ in range(READY_RUNS):
            ctx = self.context("desktop", "light", storage)
            try:
                page, _ = self.open(ctx, screen, failures, rtt=RTT_MS)
                ready = page.evaluate("window.__gui.ready")
                runs.append(ready if ready and ready > 0 else None)
            except Exception as e:
                failures.append(("harness", f"{type(e).__name__}: {str(e).splitlines()[0][:300] if str(e) else ''}"))
            finally:
                ctx.close()
            if any(f[0] in ("harness", "ready") for f in failures):
                break
        metrics, verdict = ready_verdict(runs, screen["budget"]["ready_ms_rtt"], f"{RTT_MS} ms RTT: ")
        return {"page": name, "failures": verdict + [f for f in failures if f[0].startswith(("harness", "ready"))],
                "flags": [], "metrics": metrics}

    def shoot(self, page, name, height, width, flags, compare=True):
        cur, base = self.out / "current" / f"{name}.png", self.out / "baseline" / f"{name}.png"
        opts = {"full_page": True, "animations": "disabled", "caret": "hide"}
        if height > SHOT_MAX_HEIGHT:
            opts["clip"] = {"x": 0, "y": 0, "width": width, "height": SHOT_MAX_HEIGHT}
        cur.write_bytes(page.screenshot(**opts))
        if not compare:
            return
        if not base.is_file():
            flags.append(("pixels", "no baseline (accept to make one)"))
            return
        d = pixel_diff(self.browser, cur.read_bytes(), base.read_bytes())
        if "size" in d:
            flags.append(("pixels", f"size changed {d['size']}"))
        elif d["changed"]:
            (self.out / "current" / f"{name}.diff.png").write_bytes(base64.b64decode(d["png"]))
            flags.append(("pixels", f"{d['changed']} of {d['total']} pixels differ ({name}.diff.png)"))

    def aria(self, page, name, flags):
        cur, base = self.out / "current" / f"{name}.aria.yml", self.out / "baseline" / f"{name}.aria.yml"
        snap = page.locator("body").aria_snapshot() + "\n"
        cur.write_text(snap)
        if base.is_file() and base.read_text() != snap:
            diff = [line for line in difflib.unified_diff(base.read_text().splitlines(), snap.splitlines(), lineterm="", n=0)
                    if not line.startswith(("---", "+++", "@@"))]
            flags.append(("aria", f"{len(diff)} lines changed: " + " | ".join(diff[:6])[:400]))

    def check_axe(self, page, failures):
        page.evaluate(self.axe)
        res = page.evaluate("""async (tags) => (await axe.run(document, {runOnly: {type: 'tag', values: tags},
            resultTypes: ['violations']})).violations.map(v => ({id: v.id, impact: v.impact,
            nodes: v.nodes.map(n => n.target.join(' ')),
            why: v.nodes.map(n => (n.failureSummary || '').replace(/\\s+/g, ' ').trim())}))""", AXE_TAGS)
        for v in res:
            why = dict(zip(v["nodes"], v["why"]))
            if v["id"] == "target-size":
                v["nodes"] = page.evaluate(TARGET_UNDER_CHROME_JS, v["nodes"])
                if not v["nodes"]:
                    continue
            first = why.get(v["nodes"][0], "")
            failures.append(("axe", f"{v['id']} ({v['impact']}, {len(v['nodes'])}): {'; '.join(v['nodes'][:3])}"
                             + (f" ({first[:240]})" if first else "")))

    def check_focus(self, page, failures):
        page.evaluate(FOCUS_SIG)
        page.evaluate(FOCUS_BEFORE_JS)
        for _ in range(TABS):
            page.keyboard.press("Tab")
            f = page.evaluate(FOCUS_NOW_JS)
            if f is None:
                continue
            if f["again"]:
                break
            if not f["visible"]:
                failures.append(("focus", f"{f['what']}: no visible change when focused"))


# axe's target-size judges the page at the scroll the steps left: a target half under or just below a
# sticky or fixed bar is "partially obscured" or too close to the bar's targets, though the user
# scrolls it into view before tapping it. So a target axe failed within 12 px of such a bar is judged
# again scrolled to the middle of the view.
TARGET_UNDER_CHROME_JS = """async (sels) => {
  // 12 px: the reach of WCAG 2.5.8's 24 px circle.
  const bars = [...document.querySelectorAll('body *')].filter(e => ['fixed', 'sticky'].includes(getComputedStyle(e).position));
  const near = el => {
    const r = el.getBoundingClientRect();
    return bars.some(b => {
      if (b.contains(el) || el.contains(b)) return false;
      const q = b.getBoundingClientRect();
      return q.width > 0 && q.height > 0 && q.left < r.right + 12 && q.right > r.left - 12 && q.top < r.bottom + 12 && q.bottom > r.top - 12;
    });
  };
  const at = [scrollX, scrollY], still = [];
  for (const sel of sels) {
    scrollTo({left: at[0], top: at[1], behavior: 'instant'});
    const el = document.querySelector(sel);
    if (!el || !near(el)) { still.push(sel); continue; }
    el.scrollIntoView({block: 'center', inline: 'nearest', behavior: 'instant'});
    // Run on the target alone, axe sees none of its neighbours.
    const r = await axe.run(document, {runOnly: {type: 'rule', values: ['target-size']}, resultTypes: ['violations']});
    if (r.violations.some(v => v.nodes.some(n => n.target.join(' ') === sel))) still.push(sel);
  }
  scrollTo({left: at[0], top: at[1], behavior: 'instant'});
  return still;
}"""


@functools.cache
def axe_source():
    m = re.search(r"^AXE_VERSION=(\S+)$", (ROOT / "tools/gui/fetch.sh").read_text(), re.M)
    p = ROOT / "vendor/gui/axe-core" / m.group(1) / "axe.min.js"
    if not p.is_file():
        sys.exit(f"{p} missing: run tools/gui/fetch.sh")
    return p.read_text()


def pixel_diff(browser, cur, base):
    ctx = browser.new_context()
    try:
        page = ctx.new_page()
        return page.evaluate(DIFF_JS, [base64.b64encode(cur).decode(), base64.b64encode(base).decode()])
    finally:
        ctx.close()


def load_screens(path):
    reg = json.loads(pathlib.Path(path).read_text())
    names = set()
    for s in reg["screens"]:
        if s["name"] in names or not re.fullmatch(r"[a-z0-9-]+", s["name"]):
            sys.exit(f"screens: bad or repeated name {s['name']!r}")
        names.add(s["name"])
        if s.get("scenario") not in SCENARIOS:
            sys.exit(f"screens: {s['name']}: scenario must be one of {SCENARIOS}")
    return reg


def stalls():
    """The kernel's pressure-stall totals since boot, in microseconds, keyed (kind, scope): kind
    "cpu", "memory" (reclaim, swap-in) or "io"; scope "some" (at least one task waited) or "full"
    (every task waited; the kernel gives none for the CPU). A line the kernel does not report is
    left out (Linux without PSI)."""
    out = {}
    for kind in ("cpu", "memory", "io"):
        try:
            lines = (PRESSURE / kind).read_text().splitlines()
        except OSError:
            continue
        for line in lines:
            scope, _, rest = line.partition(" ")
            try:
                out[(kind, scope)] = int(rest.rsplit("total=", 1)[1])
            except (IndexError, ValueError):
                pass
    return out


def with_stalls(res, before, after, wall_s):
    """`res` with each failure that timed out (`ready`, or a Playwright timeout) followed by the
    machine's stalls during the page (`stalls` before and after, over `wall_s` seconds): work beside
    the check, such as a build, stalls the browser and dredgr alike, and a timeout then says so.
    "some" counts too: one browser process waiting on swap-in holds up a screenshot while every
    other task runs."""
    def timed_out(kind, text):
        return kind == "ready" or kind in ("steps", "harness") and "Timeout" in text
    if not any(timed_out(*f) for f in res["failures"]) or not after:
        return res
    ms = {k: (after[k] - before.get(k, after[k])) // 1000 for k in after}
    bits = []
    for kind, name in (("cpu", "a CPU"), ("memory", "memory"), ("io", "IO")):
        if (kind, "some") in ms:
            bit = f"{ms[kind, 'some']} ms with a task waiting for {name}"
            if (kind, "full") in ms and kind != "cpu":
                bit += f" ({ms[kind, 'full']} ms with every task)"
            bits.append(bit)
    note = f"the machine over the page's {wall_s:.1f} s: " + "; ".join(bits)
    return {**res, "failures": [(k, f"{t} ({note})") if timed_out(k, t) else (k, t) for k, t in res["failures"]]}


def ready_verdict(runs, limit, label):
    """Times to data on screen (ms, None for a run without one) against `limit` (None: none): the
    median judged, every run listed."""
    metrics, failures = {}, []
    ready = [r for r in runs if r and r > 0]
    if ready:
        metrics["ready_ms"] = round(statistics.median(ready))
        metrics["ready_runs"] = [round(r) for r in ready]
        if limit and metrics["ready_ms"] > limit:
            failures.append(("budget-ready", f"{label}data on screen at {metrics['ready_ms']} ms (median of "
                             f"{metrics['ready_runs']}) > {limit} ms"))
    return metrics, failures


def throttled_verdict(runs, budget):
    """The metrics and budget failures of a screen's 4x CPU runs, each a (ready ms or None, the
    interaction's events or None): the median of the runs against the budget, every run listed."""
    metrics, failures = ready_verdict([r for r, _ in runs], budget.get("ready_ms_throttled"), "4x CPU: ")
    worst = [(max((e["duration"] for e in ev), default=0), ev) for _, ev in runs if ev is not None]
    if worst:
        metrics["inp_ms"] = statistics.median(w for w, _ in worst)
        metrics["inp_runs"] = [round(w) for w, _ in worst]
        limit = budget.get("inp_ms", INP_MS)
        if metrics["inp_ms"] > limit:
            slow = sorted({e["name"] for _, ev in worst for e in ev if e["duration"] > limit})
            failures.append(("budget-inp", f"4x CPU: an interaction took {metrics['inp_ms']:.0f} ms (median of "
                             f"{metrics['inp_runs']}) > {limit} ms ({', '.join(slow)})"))
    return metrics, failures


def scenario_up(scenario, reuse):
    """Brings the fixture to `scenario` (fresh unless `reuse` and it already runs); returns the
    browser time to use (its fill time plus 10 min) or None."""
    fixture = ["python3", "-I", str(ROOT / "tools/gui/fixture.py")]
    if scenario == "down":
        scenario_up("empty", True)
        return None
    ns = os.environ.get("RIG_NS") or "gui"
    run = STATE / ("run.json" if ns == "gui" else f"run-{ns}.json")
    current = json.loads(run.read_text()).get("scenario") if run.is_file() else None
    if not (reuse and current == scenario and subprocess.run(fixture + ["status"], stdout=subprocess.DEVNULL).returncode == 0):
        t = time.monotonic()
        subprocess.run(fixture + ["up", scenario], check=True, stdout=subprocess.DEVNULL)
        print(f"shots: scenario {scenario} up in {time.monotonic() - t:.1f} s", flush=True)
    filled = STATE / (scenario if ns == "gui" else f"{ns}-{scenario}") / "filled.json"
    return datetime.datetime.fromtimestamp(filled.stat().st_mtime + CLOCK_AHEAD_S, datetime.timezone.utc)


def fill_clock(filled):
    """The browser's time for a scenario filled at `filled` (unix seconds): 10 minutes later."""
    return datetime.datetime.fromtimestamp(filled + CLOCK_AHEAD_S, datetime.timezone.utc)


def changes_dredgr(method, rel):
    """Whether a request to dredgr's route `rel` (after the URL base) may change what dredgr or a
    site keeps: anything but a GET or HEAD of the API (SITE_GETS excepted) or /ping."""
    path = urllib.parse.urlsplit(rel).path.rstrip("/") or "/"
    if method not in ("GET", "HEAD"):
        return True
    return not (path == "/ping" or (path.startswith("/dredgr/v1") and path not in SITE_GETS))


@dataclasses.dataclass
class Instance:
    """A scenario's data as one run uses it: dredgr's address (host, port) or unix socket, the
    browser's clock, and for a warm instance its namespace and fill time."""
    scenario: str
    upstream: object
    clock: object = None
    ns: str = None
    filled: float = None
    changed: bool = False

    def age(self):
        return time.time() - self.filled if self.ns else 0.0


class Scenarios:
    """Each bring-up of a run: the next warm instance lent for the scenario (the manifest's order),
    one younger than WARM_MAX_S; none left: brought up fresh in this namespace (scenario_up)."""

    def __init__(self, upstream, manifest=None, fixture=True, reuse=False):
        self.upstream, self.fixture, self.reuse = upstream, fixture, reuse
        self.lent = {sc: list(v) for sc, v in ((manifest or {}).get("scenarios") or {}).items()}
        self.warm = manifest is not None
        self.taken, self.skipped, self.made = [], [], {}

    def up(self, scenario, counted=True):
        """`counted`: a bring-up `bringups` foresees (not one for a warm instance grown too old)."""
        if counted and scenario != "down":
            self.made[scenario] = self.made.get(scenario, 0) + 1
        if not self.fixture:
            return Instance(scenario, self.upstream)
        while scenario != "down" and self.lent.get(scenario):
            m = self.lent[scenario].pop(0)
            inst = Instance(scenario, m["socket"], fill_clock(m["filled"]), m["ns"], m["filled"])
            if inst.age() < WARM_MAX_S:
                self.taken.append(inst)
                return inst
            self.skipped.append(m["ns"])
        if self.warm and scenario != "down":
            print(f"shots: no warm {scenario} instance left: brought up here", flush=True)
        return Instance(scenario, self.upstream, scenario_up(scenario, self.reuse))

    def lendable(self, scenario, n):
        """Whether `n` warm instances of `scenario` young enough are left (pages that may then run
        side by side, each on its own)."""
        return sum(1 for m in self.lent.get(scenario, []) if time.time() - m["filled"] < WARM_MAX_S) >= n

    def usage(self):
        """{namespace: changed | clean | unused} of every instance lent to this run."""
        u = {i.ns: "changed" if i.changed else "clean" for i in self.taken}
        for ns in self.skipped + [m["ns"] for v in self.lent.values() for m in v]:
            u[ns] = "unused"
        return u


def variants(screen, light, quick=False):
    """The (viewport, theme) pages of a screen: its first only for the smoke pass; each viewport in
    its first theme (light unless it has only dark) for the quick pass."""
    if quick:
        return [(vp, screen.get("themes", list(THEMES))[0]) for vp in screen.get("viewports", list(VIEWPORTS))]
    return [(vp, theme) for vp in screen.get("viewports", list(VIEWPORTS))
            for theme in screen.get("themes", list(THEMES))][:1 if light else None]


def bringups(screens, smoke=(), quick=False):
    """{scenario: count}: the scenarios `run` brings up for these screens, as it does (each when a
    screen first needs it, one per page of a `fresh` screen, one for the screen after that)."""
    need = {}
    for scenario in sorted({s["scenario"] for s in screens}, key=SCENARIOS.index):
        if scenario == "down":
            continue
        have = dirty = False
        for s in (s for s in screens if s["scenario"] == scenario):
            if s.get("fresh"):
                need[scenario] = need.get(scenario, 0) + len(variants(s, s["name"] in smoke, quick))
                dirty = True
            elif not have or dirty:
                need[scenario] = need.get(scenario, 0) + 1
                have, dirty = True, False
    return need


class Relay(socketserver.ThreadingTCPServer):
    """A loopback port relaying each connection byte for byte to a warm instance's unix socket
    (tools/gui/bridge.py's namespace half), serving from a thread of its own. A browser cannot
    open a unix socket; what the browser sends and dredgr answers passes unchanged."""
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, path):
        class Pipe(socketserver.BaseRequestHandler):
            def handle(self):
                up = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                try:
                    up.connect(path)
                except OSError:
                    up.close()
                    return

                def copy(src, dst):
                    try:
                        while piece := src.recv(65536):
                            dst.sendall(piece)
                        dst.shutdown(socket.SHUT_WR)
                    except OSError:
                        for c in (src, dst):
                            try:
                                c.shutdown(socket.SHUT_RDWR)
                            except OSError:
                                pass

                back = threading.Thread(target=copy, args=(up, self.request), daemon=True)
                back.start()
                copy(self.request, up)
                back.join()
                up.close()

        super().__init__(("127.0.0.1", 0), Pipe)
        threading.Thread(target=self.serve_forever, daemon=True).start()


class Pool:
    """`n` threads checking pages at once, each with its own Playwright and Chromium (Playwright's
    sync API belongs to the thread that started it). A job is a function of a browser."""

    def __init__(self, n):
        self.jobs = queue.Queue()
        self.busy = 0
        self.lock = threading.Lock()
        self.threads = [threading.Thread(target=self.work, daemon=True) for _ in range(n)]
        for th in self.threads:
            th.start()

    def work(self):
        from playwright.sync_api import sync_playwright
        try:
            p = sync_playwright().start()
            browser = p.chromium.launch()
        except Exception as e:
            p = browser = None
            broken = e
        while (job := self.jobs.get()) is not None:
            fn, fut = job
            try:
                if browser is None:
                    raise broken
                with self.lock:
                    self.busy += 1
                try:
                    fut.set_result(fn(browser))
                finally:
                    with self.lock:
                        self.busy -= 1
            except BaseException as e:
                fut.set_exception(e)
        if browser is not None:
            browser.close()
            p.stop()

    def submit(self, fn):
        fut = concurrent.futures.Future()
        self.jobs.put((fn, fut))
        return fut

    def close(self):
        for _ in self.threads:
            self.jobs.put(None)
        for th in self.threads:
            th.join()


def quiet(screen):
    """Whether a screen's pages may run at once: not `fresh`, and its steps change nothing."""
    return not screen.get("fresh") and (screen.get("parallel") or
                                        all(next(iter(st)) in QUIET_STEPS for st in screen.get("steps", [])))


def run(reg, root, out, upstream, only=None, fixture=True, reuse=False, throttle=True, openapi=None, smoke=(),
        workers=WORKERS, keep=False, report_name="report.json", scenarios=None, untimed=(), quick=False, contrast_list=None):
    """Checks every screen of `reg` (or those in `only`), those in `smoke` by the smoke pass (its first
    viewport and theme, the page checks: no shot, ARIA, axe, focus or timing); returns the report. Up to `workers`
    pages at once (quiet screens, `quiet`); a screen with steps that change data runs its pages one
    by one, and every timing budget is measured with nothing else running. The data from
    `scenarios` (Scenarios: warm instances, else brought up here); the timing budgets of the
    screens in `untimed` are not measured. `quick` (the check while building): every screen
    by the quick pass (`Run.page`, `variants`), nothing timed, no whole-GUI size or contrast."""
    from playwright.sync_api import sync_playwright

    screens = [s for s in reg["screens"] if not only or s["name"] in only]
    if only and len(screens) != len(only):
        sys.exit(f"shots: unknown screens {sorted(set(only) - {s['name'] for s in screens})}")
    smoke = set(smoke or ())
    if smoke - {s["name"] for s in screens}:
        sys.exit(f"shots: unknown smoke screens {sorted(smoke - {s['name'] for s in screens})}")
    untimed = set(untimed or ())
    scen = scenarios or Scenarios(upstream, fixture=fixture, reuse=reuse)
    cur = out / "current"
    if not keep:
        shutil.rmtree(cur, ignore_errors=True)
    cur.mkdir(parents=True, exist_ok=True)
    (out / "baseline").mkdir(parents=True, exist_ok=True)
    openapi = openapi or OpenApi()
    report = {"failures": [], "pages": [], "metrics": {"workers": workers, "smoke": len(smoke),
                                                       "full": len(screens) - len(smoke), "untimed": 0}}
    total, sizes = gui_size(root)
    report["metrics"]["gui_gz"] = total
    report["metrics"]["quick"] = quick
    if total > WHOLE_GUI and not quick:
        report["failures"].append(("gui-size", f"{total} B gzipped > {WHOLE_GUI} B: " +
                                   ", ".join(f"{p} {s}" for p, s in sorted(sizes, key=lambda x: -x[1])[:8])))
    url_base = "/" + reg.get("url_base", "").strip("/") if reg.get("url_base", "").strip("/") else ""
    servers = {}

    def base_of(inst):
        if not isinstance(inst.upstream, (str, pathlib.Path)):
            return f"http://{inst.upstream[0]}:{inst.upstream[1]}{url_base}/"
        key = str(inst.upstream)
        if key not in servers:
            servers[key] = Relay(key)
        return f"http://127.0.0.1:{servers[key].server_address[1]}{url_base}/"

    pool = Pool(workers) if workers > 1 else None
    pending = []

    def done(res):
        report["pages"].append(res)
        print_page(res)

    def flush():
        """Waits for the pool's pages (in order): after it, nothing else runs."""
        for f in pending:
            done(f.result())
        pending.clear()

    def fresh_run(browser, scenario, counted=True):
        inst = scen.up(scenario, counted)
        return Run(browser, base_of(inst), url_base, out, openapi, inst.clock, inst=inst)

    try:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            if not quick:
                css, pairs = contrast_pairs(root, contrast_list)
                fails, measured = contrast(browser, css, pairs)
                report["failures"] += fails
                report["metrics"]["contrast"] = measured
            order = sorted({s["scenario"] for s in screens}, key=SCENARIOS.index)
            for scenario in order:
                flush()
                r = None
                dirty = False
                for s in (s for s in screens if s["scenario"] == scenario):
                    storage = {**reg.get("storage", {}), **s.get("storage", {})}
                    fresh = s.get("fresh") and fixture and scenario != "down"
                    light = s["name"] in smoke or quick
                    pages = variants(s, light and not quick, quick)
                    b = s.get("budget", {})
                    budgeted = s.get("interact") or b.get("ready_ms_throttled") or b.get("ready_ms") or b.get("render_ms") or b.get("ready_ms_rtt")
                    if budgeted and not light and s["name"] in untimed:
                        report["metrics"]["untimed"] += 1
                    measure = not light and s["name"] not in untimed
                    slow = throttle and measure and (s.get("interact") or b.get("ready_ms_throttled"))
                    timed = measure and (b.get("ready_ms") or b.get("render_ms"))
                    latent = measure and b.get("ready_ms_rtt")
                    if not fresh and (r is None or dirty or r.inst.age() > WARM_MAX_S):
                        flush()
                        r = fresh_run(browser, scenario, counted=r is None or dirty)
                        dirty = False
                    if pool and quiet(s):
                        futs = [pool.submit(lambda br, s=s, vp=vp, th=th, st=storage, rr=r, sm=light:
                                            Run(br, rr.base, url_base, out, openapi, rr.clock, alone=False,
                                                inst=rr.inst).page(s, vp, th, st, sm and not quick, quick))
                                for vp, th in pages]
                        if not (timed or slow or latent):
                            pending.extend(futs)
                            continue
                        flush()
                        results = [f.result() for f in futs]
                    elif fresh and pool and scen.lendable(scenario, len(pages)):
                        flush()
                        runs = [fresh_run(browser, scenario) for _ in pages]
                        futs = [pool.submit(lambda br, s=s, vp=vp, th=th, st=storage, rr=rr, sm=light:
                                            Run(br, rr.base, url_base, out, openapi, rr.clock, alone=False,
                                                inst=rr.inst).page(s, vp, th, st, sm and not quick, quick))
                                for (vp, th), rr in zip(pages, runs)]
                        results = [f.result() for f in futs]
                        r, dirty = runs[-1], True
                    else:
                        flush()
                        results = []
                        for vp, theme in pages:
                            if fresh:
                                r = fresh_run(browser, scenario)
                                dirty = True
                            results.append(r.page(s, vp, theme, storage, light and not quick, quick))
                    if (timed or slow or latent) and pool:
                        report["metrics"]["timed_beside"] = report["metrics"].get("timed_beside", 0) + pool.busy + len(pending)
                    for (vp, theme), res in zip(pages, results):
                        if timed:
                            r.timed(s, vp, theme, storage, res)
                        done(res)
                    if slow:
                        done(r.throttled(s, storage))
                    if latent:
                        done(r.latent(s, storage))
            flush()
            browser.close()
    finally:
        if pool:
            pool.close()
        for srv in servers.values():
            srv.shutdown()
            srv.server_close()
    if fixture and scen.made != bringups(screens, smoke, quick):
        report["failures"].append(("harness", f"bring-ups {scen.made} differ from bringups() {bringups(screens, smoke, quick)}"))
    report["metrics"]["bringups"] = scen.made
    report["metrics"]["warm"] = len(scen.taken)
    (cur / report_name).write_text(json.dumps(report, indent=1, ensure_ascii=False) + "\n")
    return report


def print_page(res):
    m = res["metrics"]
    bits = [f"{k} {m[k]}" for k in ("ready_ms", "ready_busy_ms", "render_ms", "first_load", "cls", "inp_ms")
            if m.get(k) is not None]
    bits += [f"{k} {'/'.join(map(str, m[k]))}" for k in ("ready_runs", "inp_runs") if m.get(k)]
    print(f"{'FAIL' if res['failures'] else 'ok  '} {res['page']}{' (smoke)' if res.get('smoke') else ' (quick)' if res.get('quick') else ''}: "
          f"{', '.join(bits)}", flush=True)
    for c, d in res["failures"]:
        print(f"     {c}: {d}")
    for c, d in res["flags"]:
        print(f"     flag {c}: {d}")


def accept(out, only):
    cur, base = out / "current", out / "baseline"
    if not cur.is_dir():
        sys.exit("shots: nothing to accept (run first)")
    base.mkdir(parents=True, exist_ok=True)
    n = 0
    for f in sorted(cur.iterdir()):
        if f.name.endswith(".diff.png") or not f.name.endswith((".png", ".aria.yml")):
            continue
        if only and f.name.split(".")[0] not in only:
            continue
        shutil.copy2(f, base / f.name)
        n += 1
    print(f"shots: {n} files accepted as the baseline")


def budgeted(screen):
    """Whether a screen has a timing budget (the 5 loads alone, the 4x CPU or latency runs)."""
    b = screen.get("budget", {})
    return bool(screen.get("interact") or b.get("ready_ms") or b.get("render_ms") or b.get("ready_ms_throttled")
                or b.get("ready_ms_rtt"))


def prep(args, only):
    """Host-side, for shots.sh: the instances to lend the run (`bringups`), the screens not to time
    (`--timed plan`: those tools/gui/target.py's plan does not touch, i.e. nothing they load changed
    since the last passing check; a shared file changed, or no passing check: every one is timed)."""
    reg = load_screens(args.screens)
    screens = [s for s in reg["screens"] if not only or s["name"] in only]
    if only and len(screens) != len(only):
        sys.exit(f"shots: unknown screens {sorted(set(only) - {s['name'] for s in screens})}")
    smoke = set(args.smoke.split(",")) if args.smoke else set()
    notes, untimed = [], []
    if args.timed == "none" and not args.quick:
        untimed = [s["name"] for s in screens if s["name"] not in smoke and budgeted(s)]
        notes.append("shots: nothing timed (--timed none)")
    if args.timed == "plan" and not args.quick:
        sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))  # -I leaves the script's folder off sys.path
        import target
        plan = target.repo_plan(False)
        if plan["errors"]:
            notes.append(f"shots: every screen timed (the plan has errors: {plan['errors'][:2]})")
        else:
            touched = set(plan["full"])
            untimed = [s["name"] for s in screens if s["name"] not in smoke and budgeted(s) and s["name"] not in touched]
            if untimed:
                notes.append(f"shots: not timed, nothing they load changed since the last passing check "
                             f"({(plan.get('base') or '')[:10]}; --timed all times them): {', '.join(untimed)}")
    need = bringups(screens, smoke, args.quick)
    print(json.dumps({"need": ",".join(f"{k}={v}" for k, v in need.items()), "untimed": untimed,
                      "warm": not args.no_warm, "notes": notes}))
    return 0


def main():
    ap = argparse.ArgumentParser(description="The GUI's screenshots and page checks.")
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("run", "prep"):
        r = sub.add_parser(name)
        r.add_argument("--only", help="screen names, comma separated")
        r.add_argument("--screens", default=str(SCREENS))
        r.add_argument("--root", default=str(ROOT / "gui"))
        r.add_argument("--out", default=str(OUT))
        r.add_argument("--reuse", action="store_true", help="keep a running fixture of the same scenario")
        r.add_argument("--no-throttle", action="store_true", help="skip the 4x CPU runs")
        r.add_argument("--smoke", help="screen names checked by the smoke pass only, comma separated")
        r.add_argument("--quick", action="store_true", help="every screen by the quick pass (check.sh's default)")
        r.add_argument("--workers", type=int, default=WORKERS, help=f"pages at once (default {WORKERS})")
        r.add_argument("--keep", action="store_true", help="keep current/ (a part of check.sh's run)")
        r.add_argument("--report", default="report.json", help="the report's name in current/")
        r.add_argument("--warm", help="warm.py's manifest: the instances lent to this run (shots.sh)")
        r.add_argument("--untimed", help="screens whose timing budgets are not measured, comma separated")
        r.add_argument("--timed", choices=("all", "plan", "none"), default="plan",
                           help="for `prep`: time every screen, those the changes since the last passing check can affect, or none")
        r.add_argument("--no-warm", action="store_true", help="for `prep`: no warm instances, every scenario brought up here")
    a = sub.add_parser("accept")
    a.add_argument("--only")
    a.add_argument("--out", default=str(OUT))
    args = ap.parse_args()
    only = set(args.only.split(",")) if args.only else None
    if args.cmd == "accept":
        accept(pathlib.Path(args.out), only)
        return 0
    if args.cmd == "prep":
        return prep(args, only)
    if os.environ.get("DREDGR_CONTAINED") != "1":
        sys.exit("refusing: run inside a rig namespace (RIG_NS=gui rig/in.sh ...)")
    scratch = ROOT / ".scratch/gui/tmp"
    scratch.mkdir(parents=True, exist_ok=True)
    os.environ["TMPDIR"] = str(scratch)
    os.environ.setdefault("PLAYWRIGHT_BROWSERS_PATH", str(pathlib.Path.home() / "tools/pw-browsers"))
    t = time.monotonic()
    smoke = set(args.smoke.split(",")) if args.smoke else set()
    manifest = json.loads(pathlib.Path(args.warm).read_text()) if args.warm else None
    scen = Scenarios(DREDGR, manifest, reuse=args.reuse)
    report = run(load_screens(args.screens), pathlib.Path(args.root), pathlib.Path(args.out), DREDGR, only,
                 reuse=args.reuse, throttle=not args.no_throttle, smoke=smoke, workers=max(1, args.workers),
                 keep=args.keep, report_name=pathlib.PurePath(args.report).name, scenarios=scen,
                 untimed=set(args.untimed.split(",")) if args.untimed else (), quick=args.quick, contrast_list=CONTRAST)
    if args.warm:
        pathlib.Path(args.warm).with_suffix(".usage").write_text(json.dumps(scen.usage()) + "\n")
    for c, d in report["failures"]:
        print(f"FAIL {c}: {d}")
    pages = report["pages"]
    failed = len(report["failures"]) + sum(1 for p in pages if p["failures"])
    flagged = sum(1 for p in pages if p["flags"])
    print(f"shots: {len(pages)} pages ({sum(1 for p in pages if p.get('smoke'))} smoke), {failed} failed, "
          f"{flagged} flagged, GUI {report['metrics']['gui_gz']} B gzipped, {time.monotonic() - t:.0f} s, "
          f"{args.workers} at once, {report['metrics']['warm']} warm instances, "
          f"{report['metrics']['untimed']} screens not timed; {pathlib.Path(args.out) / 'current'}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())

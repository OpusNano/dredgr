"""Proves tools/gui/shots.py's checks: a clean page passes every check in
both viewports and themes, and each planted fault fails exactly its own check. The pages are served
by a fake dredgr (in-process: the test pages with the GUI's headers, `{}` for the API); no fixture. Then the baseline:
accepted shots give no flag on a rerun, a changed page flags its pixels and its ARIA snapshot. Run in
the namespace (Chromium):

    tools/gui/shots.sh test    # = RIG_NS=gui rig/in.sh ~/tools/pw/bin/python -I tools/gui/shots_test.py

Prints each case as ok or FAIL; exit 0 when all hold. Files in .scratch/gui/shots_test/.
"""

import base64
import gzip
import http.server
import json
import os
import pathlib
import re
import shutil
import sys
import threading

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import shots  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCRATCH = ROOT / ".scratch/gui/shots_test"
WEB = SCRATCH / "web"
OUT = SCRATCH / "out"
LOADED = "Failed to load resource"

TOKENS = """:root { color-scheme: light dark; --fg: #1a1a1a; --bg: #ffffff; --accent: #0a5ad4; }
@media (prefers-color-scheme: dark) { :root { --fg: #ececec; --bg: #111111; --accent: #6ea8fe; } }
/* @contrast --fg on --bg 4.5 */
body { color: var(--fg); background: var(--bg); font: 16px/1.5 system-ui, sans-serif; margin: 0; padding: 16px; }
button { min-height: 32px; min-width: 32px; }
:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
"""

# The bar's link fills its height: axe counts only an overlap by another target.
BAR_CSS = (".bar { position: sticky; top: 0; z-index: 1; display: flex; height: 48px; background: var(--bg); }"
           " .bar a { display: flex; align-items: center; width: 200px; } .pad { height: 1200px; }")
UNDER_BAR_JS = """addEventListener('load', () => {
  const r = document.getElementById('t').getBoundingClientRect();
  scrollTo(0, r.top + scrollY + r.height / 2 - 48);
  document.body.dataset.at = 'set';
});"""

CUT_CSS = ".cut { width: 80px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }"
HIDDEN_CSS = "main:not(.shown) { visibility: hidden; }"
LARGE_READ_JS = """fetch('/dredgr/v1/definitions').then(r => r.json()).then(() => document.querySelector('main').classList.add('shown'));"""
CLAMP_CSS = (".cut { width: 80px; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2;"
             " overflow: hidden; }")

PAGES = {
    "clean": ('<p>A clean page with <a href="#more">a link</a>.</p><button id="b" type="button">Toggle</button>'
              '<p class="cut" title="A name too long for its box">A name too long for its box</p><ul id="list" aria-label="Items"></ul>',
              """fetch('/dredgr/v1/indexers').then(r => r.json()).then(() => {
                   const ul = document.getElementById('list');
                   for (const t of ['one', 'two', 'three']) { const li = document.createElement('li'); li.textContent = t; ul.append(li); }
                 });
                 document.getElementById('b').addEventListener('click', e => { e.target.textContent = e.target.textContent === 'Toggle' ? 'Toggled' : 'Toggle'; });""",
              CUT_CSS),
    "console-error": ("<p>x</p>", "console.error('planted error');", ""),
    "console-warning": ("<p>x</p>", "console.warn('planted warning');", ""),
    "exception": ("<p>x</p>", "setTimeout(() => { throw new Error('planted exception'); });", ""),
    "csp": ("<p>x</p><script>document.title = 'inline';</script>", "", ""),
    "status": ("<p>x</p>", "fetch('/nope.json').catch(() => {});", ""),
    "request-failed": ("<p>x</p>", "fetch('/dredgr/v1/tags').catch(() => {});", ""),
    "openapi": ("<p>x</p>", """fetch('/dredgr/v1/nope'); fetch('/dredgr/v1/health', {method: 'DELETE'});
                               fetch('/1/api?t=caps');""", ""),
    "overflow": ('<p>x</p><div class="wide"></div>', "", ".wide { width: 3000px; height: 10px; }"),
    "viewport": ("<p>x</p>", "", ""),
    "cls": ("<p>x</p>", """setTimeout(() => { const d = document.createElement('div'); d.className = 'push';
                               document.querySelector('main').prepend(d); }, 200);""", ".push { height: 200px; }"),
    "rows": ('<ul id="l" aria-label="Many"></ul>', """const ul = document.getElementById('l');
              for (let i = 0; i < 201; i++) { const li = document.createElement('li'); li.textContent = i; ul.append(li); }""", ""),
    "row-min": ('<table><tbody data-row-min="36"><tr><td>tall</td></tr><tr class="low"><td>low</td></tr></tbody></table>', "",
                ".low td { height: 20px; padding: 0; line-height: 1; } tr:not(.low) td { height: 40px; }"),
    "large-read": ("<p>x</p>", LARGE_READ_JS, HIDDEN_CSS),
    "large-read-allowed": ("<p>x</p>", LARGE_READ_JS, HIDDEN_CSS),
    "axe": ('<p>x</p><img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">', "", ""),
    "target-small": ('<div class="pair"><a href="#a">a</a><a href="#b">b</a></div>', "",
                     ".pair { display: flex; } .pair a { width: 10px; height: 10px; font-size: 8px; line-height: 10px; overflow: hidden; }"),
    "target-sticky": ('<header class="bar"><a href="#top">Top</a></header><div class="pad"></div>'
                      '<button id="t" type="button">Half under the bar</button><div class="pad"></div>', UNDER_BAR_JS, BAR_CSS),
    "target-sticky-pair": ('<header class="bar"><a href="#top">Top</a></header><div class="pad"></div>'
                           '<div id="t" class="row"><button type="button">One</button><button type="button">Two</button></div>'
                           '<div class="pad"></div>', UNDER_BAR_JS, BAR_CSS + " .row { display: flex; gap: 0; } .row button { width: 32px; height: 32px; }"),
    "target-sticky-small": ('<header class="bar"><a href="#top">Top</a></header><div class="pad"></div>'
                            '<div id="t" class="pair"><a href="#a">a</a><a href="#b">b</a></div><div class="pad"></div>',
                            UNDER_BAR_JS, BAR_CSS + " .pair { display: flex; } .pair a { width: 10px; height: 10px;"
                            " font-size: 8px; line-height: 10px; overflow: hidden; }"),
    "truncated": ('<p class="cut">A name too long for its box</p>', "", CUT_CSS),
    "truncated-clamp": ('<p class="cut">A reason far too long for two lines of its narrow box</p>', "", CLAMP_CSS),
    "focus": ('<button type="button">Fine</button> <button type="button" class="nofocus">Hidden focus</button>', "",
              "button.nofocus:focus, button.nofocus:focus-visible { outline: none; }"),
    "ready": ("<p>x</p>", "", ""),
    "steps": ("<p>x</p>", "", ""),
    "first-load": ("<p>x</p>", "/* " + base64.b64encode(os.urandom(60_000)).decode() + " */", ""),
    "budget-ready": ('<p>x</p>', """addEventListener('DOMContentLoaded', () => { const t = performance.now();
                     while (performance.now() - t < 300); const p = document.createElement('p'); p.id = 'done';
                     p.textContent = 'done'; document.querySelector('main').append(p); });""", ""),
    "budget-render": ('<p>x</p>', """fetch('/dredgr/v1/indexers').then(r => r.json()).then(() => { const t = performance.now();
                      while (performance.now() - t < 150); const p = document.createElement('p'); p.id = 'done';
                      p.textContent = 'done'; document.querySelector('main').append(p); });""", ""),
    "budget-throttled": ('<p>x</p>', """addEventListener('DOMContentLoaded', () => { let x = 0;
                         for (let i = 0; i < 3e7; i++) x += Math.sqrt(i); const p = document.createElement('p');
                         p.id = 'done'; p.textContent = 'done ' + (x > 0); document.querySelector('main').append(p); });""", ""),
    "budget-rtt": ('<p>x</p>', """fetch('/dredgr/v1/indexers').then(r => r.json()).then(() => { const p = document.createElement('p');
                   p.id = 'done'; p.textContent = 'done'; document.querySelector('main').append(p); });""", ""),
    "budget-inp": ('<button id="b" type="button">Slow</button>', """document.getElementById('b').addEventListener('click',
                   () => { const t = performance.now(); while (performance.now() - t < 200); });""", ""),
}

DESKTOP_LIGHT = {"viewports": ["desktop"], "themes": ["light"]}
SCREENS = [
    {"name": "clean", "ready": "#list li", "steps": [{"click": "#b"}], "interact": [{"click": "#b"}],
     "budget": {"ready_ms": 3000, "ready_ms_throttled": 8000, "render_after": "/dredgr/v1/indexers", "render_ms": 100}},
    {"name": "console-error", **DESKTOP_LIGHT},
    {"name": "console-warning", **DESKTOP_LIGHT},
    {"name": "exception", **DESKTOP_LIGHT},
    {"name": "csp", "allow_console": ["Content Security Policy"], **DESKTOP_LIGHT},
    {"name": "status", "allow_console": [LOADED], **DESKTOP_LIGHT},
    {"name": "request-failed", "allow_console": [LOADED], **DESKTOP_LIGHT},
    {"name": "openapi", **DESKTOP_LIGHT},
    {"name": "overflow", **DESKTOP_LIGHT},
    {"name": "viewport", "viewports": ["mobile"], "themes": ["light"]},
    {"name": "cls", **DESKTOP_LIGHT},
    {"name": "rows", **DESKTOP_LIGHT},
    {"name": "row-min", **DESKTOP_LIGHT},
    {"name": "large-read", **DESKTOP_LIGHT},
    {"name": "large-read-allowed", "large_reads": ["/definitions"], **DESKTOP_LIGHT},
    {"name": "axe", **DESKTOP_LIGHT},
    {"name": "target-small", **DESKTOP_LIGHT},
    {"name": "target-sticky", "ready": "body[data-at]", **DESKTOP_LIGHT},
    {"name": "target-sticky-pair", "ready": "body[data-at]", **DESKTOP_LIGHT},
    {"name": "target-sticky-small", "ready": "body[data-at]", **DESKTOP_LIGHT},
    {"name": "truncated", **DESKTOP_LIGHT},
    {"name": "truncated-clamp", **DESKTOP_LIGHT},
    {"name": "focus", **DESKTOP_LIGHT},
    {"name": "ready", "ready": "#never", **DESKTOP_LIGHT},
    {"name": "steps", "steps": [{"click": "#missing"}], **DESKTOP_LIGHT},
    {"name": "first-load", **DESKTOP_LIGHT},
    {"name": "budget-ready", "ready": "#done", "budget": {"ready_ms": 200}, **DESKTOP_LIGHT},
    {"name": "budget-render", "ready": "#done", "budget": {"render_after": "/dredgr/v1/indexers", "render_ms": 100},
     **DESKTOP_LIGHT},
    {"name": "budget-throttled", "ready": "#done", "budget": {"ready_ms_throttled": 1}, **DESKTOP_LIGHT},
    {"name": "budget-inp", "interact": [{"click": "#b"}], **DESKTOP_LIGHT},
    {"name": "budget-rtt", "ready": "#done", "budget": {"ready_ms_rtt": 60}, **DESKTOP_LIGHT},
]
EXPECT = {
    "console-error": {"console"}, "console-warning": {"console"}, "exception": {"exception"}, "csp": {"csp"},
    "status": {"status"}, "request-failed": {"request-failed"}, "openapi": {"openapi"}, "overflow": {"overflow"},
    "viewport": {"viewport"}, "cls": {"cls"}, "rows": {"rows"}, "row-min": {"row-min"}, "large-read": {"large-read"}, "axe": {"axe"}, "target-small": {"axe"}, "target-sticky-small": {"axe"}, "focus": {"focus"},
    "truncated": {"truncated"}, "truncated-clamp": {"truncated"},
    "ready": {"ready"}, "steps": {"steps"}, "first-load": {"first-load"}, "budget-ready": {"budget-ready"},
    "budget-render": {"budget-render"}, "budget-throttled.desktop.light.cpu4": {"budget-ready"},
    "budget-inp.desktop.light.cpu4": {"budget-inp"}, f"budget-rtt.desktop.light.rtt{shots.RTT_MS}": {"budget-ready"},
}




def gui_headers(gui_rs=ROOT / "crates/dredgr-server/src/gui.rs"):
    """The headers dredgr sends with every GUI file: `HEADERS` of gui.rs."""
    m = re.search(r"^pub const HEADERS: \[\(&str, &str\); (\d+)\] = \[\n(.*?)\n\];$", gui_rs.read_text(), re.M | re.S)
    pairs = m and re.findall(r'\(\s*"([a-z-]+)",\s*"([^"]*)",?\s*\),', m.group(2))
    if not pairs or len(pairs) != int(m.group(1)):
        raise SystemExit("shots_test.py: gui.rs's HEADERS no longer reads as gui_headers expects")
    return tuple(pairs)


GUI_HEADERS = gui_headers()
TYPES = {".html": "text/html; charset=utf-8", ".css": "text/css; charset=utf-8", ".js": "text/javascript; charset=utf-8"}


class Upstream(http.server.BaseHTTPRequestHandler):
    """A fake dredgr: its routes (shots.DREDGR_ROUTES) `{}`, but /dredgr/v1/tags closes without an
    answer; any other GET a test page of WEB as dredgr sends the GUI (gzipped when taken, its
    headers), or 404."""
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def send(self, status, body, headers=()):
        self.send_response(status)
        for k, v in headers:
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def answer(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)
        path = self.path.split("?", 1)[0]
        if shots.DREDGR_ROUTES.match(path):
            if path.startswith("/dredgr/v1/tags"):
                self.close_connection = True
                return
            return self.send(200, b"{}", [("Content-Type", "application/json")])
        f = WEB / path.lstrip("/")
        if self.command not in ("GET", "HEAD") or "/." in path or not f.is_file() or f.suffix not in TYPES:
            return self.send(404, b"")
        body, headers = f.read_bytes(), [*GUI_HEADERS, ("Content-Type", TYPES[f.suffix]), ("Vary", "Accept-Encoding")]
        if "gzip" in self.headers.get("Accept-Encoding", ""):
            body = gzip.compress(body, 9, mtime=0)
            headers.append(("Content-Encoding", "gzip"))
        self.send(200, body, headers)

    do_GET = do_POST = do_PUT = do_DELETE = do_HEAD = answer


def write_pages(changed=False):
    shutil.rmtree(WEB, ignore_errors=True)
    WEB.mkdir(parents=True)
    (WEB / "t.css").write_text(TOKENS)
    for name, (body, js, css) in PAGES.items():
        if changed and name == "clean":
            body = body.replace("A clean page", "A changed page").replace("<button", "<p>One more line.</p><button", 1)
        meta = "" if name == "viewport" else '<meta name="viewport" content="width=device-width, initial-scale=1">'
        head = (f'<meta charset="utf-8">{meta}<title>{name}</title><link rel="stylesheet" href="t.css">'
                + (f'<link rel="stylesheet" href="{name}.css">' if css else "")
                + (f'<script src="{name}.js" defer></script>' if js else ""))
        (WEB / f"{name}.html").write_text(f'<!doctype html><html lang="en"><head>{head}</head>'
                                          f'<body><main><h1>{name}</h1>{body}</main></body></html>')
        if js:
            (WEB / f"{name}.js").write_text(js)
        if css:
            (WEB / f"{name}.css").write_text(css)


def registry(names=None):
    return {"url_base": "", "storage": {}, "screens": [
        {"path": f"{s['name']}.html", "scenario": "empty", **s} for s in SCREENS if not names or s["name"] in names]}


failed = []


def check(name, ok, detail=""):
    print(f"{'ok  ' if ok else 'FAIL'} {name}{': ' + detail if detail else ''}", flush=True)
    if not ok:
        failed.append(name)


def page_checks(report):
    return {p["page"]: {c for c, _ in p["failures"]} for p in report["pages"]}


def main():
    if os.environ.get("DREDGR_CONTAINED") != "1":
        sys.exit("refusing: run inside a rig namespace (tools/gui/shots.sh test)")
    shutil.rmtree(SCRATCH, ignore_errors=True)
    (SCRATCH / "tmp").mkdir(parents=True)
    os.environ["TMPDIR"] = str(SCRATCH / "tmp")
    os.environ.setdefault("PLAYWRIGHT_BROWSERS_PATH", str(pathlib.Path.home() / "tools/pw-browsers"))
    up = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
    threading.Thread(target=up.serve_forever, daemon=True).start()
    upstream = ("127.0.0.1", up.server_address[1])
    write_pages()

    report = shots.run(registry(), WEB, OUT, upstream, fixture=False)
    got = page_checks(report)
    check("no run-wide failure (GUI size, contrast)", not report["failures"], str(report["failures"]))
    for page, checks in sorted(got.items()):
        key = page if page in EXPECT else page.split(".")[0]
        want = EXPECT.get(key, set()) if (page.endswith(".cpu4") == key.endswith(".cpu4")) else set()
        details = [f"{c}: {d}" for p in report["pages"] if p["page"] == page for c, d in p["failures"]]
        check(f"{page} fails {sorted(want) or 'nothing'}", checks == want, "; ".join(details)[:600])
    pages = {p["page"]: p for p in report["pages"]}
    od = " ".join(d for c, d in pages["openapi.desktop.light"]["failures"])
    check("openapi names the unknown path, the wrong method and the feed route",
          all(s in od for s in ("GET /dredgr/v1/nope", "DELETE /dredgr/v1/health", "GET /1/api")), od[:300])
    rt = " ".join(d for c, d in pages["ready.desktop.light"]["failures"])
    check("a ready timeout says how long the machine stalled meanwhile",
          not shots.PRESSURE.is_dir() or "the machine over the page's" in rt, rt[:300])
    shot = ("harness", "TimeoutError: Page.screenshot: Timeout 5000ms exceeded.")
    st = shots.with_stalls({"failures": [shot, ("cls", "0.2")]},
                           {("memory", "some"): 1_000_000, ("memory", "full"): 0, ("cpu", "some"): 0},
                           {("memory", "some"): 7_500_000, ("memory", "full"): 0, ("cpu", "some"): 92_000}, 10.6)
    sd = [d for c, d in st["failures"]]
    check("a timeout counts one task's wait for memory, not only every task's",
          "6500 ms with a task waiting for memory (0 ms with every task)" in sd[0]
          and "92 ms with a task waiting for a CPU" in sd[0] and sd[1] == "0.2", str(sd)[:300])
    check("focus names only the element without a visible focus",
          [d for c, d in pages["focus.desktop.light"]["failures"]] and
          all("nofocus" in d for c, d in pages["focus.desktop.light"]["failures"]),
          str(pages["focus.desktop.light"]["failures"])[:200])
    clean = pages["clean.desktop.light"]["metrics"]
    check("clean page: its API call recorded, render time measured",
          clean.get("api") == ["GET /dredgr/v1/indexers"] and clean.get("render_ms") is not None, str(clean))
    bt = pages["budget-throttled.desktop.light"]["metrics"]
    t1 = bt.get("ready_ms") or bt.get("ready_busy_ms") or 0
    t4 = pages["budget-throttled.desktop.light.cpu4"]["metrics"].get("ready_ms") or 0
    check("4x CPU throttling slows the page's work", t1 > 0 and t4 > 2 * t1, f"{t1} ms, at 4x {t4} ms")
    inp = pages["budget-inp.desktop.light.cpu4"]["metrics"]
    check("4x CPU: every run measured, the median judged", len(inp.get("inp_runs", [])) == shots.THROTTLED_RUNS
          and len(pages["budget-throttled.desktop.light.cpu4"]["metrics"].get("ready_runs", [])) == shots.THROTTLED_RUNS,
          str(inp))
    rtt = pages[f"budget-rtt.desktop.light.rtt{shots.RTT_MS}"]["metrics"]
    check("latency: every run measured, each at least the page's and its API answer's round trips late",
          len(rtt.get("ready_runs", [])) == shots.READY_RUNS and min(rtt["ready_runs"]) >= 2 * shots.RTT_MS, str(rtt))
    rd = pages["budget-ready.desktop.light"]["metrics"]
    check("unthrottled ready: every run of the budgeted page measured, the median judged",
          len(rd.get("ready_runs", [])) == shots.READY_RUNS and rd.get("ready_ms") == sorted(rd["ready_runs"])[2]
          and not pages["budget-render.desktop.light"]["metrics"].get("ready_runs"), f"{rd}")
    m, f = shots.ready_verdict([190, 205, 180, 640, None, 195], 200, "")
    check("unthrottled ready: one slow run of five fails no budget, a run without data skipped",
          not f and m["ready_ms"] == 195 and m["ready_runs"] == [190, 205, 180, 640, 195], f"{m} {f}")
    m, f = shots.ready_verdict([210, 190, 212, 205, 180], 200, "")
    check("unthrottled ready: three slow runs of five fail the budget",
          [c for c, _ in f] == ["budget-ready"] and m["ready_ms"] == 205 and "median of" in f[0][1], f"{m} {f}")
    ev = lambda *ms: [{"name": "click", "duration": d} for d in ms]
    once = [(300, ev(40, 104)), (310, ev(80)), (320, ev(88)), (900, ev(72)), (330, ev(96))]
    m, f = shots.throttled_verdict(once, {"ready_ms_throttled": 500})
    check("4x CPU: one slow run of five fails no budget", not f and m["inp_ms"] == 88 and m["ready_ms"] == 320, f"{m} {f}")
    most = [(600, ev(120)), (300, ev(80)), (700, ev(112)), (650, ev(104)), (310, ev(96))]
    m, f = shots.throttled_verdict(most, {"ready_ms_throttled": 500})
    check("4x CPU: three slow runs of five fail both budgets", sorted(c for c, _ in f) == ["budget-inp", "budget-ready"]
          and m["inp_ms"] == 104, f"{m} {f}")
    check("quiet pages checked by the workers, a page with steps alone, every timing alone",
          "ready_busy_ms" in pages["cls.desktop.light"]["metrics"] and "ready_busy_ms" not in clean
          and report["metrics"].get("workers", 0) > 1 and report["metrics"].get("timed_beside") == 0,
          f"{pages['cls.desktop.light']['metrics']} {report['metrics'].get('timed_beside')}")
    sizes = {p["page"]: " ".join(d for c, d in p["failures"] if c == "axe") for p in report["pages"]}
    check("axe: the planted targets fail as target-size, the two links half under a bar named, not the bar",
          all(sizes.get(f"{n}.desktop.light", "").startswith("target-size") for n in ("target-small", "target-sticky-small"))
          and ", 2):" in sizes.get("target-sticky-small.desktop.light", ""), str({k: v for k, v in sizes.items() if v}))
    flags = {p["page"]: p["flags"] for p in report["pages"]}
    check("a first run flags the missing baseline", any("no baseline" in d for c, d in flags["clean.desktop.light"]))

    small = SCRATCH / "small"
    small.mkdir()
    (small / "a.js").write_text("x" * 100_000)
    (small / ".hidden").write_bytes(os.urandom(200_000))
    big = SCRATCH / "big"
    big.mkdir()
    (big / "a.js").write_bytes(os.urandom(250_000))
    check("gui-size: compressible files under the budget, dot files skipped", shots.gui_size(small)[0] < 1000,
          str(shots.gui_size(small)))
    check("gui-size: 250 KB of random bytes over the budget", shots.gui_size(big)[0] > shots.WHOLE_GUI)
    api = shots.OpenApi()
    cases = [("GET", "/dredgr/v1/indexers/5", True), ("PUT", "/dredgr/v1/indexers/5", True),
             ("DELETE", "/dredgr/v1/health", False), ("GET", "/dredgr/v1x/indexers", False),
             ("GET", "/dredgr/v1/indexers/5/x", False), ("GET", "/indexers", False),
             ("HEAD", "/dredgr/v1/health", True), ("POST", "/dredgr/v1/indexers/5/test", True)]
    bad = [c for c in cases if api.documented(c[0], c[1]) != c[2]]
    check("openapi: operations matched by method and path template", not bad, str(bad))
    from playwright.sync_api import sync_playwright
    css = TOKENS + """
:root { --dim: #767676; --veil: rgb(0 0 0 / 50%); --lab: oklch(0.45 0.1 250); }
@media (prefers-color-scheme: dark) { :root { --dim: #3a3a3a; --lab: oklch(0.8 0.1 250); } }
/* @contrast --dim on --bg 4.5 */ /* @contrast --fg on --veil 4.5 */ /* @contrast --fg on --nope 3 */
/* @contrast --lab on --bg 4.5 */"""
    tokens = SCRATCH / "tokens"
    tokens.mkdir()
    (tokens / "tokens.css").write_text(css)
    (tokens / "plain.css").write_text("p { margin: 0; }")
    css_read, pairs = shots.contrast_pairs(tokens)
    check("contrast: pairs read from the declaring stylesheet only", css_read == css and len(pairs) == 5,
          str(pairs))
    listed = SCRATCH / "tokens-listed"
    listed.mkdir()
    (listed / "tokens.css").write_text(TOKENS.replace("/* @contrast --fg on --bg 4.5 */", ""))
    (listed / "plain.css").write_text("p.plain { margin: 1px; }")
    (SCRATCH / "contrast.txt").write_text("# pairs\n@contrast --fg on --bg 4.5\n@contrast --accent on --bg 3\n")
    css_l, pairs_l = shots.contrast_pairs(listed, SCRATCH / "contrast.txt")
    check("contrast: a listed file's pairs, over the stylesheet defining the tokens (not one without)",
          "--accent:" in css_l and "p.plain" not in css_l and pairs_l == [("--fg", "--bg", 4.5), ("--accent", "--bg", 3.0)],
          str(pairs_l))
    with sync_playwright() as p:
        b = p.chromium.launch()
        fails, measured = shots.contrast(b, css, pairs)
        b.close()
    msgs = sorted(d for _, d in fails)
    want = ["--dim on --bg (dark)", "--fg on --nope (dark)", "--fg on --nope (light)", "--fg on --veil (dark)",
            "--fg on --veil (light)"]
    check("contrast: a pair failing only in dark, an undefined token, a translucent background",
          [m.split(":")[0] for m in msgs] == want, "; ".join(msgs))
    check("contrast: --fg on --bg and an oklch token pass in both themes",
          all(measured.get(f"{k} ({t})", 0) >= 4.5 for k in ("--fg on --bg", "--lab on --bg") for t in shots.THEMES)
          and measured.get("--dim on --bg (light)", 0) >= 4.5, json.dumps(measured))

    some = {"clean", "axe", "focus", "console-error", "cls", "budget-ready", "viewport"}
    sm = shots.run(registry(some), WEB, SCRATCH / "out-smoke", upstream, fixture=False, smoke=some)
    got = page_checks(sm)
    want = {"clean.desktop.light": set(), "axe.desktop.light": set(), "focus.desktop.light": set(),
            "console-error.desktop.light": {"console"}, "cls.desktop.light": {"cls"},
            "budget-ready.desktop.light": set(), "viewport.mobile.light": {"viewport"}}
    check("smoke: one page each (a mobile-only screen on mobile), the page checks caught, axe, focus and "
          "budgets not judged", got == want, str(got))
    check("smoke: no shot, no timing runs", not list((SCRATCH / "out-smoke/current").glob("*.png"))
          and all(p.get("smoke") and not p["metrics"].get("ready_runs") for p in sm["pages"]),
          str(sorted(f.name for f in (SCRATCH / "out-smoke/current").glob("*.png"))))

    caught = {"console-error", "exception", "csp", "status", "request-failed", "openapi", "ready"}
    q = shots.run(registry(some | caught), WEB, SCRATCH / "out-quick", upstream, fixture=False, quick=True)
    got = page_checks(q)
    want = {"clean.desktop.light": set(), "clean.mobile.light": set(), "viewport.mobile.light": set()}
    want |= {f"{n}.desktop.light": EXPECT[n] if n in caught else set() for n in (some | caught) - {"clean", "viewport"}}
    check("quick: each viewport in light, the load, console and request checks caught; CLS, axe, focus, "
          "budgets and viewport not judged", got == want, str(got))
    shots_q = sorted(f.name for f in (SCRATCH / "out-quick/current").glob("*.png"))
    check("quick: a shot of each page, nothing flagged, no timing runs",
          shots_q == sorted(f"{k}.png" for k in want) and not any(p["flags"] for p in q["pages"])
          and all(p.get("quick") and not p["metrics"].get("ready_runs") for p in q["pages"]), str(shots_q))

    shots.accept(OUT, {"clean"})
    again = shots.run(registry({"clean"}), WEB, OUT, upstream, fixture=False, throttle=False)
    fl = [f"{p['page']}: {f}" for p in again["pages"] for f in p["flags"]]
    check("accepted baseline: a rerun flags nothing", not fl, "; ".join(fl)[:400])
    write_pages(changed=True)
    changed = shots.run(registry({"clean"}), WEB, OUT, upstream, fixture=False, throttle=False)
    for p in changed["pages"]:
        kinds = {c for c, _ in p["flags"]}
        want = {"pixels", "aria"} if p["page"].endswith(".light") else {"pixels"}
        check(f"changed page {p['page']} flags {sorted(want)}", kinds == want, str(p["flags"])[:300])
    diffs = sorted(f.name for f in (OUT / "current").glob("*.diff.png"))
    check("diff images written", len(diffs) == 4, str(diffs))
    up.shutdown()
    print("shots_test: passed" if not failed else f"shots_test: FAILED ({len(failed)}): {', '.join(failed)}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())

"""Proves the GUI's browser rig (docs/GUI.md, G0a, U-2): inside a rig namespace, headless Chromium
(Playwright's headless shell) loads a page from a server in the namespace, axe-core (vendor/gui/)
runs in it and finds a planted fault, and nothing outside the namespace can be reached, from the
browser's navigation or from the page's own fetch.

    RIG_NS=gui rig/in.sh ~/tools/pw/bin/python -I tools/gui/rigproof.py

Exit 0 when every check holds; each check printed as ok or FAIL. Refuses to run outside a
namespace (DREDGR_CONTAINED, set by rig/contain-check.sh). Temporary files in .scratch/gui/.
"""

import http.server
import os
import pathlib
import re
import sys
import threading

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCRATCH = ROOT / ".scratch" / "gui" / "rigproof"

PAGE = """<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>rig proof</title></head>
<body><main><h1 id="h">dredgr rig proof</h1>
<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">
</main></body></html>
"""


def axe_path():
    m = re.search(r"^AXE_VERSION=(\S+)$", (ROOT / "tools/gui/fetch.sh").read_text(), re.M)
    p = ROOT / "vendor/gui/axe-core" / m.group(1) / "axe.min.js"
    if not p.is_file():
        sys.exit(f"{p} missing: run tools/gui/fetch.sh")
    return p


def main():
    if os.environ.get("DREDGR_CONTAINED") != "1":
        sys.exit("refusing: run inside a rig namespace (RIG_NS=gui rig/in.sh ...)")
    SCRATCH.mkdir(parents=True, exist_ok=True)
    os.environ["TMPDIR"] = str(SCRATCH)
    os.environ.setdefault("PLAYWRIGHT_BROWSERS_PATH", str(pathlib.Path.home() / "tools/pw-browsers"))
    (SCRATCH / "index.html").write_text(PAGE)

    handler = lambda *a, **k: http.server.SimpleHTTPRequestHandler(*a, directory=str(SCRATCH), **k)
    http.server.SimpleHTTPRequestHandler.log_message = lambda *a: None
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{srv.server_address[1]}/"

    from playwright.sync_api import Error, sync_playwright

    failed = []

    def check(name, ok, detail=""):
        print(f"{'ok  ' if ok else 'FAIL'} {name}{': ' + detail if detail else ''}")
        if not ok:
            failed.append(name)

    with sync_playwright() as p:
        b = p.chromium.launch()
        check("chromium launched", True, f"{p.chromium.name} {b.version}")
        pg = b.new_page()
        errors = []
        pg.on("console", lambda m: m.type in ("error", "warning") and errors.append(m.text))
        pg.on("pageerror", lambda e: errors.append(str(e)))
        r = pg.goto(base)
        check("page from the namespace's server", r is not None and r.status == 200
              and pg.text_content("#h") == "dredgr rig proof", f"{base} -> {r.status if r else None}")
        check("no console error or warning", not errors, "; ".join(errors))

        pg.add_script_tag(path=str(axe_path()))
        res = pg.evaluate("async () => { const r = await axe.run(); "
                          "return {v: axe.version, ids: r.violations.map(v => v.id)}; }")
        check("axe-core runs and finds the planted image without alt", "image-alt" in res["ids"],
              f"axe {res['v']}, violations {res['ids']}")

        for url in ("http://1.1.1.1/", "https://example.com/", "http://192.0.2.1/"):
            try:
                r = pg.goto(url, timeout=10_000)
                check(f"navigation to {url} fails", False, f"status {r.status if r else None}")
            except Error as e:
                check(f"navigation to {url} fails", True, str(e).splitlines()[0][:100])
        pg = b.new_page()  # the last one sits on Chromium's error page
        pg.goto(base)
        out = pg.evaluate("""async () => { try { await fetch('http://1.1.1.1/', {mode: 'no-cors'});
                              return 'reached'; } catch (e) { return 'blocked: ' + e.message; } }""")
        check("page fetch to 1.1.1.1 fails", out.startswith("blocked"), out)
        # Chromium sees no network here: navigator.onLine is false although 127.0.0.1 answers.
        # The GUI must never judge "dredgr unreachable" by navigator.onLine (U-2).
        print(f"note navigator.onLine in the namespace: {pg.evaluate('navigator.onLine')}")
        b.close()
    srv.shutdown()
    print("rigproof: passed" if not failed else f"rigproof: FAILED ({len(failed)})")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())

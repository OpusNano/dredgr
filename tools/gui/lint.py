"""Static checks of the GUI's own files (docs/GUI.md, "Hostile text" and the CSP; U-7), in check.sh:

- scripts: no innerHTML, outerHTML, insertAdjacentHTML, document.write, eval, new Function,
  setAttribute("style" or "on..."), string timers; data reaches the page as text (gui/dom.js);
- every API path a script names in api("...") is an operation of openapi.json (GET by default, the
  method when it is given literally);
- HTML: no inline script or style (the CSP refuses them), no `style=` or `on...=` attributes;
- theme.js preloads the screen module the URL names (U-13): its route map is exactly main.js's
  SCREENS (route and module), "" the first one;
- tokens.css: the pinned dark theme ([data-theme="dark"]) holds exactly the values of the
  prefers-color-scheme dark block, so the toggle and the system give the same dark.

    python3 -I tools/gui/lint.py [--root gui]    # exit 0 clean, 1 with findings printed
"""

import argparse
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
OPENAPI = ROOT / "crates/dredgr-server/src/openapi.json"

FORBIDDEN_JS = [
    (re.compile(r"\.(innerHTML|outerHTML)\b"), "innerHTML/outerHTML: build DOM with gui/dom.js"),
    (re.compile(r"\binsertAdjacentHTML\b"), "insertAdjacentHTML: build DOM with gui/dom.js"),
    (re.compile(r"\bdocument\.write(ln)?\b"), "document.write"),
    (re.compile(r"\beval\s*\("), "eval"),
    (re.compile(r"\bnew\s+Function\b"), "new Function"),
    (re.compile(r"""setAttribute\(\s*["'](style|on\w+)["']"""), "a style or event attribute (CSP; use a class or addEventListener)"),
    (re.compile(r"""\bset(Timeout|Interval)\(\s*["'`]"""), "a timer given a string"),
    (re.compile(r"\bcreateContextualFragment\b|\bDOMParser\b|\bsrcdoc\b"), "HTML parsed from a string"),
]
API_CALL = re.compile(r"""\bapi\(\s*["'`]([^"'`$]+)["'`]\s*(?:,\s*\{([^}]*)\})?""")
METHOD = re.compile(r"""method:\s*["'](\w+)["']""")


def strip_comments(js):
    """JS without // and /* */ comments (string contents kept; good enough for these patterns)."""
    out, i, n, quote = [], 0, len(js), None
    while i < n:
        c = js[i]
        if quote:
            out.append(c)
            if c == "\\" and i + 1 < n:
                out.append(js[i + 1])
                i += 1
            elif c == quote:
                quote = None
        elif c in "\"'`":
            quote = c
            out.append(c)
        elif js.startswith("//", i):
            while i < n and js[i] != "\n":
                i += 1
            continue
        elif js.startswith("/*", i):
            end = js.find("*/", i + 2)
            i = n if end < 0 else end + 2
            continue
        else:
            out.append(c)
        i += 1
    return "".join(out)


def operations(path=OPENAPI):
    spec = json.loads(pathlib.Path(path).read_text())
    ops = []
    for tpl, item in spec["paths"].items():
        rx = re.compile("^" + re.sub(r"\\\{[^}]+\\\}", "[^/]+", re.escape(tpl)) + "$")
        ops.append((rx, {m.upper() for m in item}))
    return ops


def lint_js(name, text, ops):
    found = []
    code = strip_comments(text)
    for rx, why in FORBIDDEN_JS:
        for m in rx.finditer(code):
            found.append(f"{name}:{code.count(chr(10), 0, m.start()) + 1}: {why}")
    for m in API_CALL.finditer(code):
        path = "/" + m.group(1).split("?")[0].lstrip("/")
        mm = METHOD.search(m.group(2) or "")
        method = mm.group(1).upper() if mm else "GET"
        if not any(rx.match(path) and method in ms for rx, ms in ops):
            found.append(f"{name}:{code.count(chr(10), 0, m.start()) + 1}: {method} {path} is not in openapi.json")
    return found


def lint_html(name, text):
    found = []
    for m in re.finditer(r"<script\b([^>]*)>(.*?)</script>", text, re.S | re.I):
        if "src=" not in m.group(1) or m.group(2).strip():
            found.append(f"{name}: an inline script (the CSP refuses it)")
    if re.search(r"<style\b", text, re.I):
        found.append(f"{name}: an inline <style> (the CSP refuses it)")
    for m in re.finditer(r"<[a-z][^>]*\s(style|on[a-z]+)\s*=", text, re.I):
        found.append(f"{name}: a {m.group(1)}= attribute (the CSP refuses it)")
    return found


def block(css, selector):
    """The declarations of the first rule whose selector is `selector` (whitespace-insensitive)."""
    want = re.sub(r"\s+", "", selector)
    for m in re.finditer(r"([^{}]+)\{([^{}]*)\}", css):
        if re.sub(r"\s+", "", m.group(1)) == want:
            return dict(re.findall(r"(--[\w-]+|color-scheme)\s*:\s*([^;]+);", m.group(2)))
    return None


def lint_tokens(name, css):
    css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
    system = block(css, ':root:not([data-theme="light"])')
    pinned = block(css, ':root[data-theme="dark"]')
    if system is None or pinned is None:
        return [f"{name}: the dark blocks (prefers-color-scheme and [data-theme=\"dark\"]) not found"]
    diff = sorted(k for k in system.keys() | pinned.keys() if system.get(k, "").strip() != pinned.get(k, "").strip())
    return [f"{name}: the two dark blocks differ in {', '.join(diff)}"] if diff else []


def lint_preload(main, theme):
    """theme.js's route map against main.js's SCREENS."""
    screens = re.findall(r"""\{route:\s*"([\w-]+)"(?:[^{}]|\{\w+\})*?import\(\s*"\./screens/([\w-]+)\.js"\s*\)""", main, re.S)
    m = re.search(r"""\{\s*("":[^{}]*)\}\[route\]""", theme)
    if not screens or not m:
        return ["theme.js: the route map or main.js's SCREENS not found"]
    have = dict(re.findall(r"""["']?([\w-]*)["']?\s*:\s*["']([\w-]+)["']""", m.group(1)))
    want = {"": screens[0][1], **dict(screens)}
    if have != want:
        return [f"theme.js: the route map {have} is not main.js's SCREENS {want}"]
    return []


def lint(root, ops):
    root = pathlib.Path(root)
    found = []
    for p in sorted(root.rglob("*")):
        if not p.is_file():
            continue
        name = str(p.relative_to(root.parent))
        if p.suffix == ".js":
            found += lint_js(name, p.read_text(), ops)
        elif p.suffix == ".html":
            found += lint_html(name, p.read_text())
    if (root / "main.js").is_file() and (root / "theme.js").is_file():
        found += lint_preload((root / "main.js").read_text(), (root / "theme.js").read_text())
    tokens = root / "tokens.css"
    if tokens.is_file():
        found += lint_tokens(str(tokens.relative_to(root.parent)), tokens.read_text())
    return found


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", default=str(ROOT / "gui"))
    a = ap.parse_args()
    found = lint(a.root, operations())
    for f in found:
        print(f"lint: {f}")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())

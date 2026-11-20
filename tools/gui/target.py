"""What tools/gui/check.sh checks, and whether it already passed (docs/GUI.md, "Verification each
step", U-26). Host-side, stdlib only, no browser.

    python3 -I tools/gui/target.py plan [--quick|--full] [--out F]  # the plan as JSON (F, default stdout)
    python3 -I tools/gui/target.py key                       # this tree's key, empty when not clean
    python3 -I tools/gui/target.py stamped                   # exit 0: check.sh passed on this tree
    python3 -I tools/gui/target.py record KEY MODE           # check.sh passed with KEY (MODE: quick|targeted|full)
    python3 -I tools/gui/target.py state PLAN                # a hash of the tree as it is (committed or not) and the plan

Quick (`--quick`, tools/gui/check.sh's default while building, U-30): only the screens the changes
since the last passing check touch, each by shots.py's quick pass, no flows: of an area's screens
the first each of its patterns matches, and the screens.json entries that changed. A shared file, a GUI
file in no area, a new screens.json or a changed url_base or storage touch only the representative
screen (`representative` in screens.json) instead of every screen; flows_test.py touches nothing;
no passing check recorded: the representative screen. Nothing touched (docs): no screen at all.

The plan. Targeted (shots.py's `--timed plan`): the screens touched since the last passing check get the full
matrix (each viewport and theme, axe, focus, shots, budgets) and the flows of their areas; every
other screen a smoke pass (desktop, light: console, requests, openapi, overflow, CLS, rows, first
load). Full (`--full`, the polish pass only): every screen and flow. Touched, by what changed
between the last passing check's commit and the working tree (committed or not, untracked too):
- a file of `shared` in tools/gui/screens.json (the shell, tokens, dom, api, the check's harness,
  dredgr's openapi.json): every screen and flow;
- a GUI file of an area (`areas`: files, screens and flows by name pattern): that area's screens
  and flows. A file has the areas it is declared in and those of every non-shared GUI file that
  imports or loads it (`import ... from "./x.js"`, `import("./x.js")`, a quoted "x.css"), so only
  each screen's entry module is declared;
- a file under gui/ in no area and not shared: every screen and flow (unknown means all);
- tools/gui/screens.json: the screens whose entry changed or is new; `url_base` or `storage`
  changed: every screen;
- tools/gui/flows_test.py: the flows whose test method changed or is new; anything else in it
  changed (helpers, setUp): every flow;
- anything else (docs, the other tools, main's files but openapi.json): nothing. Their own tests
  run on every check.
The plan's parts (`parts`): tests (scripts, unit tests, shots_test), flows (when any), then the
screens one part per scenario: check.sh resumes a cut check by them (U-26).
No passing check recorded (or its commit gone): full. A screen or flow in no area: always fully
checked. An area pattern matching nothing is an error (the plan fails).

The stamp (as main's tools/check.sh, D-252): a pass on a clean tree records a key of HEAD's tree
and the toolchains (rustc, Playwright's version, the installed browsers) in .rig/gui/check/stamp,
with HEAD as the base of the next plan (.rig/gui/check/last-pass). `stamped` holds only for the
same key, nothing in vendor/gui/ newer than the stamp, and a clean tree: tools/gui/loop.sh then
skips its own run.
"""

import argparse
import ast
import fnmatch
import hashlib
import json
import os
import pathlib
import re
import subprocess
import sys
import time

sys.dont_write_bytecode = True

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCREENS = "tools/gui/screens.json"
FLOWS = "tools/gui/flows_test.py"
STATE = ROOT / ".rig/gui/check"
PW = pathlib.Path.home() / "tools/pw"
PW_BROWSERS = pathlib.Path(os.environ.get("PLAYWRIGHT_BROWSERS_PATH") or pathlib.Path.home() / "tools/pw-browsers")

LOADS = re.compile(r"""(?:\bfrom\s*|\bimport\s*\(\s*|\bimport\s+)["']([^"']+\.js)["']|["']([^"'\s]+\.css)["']""")


def git(*args, check=True):
    r = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True)
    if check and r.returncode:
        raise RuntimeError(f"git {' '.join(args)}: {r.stderr.strip()}")
    return r


# ---- the plan (pure: tested by tools/gui/target_test.py) ------------------------------------------

def loads(path, text):
    """The GUI files (repo paths) a GUI module or stylesheet imports or loads by a quoted name."""
    base = pathlib.PurePosixPath(path).parent
    out = set()
    for m in LOADS.finditer(text):
        ref = m.group(1) or m.group(2)
        if "://" in ref or ref.startswith("/"):
            continue
        parts = []
        for p in (base / ref).parts:
            if p == "..":
                parts and parts.pop()
            elif p != ".":
                parts.append(p)
        out.add("/".join(parts))
    return out


def file_areas(reg, gui_files):
    """{repo path: set of areas} for the GUI files: declared, then spread along what loads them.
    `gui_files`: {repo path: text}. Shared files spread nothing (they already mean every screen)."""
    shared = set(reg.get("shared", []))
    areas = {f: set() for f in gui_files}
    for name, a in reg.get("areas", {}).items():
        for f in a.get("files", []):
            areas.setdefault(f, set()).add(name)
    edges = {f: {g for g in loads(f, t) if g in gui_files and g != f} for f, t in gui_files.items() if f not in shared}
    changed = True
    while changed:
        changed = False
        for f, gs in edges.items():
            for g in gs:
                if not areas[f] <= areas[g]:
                    areas[g] |= areas[f]
                    changed = True
    return areas


def test_methods(src):
    """{test name: AST dump} of the test methods in `src`, and the dump of everything else."""
    tree = ast.parse(src)
    tests = {}
    for node in ast.walk(tree):
        if isinstance(node, ast.ClassDef):
            keep = []
            for b in node.body:
                if isinstance(b, ast.FunctionDef) and b.name.startswith("test_"):
                    tests[b.name] = ast.dump(b)
                else:
                    keep.append(b)
            node.body = keep
    return tests, ast.dump(tree)


def parts(reg, out):
    """The plan's parts in check.sh's order: tests, flows (when any), the screens by scenario."""
    ps = [{"name": "tests"}]
    if out["flows"]:
        ps.append({"name": "flows", "flows": out["flows"]})
    smoke = set(out["smoke"])
    by = {}
    for s in reg["screens"]:
        by.setdefault(s.get("scenario", ""), []).append(s["name"])
    for sc, names in by.items():
        ps.append({"name": f"screens-{sc}", "only": names, "smoke": [n for n in names if n in smoke]})
    return ps


def plan(reg, changed, *, base_reg=None, flows_src="", base_flows_src=None, gui_files=None, full=False,
         why_full="", quick=False, base_known=True):
    """The check's plan. `reg`: screens.json now; `changed`: repo paths changed since the base;
    `base_reg`, `base_flows_src`: screens.json and flows_test.py at the base (None: absent);
    `gui_files`: {path: text} of gui/ now. Returns a dict: mode, reasons, full (screen names, in
    the registry's order), smoke (the rest), flows ("all" or names), errors. `quick`: mode quick,
    `quick` the touched screens (a shared file: the representative one), no flows; `base_known`
    False (no passing check): the representative screen."""
    gui_files = gui_files or {}
    screens = [s["name"] for s in reg["screens"]]
    tests, _ = test_methods(flows_src) if flows_src else ({}, "")
    areas = reg.get("areas", {})
    errors, reasons = [], []
    for name, a in areas.items():
        for p in a.get("screens", []):
            if not fnmatch.filter(screens, p):
                errors.append(f"area {name}: screen pattern {p!r} matches no screen")
        for p in a.get("flows", []):
            if tests and not fnmatch.filter(tests, p):
                errors.append(f"area {name}: flow pattern {p!r} matches no test")
        for f in a.get("files", []):
            if f not in gui_files:
                errors.append(f"area {name}: file {f} does not exist")

    def area_screens(name):
        return {s for p in areas[name].get("screens", []) for s in fnmatch.filter(screens, p)}

    def area_first(name):
        """Quick: the first screen each of the area's patterns matches (its main states)."""
        return {m[0] for p in areas[name].get("screens", []) if (m := fnmatch.filter(screens, p))}

    def area_flows(name):
        return {t for p in areas[name].get("flows", []) for t in fnmatch.filter(tests, p)}

    rep = reg.get("representative") or (screens[0] if screens else "")
    if quick and rep not in screens:
        errors.append(f"representative {rep!r} is no screen")

    def representative(why):
        hit_screens.add(rep)
        reasons.append(f"{why}: the representative screen {rep}")

    every = full and not quick
    if every:
        reasons.append(why_full or "full run asked (--full)")
    hit_screens, hit_flows, all_flows = set(), set(), False
    shared = set(reg.get("shared", []))
    fa = file_areas(reg, gui_files)
    if quick and not base_known:
        representative("no passing check recorded")
    for f in sorted(changed):
        if every:
            break
        if f in shared:
            if quick:
                representative(f"{f} is shared")
                continue
            every = True
            reasons.append(f"{f} is shared: every screen")
        elif f.startswith("gui/"):
            names = fa.get(f, set())
            if not names and quick:
                representative(f"{f} is in no area")
            elif not names:
                every = True
                reasons.append(f"{f} is in no area: every screen")
            else:
                reasons.append(f"{f}: {', '.join(sorted(names))}")
                for n in names:
                    hit_screens |= area_first(n) if quick else area_screens(n)
                    hit_flows |= area_flows(n)
        elif f == SCREENS:
            if quick and (base_reg is None or any(reg.get(k) != base_reg.get(k) for k in ("url_base", "storage"))):
                representative(f"{f} new, or its url_base or storage changed")
                continue
            if base_reg is None:
                every = True
                reasons.append(f"{f} new: every screen")
                continue
            if any(reg.get(k) != base_reg.get(k) for k in ("url_base", "storage")):
                every = True
                reasons.append(f"{f}: url_base or storage changed: every screen")
                continue
            old = {s["name"]: s for s in base_reg.get("screens", [])}
            entries = {s["name"] for s in reg["screens"] if old.get(s["name"]) != s}
            if entries:
                reasons.append(f"{f}: entries {', '.join(sorted(entries))}")
            hit_screens |= entries
        elif f == FLOWS and not quick:  # quick: no flows
            if base_flows_src is None:
                all_flows = True
                reasons.append(f"{f} new: every flow")
                continue
            old_tests, old_rest = test_methods(base_flows_src)
            _, rest = test_methods(flows_src)
            if rest != old_rest:
                all_flows = True
                reasons.append(f"{f}: more than test methods changed: every flow")
            else:
                ts = {t for t, d in tests.items() if old_tests.get(t) != d}
                if ts:
                    reasons.append(f"{f}: {', '.join(sorted(ts))}")
                hit_flows |= ts
    mapped_screens = {s for n in areas for s in area_screens(n)}
    mapped_flows = {t for n in areas for t in area_flows(n)}
    loose = [s for s in screens if s not in mapped_screens]
    if quick:
        names = [s for s in screens if s in hit_screens]
        return {"mode": "quick", "reasons": reasons, "full": [], "quick": names, "smoke": [], "flows": [],
                "errors": errors, "parts": [{"name": "quick", "only": names}] if names else []}
    if loose and not every:
        reasons.append(f"in no area (always full): {', '.join(loose)}")
    if every:
        out = {"mode": "full", "reasons": reasons, "full": screens, "smoke": [], "flows": "all", "errors": errors}
    else:
        hit_screens |= set(loose)
        hit_flows |= {t for t in tests if t not in mapped_flows}
        out = {"mode": "targeted", "reasons": reasons,
               "full": [s for s in screens if s in hit_screens], "smoke": [s for s in screens if s not in hit_screens],
               "flows": "all" if all_flows else sorted(t for t in tests if t in hit_flows), "errors": errors}
    out["parts"] = parts(reg, out)
    return out


# ---- the repository and the stamp ----------------------------------------------------------------

def last_pass():
    """The commit of the last passing check, or None."""
    p = STATE / "last-pass"
    if not p.is_file():
        return None
    c = p.read_text().split()[0] if p.read_text().split() else ""
    if not re.fullmatch(r"[0-9a-f]{40}", c) or git("cat-file", "-e", f"{c}^{{commit}}", check=False).returncode:
        return None
    return c


def show(commit, path):
    r = git("show", f"{commit}:{path}", check=False)
    return r.stdout if r.returncode == 0 else None


def repo_plan(full, quick=False):
    reg = json.loads((ROOT / SCREENS).read_text())
    gui_files = {str(p.relative_to(ROOT)): p.read_text(errors="replace")
                 for p in sorted((ROOT / "gui").rglob("*")) if p.is_file() and p.suffix in (".js", ".css", ".html")}
    for p in sorted((ROOT / "gui").rglob("*")):  # every file, for the "in no area" rule
        if p.is_file():
            gui_files.setdefault(str(p.relative_to(ROOT)), "")
    flows = (ROOT / FLOWS).read_text()
    base = last_pass()
    if quick and base is None:
        out = plan(reg, [], flows_src=flows, gui_files=gui_files, quick=True, base_known=False)
        out["base"] = None
        return out
    if full or base is None:
        out = plan(reg, [], flows_src=flows, gui_files=gui_files, full=True,
                   why_full="full run asked (--full)" if full else "no passing check recorded: full")
        out["base"] = base
        return out
    changed = set(git("diff", "--name-only", base).stdout.split()) | \
        set(git("ls-files", "--others", "--exclude-standard").stdout.split())
    old = show(base, SCREENS)
    out = plan(reg, changed, base_reg=json.loads(old) if old else None, flows_src=flows,
               base_flows_src=show(base, FLOWS), gui_files=gui_files, quick=quick)
    out["base"] = base
    return out


def key():
    """A key of the clean tree and the browser toolchain, or "" when the tree is not clean."""
    if git("status", "--porcelain").stdout.strip():
        return ""
    h = hashlib.sha256()
    h.update(git("rev-parse", "HEAD^{tree}").stdout.encode())
    r = subprocess.run(["rustc", "-vV"], capture_output=True, text=True)  # builds dredgr and the mock
    h.update(r.stdout.encode())
    for p in sorted(PW.glob("lib/python*/site-packages/playwright-*.dist-info")):
        h.update(p.name.encode())
    if PW_BROWSERS.is_dir():
        for p in sorted(PW_BROWSERS.iterdir()):
            h.update(p.name.encode())
    return h.hexdigest()


def state(plan_file):
    """A hash of the working tree as it is (HEAD's tree, the diff to it, untracked files) and the
    plan: the parts check.sh recorded as passed count only while it is the same."""
    h = hashlib.sha256()
    h.update(git("rev-parse", "HEAD^{tree}").stdout.encode())
    h.update(subprocess.run(["git", "diff", "HEAD", "--binary"], cwd=ROOT, capture_output=True).stdout)
    for f in sorted(git("ls-files", "--others", "--exclude-standard").stdout.split()):
        h.update(f.encode() + b"\0" + (ROOT / f).read_bytes() + b"\0")
    p = json.loads(pathlib.Path(plan_file).read_text())
    p.pop("base", None)
    h.update(json.dumps(p, sort_keys=True).encode())
    h.update(key().encode())  # the toolchains (empty when the tree is not clean: then the diff above)
    return h.hexdigest()


def stamped():
    s = STATE / "stamp"
    if not s.is_file():
        return False
    lines = s.read_text().splitlines()
    k = key()
    if not k or not lines or lines[0] != k:
        return False
    t = s.stat().st_mtime
    vendor = ROOT / "vendor/gui"
    if vendor.is_dir() and any(p.stat().st_mtime > t for p in vendor.rglob("*")):
        return False
    print(" ".join(lines[1:2]))
    return True


def record(k, mode):
    """check.sh passed with key `k` (the tree as it was when it started): stamped and made the next
    plan's base, only if the tree still has that key."""
    if not k or key() != k:
        print("check: passed (tree not clean or changed: no stamp)")
        return
    STATE.mkdir(parents=True, exist_ok=True)
    head = git("rev-parse", "HEAD").stdout.strip()
    when = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    (STATE / "stamp.new").write_text(f"{k}\n{mode} check passed at {when} on {head[:10]}\n")
    os.replace(STATE / "stamp.new", STATE / "stamp")
    (STATE / "last-pass.new").write_text(f"{head} {mode} {when}\n")
    os.replace(STATE / "last-pass.new", STATE / "last-pass")
    print(f"check: passed ({mode}), stamped for tree {git('rev-parse', '--short', 'HEAD^{tree}').stdout.strip()}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("plan")
    m = p.add_mutually_exclusive_group()
    m.add_argument("--full", action="store_true")
    m.add_argument("--quick", action="store_true")
    p.add_argument("--out")
    sub.add_parser("key")
    st = sub.add_parser("state")
    st.add_argument("plan")
    sub.add_parser("stamped")
    r = sub.add_parser("record")
    r.add_argument("key")
    r.add_argument("mode", choices=("quick", "targeted", "full"))
    a = ap.parse_args()
    if a.cmd == "plan":
        out = repo_plan(a.full, a.quick)
        text = json.dumps(out, indent=1) + "\n"
        if a.out:
            pathlib.Path(a.out).write_text(text)
        else:
            sys.stdout.write(text)
        return 1 if out["errors"] else 0
    if a.cmd == "key":
        print(key())
        return 0
    if a.cmd == "state":
        print(state(a.plan))
        return 0
    if a.cmd == "stamped":
        return 0 if stamped() else 1
    record(a.key, a.mode)
    return 0


if __name__ == "__main__":
    sys.exit(main())

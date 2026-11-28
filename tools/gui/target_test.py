"""Proves tools/gui/target.py (U-26): what a change touches, and the stamp tools/gui/loop.sh skips its
check by. Host-side, no browser; the stamp's cases in a throwaway git repository under
.scratch/gui/target_test/.

    python3 -I tools/gui/target_test.py
"""

import contextlib
import io
import json
import pathlib
import shutil
import subprocess
import sys
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import target  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
FLOWS_PATH = "tools/gui/flows_test.py"
SCRATCH = ROOT / ".scratch/gui/target_test"

FLOWS = '''
import x

def helper():
    return 1

class Flows:
    def setUp(self):
        pass

    def test_shell(self):
        return 1

    def test_ix_list(self):
        return 2

    def test_ix_form(self):
        return 3

    def test_apps(self):
        return 4

    def test_loose(self):
        return 5
'''

GUI = {
    "gui/main.js": 'import {h} from "./dom.js"; const go = () => import("./screens/ix.js"); import("./screens/apps.js");',
    "gui/dom.js": "export const h = 1;",
    "gui/form.js": 'import {h} from "./dom.js";',
    "gui/toast.js": 'import {h} from "./dom.js";',
    "gui/ix.css": "p {}",
    "gui/screens/ix.js": 'import {field} from "../form.js"; load("../ix.css"); const t = () => import("../toast.js");',
    "gui/screens/apps.js": 'import {field} from "../form.js";',
    "gui/stray.js": "",
}


def registry(**over):
    reg = {"url_base": "", "storage": {"k": "v"},
           "shared": ["gui/main.js", "gui/dom.js", "tools/gui/shots.py"],
           "areas": {"shell": {"files": [], "screens": ["gate"], "flows": ["test_shell"]},
                     "ix": {"files": ["gui/screens/ix.js"], "screens": ["ix", "ix-*"], "flows": ["test_ix_*"]},
                     "apps": {"files": ["gui/screens/apps.js"], "screens": ["apps*"], "flows": ["test_apps"]}},
           "screens": [{"name": n, "path": "#/" + n} for n in ("gate", "ix", "ix-detail", "apps", "apps-add", "loose")]}
    reg.update(over)
    return reg


def plan(changed, **kw):
    kw.setdefault("base_reg", registry())
    kw.setdefault("flows_src", FLOWS)
    kw.setdefault("base_flows_src", FLOWS)
    kw.setdefault("gui_files", GUI)
    return target.plan(kw.pop("reg", registry()), changed, **kw)


class Plan(unittest.TestCase):
    def test_loads_resolves_imports_and_stylesheets(self):
        self.assertEqual(target.loads("gui/screens/ix.js", GUI["gui/screens/ix.js"]),
                         {"gui/form.js", "gui/ix.css", "gui/toast.js"})
        self.assertEqual(target.loads("gui/main.js", GUI["gui/main.js"]),
                         {"gui/dom.js", "gui/screens/ix.js", "gui/screens/apps.js"})

    def test_areas_follow_what_loads_a_file_but_not_from_shared_files(self):
        fa = target.file_areas(registry(), GUI)
        self.assertEqual(fa["gui/form.js"], {"ix", "apps"})
        self.assertEqual(fa["gui/toast.js"], {"ix"})  # a dynamic import
        self.assertEqual(fa["gui/ix.css"], {"ix"})  # a quoted stylesheet
        self.assertEqual(fa["gui/screens/apps.js"], {"apps"})  # main.js (shared) spreads nothing
        self.assertEqual(fa["gui/stray.js"], set())

    def test_nothing_changed_checks_only_the_loose_ones_fully(self):
        p = plan([])
        self.assertEqual((p["mode"], p["full"], p["flows"]), ("targeted", ["loose"], ["test_loose"]))
        self.assertEqual(p["smoke"], ["gate", "ix", "ix-detail", "apps", "apps-add"])
        self.assertEqual(p["errors"], [])

    def test_an_area_file_touches_its_screens_and_flows(self):
        p = plan(["gui/toast.js", "docs/GUI.md", "tools/gui/check.sh"])
        self.assertEqual(p["full"], ["ix", "ix-detail", "loose"])
        self.assertEqual(p["flows"], ["test_ix_form", "test_ix_list", "test_loose"])
        self.assertEqual(p["smoke"], ["gate", "apps", "apps-add"])

    def test_a_file_both_areas_load_touches_both(self):
        p = plan(["gui/form.js"])
        self.assertEqual(p["full"], ["ix", "ix-detail", "apps", "apps-add", "loose"])
        self.assertEqual(p["flows"], ["test_apps", "test_ix_form", "test_ix_list", "test_loose"])

    def test_shared_or_unknown_files_mean_every_screen(self):
        for f in ("gui/dom.js", "tools/gui/shots.py", "gui/stray.js", "gui/new.js"):
            p = plan([f])
            self.assertEqual((p["mode"], p["smoke"], p["flows"]), ("full", [], "all"), f)
            self.assertEqual(len(p["full"]), 6, f)

    def test_full_asked(self):
        p = plan([], full=True, why_full="polish")
        self.assertEqual((p["mode"], p["reasons"], len(p["full"])), ("full", ["polish"], 6))

    def test_quick_runs_the_touched_screens_and_one_for_a_shared_file(self):
        q = dict(quick=True)
        p = plan(["gui/toast.js", "docs/GUI.md", "tools/gui/check.sh", FLOWS_PATH], **q)
        self.assertEqual((p["mode"], p["quick"], p["flows"], p["full"], p["smoke"]),
                         ("quick", ["ix", "ix-detail"], [], [], []))  # the first of "ix", of "ix-*"
        self.assertEqual(p["parts"], [{"name": "quick", "only": ["ix", "ix-detail"]}])
        reg = registry(screens=registry()["screens"] + [{"name": "ix-new", "path": "#/ix/new"}])
        self.assertEqual(plan(["gui/screens/ix.js", "tools/gui/screens.json"], reg=reg, **q)["quick"],
                         ["ix", "ix-detail", "ix-new"], "a new entry: the state the step built")
        for f in ("gui/dom.js", "tools/gui/shots.py", "gui/stray.js", "gui/new.js"):
            self.assertEqual(plan([f], **q)["quick"], ["gate"], f)  # the first screen without `representative`
            self.assertEqual(plan([f, "gui/screens/apps.js"], reg=registry(representative="ix"), **q)["quick"],
                             ["ix", "apps"], f)
        self.assertEqual(plan(["docs/GUI.md"], **q)["parts"], [], "docs only: no screen")
        self.assertEqual(plan([], base_known=False, **q)["quick"], ["gate"])
        self.assertEqual(plan([], reg=registry(representative="nope"), **q)["errors"], ["representative 'nope' is no screen"])

    def test_screens_json_entries(self):
        reg = registry()
        reg["screens"][2] = {**reg["screens"][2], "steps": [{"wait": "x"}]}
        reg["screens"].append({"name": "apps-new", "path": "#/apps/new"})
        p = plan(["tools/gui/screens.json"], reg=reg)
        self.assertEqual(p["full"], ["ix-detail", "loose", "apps-new"])
        self.assertEqual(p["flows"], ["test_loose"])
        # url_base or storage: every screen; areas alone: none.
        p = plan(["tools/gui/screens.json"], reg=registry(storage={"k": "w"}))
        self.assertEqual(p["mode"], "full")
        reg = registry()
        reg["areas"]["apps"]["files"] = ["gui/screens/apps.js", "gui/form.js"]
        self.assertEqual(plan(["tools/gui/screens.json"], reg=reg)["full"], ["loose"])

    def test_flows_by_method(self):
        changed = FLOWS.replace("return 4", "return 44").replace("    def test_loose", "    def test_new(self):\n"
                                                                    "        pass\n\n    def test_loose")
        p = plan(["tools/gui/flows_test.py"], flows_src=changed)
        self.assertEqual(p["flows"], ["test_apps", "test_loose", "test_new"])
        self.assertEqual(p["full"], ["loose"])
        for other in (FLOWS.replace("return 1\n\nclass", "return 2\n\nclass"),
                      FLOWS.replace("        pass\n\n    def test_shell", "        x = 1\n\n    def test_shell")):
            self.assertEqual(plan(["tools/gui/flows_test.py"], flows_src=other)["flows"], "all")
        # Moved or re-indented only: no test changed.
        self.assertEqual(plan(["tools/gui/flows_test.py"], flows_src="\n\n" + FLOWS)["flows"], ["test_loose"])

    def test_parts_tests_flows_then_screens_by_scenario(self):
        reg = registry()
        for s, sc in zip(reg["screens"], ("empty", "imported", "imported", "apps", "apps", "imported")):
            s["scenario"] = sc
        p = plan(["gui/toast.js"], reg=reg)
        self.assertEqual(p["parts"], [
            {"name": "tests"}, {"name": "flows", "flows": ["test_ix_form", "test_ix_list", "test_loose"]},
            {"name": "screens-empty", "only": ["gate"], "smoke": ["gate"]},
            {"name": "screens-imported", "only": ["ix", "ix-detail", "loose"], "smoke": []},
            {"name": "screens-apps", "only": ["apps", "apps-add"], "smoke": ["apps", "apps-add"]}])
        reg["areas"]["shell"]["flows"] = ["test_*"]  # every flow in an area, none touched: no flows part
        self.assertEqual([x["name"] for x in plan([], reg=reg)["parts"]],
                         ["tests", "screens-empty", "screens-imported", "screens-apps"])

    def test_patterns_that_match_nothing_are_errors(self):
        reg = registry()
        reg["areas"]["ix"]["screens"].append("ixx")
        reg["areas"]["ix"]["flows"].append("test_gone")
        reg["areas"]["ix"]["files"].append("gui/screens/gone.js")
        self.assertEqual(len(plan([], reg=reg)["errors"]), 3)

    def test_the_repository_plan_is_consistent(self):
        reg = json.loads((ROOT / target.SCREENS).read_text())
        gui = {str(p.relative_to(ROOT)): p.read_text(errors="replace") for p in (ROOT / "gui").rglob("*") if p.is_file()}
        p = target.plan(reg, [], flows_src=(ROOT / target.FLOWS).read_text(), gui_files=gui)
        self.assertEqual(p["errors"], [])
        # Every GUI file shared or in an area: a step changing one is never silently a full run.
        fa = target.file_areas(reg, gui)
        self.assertEqual([f for f, a in fa.items() if not a and f not in reg["shared"]], [])
        self.assertEqual(p["full"], [], "every screen in an area")
        self.assertEqual(p["flows"], [], "every flow in an area")
        self.assertIn(reg["representative"], [s["name"] for s in reg["screens"]])


class Stamp(unittest.TestCase):
    def setUp(self):
        # record() and stamped() print for check.sh: kept out of check.sh's log here.
        quiet = contextlib.redirect_stdout(io.StringIO())
        quiet.__enter__()
        self.addCleanup(quiet.__exit__, None, None, None)
        shutil.rmtree(SCRATCH, ignore_errors=True)
        SCRATCH.mkdir(parents=True)
        self.saved = target.ROOT, target.STATE
        target.ROOT, target.STATE = SCRATCH, SCRATCH / ".rig/gui/check"
        for c in (["init", "-q", "-b", "gui"], ["config", "user.email", "t@t"], ["config", "user.name", "t"]):
            target.git(*c)
        (SCRATCH / ".gitignore").write_text(".rig/\n")
        self.commit("a.txt", "one")

    def tearDown(self):
        target.ROOT, target.STATE = self.saved
        shutil.rmtree(SCRATCH, ignore_errors=True)

    def commit(self, name, text):
        (SCRATCH / name).write_text(text)
        target.git("add", "-A")
        target.git("commit", "-q", "-m", name)

    def test_a_pass_on_the_clean_tree_is_skipped_by_the_loop(self):
        k = target.key()
        self.assertTrue(k)
        self.assertFalse(target.stamped())
        target.record(k, "targeted")
        self.assertTrue(target.stamped())
        head = target.git("rev-parse", "HEAD").stdout.strip()
        self.assertEqual(target.last_pass(), head)

    def test_never_on_an_unclean_or_other_tree(self):
        target.record(target.key(), "targeted")
        (SCRATCH / "a.txt").write_text("changed")
        self.assertEqual(target.key(), "")
        self.assertFalse(target.stamped())
        (SCRATCH / "a.txt").write_text("one")
        self.assertTrue(target.stamped())
        (SCRATCH / "new.txt").write_text("untracked")
        self.assertFalse(target.stamped())
        (SCRATCH / "new.txt").unlink()
        self.commit("b.txt", "two")
        self.assertFalse(target.stamped())

    def test_no_stamp_when_the_tree_changed_during_the_check(self):
        k = target.key()
        self.commit("b.txt", "two")
        target.record(k, "full")
        self.assertFalse(target.stamped())
        self.assertIsNone(target.last_pass())
        target.record("", "full")  # started on an unclean tree
        self.assertIsNone(target.last_pass())

    def test_fetched_material_newer_than_the_stamp(self):
        target.record(target.key(), "targeted")
        v = SCRATCH / "vendor/gui"
        v.mkdir(parents=True)
        (SCRATCH / ".gitignore").write_text(".rig/\nvendor/\n")
        target.git("commit", "-qam", "ignore vendor")
        target.record(target.key(), "targeted")
        self.assertTrue(target.stamped())
        (v / "axe.js").write_text("x")
        st = (SCRATCH / ".rig/gui/check/stamp").stat()
        import os
        os.utime(v / "axe.js", (st.st_mtime + 5, st.st_mtime + 5))
        self.assertFalse(target.stamped())

    def test_a_resumed_check_needs_the_same_tree_and_plan(self):
        pf = SCRATCH / ".rig/plan.json"
        pf.parent.mkdir(parents=True, exist_ok=True)
        pf.write_text(json.dumps({"mode": "targeted", "full": ["a"], "base": "x"}))
        s1 = target.state(pf)
        self.assertEqual(target.state(pf), s1)
        pf.write_text(json.dumps({"mode": "targeted", "full": ["a"], "base": "y"}))
        self.assertEqual(target.state(pf), s1)  # the base alone: the same plan
        (SCRATCH / "a.txt").write_text("changed")
        s2 = target.state(pf)
        self.assertNotEqual(s2, s1)
        self.assertEqual(target.state(pf), s2)  # an unclean tree resumes while it stays as it is
        (SCRATCH / "a.txt").write_text("changed again")
        self.assertNotEqual(target.state(pf), s2)
        (SCRATCH / "a.txt").write_text("one")
        (SCRATCH / "u.txt").write_text("x")
        self.assertNotEqual(target.state(pf), s1)
        (SCRATCH / "u.txt").unlink()
        self.assertEqual(target.state(pf), s1)
        pf.write_text(json.dumps({"mode": "full", "full": ["a"]}))
        self.assertNotEqual(target.state(pf), s1)

    def test_the_base_of_the_next_plan(self):
        target.record(target.key(), "targeted")
        base = target.last_pass()
        self.commit("b.txt", "two")
        self.assertEqual(target.git("diff", "--name-only", base).stdout.split(), ["b.txt"])
        (SCRATCH / ".rig/gui/check/last-pass").write_text("0" * 40 + " targeted x\n")
        self.assertIsNone(target.last_pass())  # gone: the plan is full


class Shell(unittest.TestCase):
    def test_check_and_loop_use_the_stamp(self):
        check = (ROOT / "tools/gui/check.sh").read_text()
        loop = (ROOT / "tools/gui/loop.sh").read_text()
        self.assertIn("target.py stamped", check)
        self.assertIn("target.py record", check)
        self.assertIn("tools/gui/check.sh --stamped", loop)
        self.assertIn("GUI_CHECK_LIMIT=0 tools/gui/check.sh", loop)  # the loop's run is never partial
        self.assertIn("target.py state", check)
        r = subprocess.run(["bash", "-n", str(ROOT / "tools/gui/check.sh")], capture_output=True)
        self.assertEqual(r.returncode, 0, r.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=1)

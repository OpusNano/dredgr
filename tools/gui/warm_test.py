"""Tests of the warm scenarios (tools/gui/warm.py) and what tools/gui/shots.py does with them:
when an instance may be lent, what changes its key, how lending and giving back go, which requests
count as changing dredgr, and how many bring-ups a run makes. Host-side, no namespace, no browser,
no process started (warm.py's fill, stop and running are stood in for). Run by tools/gui/check.sh:

    python3 -I tools/gui/warm_test.py
"""

import json
import math
import pathlib
import re
import shutil
import sys
import tempfile
import time
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import fixture  # noqa: E402
import shots  # noqa: E402
import warm  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
JUDGED_GETS = {"/apps", "/apps/{id}", "/auth", "/backup", "/backups", "/backups/schedule",
        "/backups/{name}", "/definition-files", "/definition-refresh", "/definitions",
        "/definitions/{id}", "/events", "/health", "/health/checks", "/history", "/indexers", "/indexers/{id}",
        "/indexers/{id}/captcha", "/logs", "/metrics", "/openapi.json", "/presets", "/proxies", "/proxies/{id}",
        "/search", "/settings", "/stats", "/syncprofiles", "/syncprofiles/{id}", "/sync/targets", "/system/status", "/tags",
        "/tags/{id}", "/webhooks", "/webhooks/{id}"}


class Lendable(unittest.TestCase):
    def test_rules(self):
        now = 10_000.0
        ok = {"state": "pristine", "key": "k", "filled": now - 10}
        self.assertTrue(warm.lendable(ok, "k", now, True))
        self.assertFalse(warm.lendable(None, "k", now, True))
        self.assertFalse(warm.lendable(ok, "other", now, True), "a rebuilt binary or edited fixture: filled again")
        self.assertFalse(warm.lendable(ok, "k", now, False), "a process gone")
        for state in ("lent", "used", None):
            self.assertFalse(warm.lendable({**ok, "state": state}, "k", now, True), state)
        self.assertFalse(warm.lendable({**ok, "filled": now - warm.REUSE_S}, "k", now, True), "too old")
        self.assertLess(warm.REUSE_S, shots.WARM_MAX_S)

    def test_used_while_it_shows_what_a_fresh_one_does(self):
        """An instance shows the pages a fresh one would until dredgr's time passes the browser's,
        dredgr's start grace ends (a failure then climbs the ladder; webhook events begin), the
        rate-limited site's back-off ends or the apps' sync comes due: shots.py takes none older."""
        src = ROOT / "crates/dredgr-server/src"
        ladder = [int(x.replace("_", "")) for x in rust_const(src / "indexer.rs", "LADDER", r"\[u64; \d+\]").strip("[]").split(",")]
        ends = {"the browser's clock": shots.CLOCK_AHEAD_S,
                "the start grace": seconds(rust_const(src / "indexer.rs", "GRACE_S")),
                "the webhooks' start grace": seconds(rust_const(src / "webhook.rs", "GRACE_S")),
                "the 429's back-off": next(s for s in ladder if s >= fixture.RATELIMIT_RETRY_S),
                "the apps' sync": seconds(rust_const(src / "sync/status.rs", "SCHEDULE_S"))}
        for what, s in ends.items():
            self.assertLessEqual(shots.WARM_MAX_S, s, what)


def rust_const(path, name, ty="i64"):
    """The value of `pub const <name>: <ty> = ...;` in `path`, as written."""
    m = re.search(rf"^pub const {name}: {ty} = (.*);$", path.read_text(), re.M)
    if not m:
        raise AssertionError(f"{path}: no `pub const {name}`")
    return m.group(1)


def seconds(expr):
    """A constant written as a product of integers (`15 * 60`)."""
    if not re.fullmatch(r"[0-9_]+( \* [0-9_]+)*", expr):
        raise AssertionError(f"not a product of integers: {expr}")
    return math.prod(int(x.replace("_", "")) for x in expr.split(" * "))


class Key(unittest.TestCase):
    def setUp(self):
        self.root = pathlib.Path(tempfile.mkdtemp(dir=ROOT / ".scratch"))
        self.old = warm.ROOT
        warm.ROOT = self.root
        warm._digests.clear()
        for path in warm.INPUTS + tuple(p for v in warm.SCENARIO_INPUTS.values() for p in v):
            f = self.root / path
            if "." in f.name or f.name in ("dredgr", "dredgr-mock", "ns.sh"):
                f.parent.mkdir(parents=True, exist_ok=True)
                f.write_text(path)
            else:
                (f / "sub").mkdir(parents=True, exist_ok=True)
                (f / "sub" / "a.yml").write_text(path)

    def tearDown(self):
        warm.ROOT = self.old
        warm._digests.clear()
        shutil.rmtree(self.root)

    def key(self, sc):
        warm._digests.clear()
        return warm.key(sc)

    def test_every_input_counts(self):
        base = {sc: self.key(sc) for sc in warm.SCENARIOS}
        self.assertEqual(len(set(base.values())), len(base), "each scenario its own key")
        self.assertEqual(self.key("stress"), base["stress"], "the same inputs, the same key")
        for path in warm.INPUTS + ("verify/golden/prowlarr-2.7.0.5723/import/backup.zip", "rig/pins.env"):
            f = self.root / path
            f = f / "sub" / "a.yml" if f.is_dir() else f
            before = f.read_bytes()
            f.write_bytes(before + b"changed")
            touched = {sc for sc in warm.SCENARIOS if self.key(sc) != base[sc]}
            f.write_bytes(before)
            want = {sc for sc in warm.SCENARIOS if path in warm.INPUTS or path in warm.SCENARIO_INPUTS.get(sc, ())}
            self.assertEqual(touched, want, path)
        new = self.root / "vendor/indexers/definitions/sub/new.yml"
        new.write_text("x")
        self.assertNotEqual(self.key("empty"), base["empty"], "a definition added")


class Lending(unittest.TestCase):
    """prepare and release with fill, stop and running stood in for."""

    def setUp(self):
        self.state = pathlib.Path(tempfile.mkdtemp(dir=ROOT / ".scratch"))
        self.saved = {n: getattr(warm, n) for n in ("STATE", "fill", "stop", "running", "key")}
        warm.STATE = self.state
        self.filled, self.stopped = [], []

        def fill(ns, sc, k):
            self.filled.append(ns)
            return {"scenario": sc, "key": k, "filled": time.time(), "state": "pristine", "bridge": 1}, 0.1

        def stop(ns):
            self.stopped.append(ns)
            (self.state / f"{ns}.json").unlink(missing_ok=True)

        warm.fill, warm.stop = fill, stop
        warm.running = lambda ns, slot: True
        warm.key = lambda sc: "k-" + sc

    def tearDown(self):
        for n, v in self.saved.items():
            setattr(warm, n, v)
        shutil.rmtree(self.state)

    def test_lend_give_back_lend_again(self):
        m = warm.prepare({"imported": 1, "failing": 2}, lender=1)
        self.assertEqual(sorted(self.filled), ["gwfailing0", "gwfailing1", "gwimported0"])
        self.assertEqual([i["ns"] for i in m["scenarios"]["failing"]], ["gwfailing0", "gwfailing1"])
        self.assertTrue(all(warm.read(ns)["state"] == "lent" for ns in self.filled))
        other = warm.prepare({"imported": 1}, lender=1)
        self.assertEqual(other["scenarios"]["imported"][0]["ns"], "gwimported1")
        warm.release(other, {"gwimported1": "clean"})
        warm.release(m, {"gwimported0": "clean", "gwfailing0": "changed", "gwfailing1": "unused"})
        self.assertEqual(warm.read("gwimported0")["state"], "pristine")
        self.assertEqual(warm.read("gwfailing1")["state"], "pristine")
        self.assertIsNone(warm.read("gwfailing0"), "changed: stopped")
        self.filled.clear()
        again = warm.prepare({"imported": 1, "failing": 2}, lender=1)
        self.assertEqual(self.filled, ["gwfailing0"], "only what is missing is filled")
        self.assertEqual({i["ns"] for i in again["scenarios"]["failing"]}, {"gwfailing0", "gwfailing1"})
        self.assertNotIn("gwimported1", self.stopped, "an extra pristine instance is kept")

    def test_no_report_means_changed(self):
        m = warm.prepare({"empty": 2}, lender=1)
        warm.release(m, None)
        self.assertEqual(sorted(self.stopped[-2:]), ["gwempty0", "gwempty1"])

    def test_stale_old_or_orphaned_are_not_lent(self):
        m = warm.prepare({"stress": 1, "apps": 1, "imported": 1}, lender=1)
        warm.release(m, {"gwstress0": "clean", "gwapps0": "clean", "gwimported0": "clean"})
        s = warm.read("gwstress0")
        warm.write("gwstress0", {**s, "key": "old"})
        s = warm.read("gwapps0")
        warm.write("gwapps0", {**s, "filled": time.time() - warm.REUSE_S - 1})
        warm.write("gwimported0", {**warm.read("gwimported0"), "state": "lent", "lender": 999_999_999})
        self.filled.clear()
        warm.prepare({"stress": 1, "apps": 1, "imported": 1}, lender=1)
        self.assertEqual(sorted(self.filled), ["gwapps0", "gwimported0", "gwstress0"])

    def test_unneeded_and_unlendable_are_stopped(self):
        m = warm.prepare({"stress": 1}, lender=1)
        warm.release(m, {"gwstress0": "clean"})
        warm.write("gwstress0", {**warm.read("gwstress0"), "key": "old"})
        warm.prepare({"empty": 1}, lender=1)
        self.assertIn("gwstress0", self.stopped)

    def test_a_failed_fill_stops_what_it_reserved(self):
        def broken(ns, sc, k):
            raise RuntimeError("fixture.py up failed")
        warm.fill = broken
        with self.assertRaises(RuntimeError):
            warm.prepare({"failing": 2}, lender=1)
        self.assertEqual(sorted(self.stopped[-2:]), ["gwfailing0", "gwfailing1"])
        self.assertEqual(warm.slots(), {})

    def test_parse_need(self):
        self.assertEqual(warm.parse_need("imported=1,failing=4,empty=0"), {"imported": 1, "failing": 4})
        with self.assertRaises(SystemExit):
            warm.parse_need("nope=1")


class Changes(unittest.TestCase):
    def test_openapi_gets_judged(self):
        spec = json.loads((ROOT / "crates/dredgr-server/src/openapi.json").read_text())
        self.assertEqual({p for p, ops in spec["paths"].items() if "get" in ops}, JUDGED_GETS)
        self.assertEqual(shots.SITE_GETS, {"/dredgr/v1/search"})

    def test_classification(self):
        reads = ["/dredgr/v1/indexers", "/dredgr/v1/indexers/3/captcha", "/dredgr/v1/health?x=1", "/ping",
                 "/dredgr/v1/history?page=2", "/dredgr/v1/indexers/"]
        for rel in reads:
            self.assertFalse(shots.changes_dredgr("GET", rel), rel)
            self.assertFalse(shots.changes_dredgr("HEAD", rel), rel)
        changes = [("GET", "/dredgr/v1/search?query=x"), ("GET", "/dredgr/v1/search/"), ("GET", "/5/api?t=search"),
                   ("GET", "/5/download?link=x"), ("GET", "/api/v1/indexer/5/newznab"),
                   ("POST", "/dredgr/v1/indexers/3/test"), ("PUT", "/dredgr/v1/indexers/3"),
                   ("DELETE", "/dredgr/v1/tags/1"), ("PATCH", "/dredgr/v1/x"), ("POST", "/dredgr/v1/import")]
        for method, rel in changes:
            self.assertTrue(shots.changes_dredgr(method, rel), (method, rel))


def screen(name, scenario, fresh=False, **kw):
    return {"name": name, "scenario": scenario, **({"fresh": True} if fresh else {}), **kw}


class Bringups(unittest.TestCase):
    def test_as_run_brings_up(self):
        screens = [screen("a", "imported"), screen("b", "imported"), screen("f", "imported", fresh=True),
                   screen("c", "imported"), screen("g", "failing", fresh=True, viewports=["desktop"]),
                   screen("d", "down"), screen("e", "empty", fresh=True)]
        self.assertEqual(shots.bringups(screens), {"imported": 1 + 4 + 1, "failing": 2, "empty": 4})
        self.assertEqual(shots.bringups(screens, smoke={"f", "e"}), {"imported": 3, "failing": 2, "empty": 1})
        self.assertEqual(shots.bringups([screen("x", "stress"), screen("y", "stress")]), {"stress": 1})
        self.assertEqual(shots.bringups([screen("d", "down")]), {})

    def test_registry_counts(self):
        reg = shots.load_screens(shots.SCREENS)
        need = shots.bringups(reg["screens"])
        self.assertEqual(set(need), {s["scenario"] for s in reg["screens"]} - {"down"})
        self.assertTrue(all(n >= 1 for n in need.values()))


class Taking(unittest.TestCase):
    def test_order_age_and_usage(self):
        now = time.time()
        m = {"scenarios": {"failing": [{"ns": "gwfailing0", "socket": "/s0", "filled": now - shots.WARM_MAX_S - 5},
                                       {"ns": "gwfailing1", "socket": "/s1", "filled": now - 5},
                                       {"ns": "gwfailing2", "socket": "/s2", "filled": now - 5},
                                       {"ns": "gwfailing3", "socket": "/s3", "filled": now - 5}]}}
        sc = shots.Scenarios(("127.0.0.1", 9696), m)
        self.assertTrue(sc.lendable("failing", 3))
        self.assertFalse(sc.lendable("failing", 4), "the old one does not count")
        a = sc.up("failing")
        self.assertEqual((a.ns, a.upstream), ("gwfailing1", "/s1"), "too old: skipped")
        self.assertAlmostEqual(a.clock.timestamp(), m["scenarios"]["failing"][1]["filled"] + 600, places=3)
        b = sc.up("failing")
        b.changed = True
        self.assertEqual(sc.usage(), {"gwfailing1": "clean", "gwfailing2": "changed", "gwfailing0": "unused",
                                      "gwfailing3": "unused"})
        self.assertEqual(sc.made, {"failing": 2})


if __name__ == "__main__":
    unittest.main(verbosity=1)

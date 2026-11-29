"""Warm scenarios for tools/gui/shots.py (docs/GUI.md, "Verification each step", U-27). Host-side,
standard library only; tools/gui/shots.sh calls it around each `run`.

    python3 -I tools/gui/warm.py prepare --need imported=1,failing=4 --out M   # hand out instances
    python3 -I tools/gui/warm.py release M                                     # after the run
    python3 -I tools/gui/warm.py status | down                                 # list | stop them all

An instance is one scenario of tools/gui/fixture.py brought up by its own `up`, unchanged, in a rig
namespace of its own (`gw<scenario><n>`, tools/gui/ns.sh): dredgr on 9696, the mock on 18100 and
Sonarr on 8989 as in a fresh scenario, so the fixture's data (the backup's feeds at :18100, the
captcha definition's link) holds as it is. The `gui` namespace, where the browser runs, reaches its
dredgr through tools/gui/bridge.py's namespace half on a unix socket (.rig/gui/warm/<ns>.sock;
shots.py's `Relay` gives the browser a loopback port to it). The flows keep using `gui`'s own fixture, untouched by this.

An instance is handed out to a run only while it is as a fresh one would be:
- its key is the key now: a hash of what makes the scenario (the dredgr and mock binaries,
  fixture.py and bridge.py, the definitions folders, the scenario's own inputs: the recorded
  backup, Sonarr's pinned version) and its name. Anything rebuilt or edited: filled again;
- it is `pristine`: filled, then only lent to runs that sent dredgr nothing but reads (shots.py
  reports each instance it used; any other request, a search included, or no report at all, and
  the instance is stopped, never lent again);
- it was filled less than REUSE_S ago, its processes all run.
Kept live, not restored from a copy of its data folder: what dredgr keeps only in memory (a captcha
waiting, proxies' failures, an app's last sync) would be lost by a restart, so a restored instance
would not be a fresh one. What is missing is filled, all at once in parallel, before any page loads.
"""

import argparse
import concurrent.futures
import fcntl
import hashlib
import json
import os
import pathlib
import socket
import subprocess
import sys
import time

sys.dont_write_bytecode = True

ROOT = pathlib.Path(__file__).resolve().parents[2]
STATE = ROOT / ".rig/gui/warm"
SCENARIOS = ("empty", "imported", "stress", "failing", "apps", "login")
# How long after its fill an instance may still be lent. What a scenario holds changes with time only
# in its first minute (the 60 s back-offs of dredgr's start grace end, as they do while a fresh
# scenario's pages run) and then not before the browser's clock (the fill plus 10 minutes, shots.py)
# or dredgr's start grace (15 minutes: a failure then climbs the ladder further) are passed; the 429's
# back-off (3 h) and the apps' schedule (6 h) later still (measured on `failing`, U-27). A targeted
# run lent an instance this old ends inside both; shots.py leaves one older than its WARM_MAX_S (9
# minutes) for a fresh one.
REUSE_S = 420
# What every scenario is made of (repo paths: files, or folders taken whole).
INPUTS = ("target/debug/dredgr", "target/release/dredgr-mock", "tools/gui/fixture.py", "tools/gui/bridge.py",
          "tools/gui/ns.sh", "rig/contain-check.sh", "vendor/indexers/definitions", "rig/defs")
SCENARIO_INPUTS = {"imported": ("verify/golden/prowlarr-2.7.0.5723/import/backup.zip",),
                   "apps": ("verify/golden/prowlarr-2.7.0.5723/import/backup.zip", "rig/pins.env")}
DREDGR = 9696


def files(path):
    p = ROOT / path
    if p.is_dir():
        return sorted(f for f in p.rglob("*") if f.is_file())
    return [p]


_digests = {}


def digest(f):
    if f not in _digests:
        h = hashlib.sha256()
        try:
            with open(f, "rb") as fh:
                while chunk := fh.read(1 << 20):
                    h.update(chunk)
        except OSError:
            h.update(b"missing")
        _digests[f] = h.hexdigest()
    return _digests[f]


def key(scenario):
    """The hash of what makes `scenario` now (INPUTS, SCENARIO_INPUTS) and its name."""
    h = hashlib.sha256(scenario.encode() + b"\0")
    for path in INPUTS + SCENARIO_INPUTS.get(scenario, ()):
        for f in files(path):
            h.update(str(f.relative_to(ROOT)).encode() + b"\0" + digest(f).encode() + b"\0")
    return h.hexdigest()


def ns_name(scenario, i):
    return f"gw{scenario}{i}"


def sock(ns):
    return STATE / f"{ns}.sock"


def slot_file(ns):
    return STATE / f"{ns}.json"


def read(ns):
    try:
        return json.loads(slot_file(ns).read_text())
    except (OSError, ValueError):
        return None


def write(ns, slot):
    tmp = slot_file(ns).with_suffix(".new")
    tmp.write_text(json.dumps(slot) + "\n")
    os.replace(tmp, slot_file(ns))


def pid_alive(pid, name):
    try:
        return name in pathlib.Path(f"/proc/{pid}/cmdline").read_bytes().decode(errors="replace")
    except OSError:
        return False


def running(ns, slot):
    """Whether everything of the instance runs: the namespace's holder, the fixture's processes
    (fixture.py's run file of that namespace), the bridge, and its socket answers."""
    holder = ROOT / f".rig/ns-{ns}.pid"
    try:
        if not pid_alive(int(holder.read_text()), "sleep"):
            return False
        run = json.loads((ROOT / f".rig/gui/run-{ns}.json").read_text())
    except (OSError, ValueError):
        return False
    if run.get("scenario") != slot["scenario"] or not all(pid_alive(p, n) for n, p in run["pids"].items()):
        return False
    if not pid_alive(slot.get("bridge", 0), "bridge.py"):
        return False
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(2)
    try:
        s.connect(str(sock(ns)))
        return True
    except OSError:
        return False
    finally:
        s.close()


def lendable(slot, k, now, alive):
    """Whether an instance may be lent: the rules of the module's docstring (pure, tested)."""
    return (slot is not None and slot.get("state") == "pristine" and slot.get("key") == k
            and now - slot.get("filled", 0) < REUSE_S and alive)


def ns_env(ns):
    return dict(os.environ, RIG_NS=ns, TMPDIR=str(ROOT / ".scratch/gui/tmp"))


def stop(ns):
    """Everything in the instance's namespace, the namespace too (tools/gui/ns.sh down)."""
    subprocess.run([str(ROOT / "tools/gui/ns.sh"), "down"], env=ns_env(ns), stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL)
    for p in (slot_file(ns), sock(ns)):
        p.unlink(missing_ok=True)


def stop_all(names):
    """stop() for each, at once (each takes about a second: tools/gui/ns.sh down waits)."""
    names = list(names)
    if names:
        with concurrent.futures.ThreadPoolExecutor(len(names)) as ex:
            list(ex.map(stop, names))


def fill(ns, scenario, k):
    """A fresh instance: the namespace, fixture.py's `up`, the bridge; returns its slot (not yet
    written: the caller writes it, lent) and the seconds it took."""
    stop(ns)
    log = STATE / f"{ns}.log"
    env = ns_env(ns)
    t = time.monotonic()
    with open(log, "wb") as out:
        subprocess.run([str(ROOT / "tools/gui/ns.sh"), "up"], env=env, stdout=out, stderr=subprocess.STDOUT, check=True)
        r = subprocess.run([str(ROOT / "rig/in.sh"), "python3", "-I", str(ROOT / "tools/gui/fixture.py"), "up", scenario],
                           env=env, stdout=out, stderr=subprocess.STDOUT)
    if r.returncode:
        raise RuntimeError(f"{ns}: fixture.py up {scenario} failed ({log}): {log.read_text()[-600:]}")
    bridge = subprocess.Popen([str(ROOT / "rig/in.sh"), "python3", "-I", str(ROOT / "tools/gui/bridge.py"), "ns",
                               "--socket", str(sock(ns)), "--to", f"127.0.0.1:{DREDGR}"],
                              env=env, stdin=subprocess.DEVNULL, stdout=open(STATE / f"{ns}.bridge.log", "ab"),
                              stderr=subprocess.STDOUT, start_new_session=True, cwd=ROOT)
    filled = (ROOT / f".rig/gui/{ns}-{scenario}/filled.json").stat().st_mtime
    slot = {"scenario": scenario, "key": k, "filled": filled, "state": "pristine", "bridge": bridge.pid}
    deadline = time.monotonic() + 15
    while not running(ns, slot):
        if bridge.poll() is not None or time.monotonic() > deadline:
            raise RuntimeError(f"{ns}: the bridge did not answer ({STATE / (ns + '.bridge.log')})")
        time.sleep(0.05)
    return slot, time.monotonic() - t


def slots():
    """{ns: slot} of every instance with a slot file."""
    out = {}
    for f in sorted(STATE.glob("gw*.json")):
        s = read(f.stem)
        if s:
            out[f.stem] = s
    return out


def lender_gone(slot):
    p = slot.get("lender")
    return not p or not pathlib.Path(f"/proc/{p}").exists()


class Lock:
    def __enter__(self):
        STATE.mkdir(parents=True, exist_ok=True)
        self.f = open(STATE / "lock", "w")
        fcntl.flock(self.f, fcntl.LOCK_EX)
        return self

    def __exit__(self, *a):
        self.f.close()


def prepare(need, lender):
    """Lends `need` ({scenario: count}) instances: lendable ones first, the rest filled (all at
    once). Instances neither lent nor lendable are stopped; lent to a run gone, they count as used.
    Returns the manifest."""
    now = time.time()
    keys = {sc: key(sc) for sc in need}
    with Lock():
        have = slots()
        for ns, s in have.items():  # a run that died with instances lent: used, never lent again
            if s.get("state") == "lent" and lender_gone(s):
                s["state"] = "used"
        lent, refill = {}, []
        for sc, n in need.items():
            mine = sorted((ns for ns, s in have.items() if s.get("scenario") == sc), key=lambda x: int(x[len("gw" + sc):]))
            ok = [ns for ns in mine if lendable(have[ns], keys[sc], now, running(ns, have[ns]))][:n]
            lent[sc] = list(ok)
            spare = [ns for ns in mine if ns not in ok and have[ns].get("state") != "lent"]
            i = 0
            while len(lent[sc]) < n:
                if spare:
                    ns = spare.pop(0)
                else:
                    while ns_name(sc, i) in have or any(ns_name(sc, i) in v for v in lent.values()):
                        i += 1
                    ns = ns_name(sc, i)
                lent[sc].append(ns)
                refill.append((ns, sc))
        chosen = {ns for v in lent.values() for ns in v}
        stop_all(ns for ns, s in have.items()  # neither lent now nor lendable later: stopped
                 if ns not in chosen and s.get("state") != "lent" and not (
                     s.get("scenario") in SCENARIOS and lendable(s, key(s["scenario"]), now, running(ns, s))))
        for ns, sc in refill:  # reserved before the lock is let go
            write(ns, {"scenario": sc, "key": keys[sc], "filled": 0, "state": "lent", "lender": lender})
        for sc, v in lent.items():
            for ns in v:
                if (ns, sc) not in refill:
                    write(ns, {**have[ns], "state": "lent", "lender": lender})
    t = time.monotonic()
    took = {}
    if refill:
        with concurrent.futures.ThreadPoolExecutor(len(refill)) as ex:
            futs = {ex.submit(fill, ns, sc, keys[sc]): ns for ns, sc in refill}
            failed = []
            for f, ns in futs.items():
                try:
                    slot, secs = f.result()
                except Exception as e:  # noqa: BLE001 - every fill's outcome, then the first failure
                    failed.append(e)
                    continue
                took[ns] = round(secs, 1)
                write(ns, {**slot, "state": "lent", "lender": lender})
        if failed:
            with Lock():
                stop_all(ns for ns, _ in refill)
            raise failed[0]
    manifest = {"scenarios": {}, "filled": took, "fill_s": round(time.monotonic() - t, 1)}
    for sc, v in lent.items():
        manifest["scenarios"][sc] = [{"ns": ns, "socket": str(sock(ns)), "filled": read(ns)["filled"]} for ns in v]
    return manifest


def release(manifest, usage):
    """After the run: each lent instance its run reported clean (or never used) is pristine again;
    one it changed, or any of a run that reported nothing, is stopped."""
    with Lock():
        changed = []
        for sc, v in manifest["scenarios"].items():
            for inst in v:
                ns = inst["ns"]
                s = read(ns)
                if s is None:
                    continue
                if usage is not None and usage.get(ns) in ("clean", "unused"):
                    write(ns, {k: x for k, x in {**s, "state": "pristine"}.items() if k != "lender"})
                else:
                    changed.append(ns)
        stop_all(changed)


def parse_need(text):
    need = {}
    for part in filter(None, (text or "").split(",")):
        sc, _, n = part.partition("=")
        if sc not in SCENARIOS or not n.isdigit():
            sys.exit(f"warm: bad --need part {part!r}")
        if int(n):
            need[sc] = int(n)
    return need


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("prepare")
    p.add_argument("--need", required=True, help="scenario=count,...")
    p.add_argument("--out", required=True)
    p.add_argument("--lender", type=int, default=os.getppid(), help="the run's pid (default: the caller)")
    r = sub.add_parser("release")
    r.add_argument("manifest")
    sub.add_parser("status")
    sub.add_parser("down")
    a = ap.parse_args()
    if os.environ.get("DREDGR_CONTAINED") == "1":
        sys.exit("warm: runs on the host (it starts namespaces), not inside one")
    STATE.mkdir(parents=True, exist_ok=True)
    if a.cmd == "prepare":
        m = prepare(parse_need(a.need), a.lender)
        pathlib.Path(a.out).write_text(json.dumps(m, indent=1) + "\n")
        made = ", ".join(f"{ns} {t} s" for ns, t in m["filled"].items())
        print(f"warm: {sum(len(v) for v in m['scenarios'].values())} instances, "
              f"{len(m['filled'])} filled in {m['fill_s']} s{': ' + made if made else ''}", flush=True)
    elif a.cmd == "release":
        mp = pathlib.Path(a.manifest)
        if not mp.is_file():
            return 0
        up = mp.with_suffix(".usage")
        usage = json.loads(up.read_text()) if up.is_file() else None
        release(json.loads(mp.read_text()), usage)
    elif a.cmd == "status":
        now = time.time()
        for ns, s in slots().items():
            print(f"{ns}: {s['scenario']} {s['state']}, filled {now - s.get('filled', now):.0f} s ago, "
                  f"key {'current' if s.get('key') == key(s['scenario']) else 'stale'}, "
                  f"{'running' if running(ns, s) else 'not running'}")
    else:
        with Lock():
            names = set(slots()) | {p.name[len("ns-"):-len(".pid")] for p in (ROOT / ".rig").glob("ns-gw*.pid")}
            stop_all(sorted(names))
        print(f"warm: {len(names)} stopped")
    return 0


if __name__ == "__main__":
    sys.exit(main())

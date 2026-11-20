# The fan-out of D1 with counters, for finding where a search's CPU goes in the server (D-198,
# D-199). Run inside the rig, nothing else CPU-heavy meanwhile:
#   flock .rig/quiet.lock rig/in.sh python3 -I tools/fan.py <dredgr binary> <bursts> [tag]
# 25 JSON + 25 HTML indexers (the bench definitions), sites at 200 ms; bursts of 50 concurrent
# searches every 2.1 s; prints one JSON line: dredgr's user+sys CPU (/proc), `perf stat` counters
# (EVENTS, default instructions:u,cycles:u) per search over the timed bursts, threads' schedstat.
# REC=instructions|cycles: also `perf record` that event (period 20000003 / 5000011) into
# $FAN_DIR/run-<tag>/perf.data (`perf report -i ... --no-children --sort sym`); REC_PERIOD=n
# instead. The kernel throttles past 2,000 samples/s (2 a ms a thread), dropping stretches
# unevenly: the old periods (100003 / 50021) kept 4% of the samples, biased (D-326); the output's
# "throttle" counts them (absent: none). ~4,000 samples need 200 bursts. FAN_CALLGRAPH=1
# with call chains (`--call-graph fp --user-callchains`, allowed at perf_event_paranoid 2; needs a
# frame-pointer build: RUSTFLAGS="-C force-frame-pointers=yes -C llvm-args=-align-loops=64"
# CARGO_TARGET_DIR=target/fp cargo build --release -p dredgr-server --bin dredgr).
# REC_WINDOW=1 with REC: record only the timed bursts (`perf record -p` after the warm-up; the
# process's start and warm-up left out, MB-2f2b). STRACE=1: `strace -f -c` instead.
# FAN_OLD_CONFIG=1 for builds before `definitions_url` (00c49bf). t0 and t1 in the output: the
# timed window (unix seconds; tools/allocsites.py takes them). Runs in $FAN_DIR (default
# .scratch/fan in the repo, D-200).
import json, os, sys, subprocess, time, threading, urllib.request, signal, shutil, random, string
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
bin_, bursts = sys.argv[1], int(sys.argv[2])
tag = sys.argv[3] if len(sys.argv) > 3 else "x"
mock = "http://127.0.0.1:18100"
run = f"{os.environ.get('FAN_DIR', os.path.join(root, '.scratch', 'fan'))}/run-{tag}"
shutil.rmtree(run, ignore_errors=True); os.makedirs(run)
ixs = [("json", i) for i in range(1, 26)] + [("html", i) for i in range(1, 26)]
net = {"json": 1, "html": 2}
cfg = {"api_key": "benchkey0123456789abcdef", "data_dir": f"{run}/data", "deadline_s": 35, "listen": "127.0.0.1:9697", "definitions_url": "",
       "indexers": [{"id": n + 1, "name": f"{k}{i}", "definition": f"{root}/rig/defs/dredgrbench{k}.yml",
                     "base_url": f"http://127.0.{net[k]}.{i}:18100/site/{k}{i}/"} for n, (k, i) in enumerate(ixs)]}
if os.environ.get("FAN_OLD_CONFIG"): del cfg["definitions_url"]  # builds before the catalogue (00c49bf)
json.dump(cfg, open(f"{run}/dredgr.json", "w"))
def req(method, url, body=None, timeout=100):
    r = urllib.request.Request(url, data=body.encode() if body else None, method=method)
    with urllib.request.urlopen(r, timeout=timeout) as f: return f.status, f.read()
mp = subprocess.Popen([f"{root}/target/release/dredgr-mock", "--listen", "0.0.0.0:18100", "--tls-listen", "0.0.0.0:18443", "--tls-dir", f"{root}/.rig/tls"], stdout=open(f"{run}/mock.log", "w"), stderr=subprocess.STDOUT)
for _ in range(100):
    try: req("GET", mock + "/__mock/health", timeout=1); break
    except Exception: time.sleep(0.1)
for k, i in ixs:
    req("PUT", f"{mock}/__mock/sites/{k}{i}", json.dumps({"kind": k, "total": 100, "latency_ms": 200, "jitter_ms": 0, "fault": "none"}))
rec_ev = {"instructions": ("instructions:u", "20000003"), "cycles": ("cycles:u", "5000011")}.get(os.environ.get("REC", ""), ("instructions:u", "20000003"))
if os.environ.get("REC_PERIOD"): rec_ev = (rec_ev[0], os.environ["REC_PERIOD"])
cg = ["--call-graph", "fp", "--user-callchains"] if os.environ.get("FAN_CALLGRAPH") else []
window = bool(os.environ.get("REC")) and bool(os.environ.get("REC_WINDOW"))
pre = ["perf", "record", "-q", *cg, "-e", rec_ev[0], "-c", rec_ev[1], "-o", f"{run}/perf.data", "--"] if os.environ.get("REC") and not window else ["strace", "-f", "-c", "-o", f"{run}/strace.txt", "--"] if os.environ.get("STRACE") else []
dp = subprocess.Popen(pre + [bin_, "--config", f"{run}/dredgr.json"], stdout=open(f"{run}/dredgr.log", "w"), stderr=subprocess.STDOUT)
for _ in range(300):
    try: req("GET", "http://127.0.0.1:9697/ping", timeout=1); break
    except Exception: time.sleep(0.1)
class P: pass
if pre:
    time.sleep(0.5); d = P(); d.pid = int(open(f"/proc/{dp.pid}/task/{dp.pid}/children").read().split()[0]); rec = dp
else: d = dp; rec = None
def sched(pid):
    out = {}
    for t in os.listdir(f"/proc/{pid}/task"):
        try:
            r, w, n = map(int, open(f"/proc/{pid}/task/{t}/schedstat").read().split())
            name = open(f"/proc/{pid}/task/{t}/comm").read().strip()
        except Exception: continue
        out[t] = (name, r, w, n)
    return out
def cpu(pid):
    f = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return int(f[11]) + int(f[12])  # ticks
def burst():
    lat = [0.0] * 50
    def one(n):
        q = "".join(random.choice(string.ascii_lowercase) for _ in range(8))
        t = time.perf_counter(); s, b = req("GET", f"http://127.0.0.1:9697/{n+1}/api?t=search&q=d{q}&apikey=benchkey0123456789abcdef")
        lat[n] = (time.perf_counter() - t) * 1000 - 200; assert s == 200 and b.count(b"<item>") > 0, (s, b[:200])
    ts = [threading.Thread(target=one, args=(n,)) for n in range(50)]
    [t.start() for t in ts]; [t.join() for t in ts]
    return lat
for w in range(3): burst(); time.sleep(2.1)
perf = subprocess.Popen(["perf", "stat", "-x,", "-e", os.environ.get("EVENTS", "instructions:u,cycles:u"), "-p", str(d.pid), "-o", f"{run}/perf.txt"])
wrec = subprocess.Popen(["perf", "record", "-q", *cg, "-e", rec_ev[0], "-c", rec_ev[1], "-p", str(d.pid), "-o", f"{run}/perf.data"]) if window else None
time.sleep(0.5)
c0 = cpu(d.pid); s0 = sched(d.pid); lats = []; t0 = time.time()
for b in range(bursts):
    t = time.monotonic(); lats += burst(); time.sleep(max(0, 2.1 - (time.monotonic() - t)))
c1 = cpu(d.pid); s1 = sched(d.pid); t1 = time.time()
perf.send_signal(signal.SIGINT); perf.wait()
if wrec: wrec.send_signal(signal.SIGINT); wrec.wait()
os.kill(d.pid, signal.SIGTERM); dp.wait(); mp.terminate(); mp.wait()
p = {l.split(",")[2]: float(l.split(",")[0]) for l in open(f"{run}/perf.txt") if l.count(",") > 3 and l[0].isdigit()}
def throttled():
    # Throttled stretches of the profile (perf_event_max_sample_rate, D-326): biased when many.
    if not os.environ.get("REC"): return {}
    st = subprocess.run(["perf", "report", "-i", f"{run}/perf.data", "--stats"], capture_output=True, text=True).stdout
    return {k.lower(): int(l.split()[2]) for l in st.splitlines() for k in ("THROTTLE", "SAMPLE") if l.split()[:2] == [k, "events:"]}
lats.sort(); n = len(lats)
byname = {}
for t, (name, r, w, k) in s1.items():
    r0, w0, k0 = s0.get(t, (name, 0, 0, 0))[1:]
    b = byname.setdefault(name, [0, 0, 0, 0]); b[0] += r - r0; b[1] += w - w0; b[2] += k - k0; b[3] += 1
sched_per = {k: {"run_us": round(v[0] / 1000 / (bursts * 50), 1), "wait_us": round(v[1] / 1000 / (bursts * 50), 1), "slices": round(v[2] / (bursts * 50), 2), "threads": v[3]} for k, v in byname.items()}
s = bursts * 50
print(json.dumps({"ev": {k: round(v / (bursts * 50)) for k, v in p.items()}, "bin": bin_, "searches": s, "cpu_us_per_search": (c1 - c0) * 10000 / s,
   "instr_u_per_search": p.get("instructions:u", 0) / s, "cycles_u_per_search": p.get("cycles:u", 0) / s,
   "instr_k_per_search": p.get("instructions:k", 0) / s, "task_clock_us_per_search": p.get("task-clock", 0) * 1000 / s,
   "sched": sched_per, "p50": lats[n // 2], "p99": lats[int(n * .99)], "t0": round(t0, 3), "t1": round(t1, 3), **throttled()}))

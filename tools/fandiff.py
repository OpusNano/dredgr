# Two tools/fan.py profiles (REC=..., REC_WINDOW=1) side by side: the event a search by function,
# scaled to perf stat's exact count a search, and B - A, largest change first (D-326).
#   python3 -I tools/fandiff.py <fan run dir A> <fan run dir B> [groups] [rows]
# Each run dir needs fan.py's JSON line saved beside it as <dir>.json. REC=cycles profiles are
# scaled by cycles, otherwise by instructions. `groups`: summed by crate or module instead.
# One sample is the record period over the searches (5000011 / 5000 = 1k a search): differences
# of a few samples are noise, and code moved between functions shows as a pair (-x / +x).
# A run whose JSON shows "throttle" well above 0 is biased (fan.py's REC_PERIOD).
import collections, json, re, subprocess, sys

GROUPS = ["dredgr_server::torznab", "dredgr_server::links", "dredgr_server::tz", "aes::", "cmac", "dredgr_engine::json", "dredgr_engine::html", "dredgr_engine::css",
          "dredgr_engine::search", "dredgr_engine", "dredgr_server::api", "dredgr_server::transport", "dredgr_server::h1", "dredgr_server", "tokio", "hyper", "sqlite",
          "malloc", "free", "mem", "core::", "alloc::", "std::"]

def per_search(d):
    j = json.load(open(f"{d}.json"))
    ev = "cycles_u_per_search" if "cycles" in subprocess.run(["perf", "evlist", "-i", f"{d}/perf.data"], capture_output=True, text=True).stdout else "instr_u_per_search"
    return j[ev], j.get("throttle")

def load(d, total):
    out = subprocess.run(["perf", "report", "-i", f"{d}/perf.data", "--no-children", "--sort", "sym", "--stdio", "-F", "overhead,sym"], capture_output=True, text=True).stdout
    r = collections.Counter()
    for line in out.splitlines():
        m = re.match(r"\s+([\d.]+)%\s+\[.\]\s+(.*)$", line)
        if m:
            r[m.group(2).strip()] += float(m.group(1)) / 100 * total
    return r

def group(s):
    return next((k for k in GROUPS if k in s), "other")

a, b = sys.argv[1], sys.argv[2]
(ta, tha), (tb, thb) = per_search(a), per_search(b)
A, B = load(a, ta), load(b, tb)
if len(sys.argv) > 3 and sys.argv[3] == "groups":
    ga, gb = collections.Counter(), collections.Counter()
    for k, v in A.items():
        ga[group(k)] += v
    for k, v in B.items():
        gb[group(k)] += v
    A, B = ga, gb
rows = int(sys.argv[4]) if len(sys.argv) > 4 else 40
print(f"a search: {ta:.0f} -> {tb:.0f} ({tb - ta:+.0f}); throttles {tha} / {thb}")
for k in sorted(set(A) | set(B), key=lambda k: -abs(B[k] - A[k]))[:rows]:
    print(f"{A[k] / 1e3:9.1f}k {B[k] / 1e3:9.1f}k {(B[k] - A[k]) / 1e3:+8.1f}k  {k[:110]}")

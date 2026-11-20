# Where a run's memory goes, phase by phase (D-319). Two modes:
#   python3 -I tools/memsample.py record <out.txt>     # until killed: every 100 ms, VmRSS,
#       RssAnon, RssFile, VmHWM and threads of every process named dredgr (the mock too)
#   python3 -I tools/memsample.py compare <out.txt> [step_s] [min_samples]
#       # the two longest-lived dredgr processes side by side (an `ab` run's A and B), RssAnon
#       # and RssFile every step_s (default 10) seconds from the first sample
# With `cargo xtask ab A B` (BENCH_NO_LOG=1: the sampler is not nothing):
#   python3 -I tools/memsample.py record .scratch/m.txt & p=$!; BENCH_NO_LOG=1 cargo xtask ab A B; kill $p
# G2 is one peak and moves ~1 MB between runs; RssAnon at each phase is steadier (D-319). The
# phases' lengths are the `(name: s)` lines `ab` prints.
import bisect, collections, os, sys, time

def record(path):
    out, seen = open(path, "w"), set()
    while True:
        for p in os.listdir("/proc"):
            if not p.isdigit():
                continue
            try:
                with open(f"/proc/{p}/status") as f:
                    st = f.read()
            except OSError:
                continue
            if not st.startswith("Name:\tdredgr"):
                continue
            if p not in seen:
                seen.add(p)
                try:
                    exe = os.readlink(f"/proc/{p}/exe")
                except OSError:
                    exe = "?"
                out.write(f"# pid {p} {exe}\n")
            v = {}
            for line in st.splitlines():
                k, _, r = line.partition(":")
                if k in ("VmRSS", "RssAnon", "RssFile", "VmHWM", "Threads"):
                    v[k] = r.split()[0]
            if len(v) == 5:
                out.write(f"{time.time():.3f} {p} {v['VmRSS']} {v['RssAnon']} {v['RssFile']} {v['VmHWM']} {v['Threads']}\n")
        out.flush()
        time.sleep(0.1)

def compare(path, step, least):
    rows, exe = collections.defaultdict(list), {}
    for line in open(path):
        if line.startswith("# pid"):
            _, _, p, e = line.split(maxsplit=3)
            exe[p] = e.strip()
            continue
        if "None" in line:
            continue
        t, p, rss, anon, file, hwm, threads = line.split()
        rows[p].append((float(t), int(anon), int(file), int(hwm)))
    ps = sorted((p for p in rows if "mock" not in exe[p] and len(rows[p]) >= least), key=lambda p: -len(rows[p]))[:2]
    ps.sort(key=lambda p: rows[p][0][0])
    a, b = rows[ps[0]], rows[ps[1]]
    print(f"A {exe[ps[0]]}\nB {exe[ps[1]]}\n   s   A anon  A file   B anon  B file  B-A anon (kB)")
    t0 = min(a[0][0], b[0][0])
    ta, tb = [x[0] for x in a], [x[0] for x in b]
    end = max(a[-1][0], b[-1][0]) - t0
    s = 0
    while s <= end:
        xa = a[min(len(a) - 1, bisect.bisect(ta, t0 + s))]
        xb = b[min(len(b) - 1, bisect.bisect(tb, t0 + s))]
        print(f"{s:4d} {xa[1]:8d} {xa[2]:7d} {xb[1]:8d} {xb[2]:7d} {xb[1] - xa[1]:8d}")
        s += step
    print(f"peak (VmHWM): A {a[-1][3]} kB, B {b[-1][3]} kB")

if sys.argv[1] == "record":
    record(sys.argv[2])
else:
    compare(sys.argv[2], int(sys.argv[3]) if len(sys.argv) > 3 else 10, int(sys.argv[4]) if len(sys.argv) > 4 else 300)

# The large blocks a process held, by allocating stack (D-321), from tools/bigalloc.c's log:
#   python3 -I tools/bigheld.py <out file> <binary> <from> <to> [at]
# the blocks allocated between unix seconds from and to and still held at `at` (default: the
# log's end), the twelve largest stacks with their frames (allocator frames left out), and the
# total. Compare two builds' logs at the same phase of an `ab` run; run the newer build as A
# once and as B once (D-321: ab's position and the threads a search lands on move RSS by MBs).
import sys, subprocess, collections
path, binary, t1, t2 = sys.argv[1], sys.argv[2], float(sys.argv[3]), float(sys.argv[4])
at = float(sys.argv[5]) if len(sys.argv) > 5 else 1e18
base = None
live = {}
for line in open(path):
    if line.startswith('#'):
        w = line.split()
        if base is None and w[3] == '00000000':
            base = int(w[1].split('-')[0], 16)
        continue
    w = line.split()
    if len(w) < 5: continue
    kind, t, p, n, old = w[0], float(w[1]), w[2], int(w[3]), w[4]
    if t > at: break
    if kind == 'f':
        live.pop(p, None)
    elif kind == 'r':
        o = live.pop(old, None)
        live[p] = (o[0] if o else t, n, tuple(w[5:]))
    else:
        live[p] = (t, n, tuple(w[5:]))
groups = collections.defaultdict(lambda: [0, 0])
for p, (t, n, st) in live.items():
    if t1 <= t <= t2:
        g = groups[st]; g[0] += 1; g[1] += n
addrs = sorted({a for st in groups for a in st})
names = {}
if addrs:
    rel = [hex(int(a, 16) - base) for a in addrs]
    out = subprocess.run(['addr2line', '-f', '-C', '-e', binary] + rel, capture_output=True, text=True).stdout.split('\n')
    for i, a in enumerate(addrs):
        f, loc = out[2*i], out[2*i+1]
        names[a] = f"{f[:110]}  {loc.split('/')[-1]}"
tot = 0
for st, (c, n) in sorted(groups.items(), key=lambda x: -x[1][1])[:12]:
    tot += n
    print(f"== {n} bytes in {c}")
    for a in st[:14]:
        nm = names.get(a, a)
        if any(s in nm for s in ('alloc::raw_vec', 'alloc::alloc', '__rust', 'core::ptr')): continue
        print("   ", nm)
print("total held from window:", sum(n for c, n in groups.values()), "in", sum(c for c, n in groups.values()))

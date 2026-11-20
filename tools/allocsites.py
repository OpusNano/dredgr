# Allocation calls per search by site, from tools/allocsites.c's log (MB-2f2b):
#   python3 -I tools/allocsites.py <out file> <binary> <from> <to> <searches> [top]
# the calls logged between unix seconds from and to (`tools/fan.py`'s t0 and t1), scaled by the
# log's sampling, per search: by the first workspace function on the stack (inlined frames
# expanded by addr2line), and the top full stacks. Compare two builds' logs of the same fan-out.
# KIND=copies: the logged memcpy and memmove calls instead (ALLOCSITES_COPIES), with their bytes.
import os, sys, subprocess, collections
path, binary, t1, t2, searches = sys.argv[1], sys.argv[2], float(sys.argv[3]), float(sys.argv[4]), int(sys.argv[5])
top = int(sys.argv[6]) if len(sys.argv) > 6 else 25
base, end, every = None, 0, 1
copies = os.environ.get('KIND') == 'copies'
stacks = collections.Counter()
nbytes = collections.Counter()
for line in open(path):
    if line.startswith('#'):
        w = line.split()
        if w[1] == 'every': every = int(w[2]); continue
        lo, hi = (int(x, 16) for x in w[1].split('-'))
        if base is None and w[3] == '00000000': base = lo
        end = max(end, hi)
        continue
    w = line.split()
    if len(w) < 3: continue
    if (w[0] == 'm') != copies: continue
    t = float(w[1])
    if t < t1 or t > t2: continue
    st = tuple(w[3:])
    stacks[st] += 1; nbytes[st] += int(w[2])
addrs = sorted({a for st in stacks for a in st if base <= int(a, 16) < end})
chains = {}
if addrs:
    rel = [hex(int(a, 16) - base - 1) for a in addrs]  # a return address: the call is the byte before
    out = subprocess.run(['addr2line', '-f', '-C', '-i', '-a', '-e', binary] + rel, capture_output=True, text=True).stdout.split('\n')
    cur, k, i = None, 0, 0
    while i < len(out):
        l = out[i]
        if l.startswith('0x') and k < len(rel) and int(l, 16) == int(rel[k], 16):
            cur = addrs[k]; chains[cur] = []; k += 1; i += 1; continue
        if cur is not None and l and i + 1 < len(out):
            chains[cur].append((l, out[i + 1].split('/')[-1])); i += 2; continue
        i += 1
STD = ('alloc::', 'core::', 'std::', 'hashbrown::', '__rust', '__rdl', '<alloc::', '<core::', '<std::', '<hashbrown::', '_<alloc', '_<core', '_<std', '??')
def frames(st):
    for a in st:
        for f, loc in chains.get(a, [('??', '')]):
            yield f, loc
def short(f): return f[:120]
def site(st, want):
    for f, loc in frames(st):
        if want(f): return f"{short(f)}  {loc}"
    return '??'
ws = lambda f: 'dredgr' in f
if copies: every = 1
total = sum(stacks.values()) * every
print(f"calls per search: {total / searches:.1f} (logged {sum(stacks.values())}, every {every}; bytes {sum(nbytes.values()) * every / searches:.0f})")
for title, want in (("first workspace frame", ws),):
    g = collections.Counter(); b = collections.Counter()
    for st, c in stacks.items():
        s = site(st, want); g[s] += c; b[s] += nbytes[st]
    print(f"== by {title}")
    for s, c in (sorted(g.items(), key=lambda x: -b[x[0]])[:top] if copies else g.most_common(top)):
        print(f"{c * every / searches:8.2f} {b[s] / c:8.0f}B {b[s] * every / searches:9.0f}B/s  {s}")
print("== top stacks")
for st, c in stacks.most_common(min(top, 12)):
    print(f"{c * every / searches:8.2f} {nbytes[st] / c:8.0f}B")
    k = 0
    for f, loc in frames(st):
        if f.startswith(STD): continue
        print(f"           {short(f)}  {loc}"); k += 1
        if k >= 6: break

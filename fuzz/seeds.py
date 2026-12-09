#!/usr/bin/env python3
"""Builds the fuzz targets' starting inputs from material in the repo and vendor/.

    fuzz/seeds.py [--out DIR] [--no-tests] [target ...]

Writes `<DIR>/<target>/<sha1>` (default `.scratch/fuzz/seeds`), each input with the first bytes
its target reads (fuzz/README.md), from: the pages, answers and backup recorded in
verify/golden and the rig's pages and definitions; html5lib-tests (`rig/fetch.sh html5lib-tests`);
the indexer definitions (`rig/fetch.sh definitions`); the streams the decoders' unit tests
decode (`cargo test` with `DREDGR_FUZZ_SEEDS`) and Python's zlib streams of the recorded pages.
`fuzz/run.py` merges them into each target's corpus; they are never committed: the committed
seeds come from a minimized corpus. Only the standard library; reads vendor/ as data.
"""

import argparse
import hashlib
import io
import json
import os
import random
import re
import shutil
import struct
import subprocess
import sys
import zipfile
import zlib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
GOLDEN = REPO / "verify" / "golden"
VENDOR = REPO / "vendor"
RIG = REPO / "rig"

TARGETS = ("inflate", "brotli", "html", "xml", "json", "definition", "page", "bencode", "zip", "import", "percent")

# Longer documents are cut (text) or left out (formats a cut breaks): libFuzzer mutates up to the
# longest input it has, and long inputs run slowly while adding little a short one would not.
MAX_TEXT = 256 << 10


class Seeds:
    def __init__(self, out: Path):
        self.out = out
        self.counts: dict[str, int] = {}

    def add(self, target: str, data: bytes) -> None:
        d = self.out / target
        d.mkdir(parents=True, exist_ok=True)
        p = d / hashlib.sha1(data).hexdigest()
        if not p.exists():
            p.write_bytes(data)
            self.counts[target] = self.counts.get(target, 0) + 1


def kind(b: bytes) -> str | None:
    s = b.lstrip(b"\xef\xbb\xbf \t\r\n")[:200].lower()
    if s.startswith((b"<?xml", b"<rss", b"<caps", b"<error", b"<feed")):
        return "xml"
    if s.startswith(b"<"):
        return "html"
    if s.startswith((b"{", b"[")):
        try:
            json.loads(b)
            return "json"
        except ValueError:
            return None
    return None


def golden_documents():
    """(kind, bytes) of every page and answer recorded in verify/golden: whole files and the
    documents inside the JSON records."""
    def strings(o):
        if isinstance(o, dict):
            for v in o.values():
                yield from strings(v)
        elif isinstance(o, list):
            for v in o:
                yield from strings(v)
        elif isinstance(o, str) and len(o) > 8:
            yield o.encode("utf-8", "surrogatepass")

    for p in sorted(GOLDEN.rglob("*")):
        if not p.is_file():
            continue
        b = p.read_bytes()
        k = kind(b)
        if k:
            yield k, b
        if k == "json":
            for s in strings(json.loads(b)):
                ks = kind(s)
                if ks:
                    yield ks, s


def rig_pages():
    for p in sorted((RIG / "pages").iterdir()):
        b = p.read_bytes()
        k = kind(b)
        if k:
            yield k, b


def pick(data: bytes, n: int) -> int:
    return hashlib.sha1(data).digest()[0] % n


def text_seeds(seeds: Seeds, targets: set[str]) -> list[tuple[str, bytes]]:
    docs = list(golden_documents()) + list(rig_pages())
    # A page served with each of the page target's rig definitions of its type (fuzz/src/page.rs
    # lists them; the high bit of the first byte searches with keywords).
    page_defs = {"html": (0, 3, 4, 7), "json": (1, 5, 6), "xml": (2,)}
    for k, b in docs:
        if k == "json" and len(b) > MAX_TEXT:
            continue
        b = b[:MAX_TEXT]
        if "json" in targets and k == "json":
            seeds.add("json", b)
        if "xml" in targets and k == "xml":
            seeds.add("xml", b)
        if "html" in targets:
            if k == "html":
                seeds.add("html", bytes([pick(b, 2)]) + b)
            elif k == "xml" and pick(b, 8) == 0:
                seeds.add("html", b"\x03" + b)
        if "page" in targets and len(b) <= 64 << 10:
            defs = page_defs[k]
            seeds.add("page", bytes([defs[pick(b, len(defs))] | (0x80 * pick(b[1:], 2))]) + b)
    return docs


def html5lib_seeds(seeds: Seeds) -> None:
    root = VENDOR / "html5lib-tests"
    if not root.is_dir():
        print("seeds: no vendor/html5lib-tests (rig/fetch.sh html5lib-tests): html without its tests", file=sys.stderr)
        return
    states = {"Data state": 0, "RCDATA state": 1, "RAWTEXT state": 2, "Script data state": 3,
              "PLAINTEXT state": 4, "CDATA section state": 5}
    for p in sorted((root / "tokenizer").glob("*.test")):
        for t in json.loads(p.read_text(encoding="utf-8")).get("tests", []):
            text = t["input"]
            if t.get("doubleEscaped"):
                text = json.loads('"' + text.replace('"', '\\"') + '"')
            data = text.encode("utf-8", "surrogatepass")
            for state in t.get("initialStates", ["Data state"]):
                bits = states.get(state, 0) | (8 if "lastStartTag" in t else 0) | (16 if "<![CDATA[" in text else 0)
                seeds.add("html", bytes([2 | bits << 2]) + data)
    for p in sorted((root / "tree-construction").rglob("*.dat")):
        text = p.read_bytes().decode("utf-8", "surrogateescape")
        for case in text.split("\n\n#data\n"):
            case = case.removeprefix("#data\n")
            data, _, rest = case.partition("\n#errors")
            head = 1 if "\n#script-off" in rest else 0
            seeds.add("html", bytes([head]) + data.encode("utf-8", "surrogateescape"))


def definition_seeds(seeds: Seeds) -> None:
    files = sorted((RIG / "defs").glob("*.yml"))
    defs = VENDOR / "indexers" / "definitions"
    if defs.is_dir():
        files += sorted(defs.rglob("*.yml"))
    else:
        print("seeds: no vendor/indexers (rig/fetch.sh definitions): only the rig's definitions", file=sys.stderr)
    for p in files:
        seeds.add("definition", p.read_bytes()[:MAX_TEXT])


def deflate(data: bytes, level: int, wbits: int, strategy: int, mem: int = 8) -> bytes:
    c = zlib.compressobj(level, zlib.DEFLATED, wbits, mem, strategy)
    return c.compress(data) + c.flush()


def gzip_member(data: bytes, flags: int, level: int = 6) -> bytes:
    """A gzip member (RFC 1952) with the header fields `flags` asks for."""
    head = bytearray(b"\x1f\x8b\x08" + bytes([flags]) + struct.pack("<I", 1_700_000_000) + b"\x00\x03")
    if flags & 4:
        head += struct.pack("<H", 6) + b"AB\x02\x00xy"
    if flags & 8:
        head += b"page.html\x00"
    if flags & 16:
        head += b"a comment\x00"
    if flags & 2:
        head += struct.pack("<H", zlib.crc32(head) & 0xFFFF)
    return bytes(head) + deflate(data, level, -15, zlib.Z_DEFAULT_STRATEGY) + struct.pack(
        "<II", zlib.crc32(data), len(data) & 0xFFFFFFFF)


def inflate_seeds(seeds: Seeds, docs: list[tuple[str, bytes]]) -> None:
    """Python's zlib streams of recorded pages: every wrapper, level, strategy and window, gzip
    header fields, several members, and streams cut or damaged."""
    rnd = random.Random(117)
    plains = [b"", b"a", b"abc" * 3, bytes(range(256)) * 4, bytes(rnd.getrandbits(8) for _ in range(5000)),
              b"\x00" * 70000]
    by_kind: dict[str, list[bytes]] = {}
    for k, b in docs:
        by_kind.setdefault(k, []).append(b)
    for k, bs in sorted(by_kind.items()):
        bs = sorted(bs, key=len)
        plains += [bs[i * (len(bs) - 1) // 5][:200_000] for i in range(6)]
    strategies = (zlib.Z_DEFAULT_STRATEGY, zlib.Z_FILTERED, zlib.Z_HUFFMAN_ONLY, zlib.Z_RLE, zlib.Z_FIXED)
    # The first byte: the wrapper (0 raw, 1 `deflate`, 2 `gzip`) plus 3 times the limit's index
    # (0: 1 MiB, then 4096, 255 and 1 byte; fuzz/src/inflate.rs).
    for i, plain in enumerate(plains):
        for level in (0, 1, 6, 9):
            for strategy in strategies:
                wbits = (9, 10, 12, 15)[(i + level + strategy) % 4]
                raw = deflate(plain, level, -wbits, strategy, mem=(i + strategy) % 9 + 1)
                seeds.add("inflate", b"\x00" + raw)
                seeds.add("inflate", b"\x01" + deflate(plain, level, wbits, strategy))
                seeds.add("inflate", b"\x01" + raw)
                seeds.add("inflate", b"\x02" + deflate(plain, level, 16 + wbits, strategy))
        for flags in (1, 2, 4, 8, 16, 30):
            seeds.add("inflate", b"\x02" + gzip_member(plain, flags))
        two = gzip_member(plain, 0) + gzip_member(plain[::-1], 8)
        seeds.add("inflate", b"\x02" + two)
        z = deflate(plain, 6, 15, zlib.Z_DEFAULT_STRATEGY)
        for limit in (1, 2, 3):
            seeds.add("inflate", bytes([1 + 3 * limit]) + z)
        for cut in (1, 2, len(z) // 2, len(z) - 4, len(z) - 1):
            if 0 < cut < len(z):
                seeds.add("inflate", b"\x01" + z[:cut])
        damaged = bytearray(z)
        if damaged:
            damaged[rnd.randrange(len(damaged))] ^= 1 << rnd.randrange(8)
            seeds.add("inflate", b"\x01" + bytes(damaged))
    # A zlib header asking for a preset dictionary, and gzip with trailing bytes.
    seeds.add("inflate", b"\x01" + b"\x78\xbb" + struct.pack(">I", zlib.adler32(b"dict")) + deflate(b"abc", 6, -15, 0))
    seeds.add("inflate", b"\x02" + gzip_member(b"abc", 0) + b"\x00\x00trailing")


def test_streams(seeds: Seeds, targets: set[str]) -> None:
    """The streams dredgr-server's decoding tests decode (decode.rs, decode/brotli.rs and
    deflate/tests.rs write them where `DREDGR_FUZZ_SEEDS` says)."""
    tmp = seeds.out / ".tests"
    shutil.rmtree(tmp, ignore_errors=True)
    env = dict(os.environ, DREDGR_FUZZ_SEEDS=str(tmp))
    cmd = ["cargo", "test", "-p", "dredgr-server", "--lib", "--", "decode::", "deflate::"]
    print("seeds:", " ".join(cmd), file=sys.stderr)
    r = subprocess.run(cmd, cwd=REPO, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    if r.returncode != 0:
        print(f"seeds: the decoding tests failed (exit {r.returncode}); their streams left out\n{r.stderr[-2000:]}",
              file=sys.stderr)
    for target in ("inflate", "brotli"):
        if target in targets and (tmp / target).is_dir():
            for p in sorted((tmp / target).iterdir()):
                seeds.add(target, p.read_bytes())
    shutil.rmtree(tmp, ignore_errors=True)


def backup_seeds(seeds: Seeds, docs: list[tuple[str, bytes]], targets: set[str]) -> None:
    """The recorded Prowlarr backup as it is and rewritten by Python's zipfile (stored,
    deflated, ZIP64, data descriptors, comments), for zip and both import modes."""
    backups = sorted(GOLDEN.glob("*/import/*.zip"))
    small = [b for _, b in docs if len(b) < 4096][:20]
    for path in backups:
        original = path.read_bytes()
        with zipfile.ZipFile(path) as z:
            files = [(i.filename, z.read(i)) for i in z.infolist()]
        variants = [original]
        for method in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED):
            for zip64 in (False, True):
                buf = io.BytesIO()
                with zipfile.ZipFile(buf, "w", method) as z:
                    z.comment = b"a comment" if zip64 else b""
                    for name, data in files:
                        with z.open(zipfile.ZipInfo(name, (2026, 12, 7, 10, 21, 0)), "w", force_zip64=zip64) as f:
                            f.write(data)
                variants.append(buf.getvalue())

        class Unseekable(io.RawIOBase):
            def __init__(self):
                self.buf = bytearray()

            def writable(self):
                return True

            def write(self, b):
                self.buf += b
                return len(b)

        stream = Unseekable()
        with zipfile.ZipFile(stream, "w", zipfile.ZIP_DEFLATED) as z:
            for name, data in files:
                z.writestr(name, data)
        variants.append(bytes(stream.buf))
        for v in variants:
            if "zip" in targets:
                seeds.add("zip", v)
            if "import" in targets:
                seeds.add("import", b"\x00" + v)
        config = dict(files).get("config.xml", b"")
        db = dict(files).get("prowlarr.db", b"")
        if "import" in targets:
            seeds.add("import", b"\x01" + struct.pack("<H", len(config)) + config + db)
            seeds.add("import", b"\x01" + struct.pack("<H", len(config)) + config + db[:4096])
            seeds.add("import", b"\x01" + struct.pack("<H", len(config)) + config)
        if "xml" in targets:
            seeds.add("xml", config)
    if "zip" in targets:
        for i in range(0, len(small), 4):
            buf = io.BytesIO()
            with zipfile.ZipFile(buf, "w", (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)[i // 4 % 2]) as z:
                for j, data in enumerate(small[i:i + 4]):
                    z.writestr(f"dir/{j}.txt", data)
            seeds.add("zip", buf.getvalue())


def bencode_seeds(seeds: Seeds) -> None:
    for p in sorted(GOLDEN.rglob("*")):
        if p.is_file() and p.stat().st_size <= MAX_TEXT:
            b = p.read_bytes()
            if b[:1] == b"d" and b.endswith(b"e"):
                seeds.add("bencode", b)


def percent_seeds(seeds: Seeds) -> None:
    """Percent-encoded text from the recordings (links, magnets, queries), each with an
    encoding picked by its first byte."""
    found = set()
    pattern = re.compile(rb"[^\s\"'<>\\]*%[0-9A-Fa-f]{2}[^\s\"'<>\\]*")
    for p in sorted(GOLDEN.rglob("*")):
        if p.is_file():
            found.update(m[:400] for m in pattern.findall(p.read_bytes()))
    for i, s in enumerate(sorted(found)[:2000]):
        seeds.add("percent", bytes([i % 256]) + s)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", type=Path, default=REPO / ".scratch" / "fuzz" / "seeds")
    ap.add_argument("--no-tests", action="store_true", help="leave out the decoding tests' streams (no cargo run)")
    ap.add_argument("targets", nargs="*", help=f"default: all of {', '.join(TARGETS)}")
    args = ap.parse_args()
    targets = set(args.targets or TARGETS)
    unknown = targets - set(TARGETS)
    if unknown:
        ap.error(f"no seeds to build for {', '.join(sorted(unknown))} (its committed seeds are all it has)")
    out = args.out.resolve()
    for t in targets:
        shutil.rmtree(out / t, ignore_errors=True)
    seeds = Seeds(out)
    docs = text_seeds(seeds, targets)
    if "html" in targets:
        html5lib_seeds(seeds)
    if "definition" in targets:
        definition_seeds(seeds)
    if "inflate" in targets:
        inflate_seeds(seeds, docs)
    if targets & {"inflate", "brotli"} and not args.no_tests:
        test_streams(seeds, targets)
    if targets & {"zip", "import", "xml"}:
        backup_seeds(seeds, docs, targets)
    if "bencode" in targets:
        bencode_seeds(seeds)
    if "percent" in targets:
        percent_seeds(seeds)
    for t in sorted(targets):
        print(f"{t:12} {seeds.counts.get(t, 0):6} seeds in {out / t}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

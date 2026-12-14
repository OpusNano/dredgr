#!/usr/bin/env python3
"""Runs fuzz targets one after another, each until it stops finding new code.

Builds the targets (`cargo fuzz build`, AddressSanitizer only for the targets in ASAN, debug
assertions and overflow checks on), then for each merges the committed seeds and regressions
into its corpus (`fuzz/corpus/<target>/`, or under `--corpus`) and fuzzes the corpus on all the
workers with libFuzzer's `-jobs`. A target stops when no new edge turns up
for `--stall` minutes of wall time, when it has used its CPU budget (BUDGET_H, from issue #109),
after `--findings` crashes, timeouts or out-of-memory inputs, or after `--time` seconds. The
memory limit is shared out as libFuzzer's `-rss_limit_mb` per job.

A failing input goes to `fuzz/regressions/<target>/` (the first of each kind of failure; every
one to `<dir>/artifacts/<target>/`). Per target, `<dir>/results.json` and `<dir>/results.txt`
(default dir `.scratch/fuzz`) hold executions, edges, features, corpus size, CPU time, why it
stopped and the tool versions; the events go to stdout and `<dir>/run.log`.

Run it again to go on: a target that stopped for its stall or budget stays done (`--again` starts
it over, CPU time counted from zero), an interrupted one resumes from its corpus with the CPU time
it used counted. SIGHUP is ignored, so the run outlives its terminal; SIGINT or SIGTERM stops the
fuzzing and saves the results. Only the standard library (Python 3.11 or later); Linux only.
"""

import argparse
import contextlib
import ctypes
import datetime
import json
import os
import re
import resource
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
FUZZ = REPO / "fuzz"
TRIPLE = "x86_64-unknown-linux-gnu"

# CPU-hours per target before it stops, from issue #109; page has JSON's, the two came in together.
BUDGET_H = {
    "inflate": 8, "brotli": 8, "html": 8, "xml": 8, "definition": 8,
    "http1": 4, "zip": 4, "json": 4, "page": 4,
    "import": 1, "bencode": 1, "percent": 1, "links": 1, "proxy": 1, "checksum": 1, "mem": 1,
}
# The targets that reach the server's allowed `unsafe` (crates/dredgr-server/tests/unsafe_allowed.rs):
# checksum.rs's SIMD CRC-32 and Adler-32 (inflate's gzip and zlib, zip and import's CRC-32) and
# mem.rs. The rest reach only code without `unsafe` and run without a sanitizer.
ASAN = {"inflate", "zip", "import", "checksum", "mem"}
DICTS = {
    "html": ["html", "xml"], "xml": ["xml"], "json": ["json"], "http1": ["h1"], "proxy": ["h1"],
    "definition": ["definition", "selectors"], "page": ["html", "json", "xml"], "import": ["xml"],
}
FLAGS = {"zip": {"malloc_limit_mb": "64"}}
MERGE_FLAGS = {"page": {"max_len": "2048"}}

POLL_S = 2
# Jobs told to stop get this long to exit, then its whole process group is killed: libFuzzer
# has hung in a futex after its stop, which held a run for 1.5 hours.
STOP_GRACE_S = 30
PR_SET_CHILD_SUBREAPER = 36

STAT_LINE = re.compile(rb"^#(\d+)\s+(\w+)\s+cov: (\d+) ft: (\d+)")
FINAL_EXECS = re.compile(rb"^stat::number_of_executed_units: (\d+)")
PANIC_AT = re.compile(rb"panicked at (\S+?):(\d+):\d+:")
ASAN_ERROR = re.compile(rb"ERROR: AddressSanitizer: ([\w-]+)")
FRAME = re.compile(rb"#\d+ 0x[0-9a-f]+ in (\S+)")
LIBFUZZER_ERROR = re.compile(rb"ERROR: libFuzzer: ([a-z -]+)")
LEAK = re.compile(rb"ERROR: LeakSanitizer")

INTERRUPT = threading.Event()


def stamp() -> str:
    return datetime.datetime.now().isoformat(timespec="seconds")


def files_in(d: Path) -> list[Path]:
    return sorted(p for p in d.iterdir() if p.is_file()) if d.is_dir() else []


def shown(path: Path) -> str:
    """`path` relative to the repo when it is inside it."""
    return str(path.relative_to(REPO)) if path.is_relative_to(REPO) else str(path)


def tool_versions() -> dict:
    def out(cmd, cwd=FUZZ):
        r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)
        return r.stdout.strip() if r.returncode == 0 else f"unknown (exit {r.returncode})"

    rustc = out(["rustc", "-vV"]).splitlines()
    libfuzzer = re.search(r'name = "libfuzzer-sys"\nversion = "([^"]+)"', (FUZZ / "Cargo.lock").read_text())
    dirty = out(["git", "status", "--porcelain", "--untracked-files=no"], REPO)
    return {
        "rustc": rustc[0],
        "llvm": next((l.split(": ", 1)[1] for l in rustc if l.startswith("LLVM version")), "unknown"),
        "cargo-fuzz": out(["cargo", "fuzz", "--version"]),
        "libfuzzer-sys": libfuzzer.group(1) if libfuzzer else "unknown",
        "dredgr": out(["git", "rev-parse", "HEAD"], REPO) + (" (modified)" if dirty else ""),
        "python": sys.version.split()[0],
    }


class Run:
    def __init__(self, args):
        self.args = args
        self.dir = args.dir.resolve()
        for d in ("tmp", "bin", "dicts"):
            (self.dir / d).mkdir(parents=True, exist_ok=True)
        self.log_file = open(self.dir / "run.log", "a", encoding="utf-8")
        self.results = self.dir / "results.json"
        self.saved = json.loads(self.results.read_text()).get("targets", {}) if self.results.exists() else {}
        self.rss_mb = max(256, args.memory // args.workers)
        sysroot = subprocess.run(["rustc", "--print", "sysroot"], cwd=FUZZ, capture_output=True, text=True).stdout.strip()
        self.symbolizer = next((str(p) for p in [Path(sysroot) / "lib" / "rustlib" / TRIPLE / "bin" / "llvm-symbolizer",
                                                 shutil.which("llvm-symbolizer")] if p and Path(p).is_file()), None)

    def log(self, msg: str) -> None:
        line = f"{stamp()} {msg}"
        print(line, file=self.log_file, flush=True)
        print(line, flush=True)

    def build(self, name: str) -> None:
        target_dir = self.args.target_dir.resolve() / ("asan" if name in ASAN else "plain")
        cmd = ["cargo", "fuzz", "build", "-O", "-a", "-s", "address" if name in ASAN else "none", "--target-dir", str(target_dir), name]
        self.log(f"build {name}: {' '.join(cmd)}")
        r = subprocess.run(cmd, cwd=FUZZ, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        if r.returncode != 0:
            raise SystemExit(f"run: building {name} failed:\n{r.stderr[-3000:]}")
        shutil.copy2(target_dir / TRIPLE / "release" / name, self.dir / "bin" / name)
        if name in DICTS:
            text = "".join((FUZZ / "dicts" / f"{d}.dict").read_text() for d in DICTS[name])
            (self.dir / "dicts" / f"{name}.dict").write_text(text)

    def env(self, name: str) -> dict:
        env = dict(os.environ, RUST_BACKTRACE="1", TMPDIR=str(self.dir / "tmp"))
        if name in ASAN:
            # Less quarantine than the default 256 MB, which would take most of a job's share.
            env["ASAN_OPTIONS"] = "quarantine_size_mb=64:detect_leaks=1:symbolize=1"
            if self.symbolizer:
                env["ASAN_SYMBOLIZER_PATH"] = self.symbolizer
        return env

    def flags(self, name: str, **extra) -> list[str]:
        flags = {"rss_limit_mb": self.rss_mb, "malloc_limit_mb": self.rss_mb, "timeout": self.args.timeout,
                 "artifact_prefix": f"{self.dir / 'artifacts' / name}/", **extra, **FLAGS.get(name, {})}
        return [f"-{k}={v}" for k, v in flags.items()]

    def signature(self, name: str, artifact: Path) -> str:
        """The kind of failure `artifact` causes, from running the target on it once."""
        r = subprocess.run([str(self.dir / "bin" / name), *self.flags(name), str(artifact)], env=self.env(name),
                           stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        text = r.stderr[-200_000:]
        if m := PANIC_AT.search(text):
            where = m.group(1) + b":" + m.group(2)
        elif m := ASAN_ERROR.search(text):
            frame = FRAME.search(text, m.end())
            where = m.group(1) + (b" in " + frame.group(1) if frame else b"")
        elif LEAK.search(text):
            where = b"leak"
        elif m := LIBFUZZER_ERROR.search(text):
            where = m.group(1).strip()
        else:
            where = b"unknown"
        return f"{artifact.name.split('-', 1)[0]}: {where.decode(errors='replace')}"

    def fuzz(self, name: str, t: dict) -> None:
        """Fuzzes `name` until one of its stops, adding to its entry `t` of the results."""
        total_s = max(1, int((BUDGET_H[name] * 3600 - t["cpu_s"]) // self.args.workers))
        if self.args.time:
            total_s = min(total_s, self.args.time)
        corpus = self.args.corpus.resolve() / name
        corpus.mkdir(parents=True, exist_ok=True)
        artifacts = self.dir / "artifacts" / name
        artifacts.mkdir(parents=True, exist_ok=True)
        seen = set(files_in(artifacts))
        seeds = [str(d) for d in (FUZZ / "seeds" / name, FUZZ / "regressions" / name) if files_in(d)]
        # A job ends at its first failing input; the extra jobs replace the workers that found one.
        extra = {"jobs": self.args.workers + self.args.findings, "workers": self.args.workers,
                 "print_final_stats": 1}
        if name in DICTS:
            extra["dict"] = self.dir / "dicts" / f"{name}.dict"
        t["runs"] += 1
        logs = self.dir / "logs" / name / f"run{t['runs']:03}"
        logs.mkdir(parents=True, exist_ok=True)
        with open(logs / "merge.log", "wb") as out:
            subprocess.run([str(self.dir / "bin" / name), *self.flags(name, merge=1, **MERGE_FLAGS.get(name, {})),
                            str(corpus), *seeds], stdout=out, stderr=subprocess.STDOUT, env=self.env(name))
        self.log(f"{name}: fuzzing ({'AddressSanitizer' if name in ASAN else 'no sanitizer'}, {BUDGET_H[name]} "
                 f"CPU-h budget, {t['cpu_s'] / 3600:.2f} used) for at most {total_s} s, logs in {shown(logs)}")
        argv = [str(self.dir / "bin" / name), *self.flags(name, **extra), str(corpus)]
        before = resource.getrusage(resource.RUSAGE_CHILDREN)
        started = last_new = time.time()
        edges, reason, stopped_at, offsets, execs = t["edges"], None, None, {}, {}
        with open(logs / "jobs.log", "wb") as out:
            # Its own process group, so a Ctrl-C reaches only this runner, which then stops the
            # jobs together. libFuzzer writes each job's log to fuzz-<job>.log in its directory.
            proc = subprocess.Popen(argv, stdout=out, stderr=subprocess.STDOUT, env=self.env(name), cwd=logs,
                                    process_group=0)
        ended = False
        while not ended:
            ended = proc.poll() is not None
            for log in logs.glob("fuzz-*.log"):
                with open(log, "rb") as f:
                    f.seek(offsets.get(log, 0))
                    data = f.read()
                end = len(data) if ended else data.rfind(b"\n") + 1
                offsets[log] = offsets.get(log, 0) + end
                for line in data[:end].splitlines():
                    if m := FINAL_EXECS.match(line):
                        execs[log] = int(m.group(1))
                    elif m := STAT_LINE.match(line):
                        execs[log] = int(m.group(1))
                        t["features"] = max(t["features"], int(m.group(4)))
                        if m.group(2) == b"INITED":
                            last_new = time.time()
                        if int(m.group(3)) > edges:
                            edges, last_new = int(m.group(3)), time.time()
            if ended:
                break
            failures = len(set(files_in(artifacts)) - seen)
            if reason is None:
                if INTERRUPT.is_set():
                    reason = "interrupted"
                elif failures >= self.args.findings:
                    reason = "findings"
                elif time.time() - last_new >= self.args.stall * 60:
                    reason = "stall"
                elif time.time() - started >= total_s:
                    reason = "budget" if total_s < (self.args.time or float("inf")) else "time"
                if reason:
                    self.log(f"{name}: stops: {reason}")
                    os.killpg(proc.pid, signal.SIGINT)
                    stopped_at = time.time()
            elif time.time() - stopped_at >= STOP_GRACE_S:
                self.log(f"{name}: did not exit {STOP_GRACE_S} s after its stop: SIGKILL")
                os.killpg(proc.pid, signal.SIGKILL)
                stopped_at = float("inf")
            time.sleep(POLL_S)
        # The jobs left behind come to this process (the subreaper): stop and reap them,
        # so their CPU time is counted.
        with contextlib.suppress(ProcessLookupError):
            os.killpg(proc.pid, signal.SIGKILL)
        with contextlib.suppress(ChildProcessError):
            while True:
                os.wait()
        after = resource.getrusage(resource.RUSAGE_CHILDREN)
        if reason is None:
            reason = "error"
            self.log(f"{name}: every job ended (exit {proc.returncode}), see {shown(logs)}")
        t["stop"] = reason
        t["cpu_s"] += after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
        t["wall_s"] += time.time() - started
        t["execs"] += sum(execs.values())
        t["edges"] = edges
        for artifact in sorted(set(files_in(artifacts)) - seen):
            self.finding(name, t, artifact)
        files = files_in(corpus)
        t["corpus_files"], t["corpus_bytes"] = len(files), sum(f.stat().st_size for f in files)

    def finding(self, name: str, t: dict, artifact: Path) -> None:
        signature = self.signature(name, artifact)
        entry = {"time": stamp(), "signature": signature, "artifact": str(artifact)}
        if not any(f["signature"] == signature for f in t["findings"]):
            dest = FUZZ / "regressions" / name / artifact.name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(artifact, dest)
            entry["reproducer"] = shown(dest)
        t["findings"].append(entry)
        self.log(f"{name}: FOUND {signature}: {entry.get('reproducer', artifact)}")

    def save(self, targets: dict) -> None:
        data = {"updated": stamp(), "versions": self.versions, "workers": self.args.workers,
                "memory_mb": self.args.memory, "rss_limit_mb": self.rss_mb, "stall_min": self.args.stall,
                "time_s": self.args.time, "targets": targets}
        tmp = self.results.with_suffix(".tmp")
        tmp.write_text(json.dumps(data, indent=1) + "\n")
        os.replace(tmp, self.results)
        rows = [("target", "san", "stop", "CPU-h", "budget", "execs", "edges", "features", "corpus", "findings")]
        for name, j in sorted(targets.items(), key=lambda kv: list(BUDGET_H).index(kv[0])):
            rows.append((name, "asan" if name in ASAN else "-", str(j["stop"]), f"{j['cpu_s'] / 3600:.2f}",
                         str(BUDGET_H[name]), str(j["execs"]), str(j["edges"]), str(j["features"]),
                         f"{j['corpus_files']} ({j['corpus_bytes'] >> 10} KiB)", str(len(j["findings"]))))
        widths = [max(len(r[i]) for r in rows) for i in range(len(rows[0]))]
        lines = ["  ".join(c.ljust(w) for c, w in zip(r, widths)).rstrip() for r in rows]
        lines += ["", f"{data['workers']} workers, {data['memory_mb']} MB ({self.rss_mb} MB a job), stall "
                      f"{data['stall_min']:g} min; updated {data['updated']}"]
        lines += [f"{k}: {v}" for k, v in self.versions.items()]
        lines += [f"{n}: {f['signature']}: {f.get('reproducer', f['artifact'])}"
                  for n, j in targets.items() for f in j["findings"]]
        (self.dir / "results.txt").write_text("\n".join(lines) + "\n")

    def main(self) -> int:
        self.log(f"run: {' '.join(self.args.targets)} on {self.args.workers} workers, {self.args.memory} MB "
                 f"({self.rss_mb} MB a job)")
        targets = dict(self.saved)
        todo = []
        for name in self.args.targets:
            t = {"stop": None, "cpu_s": 0.0, "wall_s": 0.0, "execs": 0, "edges": 0, "features": 0, "findings": [],
                 "runs": 0, "corpus_files": 0, "corpus_bytes": 0}
            if not self.args.again:
                t.update(self.saved.get(name, {}))
            targets[name] = t
            if t["stop"] in ("stall", "budget"):
                self.log(f"{name}: done in an earlier run ({t['stop']}); --again to start it over")
            else:
                todo.append(name)
        for name in todo:
            self.build(name)
        self.versions = tool_versions()
        for name in todo:
            if INTERRUPT.is_set():
                break
            self.fuzz(name, targets[name])
            self.save(targets)
            t = targets[name]
            self.log(f"{name}: {t['stop']}, {t['cpu_s'] / 3600:.2f} CPU-h, {t['execs']} execs, {t['edges']} edges, "
                     f"{t['features']} features, corpus {t['corpus_files']} files, {len(t['findings'])} findings")
        self.save(targets)
        print("\n" + (self.dir / "results.txt").read_text(), end="", flush=True)
        self.log(f"run: results in {self.results}")
        return 130 if INTERRUPT.is_set() else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("targets", nargs="*", help="default: every target, in this order: " + " ".join(BUDGET_H))
    ap.add_argument("--workers", type=int, default=len(os.sched_getaffinity(0)), help="default: the CPUs (nproc)")
    ap.add_argument("--memory", type=int, help="MB for all jobs together (default: 80%% of MemAvailable)")
    ap.add_argument("--stall", type=float, default=15, help="minutes without a new edge that stop a target (15)")
    ap.add_argument("--time", type=int, help="seconds of fuzzing after which a target stops (a smoke run)")
    ap.add_argument("--findings", type=int, default=5, help="failing inputs that stop a target (5)")
    ap.add_argument("--timeout", type=int, default=30, help="libFuzzer's -timeout, seconds an input may take (30)")
    ap.add_argument("--again", action="store_true", help="start the targets over: forget their earlier runs")
    ap.add_argument("--dir", type=Path, default=REPO / ".scratch" / "fuzz", help="results, logs, binaries")
    ap.add_argument("--corpus", type=Path, default=FUZZ / "corpus", help="the corpora, one directory a target (fuzz/corpus)")
    ap.add_argument("--target-dir", type=Path, default=FUZZ / "target", help="cargo's build directory (fuzz/target)")
    args = ap.parse_args()
    args.targets = args.targets or list(BUDGET_H)
    unknown = [t for t in args.targets if t not in BUDGET_H]
    if unknown:
        ap.error(f"unknown targets: {' '.join(unknown)}")
    if len(set(args.targets)) != len(args.targets):
        ap.error("a target listed twice")
    if args.workers < 1:
        ap.error("--workers must be at least 1")
    if args.memory is None:
        meminfo = Path("/proc/meminfo").read_text()
        args.memory = int(re.search(r"MemAvailable:\s+(\d+)", meminfo).group(1)) // 1024 * 8 // 10
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    for sig in (signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, lambda *_: INTERRUPT.set())
    ctypes.CDLL(None).prctl(PR_SET_CHILD_SUBREAPER, 1)
    return Run(args).main()


if __name__ == "__main__":
    sys.exit(main())

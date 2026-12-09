#!/usr/bin/env python3
"""Runs fuzz targets on a fixed number of workers until each stops finding new code.

    fuzz/run.py [--workers N] [--memory MB] [--stall MIN] [--time S] [--again] [--dir D] [--corpus D]
    [--target-dir D] [target ...]

Builds the targets (`cargo fuzz build`, AddressSanitizer only for the targets in ASAN, debug
assertions and overflow checks on), merges each target's committed seeds, regressions and the
inputs `fuzz/seeds.py` built into its corpus (`fuzz/corpus/<target>/`, or under `--corpus`), then runs libFuzzer
processes on the corpus, as many at a time as there are workers. Every worker stays busy until
every target has stopped: the running targets share the workers by the CPU budget each has left,
never more than one worker per 10 CPU-minutes of it, and the workers are shared out again when a
target begins or stops (and every 10 minutes). A target stops when no worker has found a new edge
for `--stall` minutes of wall time, when it has used its CPU budget (BUDGET_H, from issue #109),
after `--findings` crashes, timeouts or out-of-memory inputs, or after `--time` seconds of
fuzzing. The memory limit is shared out as libFuzzer's `-rss_limit_mb` per worker.

A failing input goes to `fuzz/regressions/<target>/` (the first of each kind of failure; every
one to `<dir>/artifacts/<target>/`). Per target, `<dir>/results.json` and `<dir>/results.txt`
(default dir `.scratch/fuzz`) hold executions, edges, features, corpus size, CPU time, why it
stopped and the tool versions; a summary goes to stdout and `<dir>/run.log`.

Run it again to go on: a target that stopped for its stall or budget stays done (`--again` starts
it over, CPU time counted from zero), an interrupted one resumes from its corpus with the CPU time
it used counted. SIGHUP is ignored, so the run outlives its terminal; SIGINT or SIGTERM stops
every worker cleanly and saves the results. A process that has not exited 30 seconds after it was
told to stop (a stall, the budget, findings, an interrupt) is killed, and the run says so. Only the
standard library; Linux only.
"""

import argparse
import ctypes
import datetime
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import time
import traceback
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
SAVE_S = 30
STATUS_S = 300
# Workers move between targets when one begins or stops, and at most this often otherwise, so that
# shares near a tie do not swap workers back and forth.
REBALANCE_S = 600
# A target gets at most one worker for each this many CPU seconds of budget it has left.
WORKER_MIN_S = 600
FAILED_START_S = 10
# A worker told to stop gets this long to write its last statistics and exit, then it is killed:
# libFuzzer has hung in a futex after its stop, which held the whole run for 1.5 hours.
STOP_GRACE_S = 30

STAT_LINE = re.compile(rb"^#(\d+)\s+(\w+)\s+cov: (\d+) ft: (\d+)(?: corp: (\d+)/)?")
FINAL_EXECS = re.compile(rb"^stat::number_of_executed_units: (\d+)")
ARTIFACT = re.compile(rb"Test unit written to (\S+)")
PANIC_AT = re.compile(rb"panicked at (\S+?):(\d+):\d+:")
ASAN_ERROR = re.compile(rb"ERROR: AddressSanitizer: ([\w-]+)")
FRAME = re.compile(rb"#\d+ 0x[0-9a-f]+ in (\S+)")
LIBFUZZER_ERROR = re.compile(rb"ERROR: libFuzzer: ([a-z -]+)")
LEAK = re.compile(rb"ERROR: LeakSanitizer")

CLK_TCK = os.sysconf("SC_CLK_TCK")
PR_SET_PDEATHSIG = 1


def now() -> float:
    return time.time()


def stamp(t: float | None = None) -> str:
    return datetime.datetime.fromtimestamp(t or now()).isoformat(timespec="seconds")


class Log:
    def __init__(self, path: Path):
        self.file = open(path, "a", encoding="utf-8")

    def __call__(self, msg: str) -> None:
        line = f"{stamp()} {msg}"
        try:
            self.file.write(line + "\n")
            self.file.flush()
        except OSError:
            pass
        try:
            print(line, flush=True)
        except OSError:
            pass


def mem_available_mb() -> int:
    for line in Path("/proc/meminfo").read_text().splitlines():
        if line.startswith("MemAvailable:"):
            return int(line.split()[1]) // 1024
    raise SystemExit("run: no MemAvailable in /proc/meminfo")


def proc_cpu_s(pid: int) -> float:
    """CPU seconds of a running process and its children it waited for, 0 once it is gone."""
    try:
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        return sum(int(f) for f in fields[11:15]) / CLK_TCK
    except (OSError, IndexError, ValueError):
        return 0.0


def files_in(d: Path) -> list[tuple[str, int]]:
    """Name and size of each file in `d`, sorted by name; none if `d` is missing. libFuzzer deletes
    corpus files while it runs (an input replaced by a shorter one): a file gone between the
    listing and its stat is left out."""
    found = []
    try:
        entries = list(os.scandir(d))
    except (FileNotFoundError, NotADirectoryError):
        return found
    for e in entries:
        try:
            if e.is_file():
                found.append((e.name, e.stat().st_size))
        except FileNotFoundError:
            continue
    return sorted(found)


def dir_size(d: Path) -> tuple[int, int]:
    files = files_in(d)
    return len(files), sum(size for _, size in files)


def fingerprint(dirs: list[Path]) -> str:
    h = hashlib.sha1()
    for d in dirs:
        for name, size in files_in(d):
            h.update(f"{d.name}/{name}:{size}\n".encode())
    return h.hexdigest()


def shown(path: Path) -> str:
    """`path` relative to the repo when it is inside it."""
    try:
        return str(path.relative_to(REPO))
    except ValueError:
        return str(path)


def tool_versions() -> dict:
    def out(cmd, cwd=FUZZ):
        try:
            return subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, check=True).stdout.strip()
        except (OSError, subprocess.CalledProcessError) as e:
            return f"unknown ({e})"

    rustc = out(["rustc", "-vV"])
    lock = (FUZZ / "Cargo.lock").read_text()
    libfuzzer = re.search(r'name = "libfuzzer-sys"\nversion = "([^"]+)"', lock)
    dirty = out(["git", "status", "--porcelain", "--untracked-files=no"], REPO)
    return {
        "rustc": rustc.splitlines()[0] if rustc else rustc,
        "llvm": next((l.split(": ", 1)[1] for l in rustc.splitlines() if l.startswith("LLVM version")), "unknown"),
        "cargo-fuzz": out(["cargo", "fuzz", "--version"]),
        "libfuzzer-sys": libfuzzer.group(1) if libfuzzer else "unknown",
        "dredgr": out(["git", "rev-parse", "HEAD"], REPO) + (" (modified)" if dirty else ""),
        "python": sys.version.split()[0],
    }


def symbolizer() -> str | None:
    sysroot = subprocess.run(["rustc", "--print", "sysroot"], cwd=FUZZ, capture_output=True, text=True).stdout.strip()
    for p in [Path(sysroot) / "lib" / "rustlib" / TRIPLE / "bin" / "llvm-symbolizer", shutil.which("llvm-symbolizer")]:
        if p and Path(p).is_file():
            return str(p)
    return None


class Process:
    """A libFuzzer process: a worker fuzzing a target, or the merge preparing it."""

    def __init__(self, target: "Target", role: str, argv: list[str], env: dict, log: Path):
        self.target, self.role, self.log = target, role, log
        self.started = now()
        self.offset = 0
        self.execs = 0
        self.final_execs = None
        self.cpu_s = 0.0
        self.stopping = False
        self.stopped_at = 0.0
        self.killed = False
        self.artifacts: list[bytes] = []
        fd = os.open(log, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o644)
        try:
            pid = os.fork()
        except OSError:
            os.close(fd)
            raise
        if pid == 0:
            try:
                # Its own process group, so a Ctrl-C reaches only the runner, which stops the
                # workers cleanly; killed with the runner, so no worker outlives it.
                os.setpgid(0, 0)
                ctypes.CDLL(None).prctl(PR_SET_PDEATHSIG, signal.SIGKILL)
                os.dup2(fd, 1)
                os.dup2(fd, 2)
                os.execve(argv[0], argv, env)
            finally:
                os._exit(127)
        os.close(fd)
        self.pid = pid

    def read(self) -> None:
        """Takes in what the process logged since the last read."""
        try:
            with open(self.log, "rb") as f:
                f.seek(self.offset)
                data = f.read()
        except OSError:
            return
        end = data.rfind(b"\n") + 1
        self.offset += end
        for line in data[:end].splitlines():
            m = STAT_LINE.match(line)
            if m:
                self.execs = int(m.group(1))
                self.target.saw_coverage(int(m.group(3)), int(m.group(4)))
                continue
            m = FINAL_EXECS.match(line)
            if m:
                self.final_execs = int(m.group(1))
                continue
            m = ARTIFACT.search(line)
            if m:
                self.artifacts.append(m.group(1))

    def poll(self) -> None:
        self.read()
        self.cpu_s = proc_cpu_s(self.pid) or self.cpu_s

    def stop(self) -> None:
        if not self.stopping:
            self.stopping = True
            self.stopped_at = now()
            try:
                os.kill(self.pid, signal.SIGINT)
            except ProcessLookupError:
                pass

    def kill(self) -> None:
        self.killed = True
        try:
            os.kill(self.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass


class Target:
    def __init__(self, name: str, run: "Runner", saved: dict | None):
        self.name, self.run = name, run
        self.sanitizer = "address" if name in ASAN else "none"
        self.budget_s = BUDGET_H[name] * 3600
        s = saved or {}
        self.cpu_s = s.get("cpu_s", 0.0)
        self.prep_cpu_s = s.get("prep_cpu_s", 0.0)
        self.execs = s.get("execs", 0)
        self.wall_s = s.get("wall_s", 0.0)
        self.edges = s.get("edges", 0)
        self.features = s.get("features", 0)
        self.findings: list[dict] = s.get("findings", [])
        self.stop_reason = s.get("stop")
        self.seeds_fingerprint = s.get("seeds_fingerprint")
        self.runs = s.get("runs", 0)
        self.state = "done" if self.stop_reason in ("stall", "budget") else "waiting"
        self.running_since = None
        self.last_new = None
        self.failed_starts = 0
        self.run_findings = 0
        self.fingerprint = None
        self.corpus = run.corpus / name
        self.regressions = FUZZ / "regressions" / name
        self.artifacts = run.dir / "artifacts" / name
        self.logs = run.dir / "logs" / name
        self.binary = run.dir / "bin" / name
        self.dict = None

    def saw_coverage(self, cov: int, ft: int) -> None:
        if cov > self.edges:
            self.edges = cov
            self.last_new = now()
        self.features = max(self.features, ft)

    def seed_dirs(self) -> list[Path]:
        return [FUZZ / "seeds" / self.name, self.regressions, self.run.seeds / self.name]

    def merged(self) -> bool:
        """Whether the corpus has every input of the seed directories as they are now."""
        if self.fingerprint is None:
            self.fingerprint = fingerprint(self.seed_dirs())
        return self.seeds_fingerprint == self.fingerprint and bool(files_in(self.corpus))

    def live_cpu_s(self) -> float:
        return self.cpu_s + sum(p.cpu_s for p in self.workers())

    def live_execs(self) -> int:
        return self.execs + sum(p.execs for p in self.run.procs if p.target is self and p.role == "worker")

    def workers(self) -> list[Process]:
        return [p for p in self.run.procs if p.target is self and p.role == "worker"]

    def active(self) -> list[Process]:
        """The workers not told to stop."""
        return [p for p in self.workers() if not p.stopping]

    def remaining_s(self) -> float:
        return max(0.0, self.budget_s - self.live_cpu_s())

    def cap(self) -> int:
        """The most workers its remaining budget can use."""
        return max(1, int(self.remaining_s() // WORKER_MIN_S))

    def flags(self, base: dict) -> list[str]:
        merged = dict(base)
        merged.update(FLAGS.get(self.name, {}))
        return [f"-{k}={v}" for k, v in merged.items()]

    def env(self) -> dict:
        env = dict(os.environ, RUST_BACKTRACE="1", TMPDIR=str(self.run.tmp))
        if self.sanitizer == "address":
            # Less quarantine than the default 256 MB, which would take most of a worker's share.
            env["ASAN_OPTIONS"] = "quarantine_size_mb=64:detect_leaks=1:symbolize=1"
            if self.run.symbolizer:
                env["ASAN_SYMBOLIZER_PATH"] = self.run.symbolizer
        return env

    def start_merge(self) -> Process:
        dirs = [str(d) for d in self.seed_dirs() if files_in(d)]
        self.corpus.mkdir(parents=True, exist_ok=True)
        base = {"merge": "1", "rss_limit_mb": self.run.rss_mb, "malloc_limit_mb": self.run.rss_mb,
                "timeout": self.run.args.timeout, "artifact_prefix": f"{self.artifacts}/"}
        base.update(MERGE_FLAGS.get(self.name, {}))
        argv = [str(self.binary), *self.flags(base), str(self.corpus), *dirs]
        merge = Process(self, "merge", argv, self.env(), self.logs / "merge.log")
        self.state = "preparing"
        return merge

    def start_worker(self) -> Process:
        if self.running_since is None:
            self.running_since = self.last_new = now()
        self.logs.mkdir(parents=True, exist_ok=True)
        n = len(list(self.logs.glob("w*.log")))
        cap = max(60, int(self.budget_s - self.live_cpu_s()) + 60)
        if self.run.args.time:
            cap = min(cap, max(10, int(self.run.args.time - (now() - self.running_since)) + 10))
        base = {"rss_limit_mb": self.run.rss_mb, "malloc_limit_mb": self.run.rss_mb, "timeout": self.run.args.timeout,
                "artifact_prefix": f"{self.artifacts}/", "print_final_stats": "1", "max_total_time": cap}
        if self.dict:
            base["dict"] = str(self.dict)
        argv = [str(self.binary), *self.flags(base), str(self.corpus)]
        return Process(self, "worker", argv, self.env(), self.logs / f"w{n:03}.log")

    def to_json(self) -> dict:
        files, size = dir_size(self.corpus)
        cpu = self.live_cpu_s()
        execs = self.live_execs()
        return {
            "sanitizer": self.sanitizer, "budget_cpu_h": BUDGET_H[self.name], "state": self.state,
            "stop": self.stop_reason, "cpu_s": round(cpu, 1), "prep_cpu_s": round(self.prep_cpu_s, 1),
            "wall_s": round(self.wall_s + (now() - self.running_since if self.running_since else 0), 1),
            "execs": execs, "execs_per_cpu_s": round(execs / cpu) if cpu else 0,
            "edges": self.edges, "features": self.features, "corpus_files": files, "corpus_bytes": size,
            "findings": self.findings, "seeds_fingerprint": self.seeds_fingerprint, "runs": self.runs,
            "workers": len(self.workers()),
        }


class Runner:
    def __init__(self, args):
        self.args = args
        self.dir = args.dir.resolve()
        self.seeds = args.seeds.resolve()
        self.corpus = args.corpus.resolve()
        self.cargo_target = args.target_dir.resolve()
        self.tmp = self.dir / "tmp"
        for d in (self.dir, self.tmp, self.dir / "bin", self.dir / "dicts"):
            d.mkdir(parents=True, exist_ok=True)
        self.log = Log(self.dir / "run.log")
        self.results = self.dir / "results.json"
        saved = json.loads(self.results.read_text()).get("targets", {}) if self.results.exists() else {}
        self.saved = saved
        self.workers = args.workers
        self.rss_mb = max(256, args.memory // self.workers)
        self.procs: list[Process] = []
        self.targets = [Target(t, self, None if args.again else saved.get(t)) for t in args.targets]
        self.interrupted = False
        self.failures: dict[str, float] = {}
        self.rebalance_at = 0.0
        self.split: dict[str, int] = {}
        self.symbolizer = None
        self.versions = {}
        self.started = now()

    def build(self) -> None:
        self.symbolizer = symbolizer()
        for t in self.targets:
            if t.state == "done":
                continue
            group = "asan" if t.sanitizer == "address" else "plain"
            cmd = ["cargo", "fuzz", "build", "-O", "-a", "-s", t.sanitizer, "--target-dir", str(self.cargo_target / group), t.name]
            self.log(f"build {t.name}: {' '.join(cmd)}")
            r = subprocess.run(cmd, cwd=FUZZ, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
            if r.returncode != 0:
                raise SystemExit(f"run: building {t.name} failed:\n{r.stderr[-3000:]}")
            shutil.copy2(self.cargo_target / group / TRIPLE / "release" / t.name, t.binary)
            if t.name in DICTS:
                t.dict = self.dir / "dicts" / f"{t.name}.dict"
                t.dict.write_text("".join((FUZZ / "dicts" / f"{d}.dict").read_text() for d in DICTS[t.name]))
            t.logs.mkdir(parents=True, exist_ok=True)
            t.artifacts.mkdir(parents=True, exist_ok=True)
        self.versions = tool_versions()

    def busy(self) -> int:
        return len(self.procs)

    def shares(self) -> tuple[dict[Target, int], int]:
        """How many workers each running target should have, and how many waiting targets may start
        their merge. A waiting target gets a slot for its merge and every running one a worker
        while there are enough; the rest in proportion to the budget each has left (Sainte-Laguë's
        method, which favours neither large nor small shares), a target never past its cap."""
        running = [t for t in self.targets if t.state == "running"]
        waiting = [t for t in self.targets if t.state == "waiting"]
        slots = self.workers - sum(p.role == "merge" for p in self.procs)
        merges = min(len(waiting), max(0, slots - len(running)))
        slots -= merges
        share = {t: 0 for t in running}
        for t in running[:slots]:
            share[t] = 1
        slots -= sum(share.values())
        caps = {t: t.cap() for t in running}
        left = {t: t.remaining_s() for t in running}
        while slots > 0:
            open_ = [t for t in running if share[t] < caps[t]]
            if not open_:
                break
            t = max(open_, key=lambda t: (left[t] / (2 * share[t] + 1), -share[t], -running.index(t)))
            share[t] += 1
            slots -= 1
        return share, merges

    def fill(self) -> None:
        if self.interrupted:
            return
        for t in self.targets:
            if t.state == "waiting" and t.merged():
                self.begin(t)
        share, merges = self.shares()
        if now() >= self.rebalance_at:
            self.rebalance_at = now() + REBALANCE_S
            for t, n in share.items():
                for p in sorted(t.active(), key=lambda p: p.started)[n:]:
                    p.stop()
            split = {t.name: n for t, n in share.items()}
            if split and split != self.split:
                self.split = split
                self.log("run: workers: " + ", ".join(f"{name} {n}" for name, n in split.items()))
        for t in self.targets:
            if merges <= 0 or self.busy() >= self.workers:
                break
            if t.state == "waiting":
                self.procs.append(t.start_merge())
                self.log(f"{t.name}: merging its seeds into {shown(t.corpus)}")
                merges -= 1
        while self.busy() < self.workers:
            short = [t for t in share if len(t.active()) < share[t]]
            if not short:
                break
            t = max(short, key=lambda t: share[t] - len(t.active()))
            self.procs.append(t.start_worker())

    def begin(self, t: Target) -> None:
        t.state = "running"
        t.runs += 1
        self.rebalance_at = 0.0
        t.stop_reason = None
        sanitizer = "AddressSanitizer" if t.sanitizer == "address" else "no sanitizer"
        self.log(f"{t.name}: fuzzing ({sanitizer}, {BUDGET_H[t.name]} CPU-h budget, "
                 f"{t.cpu_s / 3600:.2f} used)")

    def guarded(self, step: str, fn, *args) -> None:
        """Runs one step of the poll; a failure is logged (its traceback once a minute) and the
        run goes on, the step tried again at the next poll."""
        try:
            fn(*args)
        except Exception as e:
            self.log(f"run: {step} failed, going on: {e!r}")
            if now() - self.failures.get(step, 0) >= 60:
                self.failures[step] = now()
                self.log("".join(traceback.format_exception(e)).rstrip())

    def reap(self) -> None:
        while True:
            try:
                pid, status, usage = os.wait4(-1, os.WNOHANG)
            except ChildProcessError:
                return
            if pid == 0:
                return
            p = next((p for p in self.procs if p.pid == pid), None)
            if p is None:
                continue
            self.procs.remove(p)
            self.guarded(f"the end of {p.target.name}'s {p.role} {p.pid}", self.ended, p, status, usage)

    def ended(self, p: Process, status: int, usage) -> None:
        p.read()
        cpu = usage.ru_utime + usage.ru_stime
        t = p.target
        if p.role == "merge":
            t.prep_cpu_s += cpu
            code = os.waitstatus_to_exitcode(status)
            if p.stopping:
                t.state = "waiting"
            elif code != 0:
                self.finish(t, "error", f"the merge failed (exit {code}), see {p.log}")
            else:
                t.seeds_fingerprint = t.fingerprint
                self.begin(t)
            return
        t.cpu_s += cpu
        t.execs += p.final_execs if p.final_execs is not None else p.execs
        self.worker_ended(p, status)

    def worker_ended(self, p: Process, status: int) -> None:
        t = p.target
        for a in p.artifacts:
            self.finding(t, Path(a.decode()), p.log)
        if p.stopping or t.state != "running":
            return
        code = os.waitstatus_to_exitcode(status)
        if not p.artifacts and code != 0 and now() - p.started < FAILED_START_S:
            t.failed_starts += 1
            if t.failed_starts >= 3:
                self.finish(t, "error", f"workers exit at once (exit {code}), see {p.log}")
        else:
            t.failed_starts = 0
        if t.run_findings >= self.args.findings:
            self.finish(t, "findings", f"{t.run_findings} failing inputs")

    def finding(self, t: Target, artifact: Path, log: Path) -> None:
        try:
            text = log.read_bytes()[-200_000:]
        except OSError:
            text = b""
        kind = artifact.name.split("-", 1)[0]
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
        signature = f"{kind}: {where.decode(errors='replace')}"
        t.run_findings += 1
        known = any(f["signature"] == signature for f in t.findings)
        entry = {"time": stamp(), "kind": kind, "signature": signature, "artifact": str(artifact), "log": str(log)}
        if not known and artifact.is_file():
            dest = t.regressions / artifact.name
            try:
                t.regressions.mkdir(parents=True, exist_ok=True)
                shutil.copy2(artifact, dest)
                entry["reproducer"] = shown(dest)
            except OSError as e:
                self.log(f"{t.name}: copying {artifact} to {shown(dest)}: {e}")
        t.findings.append(entry)
        self.log(f"{t.name}: FOUND {signature}: {entry.get('reproducer', artifact)} (log {shown(log)})")

    def finish(self, t: Target, reason: str, why: str) -> None:
        if t.state in ("done", "stopping"):
            return
        if t.running_since:
            t.wall_s += now() - t.running_since
            t.running_since = None
        t.state = "stopping" if any(p.target is t for p in self.procs) else "done"
        t.stop_reason = reason
        self.rebalance_at = 0.0
        for p in self.procs:
            if p.target is t:
                p.stop()
        self.log(f"{t.name}: stops: {reason}: {why}")

    def check(self) -> None:
        stall_s = self.args.stall * 60
        for t in self.targets:
            if t.state == "stopping" and not any(p.target is t for p in self.procs):
                t.state = "done"
                self.log(f"{t.name}: done, {self.line(t)}")
            if t.state != "running" or t.running_since is None:
                continue
            cpu = t.live_cpu_s()
            if cpu >= t.budget_s:
                self.finish(t, "budget", f"{cpu / 3600:.2f} CPU-h used")
            elif now() - t.last_new >= stall_s:
                self.finish(t, "stall", f"no new edge for {self.args.stall:g} min, {t.edges} edges")
            elif self.args.time and now() - t.running_since >= self.args.time:
                self.finish(t, "time", f"{self.args.time} s of fuzzing")

    def line(self, t: Target) -> str:
        j = t.to_json()
        return (f"{j['stop'] or t.state}, {j['cpu_s'] / 3600:.2f} CPU-h, {j['execs']} execs ({j['execs_per_cpu_s']}/s a "
                f"worker), {j['edges']} edges, {j['features']} features, corpus {j['corpus_files']} files, "
                f"{len(j['findings'])} findings")

    def save(self) -> None:
        targets = dict(self.saved)
        targets.update({t.name: t.to_json() for t in self.targets})
        data = {
            "updated": stamp(), "started": stamp(self.started), "versions": self.versions,
            "workers": self.workers, "memory_mb": self.args.memory, "rss_limit_mb": self.rss_mb,
            "stall_min": self.args.stall, "time_s": self.args.time, "targets": targets,
        }
        tmp = self.results.with_suffix(".tmp")
        tmp.write_text(json.dumps(data, indent=1) + "\n")
        os.replace(tmp, self.results)
        (self.dir / "results.txt").write_text(self.table(targets, data))

    def table(self, targets: dict, data: dict) -> str:
        rows = [("target", "san", "stop", "CPU-h", "budget", "execs", "exec/s/w", "edges", "features", "corpus",
                 "findings")]
        for name, j in sorted(targets.items(), key=lambda kv: list(BUDGET_H).index(kv[0])):
            rows.append((name, "asan" if j["sanitizer"] == "address" else "-", j["stop"] or j["state"],
                         f"{j['cpu_s'] / 3600:.2f}", str(j["budget_cpu_h"]), str(j["execs"]),
                         str(j["execs_per_cpu_s"]), str(j["edges"]), str(j["features"]),
                         f"{j['corpus_files']} ({j['corpus_bytes'] >> 10} KiB)", str(len(j["findings"]))))
        widths = [max(len(r[i]) for r in rows) for i in range(len(rows[0]))]
        lines = ["  ".join(c.ljust(w) for c, w in zip(r, widths)).rstrip() for r in rows]
        v = data["versions"]
        lines.append("")
        lines.append(f"{data['workers']} workers, {data['memory_mb']} MB ({data['rss_limit_mb']} MB a worker), stall "
                     f"{data['stall_min']:g} min; updated {data['updated']}")
        lines += [f"{k}: {v[k]}" for k in v]
        for name, j in targets.items():
            for f in j["findings"]:
                lines.append(f"{name}: {f['signature']}: {f.get('reproducer', f['artifact'])}")
        return "\n".join(lines) + "\n"

    def status(self) -> None:
        for t in self.targets:
            if t.state in ("running", "preparing"):
                self.log(f"{t.name}: {len(t.workers())} workers, {self.line(t)}")

    def kill_stuck(self) -> None:
        """Kills each process that has not exited STOP_GRACE_S after it was told to stop."""
        for p in list(self.procs):
            if p.stopping and not p.killed and now() - p.stopped_at >= STOP_GRACE_S:
                self.log(f"{p.target.name}: {p.role} {p.pid} did not exit {STOP_GRACE_S} s after its stop: SIGKILL")
                p.kill()

    def interrupt(self, signum, _frame) -> None:
        if not self.interrupted:
            self.interrupted = True
            self.log(f"run: {signal.Signals(signum).name}: stopping every worker")
            for p in self.procs:
                p.stop()

    def main(self) -> int:
        signal.signal(signal.SIGHUP, signal.SIG_IGN)
        signal.signal(signal.SIGINT, self.interrupt)
        signal.signal(signal.SIGTERM, self.interrupt)
        self.log(f"run: {' '.join(t.name for t in self.targets)} on {self.workers} workers, {self.args.memory} MB "
                 f"({self.rss_mb} MB a worker)")
        for t in self.targets:
            if t.state == "done":
                self.log(f"{t.name}: done in an earlier run ({t.stop_reason}); --again to start it over")
        if not self.seeds.is_dir():
            self.log(f"run: no {self.seeds}: the targets start from their committed seeds (fuzz/seeds.py builds more)")
        self.build()
        self.save()
        last_save = last_status = now()
        while True:
            self.guarded("reaping", self.reap)
            for p in list(self.procs):
                self.guarded(f"reading {shown(p.log)}", p.poll)
            self.guarded("checking the stop rules", self.check)
            self.guarded("starting processes", self.fill)
            self.guarded("killing processes that did not stop", self.kill_stuck)
            if not self.procs and (self.interrupted or all(t.state == "done" for t in self.targets)):
                break
            if now() - last_save >= SAVE_S:
                self.guarded("saving the results", self.save)
                last_save = now()
            if now() - last_status >= STATUS_S:
                self.guarded("the status", self.status)
                last_status = now()
            time.sleep(POLL_S)
        for t in self.targets:
            if t.state == "running":
                if t.running_since:
                    t.wall_s += now() - t.running_since
                    t.running_since = None
                t.stop_reason = "interrupted"
            t.state = {"running": "waiting", "preparing": "waiting", "stopping": "done"}.get(t.state, t.state)
        self.guarded("saving the results", self.save)
        try:
            print("\n" + (self.dir / "results.txt").read_text(), end="", flush=True)
        except OSError:
            pass
        self.log(f"run: results in {self.results}")
        return 130 if self.interrupted else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("targets", nargs="*", help="default: every target, in this order: " + " ".join(BUDGET_H))
    ap.add_argument("--workers", type=int, default=len(os.sched_getaffinity(0)), help="default: the CPUs (nproc)")
    ap.add_argument("--memory", type=int, default=mem_available_mb() * 8 // 10,
                    help="MB for all workers together (default: 80%% of MemAvailable)")
    ap.add_argument("--stall", type=float, default=15, help="minutes without a new edge that stop a target (15)")
    ap.add_argument("--time", type=int, help="seconds of fuzzing after which a target stops (a smoke run)")
    ap.add_argument("--findings", type=int, default=5, help="failing inputs that stop a target (5)")
    ap.add_argument("--timeout", type=int, default=30, help="libFuzzer's -timeout, seconds an input may take (30)")
    ap.add_argument("--again", action="store_true", help="start the targets over: forget their earlier runs")
    ap.add_argument("--dir", type=Path, default=REPO / ".scratch" / "fuzz", help="results, logs, binaries")
    ap.add_argument("--corpus", type=Path, default=FUZZ / "corpus", help="the corpora, one directory a target (fuzz/corpus)")
    ap.add_argument("--target-dir", type=Path, default=FUZZ / "target", help="cargo's build directory (fuzz/target)")
    ap.add_argument("--seeds", type=Path, default=REPO / ".scratch" / "fuzz" / "seeds", help="fuzz/seeds.py's output")
    args = ap.parse_args()
    args.targets = args.targets or list(BUDGET_H)
    unknown = [t for t in args.targets if t not in BUDGET_H]
    if unknown:
        ap.error(f"unknown targets: {' '.join(unknown)}")
    if len(set(args.targets)) != len(args.targets):
        ap.error("a target listed twice")
    if args.workers < 1:
        ap.error("--workers must be at least 1")
    return Runner(args).main()


if __name__ == "__main__":
    sys.exit(main())

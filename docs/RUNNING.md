# How to run things

## Builds, tests and checks

```
cargo build -p dredgr-server                 # dev build: for work and rig checks, unless timing matters
cargo nextest run -p <crate> <name>          # targeted tests while working
tools/check.sh --quick                       # a change's check: after committing, before pushing
tools/check.sh                               # the full check (tests, doc tests, clippy, tools/g3.sh size); before a release
REPLAY_ONLY=<tracker> cargo test -p xtask compare_native::replay   # replay one native tracker
```

`--quick` covers the crates changed since `origin/<branch>`, their dependents and changed
scripts; logs in `.scratch/`. `cargo test --release` only with the full benchmark run. Replays:
`REPLAY_THREADS=n`, `SERIAL=1`. `target/debug/incremental` grows fast: delete its day-old folders.

`cargo xt <task>` builds xtask fast (no LTO): for tasks that time nothing (`compare`, `login`,
`corpus`, `defs`, `arr`, `soak status|stop|report|log`, `package <binary>`).
`cargo xtask <task>` is the release build, required by the timed tasks (`bench`, `baseline`,
`ab`, `floor`, `floor-ab`, `decode`, `pgo`, `package`, `soak run|start|--short`, `arr bench`).

**Other systems**: targets and linkers are in `.cargo/config.toml`; a new machine needs
`gcc-aarch64-linux-gnu gcc-arm-linux-gnueabihf zig qemu-user`, the `rustup` targets and
cargo-nextest. Test with `cargo nextest run --workspace --exclude xtask --lib --bins --tests
--target <triple>`: arm under qemu, best with `--cargo-profile emulated` (optimised, the checks
kept; `the_learned_limit_cuts_a_hung_answer` fails there only),
Windows under Wine (`WINEPREFIX=$PWD/.rig/wine CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine64`;
`rig/in.sh rig/wine.sh <exe>` runs it). macOS: clippy only here (`CC_aarch64_apple_darwin=$PWD/tools/cc-macos`).

## The rig

```
rig/fetch.sh [all|prowlarr|jackett|arr|definitions|html5lib-tests|prowlarr-src]   # pinned downloads into vendor/
rig/fetch.sh mylar|lazylibrarian             # a Python app, its pinned wheels and CPython (not in `all`)
rig/ns.sh up|down|status                     # the isolated namespace (loopback only)
rig/in.sh <command>                          # run a command inside it
rig/in.sh cargo xt pyapps                    # check the fetched Python apps start and answer their key
cargo build --release -p dredgr-mock         # the mock is always the release build
target/debug/dredgr --config dredgr.json     # the server, only inside the rig
```

Prowlarr, the apps and dredgr under test run only in the namespace: Prowlarr contacts a site as
soon as an indexer is added. Tasks take the server from `DREDGR_BIN`. Settings also work as
`DREDGR_<KEY>` or `--<key>`; log in `<data_dir>/logs/dredgr.txt`. Never wait over 10 min in real
time: use the stepped clock (`rig::Clock`) or the command API; never sleep in loops.

## Recordings and replays

Each `compare` task records Prowlarr into `verify/golden/`; `cargo test -p xtask` replays it.
A tracker Prowlarr lacks is recorded against Jackett instead (`compare jackett`, its list in
`xtask/src/compare_jackett.rs`), compared by what the user gets rather than by the feed's shape;
TorrentsCSV is recorded against both, the check that Jackett's recording agrees with Prowlarr's.
`verify/golden/`, `coverage/` and `docs/COVERAGE.md` come only from these runs, never by hand.

```
cargo xt compare [<topic>]                   # engine and feeds, or one topic (list in xtask/src/main.rs)
cargo xt compare limits|ladder|proxy|newznab|redirect|options|api|tags|test|backuproutes|vip|webhook|sync|syncmore|syncbooks|backup|arrversion|barepaths|webhookgrab [--scenario <file>]  # a topic run from the scenario stored in its golden, or from <file>
cargo xt compare appdown closed|refused|error [--scenario <file>]  # the same, for one way Sonarr is down
cargo xt compare native [<tracker>...]       # native trackers; unchanged digests are skipped
cargo xt compare jackett [<tracker>...]      # native trackers against Jackett (for those Prowlarr lacks)
cargo xt compare native --fill-cases [<tracker>...]  # store the table and site models in unchanged goldens, no run (also jackett)
cargo xt login [names]                       # login scenarios through Prowlarr, then dredgr
cargo xt corpus                              # every upstream definition; also rewrites coverage/
cargo xt defs                                # strict loader over all upstream definitions
cargo xt golden-summary <tracker> [--json]   # a tracker's recordings in short: steps, items, fields, differences
cargo xt feeds                               # rewrite verify/feeds/, verify/requests/ and verify/answers/ after an intended change in what dredgr sends
cargo xt cover <crates>                      # covered code regions of those crates (e.g. dredgr-server dredgr-engine dredgr-native) to .rig/cover/<commit>.tsv
cargo xt cover --compare <a> <b>             # regions covered at a and not at b (commits or files)
cargo xt arr [bench|grabfail [dredgr]]      # real *arr apps (need sqlite3)
```

`cover` is the gate for a change that removes or moves tests: it builds the tests of the crates and
of xtask with `-C instrument-coverage` in `.rig/cover-target` (needs `rustup component add
llvm-tools`), runs them with every golden replay, and keeps the regions of non-test code that ran.
Run it at the parent and at the change (a few regions of timing-dependent code, such as the app health check, differ between two runs of the same commit), then `--compare parent change`; a listed region lost its
cover. A test cut also gets a mutation screen: `cargo install cargo-mutants` (a dev tool, not a
dependency), then `cargo mutants --file <path> --timeout 120 -- <test filter>`, at most 20 min per
module, at the parent and at the change.

Cases run in parallel (`RECORD_THREADS=n`, `SERIAL=1`). `COMPARE_ONLY=a,b`, `CORPUS_ONLY=a,b`:
only those, nothing written. `CORPUS_FRESH=1`: reuse nothing. `NATIVE_FRESH=1`: record an
unchanged tracker. Never two native recordings at once.

## Benches

Results go to the bench log, `log.jsonl` in `$DREDGR_BENCH_DIR` (default `bench/`, which git
ignores: results measured on one machine are not part of the repo); each run prints the path it
appended to. It is append-only: a `{"run": ...}` line, then its rows. Read it with jq, e.g.
`jq -c 'select(.id == "B2") | [.date, .system, .p50, .p99]' "${DREDGR_BENCH_DIR:-bench}/log.jsonl"`.
Without a log, a bench has no earlier run or Prowlarr column to compare with: run
`cargo xtask bench prowlarr` once. Run nothing else CPU-heavy meanwhile: a row with
`others_cores` above 0.1 is not evidence. Targets: `docs/TARGETS.md`.

```
cargo xtask bench [<scenario>]               # all (about 5 min) or one: a2 a3 b b3 b6 b7 b8 b9 c2 d1 d5 d6 d7 d8 d8t d8v d9 e f2 h1 h1dl public px s tls z
cargo xtask bench prowlarr|<scenario>-prowlarr   # Prowlarr (not b, d1, s); only after a pin change or a new scenario
cargo xtask bench public-jackett|public-jackett-nocache   # Jackett, its result cache as shipped or off; as rarely
cargo xtask baseline [startup]               # Prowlarr and dredgr, about 12 min
cargo xtask ab A B [b|b3|b6|b7|b8|b9|d1|h1|s|quiet]   # two dredgr binaries, alternating
cargo xtask bench --ab <rev A> <rev B> [<scenario>] [--rounds N]   # two revisions, whole benches A,B,A,B
cargo xtask floor | floor-ab A B | decode    # local per-stage costs, no rig
```

`bench` runs `target/release/dredgr` as it is (build it first) or `DREDGR_BIN`; `BENCH_NO_LOG=1`
prints rows without appending. Each row shows the requests the bench client had answered, its
errors and the kB received (`work` in the log), so a fast row that did no work stands out.
`bench --ab` builds both revisions in `.scratch/ab/` (`CARGO_BUILD_JOBS=4` unless set), runs
`bench <scenario>` (default `b`) for each in turn, 5 rounds by default, and prints per row the
median and range of the rounds' p50, errors and work per side, and "no measurable difference"
when the gap between the medians is within the larger range; its rounds are kept under
`ab/` in the bench directory, not in the log. `bench --ab --pgo` compares the profile-guided
builds instead, built from each revision's worktree through `pgo`'s cache; `--pgo-b` only B's,
so one commit's release and profile-guided builds can be compared. Hardware counters need `sudo sysctl kernel.perf_event_paranoid=2`.
Profiling: the `floor` example; usage in its head.
arm64 hardware: `gh workflow run arm64-bench.yml` runs every scenario, `decode` and `floor` on
GitHub's arm64 runner (`-f mode=ab -f rev_a=<rev> -f rev_b=<rev> [-f scenario=<s>]`: `bench --ab`
there; `-f mode=pgo-ab [-f rev_a=<rev>]`: `bench --ab --pgo-b`, trained on the runner); the log
comes back as an artifact. A shared runner is noisy: rough numbers, not the log's.

**Full benchmark run**, before a release. Set `CARGO_BUILD_JOBS=4` for every command, or
fat-LTO builds run out of memory. Bench the PGO build: the plain one reads 10 to 17% slower.
The glibc PGO build needs `llvm-tools` (`rustup component add llvm-tools`) and `perf` with
`kernel.perf_event_paranoid` at most 2: it traces the start-up's page faults to lay its code out.
Compare with the previous release's runs in the bench log. A clean tree's PGO build is kept in
`target/pgo/cache/<commit>-<set>-<target>-<toolchain>/` and taken from there when built again
(`--rebuild` builds anyway); a tree with uncommitted changes is always built. Training is not
deterministic: two PGO builds of one commit differ by up to the build-to-build range in
`docs/TARGETS.md`, so a same-commit comparison reuses the cached binary.
```
cargo xtask pgo [--rebuild]                  # PGO build: target/pgo/use/release/dredgr
DREDGR_BIN=$PWD/target/pgo/use/release/dredgr cargo xtask bench      # twice; then c2, b3, tls, z once
cargo test --release -j 4
```

## Soak

```
RIG_NS=soak rig/ns.sh up                     # its own namespace
cargo xtask soak --short [minutes]           # the release soak: 30 min, memory judged by its rate
cargo xtask soak run|start                   # foreground (SOAK_MINUTES, 45) or detached (360)
cargo xt soak status|stop|report|log         # files in .rig/soak/; `log` writes rows to the bench log
```
No benches while a soak runs. Timed xtasks hold `.rig/quiet.lock`; the soak idles meanwhile.

The short soak runs for every release: unexpected answers, file handles and threads as in the
long one, and quiet memory may grow only as fast as earlier soaks did from minute 10 on (it
catches large leaks). The long soak (`soak start`, 6 h or more) runs before a major version: only
it judges memory after an hour's warm-up, small enough to catch a leak of 100 bytes an answer.

## Releases

Before tagging: the short soak (`cargo xtask soak --short`); before a major version, the long
soak too (see Soak).

```
cargo xtask package [musl]                   # PGO package of a clean tree into target/package/
cargo xt package <target triple|binary>      # other systems, or a build already made
tools/release/tags.sh --test                 # the tag rules
tools/release/nas-check.sh dredgr:check image|unraid|truenas   # check a locally built image, the NAS templates
git tag -a vX.Y -m "<release notes>" && git push origin vX.Y   # after setting Cargo.toml's version
```

`.github/workflows/release.yml` builds, tests and publishes a pushed tag; a tag that differs from
`Cargo.toml` stops it. Run by hand on a branch, it checks everything and publishes nothing; run
by hand on `main` before tagging, it also leaves the dependencies' builds in the cache the tag's
run starts from, and the tag's run takes the macOS arm64 archive of a passed run of the same
commit instead of building it again.

## Upstream watch

`.github/workflows/upstream.yml` compares upstream with `tools/upstream/baseline` every day and
opens (or updates) an issue for each difference: a new schema version, a definition dredgr does
not load, a native tracker added or removed in Prowlarr or Jackett, commits touching a native
tracker dredgr has too, a change to Prowlarr/Indexers' blocklist, a new release of an app pinned in
`rig/pins.env`, a definitions pin over two weeks old, a RustSec advisory affecting a crate version
in `Cargo.lock` (looked up through OSV's API). The commit that deals with an issue changes what
the issue names: the baseline's lines, or for an advisory the locked crate. Locally (GitHub,
GitLab and OSV only, no tracker):

```
tools/upstream/test.sh                       # the comparing and filing, offline
tools/upstream/watch.sh run --dry-run        # what a run would open or update
tools/upstream/watch.sh state <dir> && tools/upstream/watch.sh baseline <dir>   # a whole new baseline
```

## Scratch files

Never put scratch in `/tmp` (often a tmpfs in RAM). Use `.scratch/` (gitignored, on disk) for
worktrees, binary copies, perf data and logs, and `TMPDIR=$PWD/.scratch/tmp` for tools. What must
outlast a run goes in `.rig/`. A test that leaves a folder in `TMPDIR` is a bug.

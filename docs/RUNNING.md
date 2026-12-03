# How to run things

Moved here from `docs/PROGRESS.md` (D-170); grep it for the command you need.

## Builds, tests and checks (D-170)

- **A step's check is `tools/check.sh --quick`** (D-344), after committing, before pushing: the
  dev tests (nextest) and clippy (-D warnings) of the workspace crates changed since the base
  (default `origin/<current branch>`) and of the crates depending on them, shellcheck of changed
  `.sh` files; the native goldens and `verify/EXPLAINED.toml` count as xtask, `docs/user/` as
  dredgr-server, other goldens, `coverage/`, `rig/` and Cargo files as the whole workspace. No
  doc tests, no G3. A pass on a clean tree stamps `.rig/check/quick` (tree and toolchain key, the
  crates tested); `tools/loop.sh` runs `tools/check.sh --quick-stamped <HEAD before the step>`
  and skips its own `--quick` run when the stamp covers the step. Logs `.scratch/quick.*`.
  **While working, run only targeted tests**: `cargo nextest run -p <crate> <name>`
  (cargo-nextest 0.9.152 in ~/.cargo/bin); `cargo test --release` only at the MB.
- **The full check, `tools/check.sh`** (D-252), only when the owner asks for one (D-426; not in a final pass): `cargo
  nextest run --workspace`, `cargo test --workspace --doc`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `tools/g3.sh`; `cargo test --workspace` where nextest is not
  installed; TMPDIR `.scratch/tmp`; logs in `.scratch/check.*`; stamps `.rig/check/stamp` (the
  quick check counts it as covering everything). The whole dev suite takes about 1 min (59 s,
  D-252).
- **Native replays** (`compare_native::replay`) run their groups in 16 lanes at once
  (`REPLAY_THREADS=n`, `SERIAL=1` one at a time; `REPLAY_ONLY=<tracker>` one tracker).
- **G3 only when the owner asks** (D-426; the full `tools/check.sh` runs it): `tools/g3.sh` (release build, stripped, compared with the
  size recorded for HEAD or the nearest earlier commit in `.rig/g3/<sha>`; with uncommitted
  changes it compares and records nothing; the final pass runs it on the committed tree). No per-change size builds unless a dependency is added; no `git stash` builds of the old
  version (the record is the old version).
- **MB (milestone bench, final pass)**: every command with `CARGO_BUILD_JOBS=4` in the
  environment (at most 4 fat-LTO rustc at once, D-434; cargo and the builds xtask starts read it:
  four took 6.7 GB in `cargo test --release`, D-381; the bench machine has 8 vCPU and 12 GiB plus 4 GiB swap).
  `cargo xtask pgo`, then
  `DREDGR_BIN=$PWD/target/pgo/use/release/dredgr cargo xtask bench` twice, `bench c2`, `bench
  b3`, `bench tls` and `bench z` once (the same `DREDGR_BIN`, the build as shipped: the plain build
  reads 10 to 17% slower, D-389; `bench a3` on a stripped copy of it in `.scratch/`, D-234 (2)),
  `cargo test --release -j 4`; compare with `bench/TABLE.md` and refresh it.
  Every other release build of the final pass the same way: `tools/g3.sh` builds with `-j 4`
  itself, `CARGO_BUILD_JOBS=4 cargo xtask soak start`.
  Prowlarr's column is reused from `bench/LOG.md` while its pin and the scenario are unchanged;
  a new scenario gets `cargo xtask bench <row>` and `<row>-prowlarr`. `bench` runs
  `target/release/dredgr` as it is: build it first.
- **xtask has two builds.** `cargo xt <task>` (profile `tool`: no LTO, 16 units, incremental; a
  server change relinks in ~4 s instead of ~72 s) for every task that times nothing: `soak
  status|stop|report`, `compare`, `login`, `corpus`, `defs`, `arr`, `entities`, `lines`.
  `cargo xtask <task>` (release, fat LTO) for the timed ones, which refuse any other build:
  `baseline`, `bench`, `ab`, `floor`, `floor-ab`, `decode`, `pgo`, `soak run|start`, `arr bench`.
- **Other systems** (D-305, D-307): x86_64 musl (`musl-gcc`), arm64 glibc
  (`gcc-aarch64-linux-gnu`) and arm64 musl (zig as the C compiler, `tools/cc-aarch64-musl`); the
  Rust targets are installed, linkers and runners in `.cargo/config.toml`, arm64 run by
  `qemu-aarch64` (`qemu-user`). Tests: `cargo nextest run --workspace --exclude xtask --lib
  --bins --tests --target aarch64-unknown-linux-gnu` (or `-musl`; ~5 min under qemu; xtask and
  the profiling examples are x86_64 tools). Under qemu one test fails,
  `transport::tests::the_learned_limit_cuts_a_hung_answer`: the first loopback answer takes ~44
  ms (code translated on first run), so the learned limit exceeds the test's 250 ms floor;
  everything else passes. Packages: `cargo xt
  package aarch64-unknown-linux-gnu|-musl` (clean tree; plain release build, not PGO) or `cargo
  xt package <binary>`; `SHA256SUMS` lists every system's archives of the same commit.
  The musl builds run on mimalloc, its arenas committed as used (`CFLAGS_*_musl` in
  `.cargo/config.toml`), and on x86_64 on `mem.rs`'s `memcpy` and `memmove` (D-310).
  32-bit ARM (V13-a, D-437): `armv7-unknown-linux-gnueabihf` (Ubuntu's
  `gcc-arm-linux-gnueabihf`) and `-musleabihf` (zig, `tools/cc-armv7-musl`), run by `qemu-arm`;
  the same nextest line with `--target armv7-unknown-linux-gnueabihf` (or `-musleabihf`).
  Packages (D-440): `cargo xt package armv7-unknown-linux-gnueabihf|-musleabihf`, archives
  `...-armv7-linux-gnueabihf` and `...-armv7-linux-musleabihf`, started in the rig by `qemu-arm`.
  A new machine (D-C1, a second machine): `sudo apt-get install gcc-aarch64-linux-gnu
  gcc-arm-linux-gnueabihf zig qemu-user` (Ubuntu's zig 0.14 serves), `rustup target add
  aarch64-unknown-linux-gnu aarch64-unknown-linux-musl armv7-unknown-linux-gnueabihf
  armv7-unknown-linux-musleabihf x86_64-unknown-linux-musl`, `cargo install --locked
  cargo-nextest`. If `archive.ubuntu.com` hangs (it did on the bench machine, 2026-11-30): `apt-get install
  --print-uris -qq <pkg>` lists the files and their checksums from the signed index; fetch them
  from `de.archive.ubuntu.com`, check the sums, `sudo dpkg -i` them.
  Windows (V13-b, D-442): `x86_64-pc-windows-gnu` (`rustup target add`; Ubuntu's
  `gcc-mingw-w64-x86-64-posix mingw-w64-x86-64-dev wine64`), `cargo build --release -p
  dredgr-server --target x86_64-pc-windows-gnu`; the binary imports only Windows' own DLLs.
  `rig/in.sh rig/wine.sh <dredgr.exe>` starts it under Wine (prefix `.rig/wine`) on `C:\` and on
  a `Z:` path: `/ping`, the key, a mock indexer's search, a restore, Ctrl-C; then as a service
  through Wine's `sc.exe` (D-444; a debug `.exe` does). Ubuntu's `wineserver` is not on PATH
  (`/usr/lib/x86_64-linux-gnu/wine/wineserver`); the script keeps it persistent (`-p`), else
  Wine's `services.exe` and the service end with the last other Wine process. Examples are
  Linux-only.
  Tests under Wine (D-443; ~1.5 min once built): `WINEPREFIX=$PWD/.rig/wine WINEDEBUG=-all
  CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine64 cargo nextest run --workspace --exclude xtask --lib --bins --tests --target
  x86_64-pc-windows-gnu`; Wine enforces Windows' share modes, not its 260-character limit.
  Package (D-445): `cargo xt package x86_64-pc-windows-gnu` (a clean tree; also `zip`), the zip
  `...-x86_64-windows.zip` and `.debug.zip`, started by `rig/wine.sh`.
  macOS (V13-c, D-447): the bench machine checks only, nothing runs here (the tests on the release
  workflow's macOS runners). `rustup target add aarch64-apple-darwin x86_64-apple-darwin`; the C
  by zig through `tools/cc-macos`, given per command (not in `.cargo/config.toml`: on a Mac
  the target's own `cc` builds it): `CC_aarch64_apple_darwin=$PWD/tools/cc-macos
  AR_aarch64_apple_darwin="zig ar" cargo clippy --target aarch64-apple-darwin --workspace
  --exclude xtask --lib --bins --tests` (`x86_64_apple_darwin` the same; ~2 min each); xtask
  too (`-p xtask --all-targets`: it runs `package` on the Macs). No link here: the binary needs
  Apple's SDK (Security, CoreFoundation, libiconv), allowed on Apple hardware only (D-448).
  Package (D-448), on a Mac only: `cargo xt package aarch64-apple-darwin` (or `x86_64-`; needs
  Homebrew's `gnu-tar`), `...-arm64-macos.tar.gz` (`uname -m`'s names) and `.debug.tar.gz` (the
  dSYM); `tools/release/macos-check.sh <archive>` runs install.md's launchd steps.
- **Containers** (D-308): Docker needs root here; `rig/in.sh rig/bare.sh <dredgr binary>` runs
  the binary in a bare root (its C libraries, a CA bundle, one zone file, `/etc/hosts`; no
  shell, `/dev` or `/proc`) as PID 1 under bwrap, with an HTTPS site by name, a search and
  SIGTERM checked (~3 s; `BARE_NO_CERTS=1`: the add must say why it fails). Needs
  `target/release/dredgr-mock`.
- **Disk**: `target/debug/incremental` grows by a session's worth of stale folders (31 GB on
  2026-11-19, the disk at 98%); `find target/debug/incremental -mindepth 1 -maxdepth 1 -type d
  -mmin +1440 -exec rm -rf {} +` frees what no build touched for a day (D-307).
- **End-to-end checks in the rig use the debug server** unless timing matters:
  `DREDGR_BIN=$PWD/target/debug/dredgr` (after `cargo build -p dredgr-server`). The mock is always
  `target/release/dredgr-mock`: `cargo build --release -p dredgr-mock` after a mock change.
- **Recorders run independent cases at once** in one Prowlarr (D-212, D-213): `rig::record_threads`
  (all, at most 32, `RECORD_THREADS=n`; `SERIAL=1` one at a time), each case on its own host and
  site reading its own log (`compare::mock_seq`, `mock_log`; never `DELETE /__mock/log`),
  Prowlarr started by `rig::start_prowlarr_for_cases`; Cardigann cases need their own
  definition copy (Prowlarr shares state per definition).
- **Waiting on Prowlarr or an app**: never more than 10 min in real time in a session (AGENTS.md,
  "Until v1"): the stepped clock (`rig::Clock`, D-171: `start_prowlarr_clocked`, then
  `clock.advance_to(t)`; wall clock only, timers stay real; for long waits only, not the 2 s
  spacing, D-212) or the command API (`GET /api/v1/system/task`
  for intervals, `POST /api/v1/command` to run a task now; `xtask/src/arr.rs` `command` does it
  for Sonarr's RssSync). What still needs real time runs detached, like the soak. A recording is
  started in the background (the harness notifies when it ends) and the session keeps working:
  no sleeping in `until` loops (D-212).
- **The GUI's login** (V11-b3, D-382, D-387): the GUI sets it in Settings > General, "Sign-in"
  (first run: "Set a login" after the key). By hand: `PUT /dredgr/v1/auth` with the API key sets
  the method (`none`, `forms`, `external`), `required`, `allowedHosts`, `trustCgnatIpAddresses`
  and the one user (`{"method": "forms", "username": "me", "password": "..."}`); signed in with
  a cookie it also needs `currentPassword`. `GET /dredgr/v1/auth` says what is set. Locked out
  of the login page: start dredgr with `DREDGR_AUTHENTICATION_METHOD=external` (the GUI asks for
  the API key again), or send `PUT /dredgr/v1/auth` with the key. The feeds and the key never
  need a login. Behind a reverse proxy: `docs/user/install.md` "HTTPS and reverse proxies".
  Time of one check: `cargo run --release -j 4 -p dredgr-server --example login_check`.

## Scratch files (D-200)

- `/tmp` is a 5.9 GB tmpfs in RAM on a 12 GiB machine: never put scratch there. Use `.scratch/` in
  the repo (gitignored, on disk): `mkdir -p .scratch/<name>`; saved builds `cp target/release/dredgr
  .scratch/dredgr-<sha>`; an old commit `git worktree add .scratch/wt-<sha> <sha>` (its build:
  `CARGO_TARGET_DIR=$PWD/.scratch/wt-<sha>/target`); perf data `perf record -o .scratch/...`;
  `tools/fan.py` defaults to `.scratch/fan`; a temporary folder for a tool:
  `TMPDIR=$PWD/.scratch/tmp`. What a later step needs (soak, G3 records, saved baselines) goes in
  `.rig/`.
- `tools/check.sh` (both modes) runs with `TMPDIR=.scratch/tmp` and the tests at a 1,024
  open-file soft limit (D-300; reproduce with `ulimit -Sn 1024`); `tools/loop.sh` after each step (and when it
  stops) empties `.scratch/`, runs `git worktree prune`, and removes from the top level of `/tmp`
  what the step left: entries owned by the user, absent when the step started (inode not in
  `.loop/tmp-before`) and changed since (ctime newer than `.loop/step-start`), except `tmux-*`,
  `.X*`, `.ICE*`. Nothing older,
  nobody else's, nothing below the top level is touched (symlinks removed, not followed).
  `CLEAN_DRY=1 tools/loop.sh` prints what it would remove instead.
- Tests clean up their temporary folders; a leftover after a passing run is a bug: `mkdir -p
  .scratch/tt && TMPDIR=$PWD/.scratch/tt cargo nextest run --workspace && ls -A .scratch/tt`
  (empty).

## Releases (D-C2)

- **Cut a release**: the workspace version in `Cargo.toml` set (`1.2.0` for `v1.2`), committed,
  quick-checked (the final pass; no MB or soak until the owner asks, D-433), then an annotated tag pushed: `git tag -a v1.2 -m
  "<the release notes>" && git push origin v1.2`. `.github/workflows/release.yml` does the rest
  once the repository is public (every job guarded, D-397): arm64 tests, packages and a sanity
  bench on `ubuntu-24.04-arm` (its rows in the job summary), armv7 tests and packages under
  qemu on `ubuntu-24.04` (`tools/release/setup.sh armv7`, D-440), the Windows zip made and run
  under Wine on `ubuntu-24.04` (`setup.sh windows`), then the tests and the zip's `service.ps1`
  (`tools/release/windows-check.ps1`) on `windows-2025` (D-445), the x86_64 profile-guided packages,
  `SHA256SUMS`, provenance, a GitHub Release (the tag's message as its notes) and the image
  `ghcr.io/opusnano/dredgr` (`1.2`, `1`, `latest`; a `-rc.1` tag: that tag only, a pre-release).
  A tag that disagrees with `Cargo.toml` stops it at the first job (`tools/release/tags.sh`).
  Run by hand on a branch (Actions, "Run workflow"), it builds and checks all of it and
  publishes nothing; run by hand on a tag, it publishes that tag: the way to release a tag
  pushed while the repository was private (v1.2), after a branch run has passed.
- **Locally**: `tools/release/tags.sh --test` (the tag rules); the image from packages made
  here: copy `target/package/dredgr-*-linux-musl*.tar.gz` (every system, one commit) and its
  `SHA256SUMS` into a folder, `docker buildx build -f Dockerfile --platform linux/amd64 --load
  -t dredgr:check <folder>`, then `tools/release/image-check.sh dredgr:check` (user 9696,
  `/ping`, `/data` written, a clean stop; on an `--internal` network, nothing reaches out).
  `linux/arm64` and `linux/arm/v7` build the same way with no emulator (the build stage runs on
  the host's platform); running them needs qemu's binfmt.
- **NAS templates** (V12-w, D-C3): `tools/release/nas-check.sh dredgr:check unraid|truenas`
  starts that image as Unraid's template (`packaging/unraid/dredgr.xml`, run as 99:100) and the
  TrueNAS snippet in install.md (`docker compose`, 568:568) run it, after importing the import
  golden's Prowlarr backup into a bind-mounted folder owned so; closed network. A step changing
  either, or the image, runs both.

## Commands

```
tools/loop.sh [steps]        # unattended steps in tmux (default 5), one fresh session each; stops on
                             # STOP, 3 open questions, no commit, a failing quick check (D-116,
                             # D-344); waits out usage limits and reruns the step; ntfy on every
                             # stop or abnormal end, each new question, each wait, settings from
                             # ~/.config/dredgr/ntfy.env, outside the repo (D-117); logs in .loop/
LOOP_BRANCH=ship-c tools/loop.sh 40   # half C on a second machine (D-344, D-426): branch ship-c checked out,
                             # "Next" in docs/PROGRESS-C.md, pushes only origin ship-c; main's
                             # loop waits at `Wait: ship-c` for `Half C: done` there
tools/check.sh --quick       # a step's check (D-344); tools/check.sh: the full one, only when the owner asks (D-426)
rig/fetch.sh                 # pinned Prowlarr + definitions into vendor/ (GitHub only)
cargo build --release
cargo xtask baseline         # about 12 min; appends to bench/LOG.md and bench/log.jsonl
cargo xtask bench            # dredgr only, about 5 min; prints it beside the latest Prowlarr rows
                             # (every `bench` runs target/release/dredgr as it is: build it first)
                             # and each scenario's wall time as it goes; H1 after B2, F2 after F1;
                             # A3 (cold starts) after A1; ends with D5 (429 sites), D6 (200
                             # indexers), D7 (one core) and A2 (500 indexers)
cargo xtask bench d1         # the main start alone, through D2, X, D4 and G2 (about 4 min): B1, B2, D1
                             # in their usual places; D rows give `max_by_burst` and `tail`, B rows
                             # `tail` (the slowest 1% with their stage split, D-412)
cargo xtask bench a2         # only A2, A0-500, G1-500: ten starts with 500 indexers, each of its
                             # own definition (about 16 s; `a2-prowlarr`: Prowlarr, 95 s; D-135);
                             # dredgr also A2-fresh, A0-500-fresh: ten on an empty data dir (D-162)
cargo xtask bench a3         # only A0, A1 (warm) and A3, A3-ping, A3-caps (cold page cache): ten
                             # starts each (about 13 s; `a3-prowlarr`: Prowlarr, 115 s; D-136)
cargo xtask bench d5         # only D5 and D5-date: bursts of 20 to sites answering 429 (about 10 s;
                             # `d5-prowlarr`: Prowlarr, 90 s, its queued requests 2 s apart; D-132)
cargo xtask bench d6         # only D6, G1-200, G2-200 (about 30 s; `d6-prowlarr`: Prowlarr, 80 s)
cargo xtask bench d7         # only D7-B2, D7-D1, D7-D1w: the system alone on one core (about 45 s;
                             # `d7-prowlarr`: Prowlarr, 80 s; D-115)
cargo xtask bench d8         # only D8: five HTTPS sites, four with certificates the system must
                             # refuse (about 60 s; `d8-prowlarr` the same; D-148). The mock always
                             # serves HTTPS on 18443 too (CA in .rig/tls, trusted via SSL_CERT_FILE)
cargo xtask bench d8t        # only D8t: 11 HTTPS sites whose definitions list certificate
                             # thumbprints (about 80 s; `d8t-prowlarr` the same; D-150)
cargo xtask bench d8v-prowlarr  # only D8v: Prowlarr's certificate validation setting, 21 host
                             # kinds x 3 settings, private and public ones through the mock as its
                             # HTTP proxy (about 5.5 min; D-151). `bench d8v`: dredgr's, the 8
                             # direct cases, one start per setting (about 1 min; D-152)
cargo xtask bench d9         # only D9: compressed answers, one site per case (22 cases, about
                             # 2.2 min; `d9-prowlarr` the same; D-153)
cargo xtask bench z          # only the compression rows: B1 and B2 with pages plain, gzip and br
                             # interleaved in every round, D1-z (a fan-out over sites of the three
                             # codings), G2-z (about 5 min; `z-prowlarr` the same; D-155)
cargo xtask decode [iters]   # decoding a compressed bench page: own gzip/zlib/inflate, CRC-32 and
                             # Adler-32 against flate2/miniz_oxide/crc32fast, and brotli; one core,
                             # about 2.2 min; appends L-decode-* rows (D-154), with the heap a decode
                             # takes (D-155), hot and `-disturbed` (branch predictor disturbed before
                             # each decode, as in the server: judge decoders by these, D-156).
                             # By hand: target/release/examples/inflate [iters] [--disturbed]
                             # [--only <decoder>] [--page <page>]; under `perf stat -e
                             # instructions:u,cycles:u,branch-misses:u`, less an `--only Adler`
                             # run, counters per decode (D-157 (4))
cargo xtask bench tls        # only the HTTPS speed rows: B1-tls, B2-tls, B1-tls-resumed, B1-tls-full,
                             # C1-tls, C3-tls on 60 HTTPS sites (about 2.5 min; `tls-prowlarr` the
                             # same; not in the full bench; D-149)
cargo xtask bench c2         # only C2, C2-empty, C2-expired: logins on three login sites (about
                             # 3.7 min; `c2-prowlarr` the same; not in the full bench; D-134;
                             # C2_ONE_DEFINITION=1: one Prowlarr definition for the three)
cargo xtask bench f2         # only F2, paging as the apps page, on a start with 3 JSON and 1 HTML
                             # indexer (about 32 s; `f2-prowlarr`: Prowlarr, 37 s; D-133)
cargo xtask bench b3         # only B3, B3-first, B3-paged, B3-restart: 30 Generic Torznab indexers
                             # (about 65 s; `b3-prowlarr`: Prowlarr, 75 s; D-141)
cargo xtask bench b6         # only B6: 30 native PassThePopcorn indexers of the mock's PTP-style site
                             # (`style` `ptp`, a host each), rounds every 4.5 s (about 80 s;
                             # `b6-prowlarr`: Prowlarr, 85 s; D-242)
cargo xtask bench b7         # only B7: 30 native AvistaZ indexers of the mock's AvistaZ-style site
                             # (`style` `avistaz`, a token login, a host each), each logged in by
                             # one search first, rounds every 6.6 s (about 2 min; `b7-prowlarr`:
                             # Prowlarr, ~14 min, its adds log in and test at 6.1 s spacing; D-316)
cargo xtask bench b8         # only B8: 30 native TorrentDay indexers of the mock's TorrentDay-style
                             # site (`style` `torrentday`, the cookie required, a host each), rounds
                             # every 2.1 s (about 40 s; `b8-prowlarr`: Prowlarr, 45 s; D-318)
cargo xtask bench e          # only E1, E2, E1-hang: one search over 50 indexers through
                             # `/dredgr/v1/search` (E2 as server-sent events, each event timed;
                             # dredgr at its default 95 s deadline; D-256)
cargo xtask bench e-prowlarr # only E1, E1-hang: one search over 50 indexers through Prowlarr's
                             # `/api/v1/search` (about 3.5 min, E1-hang's first search waits 100 s;
                             # D-142). BENCH_NO_LOG=1 on any bench
                             # target: rows printed, not appended (for trying a new scenario)
cargo xtask bench h1         # only H1, grabs of a 50 kB torrent, on a start with 30 JSON indexers
                             # (about 21 s; `h1-prowlarr`: Prowlarr, 31 s; D-118)
cargo xtask bench h1dl       # only H1-dl, grabs through a download block (before, page, selector,
                             # file), 30 indexers (about 85 s; `h1dl-prowlarr`: Prowlarr, 115 s; D-204)
cargo xtask bench px         # only B1-px-direct, -http, -socks5: B1 straight and through the mock's
                             # HTTP and SOCKS5 proxies, interleaved, 90 JSON indexers (about 105 s;
                             # `px-prowlarr`: Prowlarr, 125 s; D-228)
cargo xtask bench s          # only B2-s1..: B2 in windows of 500 one after another on 30 HTML
                             # indexers (S_WINDOWS, 6: about 3.5 min; D-323)
cargo xtask bench b          # dredgr's G1 and B rows only (about 90 s), with stage medians and B0
cargo xtask ab A B [b|b3|b6|b7|b8|d1|h1|quiet]  # two dredgr binaries at once, every scenario alternating (about 4 min;
                             # BENCH_OLD_CONFIG=<part of a binary's path>: that build gets no
                             # `definitions_url` (00c49bf and other builds before it, D-324);
                             # `b3`: B3's rows, ~90 s; `b6`: B6 alone, ~80 s, D-313; `b7`: B7 alone, D-316; `b8`: B8 alone, D-318;
                             # `h1`: H1 alone on 30 JSON indexers, ~25 s, D-320;
                             # `s`: B2 in windows of 500 on 30 HTML indexers, S_AGED (0|1) first
                             # aged by S_AGE (3000) searches, S_WINDOWS (6), ~5 min at 2, D-323;
                             # `b`: G1 and B rows, 90 s; `d1`: G1 and D1 alone, AB_BURSTS bursts each,
                             # default 40, ~2.5 min, D-198; `quiet`: B1-quiet and B2-quiet, the searches
                             # after 110 s quiet (the trim's cost), AB_ROUNDS rounds, default 10, ~19 min,
                             # D-211; B1-quiet's `anon_kb`: RssAnon after each quiet spell, D-322);
                             # one log section each, printed side by side
                             # (about 8.5 min in full; a section's header names the tree's commit, its
                             # note the binary: copy an old commit's build to a name with its sha;
                             # a build older than D7's worker line: D7 not checked, D-197)
BENCH_PROBE=1 cargo xtask bench b   # also dredgr's exact CPU, minor faults and thread wake-ups
                             # per B search, first of round against the rest (D-093; marked in the note)
python3 -I tools/memsample.py record|compare <file>  # RssAnon and RssFile of an `ab` run's two
                             # dredgr processes every 100 ms, side by side per phase (D-319);
                             # tools/malloccount.c: live heap against glibc's arenas, a preload
                             # (build and wrapper in its head); both with BENCH_NO_LOG=1;
                             # tools/bigalloc.c + tools/bigheld.py: the blocks of 16 KiB or more
                             # still held, by allocating stack (D-321). Run the newer build as A
                             # once and as B once: position and thread placement move RSS by MBs
cargo xtask bench prowlarr   # Prowlarr again (only after a pin change, or for a new or changed
                             # scenario: AGENTS.md, D-158); `both` for both
cargo xtask baseline startup # startup rows only, on the last run's data directory
rig/fetch.sh arr             # pinned Sonarr and Radarr into vendor/ (also in `all`)
cargo xt arr                 # real Sonarr and Radarr against dredgr and Prowlarr: Test, RSS sync,
                             # a grab per indexer into a Torrent Blackhole, and a magnet grab with
                             # prefer magnet on, compared (about 2.5 min; D-112, D-119, D-184; needs
                             # `sqlite3`)
cargo xt arr sync            # dredgr's app sync with real Sonarr 4 and Radarr 6, SY-a's 26 steps
                             # through dredgr's API, the apps' entries after each compared with
                             # Prowlarr's golden; the apps' own test of every entry twice (~80 s;
                             # D-179; DREDGR_BIN=$PWD/target/debug/dredgr; record in .rig/run/arr-sync.json)
cargo xt arr syncmore        # the same with real Lidarr and Whisparr, AR-a1's 20 steps against
                             # sync/syncmore.json (D-264; DREDGR_BIN=$PWD/target/debug/dredgr;
                             # record in .rig/run/arr-syncmore.json)
cargo xt arr adopt           # the takeover: Prowlarr syncs real Sonarr 4 (full) and Radarr 6
                             # (add-only) and stops; dredgr on its address adopts the entries (same
                             # ids, values, names; its key), then Test, RSS, search, grabs (~2.5 min;
                             # D-187; DREDGR_BIN=$PWD/target/debug/dredgr; `sqlite3`)
cargo xt arr switch          # the switch, FEATURES' test (IM-c, AC-b3a): Prowlarr with 11 indexers
                             # (Cardigann, login, download block, Generic Torznab and Newznab, native
                             # PTP, HTTP proxy, FlareSolverr) syncs and serves real Sonarr 4 and
                             # Radarr 6 (test, RSS, search, grab every entry; a torrent and an nzb
                             # waiting in a 2 min delay profile), backs up, stops; `dredgr import`,
                             # dredgr on its address with its key; the same through dredgr compared;
                             # the links the apps held from Prowlarr asked (~6 min; D-196, D-268;
                             # DREDGR_BIN=$PWD/target/debug/dredgr; `sqlite3`; record in
                             # .rig/run/arr-switch.json)
cargo xt arr rss             # a Torrent RSS Feed across the switch (TR-c): Prowlarr syncs it to real
                             # Sonarr 4 (with 8000) and not Radarr 6; Sonarr's test, RSS grab and
                             # search; backup, `dredgr import`, dredgr on its address; the same through
                             # dredgr compared, its first sync writing nothing, a deleted entry added
                             # again as Prowlarr's (~1.5 min; D-301; DREDGR_BIN=$PWD/target/debug/dredgr;
                             # `sqlite3`; record in .rig/run/arr-rss.json)
cargo xt arr captcha         # the captcha site across the switch (AC-b3b, AC-b3c): Prowlarr with a
                             # captcha login (answered at add, then in the edit form) serves Sonarr 4
                             # and Radarr 6; backup, `dredgr import` (its session taken); the apps'
                             # turn on that session (no failure, no login); the site ends it; the
                             # turn before the answer (told it fails), `GET`/`POST .../captcha/answer`,
                             # the turn after; each compared with Prowlarr's (~5 min; D-269, D-270;
                             # DREDGR_BIN=$PWD/target/debug/dredgr;
                             # `sqlite3`; record in .rig/run/arr-captcha.json)
cargo xt arr limits          # real Sonarr 4 at an indexer's query limit (2) and grab limit (1) an
                             # hour, through dredgr and Prowlarr, compared: its answers, files and
                             # back-off (~1.5 min; D-186; DREDGR_BIN=$PWD/target/debug/dredgr; `sqlite3`)
cargo xt arr flare           # real Sonarr 4 through dredgr and Prowlarr to a site behind the mock's
                             # bot check, the indexer bound to the mock FlareSolverr: Test, search,
                             # grab, RSS, then the solver failing; compared (~1.5 min; D-224;
                             # DREDGR_BIN=$PWD/target/debug/dredgr; `sqlite3`)
cargo xtask arr bench        # row F3: their searches and RSS syncs timed, both managers alternating,
                             # every answer checked per site (about 11 min; D-113; needs `sqlite3`);
                             # F3_NO_LOG=1: nothing appended, extras printed; F3_TURNS=n: shorter
cargo test -p xtask xml_pages_dry_run -- --ignored --nocapture   # every XML L3 page, locally
cargo xt defs                # strict loader over all upstream definitions, with diagnostics
cargo xt compare          # dredgr's engine and feed writer against Prowlarr on the rig's JSON
                             # and HTML definitions (~4 min); rewrites verify/golden/.../search and .../feed,
                             # which `cargo test` replays. COMPARE_ONLY=a,b: definitions starting with
                             # these, nothing written (COMPARE_DUMP=<dir>: Prowlarr's side and feed per
                             # case); COMPARE_ENC_FIT=1: the encoding probe's `fit` mode (D-122)
cargo xt compare tags     # Prowlarr's tag API (/api/v1/tag, tags on an indexer), ~1 min (D-172);
                             # rewrites verify/golden/.../tags/tags.json, replayed by `cargo test`
cargo xt compare api      # Prowlarr's REST API tier 2 (ping, status, health, indexer list and
                             # status, stats, search, testall), three mock sites (~1 min; D-395);
                             # rewrites verify/golden/.../api/api.json
cargo xt compare barepaths    # Prowlarr's answers to an indexer's bare path (`/<id>`, `/<id>/`,
                             # GET and HEAD), sign-in required or local, with and without a URL
                             # base (~1 to 2 min, D-482); to verify/golden/.../api/barepaths.json,
                             # replayed by `cargo test -p xtask compare_barepaths`
cargo xt compare backuproutes  # Prowlarr's System, Backup routes (list, file, delete, restore;
                             # ~20 s, D-405); rewrites verify/golden/.../api/backups.json
cargo xt compare vip      # Prowlarr's VIP expiry: values taken, health checks at clock points
                             # (~4 min, stepped clock, D-291); rewrites verify/golden/.../vip/vip.json,
                             # replayed by `cargo test` (native::tests::vip_checks_as_prowlarr)
cargo xt compare webhook  # Prowlarr's Webhook notification: test, health events and their end to
                             # three receivers (~6 min, stepped clock, its services through a global
                             # proxy to the mock, D-292); rewrites verify/golden/.../webhook/webhook.json,
                             # replayed by `cargo test` (webhook::tests::prowlarr_events_replayed)
cargo xt compare webhookgrab  # Prowlarr's Webhook `Grab` events: grabs through its download link
                             # (file, failure, magnet, redirect indexer, Cardigann, its own UI) to five
                             # receivers (tags, PUT, health-only, one answering 500), ~1.5 min (D-296);
                             # rewrites verify/golden/.../webhook/grab.json, replayed by `cargo test`
                             # (webhook::tests::prowlarr_grabs_replayed)
cargo xt compare sync     # Prowlarr's app sync into real Sonarr and Radarr, 24 steps, every
                             # request it sends them recorded through a logging proxy (~2.2 min,
                             # D-174); rewrites verify/golden/.../sync/sync.json
cargo xt compare syncmore # the same for Lidarr and Whisparr, 18 steps (~2 min, D-262); rewrites
                             # verify/golden/.../sync/syncmore.json
cargo xt compare arrversion # the app versions Prowlarr syncs: its app test with the real apps'
                             # version header rewritten (Sonarr, Radarr, Lidarr, Whisparr: 45
                             # versions), an add as Sonarr v3 (~2 min, D-180, D-264); rewrites
                             # verify/golden/.../sync/versions.json
cargo xt compare appdown closed|refused|error # Prowlarr with Sonarr down (closed without an
                             # answer, refused, 503) on the stepped clock: syncs, tests, back-off,
                             # health, catch-up, the 6 h schedule (~3.7 min each, D-181); rewrites
                             # verify/golden/.../sync/appdown-<mode>.json
cargo xt compare newznab  # Prowlarr's Generic Torznab and Newznab on 36 mock sites (~3 min,
                             # D-137); rewrites verify/golden/.../newznab. COMPARE_ONLY=a,b: sites
                             # starting with these, nothing written; the summary is printed always
cargo xt compare ladder    # Prowlarr's back-off ladder: failures in a row on two Generic Torznab
                             # sites, each past the last back-off, on the stepped clock (~2 min,
                             # `ladder-stepped.json`; D-171); `grace`: where its 15 min without
                             # climbing ends (~2 min); `long`: the rungs above 3600 s (~2 min);
                             # `real`: D-167's real-time recording (~45 min, grace ~16 min)
python3 -I tools/gen_encodings.py <dump> > crates/dredgr-engine/src/encoding_tables.rs
                             # the encoding tables from a COMPARE_ONLY=dredgrprobeenc
                             # COMPARE_ENC_FIT=1 COMPARE_DUMP=<dump> run (D-122)
target/release/dredgr --config dredgr.json   # the server; only inside the rig (rig/in.sh)
                             # Its log: stdout and <data_dir>/logs/dredgr.txt ("log_level":
                             # "debug" for every request, query and grab; D-260)
                             # Its config sets "definitions_url": "" (no download of the upstream
                             # definitions, D-229), as every rig and bench config does; to try the
                             # download, serve a package.zip from 127.0.0.1 (`python3 -I -m
                             # http.server`) and point definitions_url at it
                             # Without a file: DREDGR_DATA_DIR=d DREDGR_API_KEY=k dredgr --listen
                             # 127.0.0.1:9796 --definitions-url= (each setting DREDGR_<KEY> and
                             # --<key>; a flag over a variable over the file; D-261)
cargo xt corpus           # every upstream definition through Prowlarr and dredgr, links rewritten
                             # to the mock: L0, L1 (caps), L2 (requests, D-104, D-105), L3 (D-106 JSON,
                             # D-107 HTML: a generated page, items compared). Reuses each committed
                             # record whose `inputs` digests match and whose requests the mock, sent
                             # them again, still answers byte-identically (`answers`, D-216; a mock
                             # change re-asks only the definitions it changes; bump the mock's
                             # LOG_FORMAT for a change its log does not show) and asks Prowlarr only
                             # the rest (D-131): nothing to ask ~12 s, a few definitions 1 to 3 min (a login one
                             # ~7 s per case); then also re-asks 8 reused ones and fails, writing
                             # nothing, if they differ (CORPUS_SPOT=n). CORPUS_FRESH=1: reuse nothing
                             # (~14 min; every 10th corpus step, "State"); CORPUS_REASK=a,b: ask those
                             # again. CORPUS_THREADS=n definitions at a time in L2 and L3 (96,
                             # longest recorded chains first; D-217: Prowlarr's CPU bounds it). Rewrites
                             # verify/golden/.../corpus, coverage/definitions.json, docs/COVERAGE.md
                             # (D-103); prints seconds per phase, the slowest L2 definitions and the
                             # cores Prowlarr, the mock, xtask and the machine used in L2 and L3.
                             # CORPUS_ONLY=a,b: those only, nothing written; CORPUS_DUMP=<dir>:
                             # both caps documents and each L2 golden (<id>.search.json);
                             # `cargo test -p xtask login_sites_dry_run -- --ignored --nocapture`:
                             # every login site generated locally, no rig;
                             # `... json_pages_dry_run ...` (`html_pages_dry_run`) every L3 page;
                             # `... grab_pages_dry_run ...` every download block's grab page (D-203);
                             # CORPUS_FROM=<dump dir>: on a CORPUS_DUMP run's records instead
cargo xt compare restart  # Prowlarr's back-off and status across a restart: four Generic
                             # Torznab sites, a stop and start at ~17 min (~23 min; D-169);
                             # replayed by `cargo test -p xtask compare_restart`
cargo xt compare options  # Prowlarr's feed for a Generic Torznab indexer as its options change: prefer
                             # magnet off and on (guids, where each link leads), switched off (caps,
                             # searches, grabs: 410), failing, health (~1.5 min; D-184); to
                             # verify/golden/.../options/feed.json, replayed by `cargo test -p xtask compare_options`
cargo xt compare limits   # Prowlarr at an indexer's query limit and grab limit on the stepped clock:
                             # what counts, the window (an hour, a day), the 429 and its Retry-After,
                             # a restart (~3.2 min; D-185); to verify/golden/.../limits/limits.json,
                             # its rule and dredgr's server (in process, `compare_limits::replay`,
                             # D-186) replayed by `cargo test -p xtask compare_limits`
cargo xt compare grabfail # Prowlarr's answer to 28 failed grabs (statuses, redirects, not a
                             # torrent, closed or refused connections) on Generic Torznab and a
                             # public Cardigann site, its back-off after each (~1 min, cases in
                             # parallel, D-213; `SERIAL=1` ~5 min; D-205); to
                             # verify/golden/.../grab/grabfail.json, the rule checked by `cargo test
                             # -p xtask compare_grabfail` (and replayed through dredgr's server in
                             # process, `compare_grabfail::replay`, D-206)
cargo xt compare proxy    # Prowlarr's indexer proxies (HTTP, SOCKS4, SOCKS5, credentials, down,
                             # refusing, bad credentials) and global proxy (types, bypass list,
                             # local addresses, down; an app's test under it, D-219), played by
                             # the mock (`--proxy-listen`, port
                             # 18200, one proxy per 127.0.21.n; `/__mock/proxylog`, `via` in the
                             # log): which proxy carried each request, the protocol on the wire,
                             # adds, tests, back-off, health (~3.2 min, steps side by
                             # side, D-215; `SERIAL=1` ~5.5 min; D-207); to
                             # verify/golden/.../proxy/proxy.json, the rule checked by `cargo test
                             # -p xtask compare_proxy`
cargo xt compare flare    # Prowlarr's FlareSolverr proxies, played by the mock (`solver.rs`: its
                             # API at 127.0.22.n on port 18100, `/__mock/solvers/<ip>`,
                             # `/__mock/solverlog`; a site's `clearance` puts a bot check in front
                             # of it): which pages make Prowlarr call the solver, what it sends
                             # the solver and the site after, failures, adds, tests, health, an
                             # HTTP proxy and solvers sharing tags, a site's 429 with and without
                             # a solver (cases side by side, ~6 min; D-220, D-223, D-224); to verify/golden/.../flare/flare.json, the rule
                             # checked by `cargo test -p xtask compare_flare` (and replayed through
                             # dredgr's server and API in process, `compare_flare::replay`)
cargo xt compare upstream # Prowlarr's definition refresh: the mock plays indexers.prowlarr.com
                             # behind its global proxy (index, package, single files; two package
                             # versions, a failing source), on the stepped clock: what it asks at
                             # start, on the update command and daily, its folder, its list, when
                             # a running indexer takes a changed file (~5 min; D-230); to
                             # verify/golden/.../upstream/upstream.json, the rule checked by
                             # `cargo test -p xtask compare_upstream`
cargo xt compare presets  # Prowlarr's Generic Newznab and Torznab presets (its schema API), each
                             # site played by the mock at the preset's own host behind its global
                             # proxy: adds with and without a key, caps, six searches, the key rule's
                             # probes (~1 min; D-233); to verify/golden/.../presets/presets.json,
                             # replayed by `cargo test -p xtask compare_presets`
cargo xt compare schema   # Prowlarr's indexer schema with every upstream definition as a custom
                             # one: what it pre-fills at an add (~1 min; D-403); to
                             # verify/golden/.../schema/schema.json, replayed by `cargo test -p xtask
                             # definition_defaults_as_prowlarr`
cargo xt compare legacy   # an indexer at a site's old address (a definition's `legacylinks`,
                             # a native tracker's `legacyUrls`): the hosts its add, search and
                             # details link reach, its address shown and stored, a definition
                             # moved under it, an older native row (~2 min; D-267); to
                             # verify/golden/.../legacy/legacy.json, checked by
                             # `cargo test -p xtask compare_legacy`
cargo xt compare native [<tracker>...] # Prowlarr's native trackers (NT-a1, D-235): per tracker
                             # (a tracker whose API is at another host, M-Team's: its groups at
                             # names, `https://kp.<group>.<tracker>.test/`, the site at `api.`,
                             # over HTTPS through Prowlarr's global proxy, D-332)
                             # a mock model and case table (xtask/src/compare_native/<tracker>.rs),
                             # each group on its own host and indexer, all groups at once (avistaz:
                             # 45 groups, ~80 s; cinemaz, privatehd, exoticaz: 36, ~80 s, D-239; animez: 31, ~80 s, D-240;
                             # ptp: 61, ~35 s, D-241; btn: 76, ~41 s, D-243; hdbits: 101, ~15 s, D-244; beyondhd: 125, ~16 s, D-245; filelist: 122, ~17 s, D-246; iptorrents: 130, ~20 s, D-247; torrentday: 121, ~17 s, D-248; animebytes: 141, ~30 s, D-249; torrentrss: 55, ~15 s, D-297, recorded only until TR-b; nebulance: 126, ~20 s, D-331; mteamtp: 142, ~38 s, D-332, its API at names over HTTPS through the global proxy (the replay too, D-333); greatposterwall: 142, ~53 s, D-334, its login by form or cookie (replayed, D-335); redacted: 153, ~27 s, D-336, its key as `Authorization` (replayed, D-337); orpheus: 170, ~28 s, D-338, its key as `Authorization: token` (replayed with RED's reader, D-339); secretcinema: 167, ~63 s, D-340, GPW's login (replayed on GPW's runs, D-341); dicmusic: 170, ~64 s, D-342, GPW's login or cookie (replayed with the base's parser, D-343); brokenstones: 166, ~64 s, D-347, DICMusic's model without the cookie; libble: 118, ~79 s, D-348, HTML pages, its login's redirects followed; hdtorrents: 139, ~52 s, D-349, HTML pages, a form login (its redirect not followed); speedcd: 131, ~68 s, D-350, a two-step login, its searches' filters in the path (the site's `fallback` route); xspeeds: 126, ~82 s, D-353; bithdtv: 121, ~17 s, D-354; torrentbytes: 144, ~72 s, D-355; revolutiontt: 144, ~90 s, D-356, a login page before the form, its searches' redirects not followed; pixelhd: 110, ~15 s, D-357; scenehd: 125, ~15 s, D-358; bakabt: 129, ~105 s, D-B1; anidex: 104, ~16 s, D-B2; subsplease: 122, D-B3; anidub: 112, ~7 min (every list link's page asked, 2 s apart), D-B5; rutracker: 115, ~63 s, D-B6; toloka: 111, ~69 s, D-B7; knaben: 76, ~385 s (one group after another: its API at a fixed host, `FIXED_API`), D-B8; torrentscsv: 64, ~6 min, D-B9; shazbat: 106, ~2 min, D-B10; nzbindex: 98, ~1 min, D-B11; headphones: 71, ~22 s, D-B12; myanonamouse: 154, ~9 min, D-B13; gazellegames: 136, ~17 s, D-B14; half A's all at once 2,609 groups); to verify/golden/.../native/<tracker>.json and
                             # native/<tracker>/; a tracker whose digest is unchanged is skipped
                             # (NATIVE_FRESH=1 records it anyway; never two runs at once: a second
                             # empties the first's body folder); rule and replay through dredgr in
                             # `cargo test -p xtask compare_native`. Then the clocked groups
                             # (NT-a3, D-238): one after another in a second Prowlarr on the
                             # stepped clock, past its 15 min start window; to
                             # native/<tracker>-clock.json, digest of their own (avistaz: 8 groups,
                             # ptp: 5, btn: 6 in ~3 min, hdbits: 6 in ~2 min, beyondhd: 6 in ~2 min, filelist: 6 in ~2 min, iptorrents: 6 in ~2 min, torrentday: 6 in ~2 min; animebytes: 6 in ~2.5 min; nebulance: 6 in ~2 min; mteamtp: 6 in ~2.5 min; greatposterwall: 6 in ~3 min; redacted: 6 in ~2.5 min; orpheus: 6 in ~2.5 min; secretcinema: 6 in ~3 min; dicmusic: 6 in ~3 min; brokenstones: 6 in ~3 min; libble: 6 in ~4 min; hdtorrents: 6 in ~3 min; speedcd: 6 in ~4 min; xspeeds: 6 in ~4.5 min; bithdtv: 6 in ~2 min; torrentbytes: 6 in ~3.5 min; revolutiontt: 6 in ~4.5 min; pixelhd: 6 in ~2 min; scenehd: 6 in ~2 min; bakabt: 6 in ~3 min; anidex: 5; subsplease: 5; anidub: 7 in ~7 min; rutracker: 6 in ~3.5 min; toloka: 6 in ~3 min; knaben: 5; torrentscsv: 5; shazbat: 7 in ~8.5 min (5.1 s spacing: a long background limit); nzbindex: 6 in ~3 min; headphones: 7 in ~3.5 min; myanonamouse: 6 in ~3 min; gazellegames: 6 in ~2 min; ~47 min half A's). Goldens keep `stored_settings` (FORMAT 2, D-241);
                             # a search step keeps `at`, when it was asked (D-247); the replay sets
                             # dredgr's clock to it (relative dates). `REPLAY_ONLY=<tracker> cargo test
                             # -p xtask compare_native::replay` replays one tracker (~1 min)
cargo xt arr grabfail        # real Sonarr 4 and Radarr 6 straight on mock Torznab sites: which grab
                             # answers (404, 410, 5xx, 429, not a torrent) count as the indexer's
                             # failure (~2 min; D-205); to verify/golden/.../grab/apps.json, checked
                             # by `cargo test -p xtask arr_grabfail`
cargo xt arr grabfail dredgr # the same sites through dredgr (Generic Torznab indexers, one set per
                             # app): the status each app got from dredgr's link, the site asked
                             # once (~2.5 min; D-206; DREDGR_BIN=$PWD/target/debug/dredgr; record in
                             # .rig/run/arr-grabfail-dredgr.json, nothing to verify/)
cargo xt compare backup   # a Prowlarr backup to import: tags, profiles, proxies, a client, a
                             # notification, 11 indexers of every kind, real Sonarr and Radarr
                             # synced, host settings (history days 45, backups every 3 days kept 60 in RigBackups), a grab; its Backup zip and API view to
                             # verify/golden/.../import/ (~60 s, D-188); replayed by `cargo test
                             # -p xtask compare_backup`
cargo xt compare imported # IM-b3, PX-c2: the recorded backup (proxies pointed at the mock's,
                             # TorrentLeech on) restored in Prowlarr and imported by `dredgr
                             # import`; caps, every case's site requests and their proxy per indexer,
                             # the sign-in (D-385)
                             # compared (~4 min, D-194, D-227;
                             # DREDGR_BIN=$PWD/target/debug/dredgr); Prowlarr's side to
                             # verify/golden/.../import/imported.json, replayed by `cargo test -p xtask compare_imported`
cargo xt compare redirect # Prowlarr's per-indexer redirect: Generic Torznab, Newznab, a public and
                             # a login Cardigann indexer, off and on, every grab's answer, Location
                             # and site requests, the schema's defaults, a grab limit (~2 min,
                             # D-189); to verify/golden/.../redirect/redirect.json, its rule
                             # and dredgr's server (in process, D-190) replayed by `cargo test
                             # -p xtask compare_redirect`
cargo xt compare test     # Prowlarr's test action on a Generic Torznab site and its indexer id 0,
                             # to verify/golden/.../test/ (~1 min; D-166); replayed by `cargo test -p xtask compare_test`
cargo xt login [names]    # login scenarios through Prowlarr, then through dredgr (all 141 in
                             # parallel: ~1.5 min, D-213; `SERIAL=1` one at a time, ~16 min; each
                             # scenario its own host and definition copy); replayed through the server by `cargo test -p xtask
                             # login_server`; LOGIN_DEBUG=1 also prints requests before the first step);
                             # rewrites verify/golden/.../login (only the named ones if given)
cargo run --release -p dredgr-engine --example compile_cost -- vendor/indexers/definitions/v11 vendor/indexers/definitions/v12
                             # where definition compile time goes (templates vs regexes), then
                             # every corpus regex matched over four field-like values
rig/ns.sh up|down|status     # the isolated namespace; rig/in.sh <cmd> runs inside it
RIG_NS=soak rig/ns.sh up     # a second namespace of that name (own loopback, same ports), for the
                             # soak (D-143); RIG_NS=soak rig/in.sh <cmd> runs inside it. Timed xtasks
                             # hold .rig/quiet.lock while they run; the soak idles meanwhile
cargo xtask soak run|start|status|stop|report   # row I1 (D-143, D-144; status, stop, report also
                             # as `cargo xt soak ...`, D-170): `run` in the foreground
                             # (SOAK_MINUTES, 45), `start` detached (360, AC-d); both build release, copy
                             # dredgr, mock and xtask to .rig/soak/bin and use RIG_NS=soak. Files in
                             # .rig/soak/: samples.jsonl (every minute and each cycle's quiet end),
                             # cycles.jsonl (faults, answers by class, upstream, logins), events.jsonl
                             # (every unexpected answer), report.json (memory rule: `soak::memory`,
                             # D-214); `stop` ends its namespace;
                             # heap.json: dredgr's bytes in use (`rig/heapshim.c`, preloaded, built
                             # with cc, D-195); `cargo xt soak log [dir]` writes rows I1, I1-anon,
                             # I1-heap to bench/LOG.md from a finished soak (or its bench/soak/ copy)
cargo xtask floor            # local stage costs of one search, appends L rows (no rig needed); bench
                             # pages and the UNIT3D training pages (FLOOR_PAGES=bench: bench only,
                             # FLOOR_PAGES=train: UNIT3D only);
                             # FLOOR_BIN=<saved floor build> logs that build instead
cargo xtask package          # the release package (D-265): the PGO build of a clean tree with its
                             # commit, stripped, debug file apart, checked, started in the rig;
                             # target/package/*.tar.gz and SHA256SUMS (~PGO's time)
cargo xtask package musl     # the same for the static x86_64 build (D-311): its PGO build, trained here
cargo xt package <binary>    # the same for a build already made (named by its --version)
cargo xtask pgo [all|bench|shapes|corpus, joined by +] [musl]  # the release build: instrumented server
                             # trained in the rig (default all = shapes+bench: bench load + UNIT3D-style
                             # pages, D-088; corpus: not in all, D-111), then target/pgo/use/release/dredgr
                             # (with musl: target/pgo/use/x86_64-unknown-linux-musl/release/dredgr);
                             # D-075 (needs llvm-tools); TRAIN_CORPUS=even|odd: half the corpus. No floor:
                             # an example's dev-dependency features rename every crate, so the profile
                             # would miss it; the build stops if dredgr's own crates miss it (D-312)
DREDGR_BIN=$PWD/target/release/dredgr rig/in.sh target/debug/xtask pgo train corpus
                             # every corpus definition (L3 page, login) through the real server, ~40 s (D-111);
                             # prints the server's CPU a search (D-330: ~260 us, of it ~30 the engine;
                             # runs spread 3%; alternate builds, three runs each)
FLOOR_PAGES=none FLOOR_CORPUS=all|even|odd target/release/examples/floor   # the corpus definitions
                             # on their L3 pages, one pass a sample (with floor-ab: how a profile carries over)
DREDGR_BIN=$PWD/target/pgo/use/release/dredgr cargo xtask bench   # bench that build (named in the note)
FLOOR_PACE_MS=70 target/release/examples/floor   # also time the search after the core idled (D-076)
FLOOR_PAGES=bench FLOOR_COUNTERS=1 target/release/examples/floor 200   # hardware counters per
                             # search, warm and cold (cold as `search cold`, D-095; FLOOR_COLD_BY=idle:
                             # 500 ms idle and a spin as in D-094; FLOOR_WARM_CODE=1: code read first;
                             # FLOOR_COUNTERS=feed: the page's feed instead of the search, D-417).
                             # Needs `sudo sysctl kernel.perf_event_paranoid=2` (user's OK,
                             # session 29; resets at reboot)
FLOOR_PACE_MS=500 FLOOR_SPIN_US=1500 target/release/examples/floor 200   # the same with the clock
                             # spun up first: what is left is cold memory alone (D-093);
                             # FLOOR_HUGETEXT=1 (dropped experiment) needs a 2 MB-aligned build
FLOOR_FLUSH_ONLY=code|rodata|data|heap|anon|stack|libs target/release/examples/floor 300
                             # the cold rows with one class of mapping flushed only (D-095)
cargo xt lines html|json [top]      # one search single-stepped (LINES_BIN=<saved floor build>: that
                             # build, to compare commits, D-198): the distinct code lines it runs, by
                             # function (JSON about 1.5 min, HTML about 5); LINES_PAGES=train: the
                             # UNIT3D page instead of the bench one; LINES_SOURCE=<function>
                             # also lists the inlined calls and source lines inside that function,
                             # with the instructions each ran; LINES_SOURCE= (empty): the whole
                             # search, also by innermost workspace function, whatever was inlined
                             # where (D-199); LINES_FILL=1: per function, the lines run by at most
                             # 3 instructions (rare code between run code) and their source (D-421)
flock .rig/quiet.lock rig/in.sh python3 -I tools/fan.py <dredgr> <bursts> [tag]   # D1's fan-out
                             # with counters per search in the server (instructions, cycles, CPU,
                             # schedstat); REC=cycles|instructions: `perf record` by function;
                             # FAN_CALLGRAPH=1 with callers (`--user-callchains`, works at paranoid
                             # 2; a frame-pointer build, see the script) (D-199); REC_WINDOW=1:
                             # the timed bursts only (`perf record -p`); FAN_OLD_CONFIG=1 for
                             # builds before `definitions_url` (00c49bf); t0 and t1: the window (D-324)
                             # REC periods 20000003 (instructions) / 5000011 (cycles): the kernel
                             # throttles past 2,000 samples/s, and the old 100003 kept 4% of D1's
                             # samples, unevenly (D-326); `throttle` in the output (absent: none);
                             # REC_PERIOD=n to change; 200 bursts give ~4,000 samples
python3 -I tools/fandiff.py <run dir A> <run dir B> [groups] [rows]   # two fan.py profiles by function
                             # (or `groups`: by crate/module), scaled to the exact counts, B - A (D-326)
tools/allocsites.c + tools/allocsites.py   # allocation calls (ALLOCSITES_COPIES=n: also memcpy and
                             # memmove of n bytes or more) per search by site, a preload wrapped as
                             # tools/malloccount.c says, over fan.py's window (D-324)
cargo xt lines html|json rodata [top]      # every read of read-only data in one search, by the
                             # function that made it (seconds; D-096)
FLOOR_PAGES=bench FLOOR_PROFILE=html-touch target/release/examples/floor 10   # which heap,
                             # anonymous, stack and data lines one cold search touches, by block and
                             # allocation site, and each group's cold cost alone (D-097; counters)
cargo xtask floor-ab A B [rounds] [iters]   # two saved floor builds in turn, per-stage change
                             # (save one: cargo build --release -p dredgr-server --example floor;
                             #  cp target/release/examples/floor /somewhere/floor-before)
cargo xt entities         # regenerate html/entities.rs from vendor/html5lib-tests
rig/fetch.sh html5lib-tests  # conformance tests the HTML parser's `cargo test` needs
rig/fetch.sh prowlarr-src    # Prowlarr's Indexers/ source at the pinned tag into vendor/prowlarr-src/
                             # (data to read for the native trackers only, D-235; not in `all`)
FLOOR_PROFILE=html-search target/prof/release/examples/floor   # CPU profile of one stage
                             # (build: CARGO_TARGET_DIR=target/prof RUSTFLAGS="-C force-frame-pointers=yes
                             #  -C llvm-args=-align-loops=64" cargo build --release -p dredgr-server --example floor);
                             # FLOOR_FOCUS=<fn> (suffix match: `row` also matches `in_row`), FLOOR_SECONDS=<n>
rig/in.sh target/prof/release/examples/serve_profile html 20   # CPU profile of the whole server
SERVE_STACK=1 rig/in.sh target/release/examples/serve_profile json 8   # stack lines the workers
                             # write per search, by depth, the connection's polls alone (D-101);
                             # SERVE_COUNTERS=1: the workers' cycles and instructions per search;
                             # with SERVE_COUNTER_SET=1: branches mispredicted, TLB walks (D-156)
FLOOR_STACK=1 target/release/examples/floor 10   # stack lines one search and one feed write
SERVE_BURST=50 rig/in.sh target/prof/release/examples/serve_profile mix 20   # the same in D-row bursts
                             # (samples only the server's threads, one timer each; prints their exact
                             #  CPU per burst to check against; SERVE_GAP_MS=n idles before each burst)
                             # (FLOOR_TOP=n for more inclusive rows; SERVE_SITES=1 for allocation
                             #  sites instead; allocations per search are printed either way)
FLOOR_PROFILE=html-walk target/prof/release/examples/floor     # the rows' one selector walk
FLOOR_DUMP=<dir> target/release/examples/floor 10   # also write each page's feed there (byte checks)
cargo nextest run --workspace && cargo test --workspace --doc && cargo clippy --workspace --all-targets -- -D warnings
                             # the full check's tests and clippy (dev builds; `cargo test --workspace`
                             # where nextest is missing; `cargo test --release -j 4` at the MB only, D-434)
tools/g3.sh                  # G3 in the final pass (D-344): stripped release binary against the last recorded size
cargo test --release -p dredgr-server --lib system_store -- --ignored --nocapture   # what reading
                             # the system's root certificates costs (D-147 (3))
cargo test --release -p dredgr-server --lib handshake_cost -- --ignored --nocapture   # the client's
                             # CPU per full and resumed handshake and per answer, in memory (D-149)
SERVE_TLS=1 rig/in.sh target/prof/release/examples/serve_profile html 20   # the profile over HTTPS
```

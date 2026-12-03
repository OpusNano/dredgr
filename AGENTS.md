# dredgr

An indexer manager written from scratch in Rust: a faster, leaner, more reliable replacement for
Prowlarr. Sonarr, Radarr and the other *arr apps must be able to use dredgr where they use Prowlarr
today and notice only that it is quicker and breaks less.

Every session reads the top section of `docs/PROGRESS.md` it needs ("Next"; how to run things:
`docs/RUNNING.md`), then `docs/QUESTIONS.md` (act on answered ones first), then the last section
of `docs/DECISIONS.md` (ideas dropped; grep, never page). Rules "Small context" below apply. Search `docs/DECISIONS.md` before trying an idea. Design: `docs/DESIGN.md`; scope:
`docs/FEATURES.md`; measurement: `docs/VERIFICATION.md`; background only: `docs/HISTORY.md`.

## Priorities, in order (user, 2026-11-15)

1. **Correctness, speed and performance**, together. Correct means the user gets the right answer,
   not Prowlarr's: every release the tracker shows and none from another site, every field read
   right, names intact, failures reported honestly so the apps back off; the apps must understand
   everything dredgr sends. Speed as a user feels it: search and RSS latency, tail as much as
   median, also with slow or failing indexers, and startup. In a true conflict correctness wins.
2. **Lean**, still very important: memory, CPU, binary size, dependencies, nothing external to run.
3. Everything else.

Measure before optimising; every performance claim needs a number from `bench/LOG.md`. Reports
separate what was verified from what is assumed.

## What is right, and the source rules

- In order: (1) the goals above: dredgr may work completely differently from Prowlarr as long as
  the apps, every indexer's results and what users rely on work. (2) Our own evidence: specs, the
  apps' source, the tracker's own pages and API, tests. (3) Prowlarr as the fallback reference when
  that runs out: follow it unless it is provably wrong for the user. Each deliberate difference
  goes in `verify/EXPLAINED.toml` with its evidence.
- Do NOT read Prowlarr's source to decide dredgr's structure or general logic. DO study the
  contract: Torznab/Newznab specs, the *arr apps' source, Prowlarr's public docs and API, the
  Cardigann definitions and schema.
- Definitions: settle questions by differential testing; read the relevant part of Prowlarr's
  engine only when that does not answer it, log the read in `docs/DECISIONS.md`, implement our way.
- Custom-code indexers: read Prowlarr's implementation to learn the tracker's protocol and edge
  cases, then design and write our own.
- Do NOT read the source of, or write-ups about, other indexer managers or release-name parsers
  (Jackett, Cardigann, NZBHydra2, Scryer, hunch, Mayoi and similar).

## Safety and the rig

- Never send traffic to live trackers or indexers without the user's OK for that specific action.
- GitHub Actions (D-397): every job guarded by `if: github.event.repository.private == false`
  (no minutes while the repo is private); only the workflow's `GITHUB_TOKEN`, no other secret.
- Credentials, API keys, cookies and passkeys never go into the repo; scrub recordings (passkeys
  hide in download links) before committing. The pre-push check (`tools/hooks/`) refuses what
  looks like a secret: fix the cause, never bypass it.
- Prowlarr, the *arr apps and dredgr under test run only inside the rig's namespace (`rig/ns.sh
  up`, `rig/in.sh <command>`; loopback only): Prowlarr contacts a site as soon as an indexer is
  added. `rig/fetch.sh` fills `vendor/` (never committed). Never execute scripts from downloaded
  repositories; read them as data.
- Benches (MB's commands in `docs/RUNNING.md`): `bench/LOG.md` and `bench/log.jsonl` are append-only.
  Run nothing else CPU-heavy meanwhile; a row with `others_cores` above 0.1 is not evidence.
  Prowlarr is measured again only after a pin change or for a new or changed scenario; otherwise
  its recorded column is reused.
- Scratch never in `/tmp` (a tmpfs in RAM; owner, 2026-11-17, D-200): worktrees, binary copies,
  perf data and logs go in `.scratch/` (gitignored, on disk), which `tools/loop.sh` empties after
  each step with what the step left in `/tmp`; anything needed across steps in `.rig/`. How:
  `docs/RUNNING.md`.
- `verify/golden/`, `coverage/` and `docs/COVERAGE.md` come only from `cargo xtask` recording runs
  (`compare`, `login`, `corpus`, and those the v1 sequence adds); never edit them by hand.

## Small context (owner, 2026-11-28, D-346)

Steps must not build massive context windows (sessions peaked at 190k to 340k tokens).
1. Read narrowly: grep first, then line ranges. Never cat or read a whole file over about 300
   lines. `docs/DECISIONS.md` only for the entries the step needs (grep the D-number), never
   paged through; of a progress file only the top section the step needs.
2. Hand large reads to a subagent (Agent/Task tool) that returns only what the step needs:
   Prowlarr's `.cs` of a tracker summarised into the behaviour to build, golden JSON or
   recording logs summarised into the facts needed, surveys of existing modules.
3. One tracker per step; several only when near-identical variants of a base already built
   (one small module each).
4. Keep tool output short: head/tail/cut, quiet flags; check logs with grep, never print them.

## Ship (owner, 2026-11-28, D-344; kept for v1.2, D-392)

- The backlog is GitHub Issues on OpusNano/dredgr (owner, 2026-12-03, D-481; `gh issue list`),
  never a file in the repo. Sessions take work from the milestone `v1.4` only: the
  lowest-numbered open issue (`gh issue list --milestone v1.4 --state open`), plus the ones
  right after it that fit the same session (D-426); issues without a milestone wait for the
  owner. A commit that finishes an issue says `Fixes #<n>` in its body; a found problem or
  idea that is not fixed in the step becomes a new issue (no milestone), not a note in a file.
  `docs/PROGRESS.md` holds only the current state and the current step.
- One whole tracker per step: recorded against Prowlarr, built and replayed in the same session,
  no -rec/-use splits; several only when near-identical variants of a base already built (one
  small module each, D-346). The
  Prowlarr recording and replay of every tracker is the proof of correctness and is never
  skipped.
- Checks per step, quick and targeted only: `tools/check.sh --quick` after committing, before
  pushing (nextest and clippy of the crates the step touched and their dependents, shellcheck
  of changed scripts; the loop skips its own run on the tree it stamped), plus the step's own
  replays. No G3, no bench rows (a speed or lean step: only its own rows, D-394), no full check, no
  `cargo test --release` per step. No full check (`tools/check.sh` without `--quick`, G3) in
  any step or final pass until the owner asks for one (owner, 2026-11-30, D-426: handwork after
  v1.3 first); a final pass is the quick check, the release notes and the tag. No milestone
  bench (MB) and no soak in any step or final pass until the owner asks (owner, 2026-11-30,
  D-433: the owner benches and soaks by hand after v1.3); the release notes say they were not
  run. A correctness problem is fixed before the tag.
- Builds (D-170): dev builds; while working only targeted tests. Rig end-to-end checks use the
  debug server unless timing matters. xtask: `cargo xt` for what times nothing, `cargo xtask` for
  timed tasks (`docs/RUNNING.md`).
- Docs per step: one short D-entry (a few lines; details in tests and the commit message),
  FEATURES' row, the "Next" line; the issue closed by the commit's `Fixes #<n>`. No HISTORY or
  RUNNING prose unless a how-to changed.
- Half B's decisions (v1.1, merged D-367) are the `D-B<n>` entries in `docs/DECISIONS.md`; half
  C's (V12-t, V12-v, V12-w on a second machine, D-426; merged D-432) the `D-C<n>` entries.
- No session waits more than 10 min in real time on Prowlarr or an app (D-170): use the stepped
  clock (CLK-a) or the command API; what still needs real time runs detached in its own
  namespace like the soak.
- Recordings (D-212): independent cases in parallel in one Prowlarr (`SERIAL=1` kept). A session
  starts a recording in the background and keeps working (D-entry, tests, replay), never
  sleeping in `until` loops. The stepped clock is for long waits only, not the 2 s spacing.
- v1.2 and v1.3 are tagged as v1 and v1.1 were (D-279, D-309, D-390): annotated, pushed, on the final
  pass's quick-checked code (D-433: not benched, no soak). While a soak runs: no benches.
- D-entries at most about 2.5 KB (D-170).
- GUI (D-345): `gui/` is part of dredgr (built into the binary, served by `src/gui.rs`) and
  changed like the rest; `docs/GUI.md` is its design, budgets and checks. V11-b2, V11-b3, V12-e2, V12-f2 and G-1 to G-5 steps: D-369's reduced GUI check instead. New GUI features (FEATURES'
  "With the GUI" items) wait for the owner (D-158 (10)); the login screen is decided (owner,
  2026-11-29, D-381: V11-b3, before the tag), the Backups screen and the add form's defaults too
  (D-397: V12-f2, V12-e2).

## Scope

In: everything Prowlarr does as an indexer manager (`docs/FEATURES.md`). Out: IRC announces,
media management, downloading, download clients, Postgres, self-update, notification providers.
Keep it tight: when in doubt, leave it out and note it in `docs/FEATURES.md`. API-first, OpenAPI
generated from code; the GUI (`gui/`, D-345) is a plain client of the public API. The
definition engine must be usable as a standalone library.
Identity and clients (owner, 2026-12-02, D-476): dredgr always identifies as dredgr, never as
Prowlarr (Prowlarr's shapes and routes, `appName` `dredgr`); Torznab/Newznab per indexer is the
universal surface and must be flawless; push sync only to the *arr family, no per-client
integrations; a Prowlarr-locked client gets an upstream request, not a dredgr change.

## Working agreements

- "proceed" means: the next step of "Next" in `docs/PROGRESS.md` (the next open `v1.4` issue). Steps usually run unattended
  (`tools/loop.sh`, a fresh session each): nobody answers mid-session, never wait for a reply.
  The loop starts no step at 80% or more of the shared 5-hour usage window and ends a running
  one at 90%, rerunning it after the reset (D-351).
- A step must fit one session (a tracker is one step, D-344; small items grouped, D-426); anything else that does not fit is
  split into substeps in the progress file (that split is the commit), one per session.
- When done: update the progress file for a fresh session, the decisions file, and this file if
  a standing rule changed; commit to the loop's branch (`main`) (message: "Commit messages"
  below); `tools/check.sh --quick` passes on that commit (a fix: commit again, re-run);
  `git push origin <branch>`; stop with a short report.
- Public text has no internal codes (owner, 2026-12-03): commit messages, GitHub issues and
  their comments, PR text and release notes never contain decision numbers (D-123), step or
  plan codes (SC-2, V12-x, Q-5, "v1.3 plan") or internal bench row codes (D1, D2, G1, G2-200,
  G3, I1, B8, MB for the milestone bench). Say what they mean in plain words ("the full check",
  "the milestone bench", "the search latency bench"). Link issues with #N and `Fixes #N`.
  Standard industry terms stay: p50, p99, RSS, PGO, LTO, musl, qemu and the like. D-entries in
  `docs/DECISIONS.md` stay internal and keep their codes; they cite commits by hash.
- Commit messages (owner, 2026-12-03, D-480) read like a normal project's history:
  - Subject: imperative plain English, at most ~72 characters, saying what changed ("Answer
    bare indexer paths with the web UI", "Fix accept queue size on Windows"). No commit hashes.
  - Body (optional, wrapped at 72): what changed and why, briefly. Never "The owner asked…",
    no narration of the session or the decision process, no bench or process bookkeeping
    unless that is the change itself.
  - Trailers at the end: `Fixes #<n>` when the commit finishes an issue, then the
    `Co-Authored-By` line. No `Refs:` line.
  - Existing history is not rewritten.
- Full autonomy (user, 2026-11-15): technical and product decisions are mine, by the priorities,
  recorded in `docs/DECISIONS.md` with alternatives.
- Questions only for what absolutely needs the user (first traffic to a live tracker, accounts and
  credentials, money, a source rule blocking getting something right): write it to
  `docs/QUESTIONS.md`, mark the item waiting in `docs/PROGRESS.md`, go on with work that does not
  depend on it; never build on a guessed answer. Nothing unblocked left: write why to `STOP`.
- Keep this file and `docs/PROGRESS.md` short; finished sessions go to `docs/HISTORY.md`. Reports
  to the user: short and simple.
- Tests exist to find problems: fix the cause, never loosen the test or special-case the fixture.
  The code will be attacked later by sessions with no context.

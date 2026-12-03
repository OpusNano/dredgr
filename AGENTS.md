# dredgr

An indexer manager written from scratch in Rust: a faster, leaner, more reliable replacement for
Prowlarr. Sonarr, Radarr and the other *arr apps must be able to use dredgr where they use Prowlarr
today and notice only that it is quicker and breaks less.

How to run things: `docs/RUNNING.md`. What dredgr does and does not do: `docs/FEATURES.md`.
Protocol evidence from outside the repo: `docs/research/`. The work: GitHub Issues (below).

Layout: `crates/dredgr-engine` runs Cardigann definitions (a standalone library),
`crates/dredgr-native` holds the trackers written in code, `crates/dredgr-server` is the service
around them, `crates/dredgr-mock` the rig's mock indexers; `xtask/` records, compares and benches;
`gui/` is the web UI; `verify/` holds golden recordings and `EXPLAINED.toml`; `rig/` the test
namespace; `tools/` the checks and the loop.

## Priorities, in order

1. **Correctness, speed and performance**, together. Correct means the user gets the right answer,
   not Prowlarr's: every release the tracker shows and none from another site, every field read
   right, names intact, failures reported honestly so the apps back off; the apps must understand
   everything dredgr sends. Speed as a user feels it: search and RSS latency, tail as much as
   median, also with slow or failing indexers, and startup. In a true conflict correctness wins.
2. **Lean**, still very important: memory, CPU, binary size, dependencies, nothing external to run.
3. Everything else.

Measure before optimising, and measure rather than infer whenever a question can be measured;
every performance claim needs a number from `bench/log.jsonl`. Reports separate what was verified
from what is assumed. Speed comes only from doing less work per search: no OS priorities,
reordering, pauses or changes that flatter a bench but not every user. Targets come from the
measured cost floor (about 1.5x it), not from Prowlarr, and are never loosened: one out of reach is
a design problem; parking it is the owner's call (a `question` issue with the gain, each lever's
risk and a recommendation).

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
  engine only when that does not answer it, say so in the commit message, implement our way.
- Custom-code indexers: read Prowlarr's implementation to learn the tracker's protocol and edge
  cases, then design and write our own.
- Do NOT read the source of, or write-ups about, other indexer managers or release-name parsers
  (Jackett, Cardigann's own code, NZBHydra2, Scryer, hunch, Mayoi and similar).

## Never

- Send traffic to live trackers or indexers without the user's OK for that specific action.
- Put credentials, API keys, cookies or passkeys in the repo. Scrub recordings (passkeys hide in
  download links) before committing. The pre-push check (`tools/hooks/`) refuses what looks like
  a secret: fix the cause, never bypass it.
- Run Prowlarr, the *arr apps or dredgr under test outside the rig's namespace: Prowlarr contacts
  a site as soon as an indexer is added.
- Execute scripts from downloaded repositories (`vendor/`); read them as data.
- Edit `verify/golden/`, `coverage/` or `docs/COVERAGE.md` by hand: they come only from
  `cargo xtask` recording runs (`compare`, `login`, `corpus`).
- Run `cargo fmt` or `rustfmt` on repo files: the code is formatted by hand and no rustfmt setting
  reproduces it. Write new code in the surrounding style.
- Add a GitHub Actions job without `if: github.event.repository.private == false`, or use any
  secret but the workflow's `GITHUB_TOKEN`.

## The rig

- Namespace: `rig/ns.sh up`, then `rig/in.sh <command>`; loopback only. `rig/fetch.sh` fills
  `vendor/` (never committed) with the upstream versions pinned in `rig/pins.env`.
- Benches: `bench/log.jsonl` is append-only (corrections in `bench/NOTES.md`). Run nothing else
  CPU-heavy meanwhile; a row with `others_cores` above 0.1 is not evidence. Prowlarr is measured
  again only after a pin change (a new version in `rig/pins.env`) or for a new or changed
  scenario; otherwise its recorded column is reused.
- Scratch never in `/tmp` (a tmpfs in RAM): worktrees, binary copies, perf data and logs go in
  `.scratch/` (gitignored, on disk), which `tools/loop.sh` empties after each step; anything
  needed across steps in `.rig/`.

## The repo speaks for itself

No decision logs, session histories, design or plan docs, progress or state files. The code, the
tests, the commit messages and the issues are the record:
- why a change was made: its commit message;
- open work, found problems, ideas: a GitHub issue;
- a question only the owner can answer: an issue labelled `question`;
- a fact that must stay with the code: a comment next to it.

Old comments cite `D-<n>` entries and docs that were deleted; read them from git history if needed:
`git show $(git log --diff-filter=D -1 --format=%h -- docs/DECISIONS.md)^:docs/DECISIONS.md | grep -n 'D-123\b'`.

## Small context

Steps must not build massive context windows.
1. Read narrowly: grep first, then line ranges. Never read a whole file over about 300 lines.
2. Hand large reads to a subagent that returns only what the step needs: Prowlarr's `.cs` of a
   tracker summarised into the behaviour to build, golden JSON or recording logs summarised into
   the facts needed, surveys of existing modules.
3. Keep tool output short: head/tail/cut, quiet flags; check logs with grep, never print them.

## The work

- The backlog is GitHub Issues on OpusNano/dredgr (`gh issue list`). "proceed" means: take the
  lowest-numbered open issue of the lowest open milestone (`gh api repos/OpusNano/dredgr/milestones
  --jq '.[].title' | sort -V | head -1`, then `gh issue list --milestone <it> --state open`), plus
  the ones right after it that fit the same session. Issues without a milestone wait for the
  owner. A commit that finishes an issue says `Fixes #<n>` in its body.
- One tracker per step (several only when near-identical variants of a base already built, one
  small module each): recorded against Prowlarr, built and replayed in the same session. The
  Prowlarr recording and replay of every tracker is the proof of correctness and is never skipped.
- Checks per step: `tools/check.sh --quick` after committing, before pushing, plus the step's own
  replays; `tools/gui/check.sh` when the GUI changed. No full check, no milestone bench and no
  soak unless the owner asks; a speed or lean step adds only its own bench rows. A correctness
  problem is fixed before a tag.
- Builds: dev builds while working, only targeted tests. Rig end-to-end checks use the debug
  server unless timing matters. `cargo xt` for what times nothing, `cargo xtask` for timed tasks.
- Recordings: independent cases in parallel in one Prowlarr; start them in the background and
  keep working, never sleep in `until` loops. No session waits more than 10 min in real time on
  Prowlarr or an app: use the stepped clock (`rig::Clock` in `xtask/src/rig.rs`) or the command
  API.
- Releases are annotated tags, pushed, on quick-checked code.
- GUI: `gui/` is part of dredgr (built into the binary, served by `crates/dredgr-server/src/gui.rs`), a plain client
  of the public API, changed like the rest. New GUI features wait for the owner.

## Scope

In: everything Prowlarr does as an indexer manager. Out: IRC announces, media management,
downloading, download clients, Postgres, self-update, notification providers. Keep it tight: when
in doubt, leave it out. API-first, OpenAPI generated from code. The definition engine must be
usable as a standalone library.
dredgr always identifies as dredgr, never as Prowlarr (Prowlarr's shapes and routes, `appName`
`dredgr`); Torznab/Newznab per indexer is the universal surface and must be flawless; push sync
only to the *arr family, no per-client integrations; a Prowlarr-locked client gets an upstream
request, not a dredgr change.

## Working agreements

- Steps usually run unattended (`tools/loop.sh`, a fresh session each): nobody answers
  mid-session, never wait for a reply. A step must fit one session; what does not fit is split
  into issues.
- When done: commit to the loop's branch (`main`), `tools/check.sh --quick` passes on that commit
  (a fix: commit again, re-run), `git push origin <branch>`, stop with a short report.
- Public text has no internal codes: commit messages, issues and their comments, PR text and
  release notes never contain decision numbers (D-123), step or plan codes, or bench row codes
  (D1, G2-200, MB). Say what they mean in plain words. Standard industry terms stay (p50, p99,
  RSS, PGO, LTO, musl, qemu).
- Commit messages read like a normal project's history:
  - Subject: imperative plain English, at most ~72 characters, saying what changed. No hashes.
  - Body (optional, wrapped at 72): what changed and why, briefly. No narration of the session
    or the decision process.
  - Trailers at the end: `Fixes #<n>` when the commit finishes an issue, then `Co-Authored-By`.
  - Existing history is not rewritten.
- Full autonomy: technical and product decisions are mine, by the priorities; the commit message
  says why when it is not obvious.
- Questions only for what absolutely needs the user (first traffic to a live tracker, accounts and
  credentials, money, a source rule blocking getting something right): an issue labelled
  `question`, then go on with work that does not depend on it; never build on a guessed answer.
  Nothing unblocked left: write why to `STOP`.
- Keep this file short. Reports to the user: short and simple.
- Tests exist to find problems: fix the cause, never loosen the test or special-case the fixture.
  The code will be attacked later by sessions with no context.

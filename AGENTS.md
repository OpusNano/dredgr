# dredgr

An independent indexer manager written from scratch in Rust: fast, lean and honest about
failures. It runs the Cardigann definitions of the Prowlarr Indexers project (and Jackett's) next
to trackers written in code, serves Sonarr, Radarr and the other *arr apps over Torznab/Newznab,
syncs to them, and can import an existing Prowlarr setup. It has its own design, API, web page
and priorities. Where it speaks Prowlarr's language (a Prowlarr-shaped `/api/v1` for the dashboards
and monitoring tools that read it, the import) that is compatibility, not identity.

How to run things: `docs/RUNNING.md`. What dredgr does and does not do: `docs/FEATURES.md`.
Protocol evidence from outside the repo: `docs/research/`. Open work: GitHub Issues on
OpusNano/dredgr, grouped in milestones; a commit that finishes an issue says `Fixes #<n>`.

Layout: `crates/dredgr-engine` runs Cardigann definitions (a standalone library),
`crates/dredgr-native` holds the trackers written in code, `crates/dredgr-server` is the service
around them, `crates/dredgr-mock` the rig's mock indexers; `xtask/` records, compares and benches;
`gui/` is the web UI; `verify/` holds golden recordings and `EXPLAINED.toml`; `rig/` the test
namespace; `tools/` the checks and helper scripts.

## Priorities, in order

1. **Correctness, speed and performance**, together. Correct means the user gets the right answer,
   not Prowlarr's: every release the tracker shows and none from another site, every field read
   right, names intact, failures reported honestly so the apps back off; the apps must understand
   everything dredgr sends. Speed as a user feels it: search and RSS latency, tail as much as
   median, also with slow or failing indexers, and startup. In a true conflict correctness wins.
2. **Lean**: memory, CPU, binary size, dependencies, nothing external to run.
3. Everything else.

Measure before optimising, and measure rather than infer whenever a question can be measured.
Every performance claim needs a number measured with `cargo xtask bench` (or another timed
`cargo xtask` task), cited with its value, date and machine, and says what was verified apart
from what is assumed. Speed comes only from doing less work per search: no OS priorities,
reordering, pauses or changes that flatter a bench but not every user. Targets come from the
measured cost floor (about 1.5x it), not from Prowlarr, and are never loosened: one out of reach
is a design problem.

## What is right, and the source rules

- In order: (1) the goals above: dredgr may work completely differently from Prowlarr as long as
  the apps, every indexer's results and what users rely on work. (2) Our own evidence: specs, the
  apps' source, the tracker's own pages and API, tests. (3) Prowlarr as the fallback reference when
  that runs out, but only where something outside dredgr depends on matching it (next point):
  follow it unless it is provably wrong for the user.
- Prowlarr is the reference for these, and only these:
  - what the Cardigann definitions mean and how they behave when run (they are written for
    Prowlarr's engine and used unchanged);
  - the protocol and edge cases of trackers written in code;
  - what the *arr apps are sent and read: the Torznab/Newznab feeds, grabs, app sync;
  - the Prowlarr-compatible `/api/v1` routes, the webhook format and the backup import, which
    exist so existing tools and setups keep working.
  A difference in any of these goes in `verify/EXPLAINED.toml` with its evidence.
- Everything else is dredgr's own, decided on the goals above and not by what Prowlarr does:
  dredgr's own API, the web page (layout, wording, features), settings and defaults of its own
  features, logs, health messages, structure. Prowlarr is not the model for them and a
  difference needs no entry.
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

- Send traffic to live trackers or indexers, except with explicit permission for that specific
  action.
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
- Benches: the bench log (`log.jsonl` in `$DREDGR_BENCH_DIR`, default `bench/`, which git
  ignores) is append-only; a correction is a note beside it, never an edit. Run nothing else
  CPU-heavy meanwhile; a row with `others_cores` above 0.1 is not evidence. Prowlarr is measured
  again only after a pin change (a new version in `rig/pins.env`) or for a new or changed
  scenario; otherwise its recorded column is reused.
- Recordings: run independent cases in parallel in one Prowlarr. Never wait on Prowlarr or an app
  in real time: use the stepped clock (`rig::Clock` in `xtask/src/rig.rs`) or the command API.
- Scratch goes in `.scratch/` (gitignored), not `/tmp`; anything needed across runs in `.rig/`.

## Building and checking

- Every tracker is recorded against Prowlarr, built and replayed against that recording. The
  recording and replay are its proof of correctness and are never skipped.
- Before pushing: `tools/check.sh --quick` on the commit, plus the replays of what changed;
  `tools/gui/check.sh` when the GUI changed. A correctness problem is fixed before a tag.
- Dev builds and targeted tests while working; rig end-to-end checks use the debug server unless
  timing matters. `cargo xt` for what times nothing, `cargo xtask` for timed tasks.
- Releases are annotated tags, pushed, on quick-checked code.
- `gui/` is part of dredgr (built into the binary, served by `crates/dredgr-server/src/gui.rs`), a
  plain client of the public API, changed like the rest.
- Tests exist to find problems: fix the cause, never loosen the test or special-case the fixture.

## The repo speaks for itself

The repo holds only what anyone needs to build, test and verify dredgr: no process notes, machine
setup, logs, or results measured on a particular machine. No decision logs, design or plan docs,
progress or state files. The record is:
- why a change was made: its commit message;
- open work, found problems, ideas: a GitHub issue;
- a fact about the code that the code itself cannot say: a comment next to it (see Comments).

## Comments

The code says what it does; a comment says only what it cannot. A comment is one of:
- a license or copyright header;
- behaviour forced by something we cannot change: Prowlarr's or Cardigann's behaviour that dredgr
  copies, a tracker's or site's quirk, an HTTP, Torznab or Newznab detail, an OS or platform
  limit, a dependency's bug;
- a doc comment (`///`, `//!`) stating a contract the signature does not show: units,
  invariants, errors, panics, ordering, thread safety;
- a link to an issue, RFC or upstream source explaining a constraint the code cannot express.

Nothing else: no narration, section banners, commented-out code, TODOs (open an issue), or notes
explaining a surprise in our own code (make the code unsurprising: a name, a function, a type).
A "do not change" warning becomes a test, a type or an assertion. Lint suppressions only for
pedantic or style lints, with the reason.

## Commits

- Subject: imperative plain English, at most ~72 characters, saying what changed. No hashes.
- Body (optional, wrapped at 72): what changed and why, briefly.
- Trailers at the end: `Fixes #<n>` when the commit finishes an issue.
- Public text (commit messages, issues and comments, PR text, release notes) has no internal
  codes: no decision numbers, plan codes or bench row ids; say what they mean in plain words.
  Standard industry terms stay (p50, p99, RSS, PGO, LTO, musl, qemu).

## Scope

In: an indexer manager for the *arr apps, which includes what people use Prowlarr for as one.
Out: IRC announces, media management, downloading, download clients, Postgres, self-update,
notification providers. When in doubt, leave it out. API-first, OpenAPI generated from code. The
definition engine must be usable as a standalone library. dredgr always identifies as dredgr,
never as Prowlarr (Prowlarr's shapes and routes, `appName` `dredgr`); Torznab/Newznab per indexer
is the universal surface and must be flawless; push sync only to the *arr family, no per-client
integrations; a Prowlarr-locked client gets an upstream request, not a dredgr change.

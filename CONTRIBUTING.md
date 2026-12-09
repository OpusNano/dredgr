# Contributing to dredgr

## What is welcome

Fixes, indexer and definition problems with a clear way to reproduce them, and features that fit
[what dredgr does](docs/FEATURES.md). Anything beyond a fix starts as an issue, so nobody writes a
patch for something dredgr leaves out on purpose ([Not included](docs/FEATURES.md#not-included)).

## Reporting

Open an issue with [one of the forms](https://github.com/OpusNano/dredgr/issues/new/choose). Never
put passwords, API keys, cookies, passkeys or tracker user names in an issue, and never attach
`dredgr.db`, a backup or a page saved from a tracker.

A security problem goes to
[private reporting](https://github.com/OpusNano/dredgr/security/advisories/new), not an issue.

## Questions

Ask in [Discussions, Q&A](https://github.com/OpusNano/dredgr/discussions/categories/q-a). Issues
are for something broken or missing; a question whose answer turns out to be a bug becomes an
issue.

## The rules

[AGENTS.md](AGENTS.md) holds them: the priorities, the source rules (what to read and what not
to), Comments and Commits. Three that a first patch tends to break:

- No traffic to a live tracker or indexer, not even from a test.
- No secret in the repo. `git config core.hooksPath tools/hooks` turns on the pre-push check;
  never bypass it.
- `verify/golden/`, `coverage/` and `docs/COVERAGE.md` come from `cargo xt` recording runs, never
  from an edit by hand.

## Build and test

Rust 1.90 or newer (`rust-version` in `Cargo.toml`). These are the commands CI runs, in its
order, so a green local run means a green pull request:

```sh
rig/fetch.sh definitions
rig/fetch.sh html5lib-tests
rig/fetch.sh jackett-definitions
cargo nextest run --workspace
cargo test --workspace --doc
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
git ls-files -z '*.sh' | xargs -0 shellcheck -x
```

`tools/check.sh --quick` runs the same on what changed; `tools/gui/check.sh` when `gui/` changed.
The rig, recordings and benches are in [docs/RUNNING.md](docs/RUNNING.md). You do not need them:
a pull request that changes a tracker's behaviour says so up front, and the maintainers make the
recordings before merging.

## Pull requests

One change, from `main`, with commit messages as in [AGENTS.md](AGENTS.md#commits) and
`Fixes #<n>` when it finishes an issue. The description says what changed, which checks ran and,
for a protocol detail, where it comes from (a spec, an app's source, a recording, the tracker's
own documentation). A speed claim comes with its `cargo xtask bench` number. CI must be green.

## Licence

Contributions are under the MIT licence of [LICENSE](LICENSE); no CLA, no sign-off. Code under
another licence cannot be copied in (Prowlarr is GPL-3.0 and Jackett GPL-2.0, see
[NOTICE](NOTICE)); anything taken from others goes in `NOTICE`. A new dependency says in the pull
request what it costs in binary size and memory.

#!/usr/bin/env bash
# The checks tools/loop.sh runs after a step, as one command (D-252): the dev tests (nextest, then
# the doc tests; `cargo test` where nextest is not installed), clippy with -D warnings, then G3
# (tools/g3.sh, reported, never a failure). Temporary files in .scratch/tmp (D-200).
#
#   tools/check.sh [log-prefix]  # logs in <prefix>.test, .clippy, .g3 (default .scratch/check);
#                                # exit 0 passed, 1 tests failed, 2 clippy failed
#   tools/check.sh --stamped     # exit 0 (G3's saved lines on stdout) if the checks already
#                                # passed on exactly this tree; else 1
#
# A pass on a clean working tree (nothing changed, nothing untracked) leaves a stamp in
# .rig/check/stamp: a key of HEAD's tree, the toolchain (rustc, clippy, nextest) and RUSTFLAGS,
# then G3's output. Sessions run this as their final check, after committing; the loop then skips
# its own run when `--stamped` says the tree is the one that passed. Any doubt runs the checks: a
# changed or dirty tree, another toolchain, anything in vendor/ newer than the stamp.
set -u
cd "$(dirname "$0")/.." || exit 1
stamp=.rig/check/stamp

# The key of the tree as it is, or nothing when it is not clean.
key() {
    [ -z "$(git status --porcelain)" ] || return 0
    {
        git rev-parse 'HEAD^{tree}'
        rustc -vV
        cargo clippy -V 2>&1
        cargo nextest --version 2>/dev/null | head -n 1
        echo "RUSTFLAGS=${RUSTFLAGS:-}"
    } | sha256sum | cut -d' ' -f1
}

if [ "${1:-}" = "--stamped" ]; then
    [ -f "$stamp" ] || exit 1
    k=$(key)
    [ -n "$k" ] && [ "$(head -n 1 "$stamp")" = "$k" ] || exit 1
    # Upstream material is not in the tree: fetched since the pass, it is checked again.
    [ -z "$(find vendor -newer "$stamp" -print -quit 2>/dev/null)" ] || exit 1
    tail -n +2 "$stamp"
    exit 0
fi

log=${1:-.scratch/check}
mkdir -p "$(dirname "$log")" .scratch/tmp .rig/check
export TMPDIR=$PWD/.scratch/tmp
rm -f "$stamp"
# The tests under the usual 1,024 open-file limit whatever the shell's, so a session's pass holds
# where the loop's and a user's shell have that limit (D-300).
files=$(ulimit -Sn)
{ [ "$files" = unlimited ] || [ "$files" -gt 1024 ]; } && ulimit -Sn 1024
before=$(key)
if cargo nextest --version >/dev/null 2>&1; then
    tests() { cargo nextest run --workspace && cargo test --workspace --doc; }
else
    tests() { cargo test --workspace; }
fi
if ! tests >"$log.test" 2>&1; then
    echo "check: tests fail (see $log.test)"
    exit 1
fi
grep -E '^ +Summary ' "$log.test" | tail -n 1
if ! cargo clippy --workspace --all-targets -- -D warnings >"$log.clippy" 2>&1; then
    echo "check: clippy fails (see $log.clippy)"
    exit 2
fi
echo "check: clippy clean"
tools/g3.sh >"$log.g3" 2>&1
tail -n 1 "$log.g3"
# Stamped only when the tree that passed is still the one there.
if [ -n "$before" ] && [ "$(key)" = "$before" ]; then
    { echo "$before"; cat "$log.g3"; } >"$stamp.new" && mv "$stamp.new" "$stamp"
    echo "check: passed, stamped for tree $(git rev-parse --short 'HEAD^{tree}')"
else
    echo "check: passed (tree not clean: no stamp)"
fi

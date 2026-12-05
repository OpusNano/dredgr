#!/usr/bin/env bash
# The arm64 job's speed and memory sanity run: `cargo xtask bench b` (G1, idle memory, and
# the B rows, local overhead per search: docs/TARGETS.md; ~90 s each) on each arm64 build this
# commit packaged, as shipped (unpacked from its archive), against the mock in the rig.
# Markdown on stdout for the job summary: each row's id and measures as the bench prints them
# with BENCH_NO_LOG (appended nowhere: the bench log holds only numbers from the dedicated
# benchmark machine). Exit 1 if a bench fails. It stands in for a run on arm64 hardware by hand:
# no target to meet, a record.
#   tools/release/sanity.sh >>"$GITHUB_STEP_SUMMARY"
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
commit=$(git rev-parse --short HEAD)
work=.scratch/sanity
rm -rf "$work"
mkdir -p "$work"
cargo build --quiet --release -p dredgr-mock >&2
rig/ns.sh up >&2

echo "## arm64 sanity run ($commit, $(nproc) cores, $(uname -m))"
found=0
for a in target/package/dredgr-*-"$commit"-aarch64-linux-*.tar.gz; do
    case $a in *.debug.tar.gz) continue ;; esac
    [ -f "$a" ] || continue
    found=$((found + 1))
    name=$(basename "$a" .tar.gz)
    mkdir -p "$work/$name"
    tar -xzf "$a" -C "$work/$name" --strip-components=1
    echo
    echo "### $name"
    echo
    if ! DREDGR_BIN="$root/$work/$name/dredgr" BENCH_NO_LOG=1 cargo xtask bench b >"$work/$name.log" 2>&1; then
        echo "The bench failed:"
        echo '```'
        tail -n 30 "$work/$name.log"
        echo '```'
        exit 1
    fi
    echo '```'
    sed -n '/^BENCH_NO_LOG=1: /,$p' "$work/$name.log"
    echo '```'
done
[ "$found" -gt 0 ] || { echo "sanity: no arm64 package of $commit in target/package" >&2; exit 1; }

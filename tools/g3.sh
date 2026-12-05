#!/usr/bin/env bash
# The install size (bench row G3 in docs/TARGETS.md) of the current commit: the release build of
# the server, stripped, its size in bytes compared with the nearest size recorded for an earlier
# commit.
#
#   tools/g3.sh
#
# A clean tree records the size for HEAD in .rig/g3/<sha> (outside the repo) and compares it with
# the nearest recorded ancestor of HEAD's parent: the growth of the last commit. A tree with changes
# records nothing and compares with the nearest record at or before HEAD: the growth of the work
# in progress. The build is the bench's own (target/release/dredgr), so it is a no-op when that is
# current. Exit 0 whatever the size did (a growth is reported, never fatal); 1 if the build fails.
set -u
cd "$(dirname "$0")/.." || exit 1
mkdir -p .rig/g3
# -j 4: at most four fat-LTO release rustc at once (four at once took 6.7 GB on an x86_64 build
# host; more would not fit a host with 8 GB of memory).
if ! cargo build --quiet --release -j 4 -p dredgr-server --bin dredgr; then
    echo "G3: the release build failed"
    exit 1
fi
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
strip -o "$tmp" target/release/dredgr || { echo "G3: strip failed"; exit 1; }
size=$(stat -c %s "$tmp")
head=$(git rev-parse HEAD)
if [ -z "$(git status --porcelain)" ]; then
    echo "$size" > ".rig/g3/$head"
    what="$(git rev-parse --short HEAD)"
    from="$head~1"
else
    what="$(git rev-parse --short HEAD) with uncommitted changes (not recorded)"
    from="$head"
fi
mb() { awk -v b="$1" 'BEGIN { printf "%.2f MB", b / 1048576 }'; }
base=
for c in $(git rev-list --max-count=500 "$from" 2>/dev/null); do
    [ -f ".rig/g3/$c" ] && { base=$c; break; }
done
if [ -z "$base" ]; then
    echo "G3: $size bytes ($(mb "$size")) at $what; no earlier record to compare with"
    exit 0
fi
old=$(cat ".rig/g3/$base")
diff=$((size - old))
pct=$(awk -v d="$diff" -v o="$old" 'BEGIN { printf "%+.2f%%", 100 * d / o }')
line="G3: $size bytes ($(mb "$size")) at $what; $(printf '%+d' "$diff") bytes ($pct) against $old at $(git rev-parse --short "$base")"
if [ "$diff" -gt 0 ]; then echo "$line: GREW, report it (AGENTS.md)"; else echo "$line"; fi

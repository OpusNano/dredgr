#!/usr/bin/env bash
# The upstream watch's comparing and filing, offline: a made-up upstream state against a baseline
# that differs from it in every kind of line, the issues kept in a local file. Exit 0 when every
# finding is opened once, a second run opens nothing, a new upstream commit updates its open
# issue, a closed issue stays closed until its finding changes, and a definitions pin is reported
# once it is over 14 days old with changed definitions, its open issue updated rather than filed
# again. A RustSec advisory affecting a locked crate is reported with its affected and fixed
# versions (a withdrawn one, or one not from RustSec, is not), and a Cargo.lock no advisory affects
# reports none.
#
#   tools/upstream/test.sh
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
mkdir -p "$root/.scratch"
t=$(mktemp -d "$root/.scratch/upstream-test.XXXXXX")
trap 'rm -rf "$t"' EXIT
w=$here/watch.sh
fail() { echo "upstream test: $*" >&2; exit 1; }

st=$t/state
mkdir -p "$st/commits/prowlarr" "$st/commits/jackett"
printf 'CURRENT_VERSION=11\nMAX_VERSION=13\n' >"$st/versions"
printf 'v11\nv12\nv13\n' >"$st/folders"
printf 'a.yml\nnew.yml\n' >"$st/blocklist"
printf 'AlphaRatio\nFresh\n' >"$st/natives.prowlarr"
printf 'AlphaRatio\n' >"$st/natives.jackett"
printf 'jackett broken.yml\tline 3 (search): no\n' >"$st/unloaded"
printf 'c3 https://example.invalid/c3 Third\nc2 https://example.invalid/c2 Second\nc1 https://example.invalid/c1 First\n' >"$st/commits/prowlarr/AlphaRatio.cs"
printf 'g1 https://example.invalid/g1 Base\n' >"$st/commits/prowlarr/Gazelle"
printf 'j1 https://example.invalid/j1 Jackett\n' >"$st/commits/jackett/AlphaRatio.cs"
printf 'github.com/A/a v2\ngithub.com/B/b v1\ngitlab.com/C/c c2\n' >"$st/releases"
printf 'p1 2026-12-01T05:00:00Z 86400 3\n' >"$st/pin"
mkdir -p "$st/osv"
printf 'foo 1.2.3\nbar 0.5.0\nfoo 2.0.1\n' >"$st/locked"
cat >"$st/osv/batch.json" <<'EOF'
{"results": [{"vulns": [{"id": "RUSTSEC-2099-0001"}]}, {},
  {"vulns": [{"id": "GHSA-aaaa-bbbb-cccc"}, {"id": "RUSTSEC-2099-0001"}, {"id": "RUSTSEC-2099-0002"}]}]}
EOF
cat >"$st/osv/RUSTSEC-2099-0001.json" <<'EOF'
{"id": "RUSTSEC-2099-0001", "summary": "Made-up\nhole", "withdrawn": null,
 "affected": [{"package": {"name": "foo", "ecosystem": "crates.io"}, "database_specific": {"informational": null},
   "ranges": [{"type": "SEMVER", "events": [{"introduced": "0.0.0-0"}, {"fixed": "1.5.0"}, {"introduced": "2.0.0"}, {"fixed": "2.0.4"}]}]}]}
EOF
cat >"$st/osv/RUSTSEC-2099-0002.json" <<'EOF'
{"id": "RUSTSEC-2099-0002", "summary": "Withdrawn", "withdrawn": "2099-01-02T00:00:00Z",
 "affected": [{"package": {"name": "foo", "ecosystem": "crates.io"}, "ranges": [{"type": "SEMVER", "events": [{"introduced": "0.0.0-0"}]}]}]}
EOF

cat >"$t/baseline" <<'EOF'
# a comment
versions CURRENT_VERSION=11
versions MAX_VERSION=12
versions MIN_VERSION=11
folder v11
folder v12
blocked a.yml
blocked old.yml
native prowlarr AlphaRatio
native prowlarr Gone
native jackett AlphaRatio
unloaded prowlarr fixed.yml
release github.com/A/a v1
release github.com/B/b v1
watch alpharatio prowlarr AlphaRatio.cs c1
watch gazelle-base prowlarr Gazelle g1
watch alpharatio jackett AlphaRatio.cs j1
advisory RUSTSEC-2099-0003
EOF

expected="Upstream: A/a has a new release
Upstream: C/c has a new commit
Upstream: Prowlarr adds the native tracker Fresh
Upstream: Prowlarr changed the native tracker alpharatio
Upstream: Prowlarr removes the native tracker Gone
Upstream: Prowlarr/Indexers adds definitions/v13
Upstream: Prowlarr/Indexers' VERSIONS no longer sets MIN_VERSION
Upstream: Prowlarr/Indexers' VERSIONS now says MAX_VERSION=13
Upstream: Prowlarr/Indexers' blocklist adds new.yml
Upstream: Prowlarr/Indexers' blocklist drops old.yml
Upstream: RustSec advisory RUSTSEC-2099-0001 affects foo
Upstream: RustSec advisory RUSTSEC-2099-0003 no longer affects Cargo.lock
Upstream: dredgr does not load Jackett's definition broken.yml
Upstream: dredgr's loader no longer refuses Prowlarr's definition fixed.yml"

"$w" findings "$st" "$t/baseline" "$t/f" >/dev/null
got=$(for f in "$t"/f/*; do head -1 "$f"; done | sort)
[ "$got" = "$expected" ] || fail "findings differ:
$(diff <(echo "$expected") <(echo "$got"))"
grep -q 'https://example.invalid/c3) Third' "$t"/f/* || fail "the new commits are not listed"
grep -q 'example.invalid/c1' "$t"/f/* && fail "a commit the baseline has seen is listed"
grep -qx 'watch alpharatio prowlarr AlphaRatio.cs c3' "$t"/f/* || fail "the baseline line to set is not given"
grep -q 'line 3 (search): no' "$t"/f/* || fail "the loader's message is not given"
grep -q '(https://github.com/A/a/compare/v1...v2)' "$t"/f/* || fail "the release's changes are not linked"
grep -qF 'release gitlab.com/C/c c2' "$t"/f/* || fail "the release's baseline line is not given"
grep -qF '[RUSTSEC-2099-0001](https://rustsec.org/advisories/RUSTSEC-2099-0001.html) (vulnerability): Made-up hole' "$t"/f/* || fail "the advisory is not named"
# shellcheck disable=SC2016 # the backquotes are Markdown
grep -qF -- '- `foo` 1.2.3 in `Cargo.lock`: affected `< 1.5.0; >= 2.0.0, < 2.0.4`, fixed in `1.5.0, 2.0.4`' "$t"/f/* || fail "the advisory's first locked version is not given"
# shellcheck disable=SC2016 # the backquotes are Markdown
grep -qF -- '- `foo` 2.0.1 in `Cargo.lock`' "$t"/f/* || fail "the advisory's second locked version is not given"
grep -qF 'advisory RUSTSEC-2099-0001`' "$t"/f/* || fail "the advisory's baseline line is not given"
grep -q 'RUSTSEC-2099-0002\|GHSA' "$t"/f/* && fail "a withdrawn or non-RustSec advisory is reported"

issues=$t/issues.json
out=$("$w" file "$t/f" --local "$issues")
[ "$out" = "upstream: 14 opened, 0 updated" ] || fail "first run: $out"
out=$("$w" file "$t/f" --local "$issues")
[ "$out" = "upstream: 0 opened, 0 updated" ] || fail "second run: $out"

sed -i '1i c4 https://example.invalid/c4 Fourth' "$st/commits/prowlarr/AlphaRatio.cs"
"$w" findings "$st" "$t/baseline" "$t/f" >/dev/null
out=$("$w" file "$t/f" --local "$issues")
[ "$out" = "upstream: 0 opened, 1 updated" ] || fail "after a new commit: $out"
jq -e 'any(.[]; .body | contains("c4) Fourth"))' "$issues" >/dev/null || fail "the issue does not list the new commit"

jq 'map(if (.title | endswith("native tracker alpharatio")) or .title == "Upstream: A/a has a new release" then .state = "CLOSED" else . end)' "$issues" >"$t/i" && mv "$t/i" "$issues"
out=$("$w" file "$t/f" --local "$issues")
[ "$out" = "upstream: 0 opened, 0 updated" ] || fail "closed issue, same finding: $out"
sed -i '1i c5 https://example.invalid/c5 Fifth' "$st/commits/prowlarr/AlphaRatio.cs"
"$w" findings "$st" "$t/baseline" "$t/f" >/dev/null
out=$("$w" file "$t/f" --local "$issues")
[ "$out" = "upstream: 1 opened, 0 updated" ] || fail "closed issue, new commit: $out"

"$w" baseline "$st" "$t/baseline" >"$t/fresh"
"$w" findings "$st" "$t/fresh" "$t/f" >/dev/null
[ -z "$(ls -A "$t/f")" ] || fail "a fresh baseline still has findings: $(head -qn1 "$t"/f/*)"
grep -qx 'watch alpharatio prowlarr AlphaRatio.cs c5' "$t/fresh" || fail "the fresh baseline does not move the watch line"
grep -qx '# a comment' "$t/fresh" || fail "the fresh baseline drops the comments"
pinned() {
    printf 'p1 2026-12-01T05:00:00Z %s %s\n' "$1" "$2" >"$st/pin"
    "$w" findings "$st" "$t/fresh" "$t/f" >/dev/null
    head -qn1 "$t"/f/* 2>/dev/null || true
}
stale="Upstream: the pinned definitions are more than two weeks old"
[ -z "$(pinned $((14 * 86400)) 3)" ] || fail "a pin of exactly 14 days is reported"
[ -z "$(pinned $((30 * 86400)) 0)" ] || fail "an old pin with no changed definition is reported"
[ "$(pinned $((14 * 86400 + 1)) 3)" = "$stale" ] || fail "a pin over 14 days old is not reported"
grep -qF 'of 2026-12-01, 14 days ago, and 3 definition files differ' "$t"/f/* || fail "the pin's age and changed files are not named"
out=$("$w" file "$t/f" --local "$issues")
[ "$out" = "upstream: 1 opened, 0 updated" ] || fail "stale pin: $out"
[ "$(pinned $((15 * 86400)) 4)" = "$stale" ] || fail "a day later the stale pin is not reported"
out=$("$w" file "$t/f" --local "$issues")
[ "$out" = "upstream: 0 opened, 1 updated" ] || fail "stale pin a day later: $out"
jq -e --arg t "$stale" '[.[] | select(.title == $t)] | length == 1 and (.[0].body | contains("15 days ago, and 4 definition files"))' "$issues" >/dev/null ||
    fail "the stale pin's issue is not the one updated"
grep -qx 'advisory RUSTSEC-2099-0001' "$t/fresh" || fail "the fresh baseline does not accept the advisory"
grep -q '^advisory RUSTSEC-2099-000[23]' "$t/fresh" && fail "the fresh baseline keeps a withdrawn or gone advisory"
echo '{"results": [{}, {}, {}]}' >"$st/osv/batch.json"
grep -v '^advisory ' "$t/fresh" >"$t/clean"
"$w" findings "$st" "$t/clean" "$t/f" >/dev/null
! grep -qs RustSec "$t"/f/* || fail "a Cargo.lock with no advisory has advisory findings"
echo "upstream test: passed"

#!/usr/bin/env bash
# What changed upstream that may need work in dredgr, reported as GitHub issues: Prowlarr/Indexers'
# schema versions and blocklist, the upstream definitions dredgr's loader refuses, Prowlarr's and
# Jackett's native trackers (added, removed, and commits touching the ones dredgr also has as
# native code), new releases of the apps pinned in rig/pins.env, a definitions pin
# (`DEFINITIONS_COMMIT` there) more than two weeks old while master's definitions differ from it,
# and RustSec advisories that affect a crate version in Cargo.lock.
# Run daily by .github/workflows/upstream.yml; runs the same way locally.
#
#   tools/upstream/watch.sh state <dir>
#       Fetch upstream into <dir> (made empty first): the archives of Prowlarr/Indexers and
#       Jackett from GitHub, the native trackers' file trees and, for each `watch` line of the
#       baseline, the last 100 commits touching its path (GitHub's API through `gh`), each pinned
#       app's newest release that is not a prerelease (LazyLibrarian, which has no releases: the
#       newest commit of its default branch, GitLab's API), and the definitions at the pinned
#       commit with that commit's date, and the RustSec advisories of the crates.io packages
#       in Cargo.lock (OSV's API, which matches the versions: https://osv.dev). The
#       definitions dredgr would install (the server's `examples/install.rs`) are loaded by the
#       engine (`examples/load.rs`). No traffic to any tracker.
#   tools/upstream/watch.sh findings <state> <baseline> <out>
#       Compare: one file per finding in <out> (made empty first), its first line the issue's
#       title, the rest its body. Offline.
#   tools/upstream/watch.sh file <findings> [--dry-run | --local <issues.json>]
#       Open an issue for each finding, or update the open one of the same title when its body
#       changed. A closed issue of that title and body is left closed: the finding was seen and
#       let be. New issues go to the lowest open milestone. --dry-run prints what it would do;
#       --local keeps the issues in a JSON file instead of on GitHub (the tests).
#   tools/upstream/watch.sh run [--dry-run]
#       state, findings and file in one go, in .scratch/upstream.
#   tools/upstream/watch.sh baseline <state> [<baseline>]
#       Print the baseline <state> gives: everything as it is upstream now, the `watch` paths of
#       <baseline> (default the repository's) each at its newest commit.
#
# The baseline (tools/upstream/baseline) is what dredgr has already taken into account. It moves
# forward in the commit that fixes a finding: each issue's body says which lines to change.
# The issues are found by title, so a title never holds anything that changes between runs.
#
# Needs bash, curl, awk, unzip, jq, gh (logged in, or GH_TOKEN set) and cargo.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
repo=${DREDGR_REPO:-OpusNano/dredgr}

gh_repo() { case $1 in prowlarr) echo Prowlarr/Prowlarr ;; jackett) echo Jackett/Jackett ;; *) return 1 ;; esac; }
branch() { case $1 in prowlarr) echo develop ;; jackett) echo master ;; esac; }
natives_dir() { case $1 in prowlarr) echo src/NzbDrone.Core/Indexers/Definitions ;; jackett) echo src/Jackett.Common/Indexers/Definitions ;; esac; }
shown() { case $1 in prowlarr) echo Prowlarr ;; jackett) echo Jackett ;; esac; }
INDEXERS=https://codeload.github.com/Prowlarr/Indexers/zip/refs/heads/master
JACKETT=https://codeload.github.com/Jackett/Jackett/zip/refs/heads/master
OSV=https://api.osv.dev/v1

die() { echo "upstream: $*" >&2; exit 1; }

schemas() {
    sed -n 's/^pub const SCHEMAS: \[u32; 2\] = \[\([0-9]*\), \([0-9]*\)\];/\1 \2/p' "$root/crates/dredgr-server/src/upstream.rs" | grep . || die "SCHEMAS not found in crates/dredgr-server/src/upstream.rs"
}

flat() { tr '/' '~' <<<"$1"; }

state() {
    local dir=$1 base=${2:-$here/baseline}
    rm -rf "$dir" && mkdir -p "$dir/zip" "$dir/defs/prowlarr" "$dir/defs/jackett" "$dir/commits"
    curl -sSfL --retry 3 -o "$dir/zip/indexers.zip" "$INDEXERS"
    curl -sSfL --retry 3 -o "$dir/zip/jackett.zip" "$JACKETT"
    (cd "$dir/zip" && unzip -qo indexers.zip 'Indexers-master/VERSIONS' 'Indexers-master/scripts/blocklist.txt' 'Indexers-master/definitions/*')
    local pi=$dir/zip/Indexers-master
    grep -E '^[A-Z_]+=' "$pi/VERSIONS" | sort >"$dir/versions"
    find "$pi/definitions" -mindepth 1 -maxdepth 1 -type d -name 'v*' -printf '%f\n' | sort >"$dir/folders"
    sed 's/[[:space:]]//g' "$pi/scripts/blocklist.txt" | grep -E '^[A-Za-z0-9._-]+\.yml$' | sort -u >"$dir/blocklist"
    (cd "$root" && cargo build -q -p dredgr-engine --example load && cargo build -q -p dredgr-server --example install)
    local load install
    load=$(cd "$root" && cargo metadata -q --format-version 1 --no-deps | jq -r .target_directory)/debug/examples/load
    install=$(dirname "$load")/install
    "$install" "$dir/defs/prowlarr" "$dir/zip/indexers.zip"
    "$install" "$dir/defs/jackett" "$dir/zip/jackett.zip" "$pi/scripts/blocklist.txt"
    : >"$dir/unloaded"
    for s in prowlarr jackett; do
        find "$dir/defs/$s" -name '*.yml' -print0 | sort -z | xargs -0 -r "$load" | sed "s/^/$s /" >>"$dir/unloaded"
    done
    for s in prowlarr jackett; do
        gh api "repos/$(gh_repo $s)/git/trees/$(branch $s)?recursive=1" >"$dir/tree.json"
        [ "$(jq .truncated "$dir/tree.json")" = false ] || die "$(gh_repo $s)'s tree is truncated"
        jq -r --arg d "$(natives_dir $s)/" '.tree[] | select(.path | startswith($d)) | .path | ltrimstr($d) | split("/")[0] | rtrimstr(".cs")' "$dir/tree.json" | sort -u >"$dir/natives.$s"
        rm "$dir/tree.json"
    done
    local label s path sha
    while read -r label s path sha; do
        mkdir -p "$dir/commits/$s"
        gh api "repos/$(gh_repo "$s")/commits?sha=$(branch "$s")&per_page=100&path=$(natives_dir "$s")/$path" \
            --jq '.[] | "\(.sha) \(.html_url) \(.commit.message | split("\n")[0])"' >"$dir/commits/$s/$(flat "$path")"
        [ -s "$dir/commits/$s/$(flat "$path")" ] || echo "upstream: no commit touches $s $path (watched for $label)" >&2
    done < <(grep '^watch ' "$base" | cut -d' ' -f2-)
    for a in Prowlarr/Prowlarr Sonarr/Sonarr Radarr/Radarr Lidarr/Lidarr Whisparr/Whisparr Readarr/Readarr mylar3/mylar3; do
        gh api "repos/$a/releases?per_page=100" --jq 'map(select(.prerelease | not))[0].tag_name // empty' | sed "s|^|github.com/$a |"
    done >"$dir/releases.all"
    curl -sSfL --retry 3 'https://gitlab.com/api/v4/projects/LazyLibrarian%2FLazyLibrarian/repository/commits?per_page=1' |
        jq -er '"gitlab.com/LazyLibrarian/LazyLibrarian \(.[0].id // error("no commit"))"' >>"$dir/releases.all"
    sort "$dir/releases.all" >"$dir/releases"
    local pin date
    pin=$(sed -n 's/^DEFINITIONS_COMMIT=//p' "$root/rig/pins.env")
    [ -n "$pin" ] || die "DEFINITIONS_COMMIT not found in rig/pins.env"
    curl -sSfL --retry 3 -o "$dir/zip/pinned.zip" "https://codeload.github.com/Prowlarr/Indexers/zip/$pin"
    (cd "$dir/zip" && unzip -qo pinned.zip "Indexers-$pin/definitions/*")
    date=$(gh api "repos/Prowlarr/Indexers/commits/$pin" --jq .commit.committer.date)
    echo "$pin $date $(($(date +%s) - $(date -d "$date" +%s))) $(changed_definitions "$dir/zip/Indexers-$pin" "$pi")" >"$dir/pin"
    osv "$dir"
}

# The crates.io packages of Cargo.lock as `<name> <version>` lines, in the file's order.
locked() {
    awk '/^\[\[package\]\]/ { n = v = "" }
        /^name = / { n = $3 } /^version = / { v = $3 }
        /^source = "registry\+https:\/\/github.com\/rust-lang\/crates.io-index"$/ { gsub(/"/, "", n); gsub(/"/, "", v); print n, v }' "$1"
}

# Into <dir>: `locked`, `osv/batch.json` (OSV's answer for each locked line, in the same order)
# and `osv/<id>.json` for each RustSec advisory named there.
osv() {
    local dir=$1 id
    mkdir -p "$dir/osv"
    locked "$root/Cargo.lock" >"$dir/locked"
    [ -s "$dir/locked" ] || die "no crates.io package found in Cargo.lock"
    # OSV's limit for one batch.
    [ "$(wc -l <"$dir/locked")" -le 1000 ] || die "Cargo.lock has over 1000 packages: query OSV in batches"
    jq -R 'split(" ") | {package: {name: .[0], ecosystem: "crates.io"}, version: .[1]}' "$dir/locked" | jq -s '{queries: .}' |
        curl -sSfL --retry 3 -H 'Content-Type: application/json' --data-binary @- -o "$dir/osv/batch.json" "$OSV/querybatch"
    jq -e --slurpfile l <(jq -R . "$dir/locked") '(.results | length) == ($l | length) and all(.results[]; .next_page_token == null)' "$dir/osv/batch.json" >/dev/null ||
        die "OSV's answer does not match Cargo.lock's packages one for one, or is paged"
    for id in $(jq -r '[.results[].vulns[]?.id | select(test("^RUSTSEC-[0-9]{4}-[0-9]{4,}$"))] | unique[]' "$dir/osv/batch.json"); do
        curl -sSfL --retry 3 -o "$dir/osv/$id.json" "$OSV/vulns/$id"
    done
}

# The RustSec advisories that affect a locked package, from what `osv` fetched into <state>: one
# tab-separated line per advisory, crate and locked version: id, crate, version, kind
# (`vulnerability`, `unmaintained`, `unsound`...), affected versions, fixed versions, summary.
# A withdrawn advisory affects nothing.
advisories() {
    local st=$1
    [ -f "$st/osv/batch.json" ] || die "no OSV answer in $st: run state again"
    find "$st/osv" -name 'RUSTSEC-*.json' -print0 | sort -z | xargs -0 -r cat |
        jq -rn --slurpfile b "$st/osv/batch.json" --rawfile l "$st/locked" '
        def bounds:
            reduce .events[] as $e ({out: [], cur: null};
                if $e.introduced then .cur = (if $e.introduced == "0" or $e.introduced == "0.0.0-0" then [] else [">= \($e.introduced)"] end)
                elif $e.fixed then .out += [(.cur // []) + ["< \($e.fixed)"] | join(", ")] | .cur = null
                elif $e.last_affected then .out += [(.cur // []) + ["<= \($e.last_affected)"] | join(", ")] | .cur = null
                else . end)
            | .out + (if .cur == null then [] elif .cur == [] then ["all"] else [.cur | join(", ")] end);
        ([inputs] | INDEX(.id)) as $by
        | ($l | split("\n") | map(select(. != "") | split(" "))) as $locked
        | [range($b[0].results | length) as $i
           | $b[0].results[$i].vulns[]?.id | select(startswith("RUSTSEC-"))
           | ($by[.] // error("no details fetched for \(.)")) | select(.withdrawn == null) | . as $a
           | $locked[$i] as [$name, $version]
           | $a.affected[] | select(.package.ecosystem == "crates.io" and .package.name == $name)
           | [$a.id, $name, $version, (.database_specific.informational // "vulnerability"),
              ([.ranges[]? | select(.type == "SEMVER") | bounds[]] | join("; ")),
              ([.ranges[]?.events[]?.fixed // empty] | join(", ")),
              ($a.summary // "" | gsub("\\s+"; " ") | if . == "" then "no summary" else . end)]
           | @tsv] | unique[]'
}

hashes() { (cd "$1/definitions" && find . -type f -print0 | xargs -0 -r sha256sum | sort); }

# The number of files under definitions/ added, removed or changed between two trees.
changed_definitions() {
    comm -3 <(hashes "$1") <(hashes "$2") | sed 's/^\t//' | cut -d' ' -f3- | sort -u | wc -l
}

kind() { sed -n "s/^$1 //p" "$2" | sort -u; }

finding() {
    local out=$1 title=$2
    { echo "$title"; cat; } >"$out/$(printf '%s' "$title" | sha256sum | cut -c1-16)"
}

findings() {
    local st=$1 base=$2 out=$3 x s file why a v was what c
    rm -rf "$out" && mkdir -p "$out"
    local t; t=$(mktemp -d "$root/.scratch/upstream-find.XXXXXX")
    kind versions "$base" >"$t/versions"
    comm -13 "$t/versions" "$st/versions" | while read -r x; do
        # shellcheck disable=SC2016 # the backquotes are Markdown
        finding "$out" "Upstream: Prowlarr/Indexers' VERSIONS now says ${x%%=*}=${x#*=}" <<EOF
Prowlarr/Indexers' \`VERSIONS\` file now says \`$x\` (the baseline has $(grep "^${x%%=*}=" "$t/versions" | sed 's/.*/`&`/' | grep . || echo "no ${x%%=*}")). A new schema version may need the engine to read it: see what the definitions of that version use that the engine does not know.

When dredgr reads it, the fixing commit sets \`versions $x\` in \`tools/upstream/baseline\`.
EOF
    done
    comm -23 "$t/versions" "$st/versions" | while read -r x; do
        grep -q "^${x%%=*}=" "$st/versions" && continue
        finding "$out" "Upstream: Prowlarr/Indexers' VERSIONS no longer sets ${x%%=*}" <<EOF
Prowlarr/Indexers' \`VERSIONS\` file no longer sets \`${x%%=*}\` (the baseline has \`$x\`).

The fixing commit removes \`versions $x\` from \`tools/upstream/baseline\`.
EOF
    done
    kind folder "$base" >"$t/folders"
    comm -13 "$t/folders" "$st/folders" | while read -r x; do
        if schemas | tr ' ' '\n' | grep -qx "${x#v}"; then
            why="a schema version dredgr reads: see that its definitions load (the loader's refusals are reported apart)."
        else
            why="a schema version dredgr does not read yet (it reads $(schemas | sed 's/\([0-9]*\) \([0-9]*\)/v\1 and v\2/')). Find what its definitions use that the engine does not know, then read it (\`SCHEMAS\` in \`crates/dredgr-server/src/upstream.rs\`)."
        fi
        finding "$out" "Upstream: Prowlarr/Indexers adds definitions/$x" <<EOF
Prowlarr/Indexers has a new folder \`definitions/$x\`: $why

The fixing commit adds \`folder $x\` to \`tools/upstream/baseline\`.
EOF
    done
    comm -23 "$t/folders" "$st/folders" | while read -r x; do
        finding "$out" "Upstream: Prowlarr/Indexers drops definitions/$x" <<EOF
Prowlarr/Indexers no longer has the folder \`definitions/$x\`. If dredgr reads that version, its definitions stop being updated.

The fixing commit removes \`folder $x\` from \`tools/upstream/baseline\`.
EOF
    done
    kind unloaded "$base" >"$t/unloaded"
    cut -f1 "$st/unloaded" | sort -u >"$t/now"
    comm -13 "$t/unloaded" "$t/now" | while read -r s file; do
        why=$(grep -F "$s $file	" "$st/unloaded" | head -1 | cut -f2-)
        finding "$out" "Upstream: dredgr does not load $(shown "$s")'s definition $file" <<EOF
dredgr's loader refuses $(shown "$s")'s definition \`$file\`, which the server installs from $(shown "$s" | sed 's/Prowlarr/Prowlarr\/Indexers/'):

\`\`\`
$why
\`\`\`

Load it, or keep refusing it with the reason in \`verify/EXPLAINED.toml\`; either way the fixing commit adds \`unloaded $s $file\` to \`tools/upstream/baseline\` if it still does not load.
EOF
    done
    comm -23 "$t/unloaded" "$t/now" | while read -r s file; do
        finding "$out" "Upstream: dredgr's loader no longer refuses $(shown "$s")'s definition $file" <<EOF
The baseline lists $(shown "$s")'s \`$file\` as a definition dredgr does not load, but it now loads, or upstream no longer has it. Left in the baseline, the entry would hide the definition breaking again.

The fixing commit removes \`unloaded $s $file\` from \`tools/upstream/baseline\`.
EOF
    done
    for s in prowlarr jackett; do
        kind "native $s" "$base" >"$t/natives"
        comm -13 "$t/natives" "$st/natives.$s" | while read -r x; do
            finding "$out" "Upstream: $(shown "$s") adds the native tracker $x" <<EOF
$(shown "$s") has a new native tracker (or helper) \`$x\` in [\`$(natives_dir "$s")\`](https://github.com/$(gh_repo "$s")/tree/$(branch "$s")/$(natives_dir "$s")). See whether dredgr should have it.

The fixing commit adds \`native $s $x\` to \`tools/upstream/baseline\`.
EOF
        done
        comm -23 "$t/natives" "$st/natives.$s" | while read -r x; do
            finding "$out" "Upstream: $(shown "$s") removes the native tracker $x" <<EOF
$(shown "$s") no longer has the native tracker (or helper) \`$x\` in \`$(natives_dir "$s")\`: the site may be gone or have moved to a definition. See whether dredgr's own should follow.

The fixing commit removes \`native $s $x\` from \`tools/upstream/baseline\`.
EOF
        done
    done
    local labels
    labels=$(kind watch "$base" | cut -d' ' -f1,2 | sort -u)
    while read -r label s; do
        [ -n "$label" ] || continue
        : >"$t/new" && : >"$t/lines"
        while read -r path sha; do
            local f
            f=$st/commits/$s/$(flat "$path")
            [ -f "$f" ] || die "no commits fetched for $s $path: run state with this baseline"
            [ -s "$f" ] || continue
            if grep -q "^$sha " "$f"; then
                sed "/^$sha /,\$d" "$f" >"$t/path.new"
            else
                echo "- \`$path\`: the baseline's commit $sha is not among its last $(wc -l <"$f") commits; the newest:" >>"$t/new"
                head -5 "$f" >"$t/path.new"
            fi
            [ -s "$t/path.new" ] || continue
            # shellcheck disable=SC2016 # the backquotes are Markdown
            sed 's/^\([0-9a-f]*\) \([^ ]*\) \(.*\)/- [`\1`](\2) \3/; s/^- \[`\([0-9a-f]\{10\}\)[0-9a-f]*`/- [`\1`/' "$t/path.new" | sed "s|$| (\`$path\`)|" >>"$t/new"
            echo "watch $label $s $path $(head -1 "$f" | cut -d' ' -f1)" >>"$t/lines"
        done < <(kind watch "$base" | awk -v l="$label" -v s="$s" '$1 == l && $2 == s { print $3, $4 }')
        [ -s "$t/new" ] || continue
        finding "$out" "Upstream: $(shown "$s") changed the native tracker $label" <<EOF
$(shown "$s") committed changes to its native tracker for \`$label\`, which dredgr has as native code too. A change there often follows a change on the site: see whether dredgr's tracker needs the same.

$(cat "$t/new")

The fixing commit sets these lines in \`tools/upstream/baseline\`:

\`\`\`
$(cat "$t/lines")
\`\`\`
EOF
    done <<<"$labels"
    kind blocked "$base" >"$t/blocked"
    comm -13 "$t/blocked" "$st/blocklist" | while read -r x; do
        finding "$out" "Upstream: Prowlarr/Indexers' blocklist adds $x" <<EOF
Prowlarr/Indexers' \`scripts/blocklist.txt\` now names \`$x\`: dredgr stops installing Jackett's \`$x\` (indexers that use it keep the copy they have). See why upstream blocks it, and whether \`BLOCKLIST_COPY\` in \`crates/dredgr-server/src/upstream.rs\` should follow.

The fixing commit adds \`blocked $x\` to \`tools/upstream/baseline\`.
EOF
    done
    comm -23 "$t/blocked" "$st/blocklist" | while read -r x; do
        finding "$out" "Upstream: Prowlarr/Indexers' blocklist drops $x" <<EOF
Prowlarr/Indexers' \`scripts/blocklist.txt\` no longer names \`$x\`: dredgr installs Jackett's \`$x\` again. See whether \`BLOCKLIST_COPY\` in \`crates/dredgr-server/src/upstream.rs\` should follow.

The fixing commit removes \`blocked $x\` from \`tools/upstream/baseline\`.
EOF
    done
    kind release "$base" >"$t/releases"
    comm -13 "$t/releases" "$st/releases" | while read -r a v; do
        case $a in gitlab.com/*) what=commit c=-/compare ;; *) what=release c=compare ;; esac
        was=$(awk -v a="$a" '$1 == a { print $2 }' "$t/releases")
        if [ -z "$was" ]; then was=none; else was="\`$was\`: [the changes since](https://$a/$c/$was...$v)"; fi
        finding "$out" "Upstream: ${a#*/} has a new $what" <<EOF
[${a#*/}](https://$a)'s newest $what is \`$v\` (the baseline has $was). dredgr syncs its indexers to this app or tests against it: see whether what it reads from dredgr or sends it changed, and whether its pin in \`rig/pins.env\` should move (and the recordings with it).

The fixing commit sets \`release $a $v\` in \`tools/upstream/baseline\`.
EOF
    done
    local pin date age changed
    [ -f "$st/pin" ] || die "no definitions pin in $st: run state again"
    read -r pin date age changed <"$st/pin"
    if [ "$age" -gt $((14 * 86400)) ] && [ "$changed" -gt 0 ]; then
        finding "$out" "Upstream: the pinned definitions are more than two weeks old" <<EOF
\`DEFINITIONS_COMMIT\` in \`rig/pins.env\` pins Prowlarr/Indexers at [\`${pin:0:10}\`](https://github.com/Prowlarr/Indexers/commit/$pin) of ${date%%T*}, $((age / 86400)) days ago, and $changed definition files differ on master since ([the changes](https://github.com/Prowlarr/Indexers/compare/$pin...master)). The recordings and \`docs/COVERAGE.md\` describe those older files, not the ones dredgr installs for its users.

The fixing commit moves \`DEFINITIONS_COMMIT\` to a newer commit of master (\`rig/fetch.sh definitions\`), with the recordings made again on it (\`cargo xt corpus\`) and what they show fixed.
EOF
    fi
    advisories "$st" >"$t/advisories"
    kind advisory "$base" >"$t/accepted"
    cut -f1 "$t/advisories" | sort -u >"$t/ids"
    comm -13 "$t/accepted" "$t/ids" | while read -r x; do
        grep "^$x	" "$t/advisories" >"$t/hit"
        # shellcheck disable=SC2016 # the backquotes are Markdown
        finding "$out" "Upstream: RustSec advisory $x affects $(cut -f2 "$t/hit" | sort -u | paste -sd, | sed 's/,/, /g')" <<EOF
[$x](https://rustsec.org/advisories/$x.html) ($(head -1 "$t/hit" | cut -f4)): $(head -1 "$t/hit" | cut -f7)

$(awk -F'\t' '{ printf "- `%s` %s in `Cargo.lock`: affected `%s`, %s\n", $2, $3, ($5 == "" ? "all" : $5), ($6 == "" ? "no fixed version yet" : "fixed in `" $6 "`") }' "$t/hit")

Move the crate to a version the advisory does not affect (\`cargo update -p <crate>\`, or update what pulls it in), which ends the finding. If dredgr cannot be affected, or nothing fixes it yet, the fixing commit adds \`advisory $x\` to \`tools/upstream/baseline\` instead and says why.
EOF
    done
    comm -23 "$t/accepted" "$t/ids" | while read -r x; do
        finding "$out" "Upstream: RustSec advisory $x no longer affects Cargo.lock" <<EOF
The baseline accepts [$x](https://rustsec.org/advisories/$x.html), but no crate version in \`Cargo.lock\` is affected by it any more (or it was withdrawn). Left in the baseline, the entry would hide the advisory if an affected version came back.

The fixing commit removes \`advisory $x\` from \`tools/upstream/baseline\`.
EOF
    done
    rm -rf "$t"
    echo "upstream: $(find "$out" -type f | wc -l) findings in $out"
}

baseline() {
    local st=$1 base=${2:-$here/baseline} label s path sha
    sed -n '/^#/p' "$base"
    sed 's/^/versions /' "$st/versions"
    sed 's/^/folder /' "$st/folders"
    sed 's/^/blocked /' "$st/blocklist"
    for s in prowlarr jackett; do sed "s/^/native $s /" "$st/natives.$s"; done
    cut -f1 "$st/unloaded" | sed 's/^/unloaded /' | sort -u
    sed 's/^/release /' "$st/releases"
    kind watch "$base" | while read -r label s path sha; do
        sha=$(head -1 "$st/commits/$s/$(flat "$path")" | cut -d' ' -f1)
        echo "watch $label $s $path ${sha:-none}"
    done
    advisories "$st" | cut -f1 | sort -u | sed 's/^/advisory /'
}

# GitHub keeps an issue body without CR and trailing blank space.
NORM='gsub("\r"; "") | sub("\\s+$"; "")'

file_findings() {
    local dir=$1 mode=${2:-gh} local=${3:-} issues milestone f title body n opened=0 updated=0
    issues=$(mktemp "$root/.scratch/upstream-issues.XXXXXX")
    case $mode in
        --local) [ -f "$local" ] || echo '[]' >"$local"; cp "$local" "$issues"; milestone=local ;;
        gh | --dry-run)
            gh issue list --repo "$repo" --state all --limit 5000 --json number,title,state,body >"$issues"
            milestone=$(gh api "repos/$repo/milestones?state=open&per_page=100" --jq '.[].title' | sort -V | head -1)
            [ -n "$milestone" ] || die "$repo has no open milestone" ;;
        *) die "file: unknown mode $mode" ;;
    esac
    for f in "$dir"/*; do
        [ -f "$f" ] || continue
        title=$(head -1 "$f")
        body=$(tail -n +2 "$f")
        n=$(jq -r --arg t "$title" '[.[] | select(.title == $t and (.state | ascii_downcase) == "open")][0].number // empty' "$issues")
        if [ -n "$n" ]; then
            if jq -e --arg t "$title" --argjson n "$n" --arg b "$body" ".[] | select(.number == \$n) | (.body | $NORM) == (\$b | $NORM)" "$issues" >/dev/null; then
                continue
            fi
            updated=$((updated + 1))
            case $mode in
                --local) jq --argjson n "$n" --arg b "$body" 'map(if .number == $n then .body = $b else . end)' "$local" >"$local.new" && mv "$local.new" "$local" ;;
                --dry-run) echo "would update #$n: $title" ;;
                gh) gh issue edit "$n" --repo "$repo" --body "$body" >/dev/null && echo "updated #$n: $title" ;;
            esac
            continue
        fi
        if jq -e --arg t "$title" --arg b "$body" "any(.[]; .title == \$t and (.body | $NORM) == (\$b | $NORM))" "$issues" >/dev/null; then
            continue
        fi
        opened=$((opened + 1))
        case $mode in
            --local) jq --arg t "$title" --arg b "$body" --arg m "$milestone" '. + [{number: (length + 1), title: $t, state: "OPEN", body: $b, milestone: $m}]' "$local" >"$local.new" && mv "$local.new" "$local" ;;
            --dry-run) echo "would open ($milestone): $title" ;;
            gh) gh issue create --repo "$repo" --milestone "$milestone" --title "$title" --body "$body" ;;
        esac
    done
    rm -f "$issues"
    if [ "$mode" = --dry-run ]; then
        echo "upstream: $opened to open, $updated to update"
    else
        echo "upstream: $opened opened, $updated updated"
    fi
}

mkdir -p "$root/.scratch"
case ${1:-} in
    state) [ $# -ge 2 ] || die "state <dir>"; state "$2" "${3:-}" ;;
    findings) [ $# -eq 4 ] || die "findings <state> <baseline> <out>"; findings "$2" "$3" "$4" ;;
    file) [ $# -ge 2 ] || die "file <findings> [--dry-run | --local <issues.json>]"; file_findings "$2" "${3:-gh}" "${4:-}" ;;
    baseline) [ $# -ge 2 ] || die "baseline <state> [<baseline>]"; baseline "$2" "${3:-}" ;;
    run)
        w=$root/.scratch/upstream
        state "$w/state"
        findings "$w/state" "$here/baseline" "$w/findings"
        file_findings "$w/findings" "${2:-gh}" ;;
    *) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 2 ;;
esac

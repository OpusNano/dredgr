#!/usr/bin/env bash
# What changed upstream that may need work in dredgr, reported as GitHub issues: Prowlarr/Indexers'
# schema versions and blocklist, the upstream definitions dredgr's loader refuses, Prowlarr's and
# Jackett's native trackers (added, removed, and commits touching the ones dredgr also has as
# native code). Run weekly by .github/workflows/upstream.yml; runs the same way locally.
#
#   tools/upstream/watch.sh state <dir>
#       Fetch upstream into <dir> (made empty first): the archives of Prowlarr/Indexers and
#       Jackett from GitHub, the native trackers' file trees and, for each `watch` line of the
#       baseline, the last 100 commits touching its path (GitHub's API through `gh`). The
#       definitions dredgr would install are loaded by the engine (`examples/load.rs`). No
#       traffic to any tracker.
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
# Needs bash, curl, unzip, jq, gh (logged in, or GH_TOKEN set) and cargo.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
repo=${DREDGR_REPO:-OpusNano/dredgr}

# The upstream repositories by the names the baseline uses: GitHub repository, branch, the
# folder of its native trackers.
gh_repo() { case $1 in prowlarr) echo Prowlarr/Prowlarr ;; jackett) echo Jackett/Jackett ;; *) return 1 ;; esac; }
branch() { case $1 in prowlarr) echo develop ;; jackett) echo master ;; esac; }
natives_dir() { case $1 in prowlarr) echo src/NzbDrone.Core/Indexers/Definitions ;; jackett) echo src/Jackett.Common/Indexers/Definitions ;; esac; }
shown() { case $1 in prowlarr) echo Prowlarr ;; jackett) echo Jackett ;; esac; }
INDEXERS=https://codeload.github.com/Prowlarr/Indexers/zip/refs/heads/master
JACKETT=https://codeload.github.com/Jackett/Jackett/zip/refs/heads/master

die() { echo "upstream: $*" >&2; exit 1; }

# The schema versions dredgr reads, highest first, as the server declares them.
schemas() {
    sed -n 's/^pub const SCHEMAS: \[u32; 2\] = \[\([0-9]*\), \([0-9]*\)\];/\1 \2/p' "$root/crates/dredgr-server/src/upstream.rs" | grep . || die "SCHEMAS not found in crates/dredgr-server/src/upstream.rs"
}

# A path as a file name.
flat() { tr '/' '~' <<<"$1"; }

state() {
    local dir=$1 base=${2:-$here/baseline}
    rm -rf "$dir" && mkdir -p "$dir/zip" "$dir/defs/prowlarr" "$dir/defs/jackett" "$dir/commits"
    curl -sSfL --retry 3 -o "$dir/zip/indexers.zip" "$INDEXERS"
    curl -sSfL --retry 3 -o "$dir/zip/jackett.zip" "$JACKETT"
    (cd "$dir/zip" && unzip -qo indexers.zip 'Indexers-master/VERSIONS' 'Indexers-master/scripts/blocklist.txt' 'Indexers-master/definitions/*' \
        && unzip -qo jackett.zip 'Jackett-master/src/Jackett.Common/Definitions/*')
    local pi=$dir/zip/Indexers-master ja=$dir/zip/Jackett-master/src/Jackett.Common/Definitions
    grep -E '^[A-Z_]+=' "$pi/VERSIONS" | sort >"$dir/versions"
    find "$pi/definitions" -mindepth 1 -maxdepth 1 -type d -name 'v*' -printf '%f\n' | sort >"$dir/folders"
    sed 's/[[:space:]]//g' "$pi/scripts/blocklist.txt" | grep -E '^[A-Za-z0-9._-]+\.yml$' | sort -u >"$dir/blocklist"
    # The definitions the server installs (crates/dredgr-server/src/upstream.rs, `take`): from
    # Prowlarr/Indexers each id at the highest version dredgr reads; from Jackett every file the
    # blocklist does not name.
    local v
    for v in $(schemas | tr ' ' '\n' | sort -n); do
        if [ -d "$pi/definitions/v$v" ]; then
            find "$pi/definitions/v$v" -maxdepth 1 -name '*.yml' -exec cp -t "$dir/defs/prowlarr" {} +
        fi
    done
    find "$ja" -maxdepth 1 -name '*.yml' -printf '%f\n' | grep -vxFf "$dir/blocklist" | sed "s|^|$ja/|" | xargs -r cp -t "$dir/defs/jackett"
    (cd "$root" && cargo build -q -p dredgr-engine --example load)
    local load
    load=$(cd "$root" && cargo metadata -q --format-version 1 --no-deps | jq -r .target_directory)/debug/examples/load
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
    # The commits of each watched path, newest first: `<sha> <url> <subject>`.
    local label s path sha
    while read -r label s path sha; do
        mkdir -p "$dir/commits/$s"
        gh api "repos/$(gh_repo "$s")/commits?sha=$(branch "$s")&per_page=100&path=$(natives_dir "$s")/$path" \
            --jq '.[] | "\(.sha) \(.html_url) \(.commit.message | split("\n")[0])"' >"$dir/commits/$s/$(flat "$path")"
        [ -s "$dir/commits/$s/$(flat "$path")" ] || echo "upstream: no commit touches $s $path (watched for $label)" >&2
    done < <(grep '^watch ' "$base" | cut -d' ' -f2-)
}

# Lines of the baseline of one kind, without the kind.
kind() { sed -n "s/^$1 //p" "$2" | sort -u; }

# Write a finding: title, then the body from stdin.
finding() {
    local out=$1 title=$2
    { echo "$title"; cat; } >"$out/$(printf '%s' "$title" | sha256sum | cut -c1-16)"
}

findings() {
    local st=$1 base=$2 out=$3 x s file why
    rm -rf "$out" && mkdir -p "$out"
    local t; t=$(mktemp -d "$root/.scratch/upstream-find.XXXXXX")
    # 1. Schema versions: VERSIONS' settings and the definitions/v<N> folders.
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
    # 2. Definitions the loader refuses.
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
    # 3. Native trackers added or removed.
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
    # 4. Commits touching a native tracker dredgr has too, newer than the baseline's commit.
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
    # 5. Prowlarr/Indexers' blocklist, which keeps Jackett's definitions out of dredgr too.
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
    kind watch "$base" | while read -r label s path sha; do
        sha=$(head -1 "$st/commits/$s/$(flat "$path")" | cut -d' ' -f1)
        echo "watch $label $s $path ${sha:-none}"
    done
}

# Normalised body, as GitHub keeps it: no CR, no trailing blank space.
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
        # The open issue of that title; else whether a closed one has the same body.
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

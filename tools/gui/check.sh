#!/usr/bin/env bash
# The GUI's checks (docs/GUI.md, "Verification each step"), run by each GUI session after it
# commits and by tools/gui/loop.sh after each step:
#   - the branch touches only what GUI work may touch (gui/, tools/gui/, docs/GUI.md, .gitignore),
#     compared with where it last met origin/main, committed and uncommitted alike;
#   - docs/GUI.md holds the sections the loop and the sessions rely on;
#   - shellcheck on tools/gui/*.sh, Python syntax of tools/gui/*.py;
#   - the dev server's tests (tools/gui/serve_test.py: in-process, a fake dredgr on loopback) and the
#     preview relay's (tools/gui/bridge_test.py: in-process, loopback and a unix socket);
#   - the GUI's static rules (tools/gui/lint.py: no HTML from strings, no inline script or style,
#     API calls documented, the two dark blocks in step) and their proof (tools/gui/lint_test.py);
#   - the plan (tools/gui/target.py, U-26) and its own proof (tools/gui/target_test.py);
#   - the page checks' own proof (tools/gui/shots_test.py: each planted fault caught, in the `gui`
#     namespace's Chromium), then the screens of tools/gui/screens.json through
#     `tools/gui/shots.sh run` (console, requests, openapi.json paths, overflow, CLS, rows, axe-core,
#     focus, budgets, the whole GUI's size, token contrast; shots and diffs in .rig/gui/shots/current/,
#     flags there are for the session to look at, not failures). U-6.
#   - the flows (tools/gui/flows_test.py). U-7.
# Targeted (the default, U-26): the screens touched since the last passing check get the full
# matrix and their areas' flows, every other screen the smoke pass (target.py says what and why).
# `--full` (the polish pass only): every screen and flow. A pass on a clean tree is stamped
# (.rig/gui/check/) and becomes the next plan's base; `--stamped` says whether this exact tree
# already passed, so tools/gui/loop.sh skips its own run (as tools/loop.sh, D-252).
#
#   tools/gui/check.sh [--full] [log-prefix]   # log in <prefix>.check (default .scratch/gui/check);
#                                              # exit 0 passed, 1 failed
#   tools/gui/check.sh --stamped               # exit 0 if a check passed on exactly this clean tree
set -u
cd "$(dirname "$0")/../.." || exit 1
[ "${1:-}" = "--stamped" ] && exec python3 -I tools/gui/target.py stamped
full=
[ "${1:-}" = "--full" ] && { full=--full; shift; }
log=${1:-.scratch/gui/check}
mkdir -p "$(dirname "$log")" .scratch/gui/tmp .rig/gui
# One check at a time: two would bring fixtures up under each other in the one namespace. The lock
# is inherited by what the check starts, so whatever outlives a check cut short (SIGKILL) holds it.
exec 9>.rig/gui/check.lock
flock -n 9 || { echo "check: another tools/gui/check.sh, or what is left of one, runs: $(pgrep -af 'shots\.py|flows_test\.py|fixture\.py' | head -n 3 | tr '\n' ' ')"; exit 1; }
# Cut short (a timeout, Ctrl-C): nothing of the check runs on. Each part runs in the background and
# is waited for, so the trap fires at once; their own `timeout`s start new process groups, which a
# signal to this one does not reach (U-26: a cut check's shots.py ran on and broke the next check).
kill_tree() { local c; for c in $(pgrep -P "$1"); do kill_tree "$c"; done; kill -TERM "$1" 2>/dev/null; }
trap 'for c in $(pgrep -P $$); do kill_tree "$c"; done; exit 143' TERM INT HUP
bg() { "$@" & wait $!; }
export TMPDIR=$PWD/.scratch/gui/tmp
fail=0
bad() { echo "check: $1"; fail=1; }
t0=$SECONDS
took() { echo "check: $1 in $((SECONDS - t0)) s"; t0=$SECONDS; } # each part's time, for the U-entry
key=$(python3 -I tools/gui/target.py key)
started=$SECONDS

{
    # 1. Only GUI paths differ from main.
    if base=$(git merge-base HEAD origin/main 2>/dev/null); then
        outside=$({
            git diff --name-only "$base"
            git ls-files --others --exclude-standard
        } | sort -u | grep -Ev '^(gui/|tools/gui/|docs/GUI\.md$|\.gitignore$)')
        [ -z "$outside" ] || bad "files outside the GUI's paths differ from main: $(echo "$outside" | tr '\n' ' ')"
    else
        bad "no merge base with origin/main (git fetch origin)"
    fi

    # 2. docs/GUI.md's sections.
    for s in '## Rules for GUI sessions' '## Budgets and the stop rule' '## API asks' \
        '## Open owner decisions' '## Questions' '## Decisions' '## State' '## Next'; do
        grep -qxF -- "$s" docs/GUI.md || bad "docs/GUI.md lacks \"$s\""
    done

    # 3. Scripts.
    shopt -s nullglob
    sh=(tools/gui/*.sh)
    if [ ${#sh[@]} -gt 0 ]; then
        if command -v shellcheck >/dev/null; then
            shellcheck "${sh[@]}" || bad "shellcheck"
        else
            bad "shellcheck is not installed"
        fi
    fi
    for f in tools/gui/*.py; do
        python3 -I -c 'import ast, sys; ast.parse(open(sys.argv[1]).read(), sys.argv[1])' "$f" || bad "python syntax: $f"
    done

    # 4. The plan: what this check covers fully, what by the smoke pass.
    bg timeout 60 python3 -I tools/gui/target_test.py || bad "tools/gui/target_test.py"
    plan=.scratch/gui/plan.json
    rm -f "$plan" # no plan read: a full run
    python3 -I tools/gui/target.py plan $full --out "$plan" || bad "tools/gui/target.py plan: $(jq -c .errors "$plan" 2>/dev/null)"
    mode=$(jq -r '.mode // "full"' "$plan" 2>/dev/null || echo full)
    smoke=$(jq -r '.smoke // [] | join(",")' "$plan" 2>/dev/null)
    flows=$(jq -r 'if .flows == "all" or .flows == null then "all" else .flows | map("Flows." + .) | join(" ") end' "$plan" 2>/dev/null || echo all)
    echo "check: $mode; full matrix: $(jq -r '.full | length' "$plan" 2>/dev/null) screens, smoke: $(jq -r '.smoke | length' "$plan" 2>/dev/null), flows: $(jq -r 'if .flows == "all" then "all" else (.flows | length) end' "$plan" 2>/dev/null); since $(jq -r '.base // "none" | .[0:10]' "$plan" 2>/dev/null)"
    jq -r '.reasons[] | "check:   " + .' "$plan" 2>/dev/null
    took "scripts and the plan"

    # 5. Tests.
    bg timeout 120 python3 -I tools/gui/serve_test.py || bad "tools/gui/serve_test.py"
    bg timeout 120 python3 -I tools/gui/bridge_test.py || bad "tools/gui/bridge_test.py"
    python3 -I tools/gui/lint.py || bad "tools/gui/lint.py"
    bg timeout 60 python3 -I tools/gui/lint_test.py || bad "tools/gui/lint_test.py"
    took "the dev server's, the relay's and the lint's tests"
    bg timeout 300 tools/gui/shots.sh test || bad "tools/gui/shots_test.py"
    took "shots_test"
    if [ "$flows" = all ]; then
        bg timeout 600 tools/gui/shots.sh flows || bad "tools/gui/flows_test.py"
    elif [ -n "$flows" ]; then
        # shellcheck disable=SC2086 # the names, one word each
        bg timeout 600 tools/gui/shots.sh flows $flows || bad "tools/gui/flows_test.py ($flows)"
    else
        echo "check: no flow touched"
    fi
    took "flows"

    # 6. The GUI's screens: the plan's full ones fully, the rest by the smoke pass.
    bg timeout 1800 tools/gui/shots.sh run ${smoke:+--smoke "$smoke"} ||
        bad "tools/gui/shots.sh run (.rig/gui/shots/current/report.json)"
    took "screens"

    if [ "$fail" -eq 0 ]; then
        echo "check: passed ($mode) in $((SECONDS - started)) s"
        python3 -I tools/gui/target.py record "${key:-}" "$mode" || true
    else
        echo "check: FAILED ($mode) in $((SECONDS - started)) s"
    fi
} >"$log.check" 2>&1
if [ "$fail" -eq 0 ]; then
    grep '^check: passed' "$log.check"
else
    grep '^check: ' "$log.check" | head -n 30
    exit 1
fi

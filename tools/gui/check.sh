#!/usr/bin/env bash
# The GUI's checks (docs/GUI.md, "Verification each step"). Quick (the default while building, U-30):
# run once at the end of a step and by tools/gui/loop.sh after it, aimed at well under a minute:
#   - the branch-path rule, docs/GUI.md's sections, shellcheck, Python syntax, tools/gui/lint.py;
#   - the screens the changes since the last passing check touch (tools/gui/target.py --quick; a
#     shared file: the representative screen) by shots.py's quick pass: desktop and phone in one
#     theme, the page loads, no console error, exception, failed or undocumented request; their shots
#     in .rig/gui/shots/current/ for the session to look at. No tool tests, flows, budgets, timing,
#     axe, focus, baselines.
# Full (`--full`, the polish pass, U-30: everything quick leaves out):
#   - the branch touches only what GUI work may touch (gui/, tools/gui/, docs/GUI.md, .gitignore),
#     compared with where it last met origin/main, committed and uncommitted alike;
#   - docs/GUI.md holds the sections the loop and the sessions rely on;
#   - shellcheck on tools/gui/*.sh, Python syntax of tools/gui/*.py;
#   - the dev server's tests (tools/gui/serve_test.py: in-process, a fake dredgr on loopback) and the
#     preview relay's (tools/gui/bridge_test.py: in-process, loopback and a unix socket);
#   - the GUI's static rules (tools/gui/lint.py: no HTML from strings, no inline script or style,
#     API calls documented, the two dark blocks in step) and their proof (tools/gui/lint_test.py);
#   - the plan (tools/gui/target.py, U-26) and its own proof (tools/gui/target_test.py);
#   - the warm scenarios' rules (tools/gui/warm_test.py, U-27);
#   - the page checks' own proof (tools/gui/shots_test.py: each planted fault caught, in the `gui`
#     namespace's Chromium), then the screens of tools/gui/screens.json through
#     `tools/gui/shots.sh run` (console, requests, openapi.json paths, overflow, CLS, rows, axe-core,
#     focus, budgets, the whole GUI's size, token contrast; shots and diffs in .rig/gui/shots/current/,
#     flags there are for the session to look at, not failures). U-6.
#   - the flows (tools/gui/flows_test.py). U-7.
# `--full` (the polish pass only): every screen and flow, the full matrix. A pass on a clean tree is stamped
# (.rig/gui/check/) and becomes the next plan's base; `--stamped` says whether this exact tree
# already passed, so tools/gui/loop.sh skips its own run (as tools/loop.sh, D-252).
#
#   tools/gui/check.sh [--full] [log-prefix]   # log in <prefix>.check (default .scratch/gui/check);
#                                              # exit 0 passed, 1 failed, 3 partial (--full): run it again
#   GUI_CHECK_LIMIT=0 tools/gui/check.sh       # no time limit per call (the loop; default 480 s)
#   tools/gui/check.sh --stamped               # exit 0 if a check passed on exactly this clean tree
set -u
cd "$(dirname "$0")/../.." || exit 1
[ "${1:-}" = "--stamped" ] && exec python3 -I tools/gui/target.py stamped
full=--quick
[ "${1:-}" = "--full" ] && { full=--full; shift; }
# Seconds after which no further part starts (0: no limit, the loop's run); a session's call stays
# under the Bash tool's 10 min with the default.
limit=${GUI_CHECK_LIMIT:-480}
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

    python3 -I tools/gui/lint.py || bad "tools/gui/lint.py"

    # 4. The plan: what this check covers fully, what by the smoke pass (--full), or quick.
    [ "$full" = --full ] && { bg timeout 60 python3 -I tools/gui/target_test.py || bad "tools/gui/target_test.py"; }
    plan=.scratch/gui/plan.json
    rm -f "$plan" # no plan read: a full run
    python3 -I tools/gui/target.py plan $full --out "$plan" || bad "tools/gui/target.py plan: $(jq -c .errors "$plan" 2>/dev/null)"
    mode=$(jq -r '.mode // "full"' "$plan" 2>/dev/null || echo full)
    [ "$mode" = quick ] && echo "check: quick; screens: $(jq -r '.quick | join(" ")' "$plan" 2>/dev/null); since $(jq -r '.base // "none" | .[0:10]' "$plan" 2>/dev/null)" ||
    echo "check: $mode; full matrix: $(jq -r '.full | length' "$plan" 2>/dev/null) screens, smoke: $(jq -r '.smoke | length' "$plan" 2>/dev/null), flows: $(jq -r 'if .flows == "all" then "all" else (.flows | length) end' "$plan" 2>/dev/null); since $(jq -r '.base // "none" | .[0:10]' "$plan" 2>/dev/null)"
    jq -r '.reasons[] | "check:   " + .' "$plan" 2>/dev/null
    took "scripts and the plan"

    # 5. The plan's parts (tests, flows, the screens by scenario), each recorded when it passes for
    # this exact tree and plan; a call that has run past its time limit stops between parts (exit 3)
    # and the next call goes on from there (U-26: a session's foreground call stays under 10 min).
    state=$(python3 -I tools/gui/target.py state "$plan" 2>/dev/null)
    progress=.rig/gui/check/progress
    times=.rig/gui/check/times # each part's last time, the estimate whether one more fits
    mkdir -p .rig/gui/check
    [ -n "$state" ] && [ "$(head -n 1 "$progress" 2>/dev/null)" = "$state" ] || {
        echo "${state:-none}" >"$progress"
        rm -rf .rig/gui/shots/current
    }
    n=$(jq -r '.parts | length' "$plan" 2>/dev/null || echo 0)
    [ "$n" -gt 0 ] || [ "$mode" = quick ] || bad "the plan has no parts"
    partial=
    for ((i = 0; i < n && fail == 0; i++)); do
        part=$(jq -r ".parts[$i].name" "$plan")
        if grep -qxF -- "$part" <(tail -n +2 "$progress"); then
            echo "check: $part passed on this tree already"
            continue
        fi
        est=$(awk -v p="$part" '$1 == p { print $2 }' "$times" 2>/dev/null | tail -n 1)
        if [ "$limit" -gt 0 ] && [ $((SECONDS - started)) -gt 60 ] && [ $((SECONDS - started + ${est:-300})) -gt "$limit" ]; then
            partial=$part
            break
        fi
        case $part in
            tests)
                bg timeout 120 python3 -I tools/gui/serve_test.py || bad "tools/gui/serve_test.py"
                bg timeout 120 python3 -I tools/gui/bridge_test.py || bad "tools/gui/bridge_test.py"
                bg timeout 60 python3 -I tools/gui/lint_test.py || bad "tools/gui/lint_test.py"
                bg timeout 60 python3 -I tools/gui/warm_test.py || bad "tools/gui/warm_test.py"
                bg timeout 300 tools/gui/shots.sh test || bad "tools/gui/shots_test.py" ;;
            flows)
                flows=$(jq -r 'if .flows == "all" then "all" else .flows | map("Flows." + .) | join(" ") end' "$plan")
                if [ "$flows" = all ]; then
                    bg timeout 900 tools/gui/shots.sh flows || bad "tools/gui/flows_test.py"
                else
                    # shellcheck disable=SC2086 # the names, one word each
                    bg timeout 900 tools/gui/shots.sh flows $flows || bad "tools/gui/flows_test.py ($flows)"
                fi ;;
            quick)
                bg timeout 300 tools/gui/shots.sh run --quick --only "$(jq -r ".parts[$i].only | join(\",\")" "$plan")" ||
                    bad "tools/gui/shots.sh run --quick (.rig/gui/shots/current/report.json)" ;;
            screens-*)
                only=$(jq -r ".parts[$i].only | join(\",\")" "$plan")
                smoke=$(jq -r ".parts[$i].smoke | join(\",\")" "$plan")
                # Every timing budget of the full matrix measured (--timed all): the plan's full screens
                # are those the changes can affect; the scenarios come warm (U-27, tools/gui/warm.py).
                bg timeout 1800 tools/gui/shots.sh run --keep --report "report-${part#screens-}.json" \
                    --timed all --only "$only" ${smoke:+--smoke "$smoke"} ||
                    bad "tools/gui/shots.sh run: $part (.rig/gui/shots/current/report-${part#screens-}.json)" ;;
            *) bad "unknown part $part" ;;
        esac
        [ "$fail" -eq 0 ] && echo "$part" >>"$progress"
        { tail -n 100 "$times" 2>/dev/null; echo "$part $((SECONDS - t0))"; } >"$times.new" && mv "$times.new" "$times"
        took "$part"
    done

    if [ "$fail" -ne 0 ]; then
        echo "check: FAILED ($mode) in $((SECONDS - started)) s"
    elif [ -n "$partial" ]; then
        echo "check: partial ($mode): $(($(wc -l <"$progress") - 1)) of $n parts passed on this tree, $((SECONDS - started)) s; run tools/gui/check.sh again to go on (from $partial)"
    else
        echo "check: passed ($mode) in $((SECONDS - started)) s"
        rm -f "$progress"
        python3 -I tools/gui/target.py record "${key:-}" "$mode" || true
    fi
} >"$log.check" 2>&1
if [ "$fail" -ne 0 ]; then
    grep '^check: ' "$log.check" | head -n 30
    exit 1
elif grep -q '^check: partial' "$log.check"; then
    grep '^check: partial' "$log.check"
    exit 3
fi
grep '^check: passed' "$log.check"

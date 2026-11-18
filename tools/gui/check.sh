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
#   - the page checks' own proof (tools/gui/shots_test.py: each planted fault caught, in the `gui`
#     namespace's Chromium), then every screen of tools/gui/screens.json through
#     `tools/gui/shots.sh run` (console, requests, openapi.json paths, overflow, CLS, rows, axe-core,
#     focus, budgets, the whole GUI's size, token contrast; shots and diffs in .rig/gui/shots/current/,
#     flags there are for the session to look at, not failures). U-6.
#   - the shell's flows (tools/gui/flows_test.py: dredgr stopping and coming back, theme, forgetting
#     the key, the mobile menu). U-7.
#
#   tools/gui/check.sh [log-prefix]   # log in <prefix>.check (default .scratch/gui/check);
#                                     # exit 0 passed, 1 failed
set -u
cd "$(dirname "$0")/../.." || exit 1
log=${1:-.scratch/gui/check}
mkdir -p "$(dirname "$log")" .scratch/gui/tmp
export TMPDIR=$PWD/.scratch/gui/tmp
fail=0
bad() { echo "check: $1"; fail=1; }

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

    # 4. Tests.
    timeout 120 python3 -I tools/gui/serve_test.py || bad "tools/gui/serve_test.py"
    timeout 120 python3 -I tools/gui/bridge_test.py || bad "tools/gui/bridge_test.py"
    python3 -I tools/gui/lint.py || bad "tools/gui/lint.py"
    timeout 60 python3 -I tools/gui/lint_test.py || bad "tools/gui/lint_test.py"
    timeout 300 tools/gui/shots.sh test || bad "tools/gui/shots_test.py"
    timeout 300 tools/gui/shots.sh flows || bad "tools/gui/flows_test.py"

    # 5. The GUI's screens.
    timeout 1800 tools/gui/shots.sh run || bad "tools/gui/shots.sh run (.rig/gui/shots/current/report.json)"

    if [ "$fail" -eq 0 ]; then echo "check: passed"; else echo "check: FAILED"; fi
} >"$log.check" 2>&1
if [ "$fail" -eq 0 ]; then
    tail -n 1 "$log.check"
else
    grep '^check: ' "$log.check" | head -n 20
    exit 1
fi

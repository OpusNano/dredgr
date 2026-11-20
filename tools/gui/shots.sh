#!/usr/bin/env bash
# The GUI's screenshots and page checks (docs/GUI.md, G0e, U-6): builds dredgr (debug) and the mock
# (release) when a screen needs a scenario, brings the namespace up, then runs tools/gui/shots.py in
# it with Playwright's Python (~/tools/pw). `accept` needs no namespace.
#
#   tools/gui/shots.sh run [--only a,b] [--smoke c,d] [--workers N] [--reuse] [--no-throttle]
#                                                  # exit 0: no check failed (shots.py's docstring)
#   tools/gui/shots.sh accept [--only a,b]         # current shots -> baseline
#   tools/gui/shots.sh test                        # tools/gui/shots_test.py
#   tools/gui/shots.sh flows [Flows.test_x ...]    # tools/gui/flows_test.py (U-7), all or those
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
export RIG_NS="${RIG_NS:-gui}"
mkdir -p .scratch/gui/tmp
export TMPDIR="$root/.scratch/gui/tmp"
py="$HOME/tools/pw/bin/python"
[ -x "$py" ] || { echo "Playwright's Python missing at $py (docs/GUI.md, G0a)" >&2; exit 3; }
case "${1:-}" in
  run)
    if python3 -I -c 'import json, sys; sys.exit(0 if any(s["scenario"] != "down" for s in json.load(open("tools/gui/screens.json"))["screens"]) else 1)'; then
      cargo build -q -p dredgr-server
      cargo build -q --release -p dredgr-mock
    fi
    tools/gui/ns.sh up >/dev/null
    exec rig/in.sh "$py" -I tools/gui/shots.py "$@" ;;
  accept) exec python3 -I tools/gui/shots.py "$@" ;;
  test)
    tools/gui/ns.sh up >/dev/null
    exec rig/in.sh "$py" -I tools/gui/shots_test.py ;;
  flows)
    shift
    cargo build -q -p dredgr-server
    cargo build -q --release -p dredgr-mock
    tools/gui/ns.sh up >/dev/null
    exec rig/in.sh "$py" -I tools/gui/flows_test.py "$@" ;;
  *) echo "usage: tools/gui/shots.sh run [--only a,b] [--smoke c,d] [--workers N] [--reuse] [--no-throttle] | accept [--only a,b] | test | flows [Flows.test_x ...]" >&2; exit 2 ;;
esac

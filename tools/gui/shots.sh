#!/usr/bin/env bash
# The GUI's screenshots and page checks (docs/GUI.md, G0e, U-6): builds dredgr (debug) and the mock
# (release) when a screen needs a scenario, brings the namespace up, then runs tools/gui/shots.py in
# it with Playwright's Python (~/tools/pw). `accept` needs no namespace.
# `run` (U-27): the scenarios come warm from tools/gui/warm.py (lent before, given back after; the
# missing ones filled at once, in parallel); the timing budgets only of the screens the changes since
# the last passing check can affect (shots.py `prep`; `--timed all`: every one; check.sh's).
#
#   tools/gui/shots.sh run [--only a,b] [--smoke c,d] [--quick] [--workers N] [--reuse] [--no-throttle]
#                          [--timed all|plan] [--no-warm]
#                                                  # exit 0: no check failed (shots.py's docstring)
#   python3 -I tools/gui/warm.py status | down     # the warm instances: list | stop them all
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
    prep=$(python3 -I tools/gui/shots.py prep "${@:2}")
    jq -r '.notes[]' <<<"$prep"
    need=$(jq -r '.need' <<<"$prep")
    untimed=$(jq -r '.untimed | join(",")' <<<"$prep")
    manifest=
    if [ -n "$need" ] && [ "$(jq -r '.warm' <<<"$prep")" = true ]; then
      # Lent to this shell ($$): should it die, warm.py takes them as changed and stops them.
      manifest=.scratch/gui/warm-$$.json
      python3 -I tools/gui/warm.py prepare --need "$need" --out "$manifest" --lender $$
    fi
    rc=0
    rig/in.sh "$py" -I tools/gui/shots.py "$@" ${manifest:+--warm "$manifest"} ${untimed:+--untimed "$untimed"} || rc=$?
    if [ -n "$manifest" ]; then
      python3 -I tools/gui/warm.py release "$manifest"
      rm -f "$manifest" "${manifest%.json}.usage"
    fi
    exit "$rc" ;;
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
  *) echo "usage: tools/gui/shots.sh run [--only a,b] [--smoke c,d] [--quick] [--workers N] [--reuse] [--no-throttle] [--timed all|plan] [--no-warm] | accept [--only a,b] | test | flows [Flows.test_x ...]" >&2; exit 2 ;;
esac

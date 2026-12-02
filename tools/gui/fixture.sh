#!/usr/bin/env bash
# The GUI's data scenarios (docs/GUI.md, G0c, U-4): builds dredgr (debug) and dredgr-mock
# (release) when their sources changed, brings the namespace up, then runs tools/gui/fixture.py in
# it (see there for the scenarios and what each holds).
#
#   tools/gui/fixture.sh up <empty|imported|stress|failing|apps|login|showcase> # fresh data in .rig/gui/<scenario>/
#   tools/gui/fixture.sh down | status
#   tools/gui/fixture.sh sse                                  # the streaming proof, on `failing`
#
# RIG_NS picks the namespace (default gui; the preview uses its own).
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
export RIG_NS="${RIG_NS:-gui}"
mkdir -p .scratch/gui/tmp
export TMPDIR="$root/.scratch/gui/tmp"
case "${1:-}" in
  up)
    cargo build -q -p dredgr-server
    cargo build -q --release -p dredgr-mock
    tools/gui/ns.sh up >/dev/null ;;
  down|status|sse) ;;
  *) echo "usage: tools/gui/fixture.sh up <empty|imported|stress|failing|apps|login|showcase> | down | status | sse" >&2; exit 2 ;;
esac
exec rig/in.sh python3 -I tools/gui/fixture.py "$@"

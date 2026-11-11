#!/usr/bin/env bash
# Run a command inside the rig's isolated namespace (see rig/ns.sh). Isolation is re-proven
# before the command starts; a leak aborts with exit 4.
#   rig/in.sh <command> [args...]
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
pidfile="$root/.rig/ns.pid"
{ [ -f "$pidfile" ] && kill -0 "$(cat "$pidfile")" 2>/dev/null; } \
  || { echo "rig namespace is not up; run rig/ns.sh up" >&2; exit 3; }
exec nsenter -t "$(cat "$pidfile")" -U -n --preserve-credentials \
  bash "$root/rig/contain-check.sh" "$@"

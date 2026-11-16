#!/usr/bin/env bash
# Run a command inside the rig's isolated namespace (see rig/ns.sh). Isolation is re-proven
# before the command starts; a leak aborts with exit 4.
#   rig/in.sh <command> [args...]
# RIG_NS=<name>: the namespace of that name (rig/ns.sh) instead of the rig's.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
name="${RIG_NS:-}"
[[ "$name" =~ ^[a-z0-9]*$ ]] || { echo "RIG_NS must be lowercase letters and digits" >&2; exit 2; }
pidfile="$root/.rig/ns${name:+-$name}.pid"
{ [ -f "$pidfile" ] && kill -0 "$(cat "$pidfile")" 2>/dev/null; } \
  || { echo "rig namespace${name:+ $name} is not up; run ${name:+RIG_NS=$name }rig/ns.sh up" >&2; exit 3; }
exec nsenter -t "$(cat "$pidfile")" -U -n --preserve-credentials \
  bash "$root/rig/contain-check.sh" "$@"

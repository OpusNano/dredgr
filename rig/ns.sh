#!/usr/bin/env bash
# Manage the long-lived isolated network namespace that the whole rig runs in.
#   rig/ns.sh up | down | status
# RIG_NS=<name> manages a second namespace of that name instead (lowercase letters and digits):
# its own loopback, so the same ports, apart from the rig's. The soak (row I1, D-143) runs in
# RIG_NS=soak for a day while other sessions use the rig; `rig/ns.sh down` leaves it alone.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
name="${RIG_NS:-}"
[[ "$name" =~ ^[a-z0-9]*$ ]] || { echo "RIG_NS must be lowercase letters and digits" >&2; exit 2; }
pidfile="$root/.rig/ns${name:+-$name}.pid"
mkdir -p "$root/.rig"
alive() { [ -f "$pidfile" ] && kill -0 "$(cat "$pidfile")" 2>/dev/null; }
case "${1:-status}" in
  up)
    if alive; then echo "namespace already up (holder pid $(cat "$pidfile"))"; exit 0; fi
    # The holder records its own pid (no pid namespace is created, so it is a host pid).
    # A plain `sh` stays bwrap's parent: bubblewrap 0.11's --die-with-parent ends the sandbox
    # when bwrap's own parent exits (this script), so bwrap must not be its child.
    setsid sh -c '"$@"; :' holder "$root/rig/contain.sh" sh -c "echo \$\$ > '$pidfile'; exec sleep infinity" \
      >/dev/null 2>"$root/.rig/ns${name:+-$name}.err" </dev/null &
    for _ in $(seq 50); do alive && break; sleep 0.1; done
    alive || { echo "namespace failed to start: $(cat "$root/.rig/ns${name:+-$name}.err")" >&2; exit 1; }
    echo "namespace up (holder pid $(cat "$pidfile"))" ;;
  down)
    if alive; then
      # Kill every process that lives in the namespace, then the holder.
      ns="$(readlink "/proc/$(cat "$pidfile")/ns/net")"
      for p in /proc/[0-9]*; do
        [ "$(readlink "$p/ns/net" 2>/dev/null)" = "$ns" ] && kill "${p#/proc/}" 2>/dev/null || true
      done
      sleep 0.5
      for p in /proc/[0-9]*; do
        [ "$(readlink "$p/ns/net" 2>/dev/null)" = "$ns" ] && kill -9 "${p#/proc/}" 2>/dev/null || true
      done
    fi
    rm -f "$pidfile"; echo "namespace down" ;;
  status)
    if alive; then echo "up (holder pid $(cat "$pidfile"))"; else echo "down"; exit 1; fi ;;
  *) echo "usage: rig/ns.sh up|down|status" >&2; exit 2 ;;
esac

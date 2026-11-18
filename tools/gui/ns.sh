#!/usr/bin/env bash
# The GUI's rig namespaces (docs/GUI.md, U-2): `up` as rig/ns.sh's, `down` and `status` handed to
# rig/ns.sh. Why its own `up`: rig/contain.sh runs bwrap with --die-with-parent, and with the second machine's
# bubblewrap 0.11.1 the holder then dies the moment rig/ns.sh (its parent) exits, so `rig/ns.sh up`
# reports "up" and leaves nothing. Here the holder is started without that flag, detached
# (setsid -f), and writes the same pidfile, so rig/in.sh (which re-proves the isolation with
# rig/contain-check.sh before every command) and `rig/ns.sh down|status` work on it unchanged.
#
#   RIG_NS=gui tools/gui/ns.sh up|down|status     # RIG_NS required: gui, preview, ... never the rig's
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
name="${RIG_NS:-}"
[[ "$name" =~ ^[a-z0-9]+$ ]] || { echo "set RIG_NS (lowercase letters and digits; gui, preview)" >&2; exit 2; }
pidfile="$root/.rig/ns-$name.pid"
err="$root/.rig/ns-$name.err"
alive() { [ -f "$pidfile" ] && kill -0 "$(cat "$pidfile")" 2>/dev/null; }
case "${1:-status}" in
  up)
    mkdir -p "$root/.rig"
    if alive; then echo "namespace $name already up (holder pid $(cat "$pidfile"))"; exit 0; fi
    rm -f "$pidfile"
    command -v bwrap >/dev/null || { echo "bubblewrap (bwrap) is not installed" >&2; exit 3; }
    # The holder records its own pid (no pid namespace, so a host pid) only after
    # rig/contain-check.sh has proven loopback only, no routes, no outbound connection.
    setsid -f bwrap --unshare-net --dev-bind / / bash "$root/rig/contain-check.sh" \
      sh -c "echo \$\$ > '$pidfile'; exec sleep infinity" >/dev/null 2>"$err" </dev/null
    for _ in $(seq 100); do alive && break; sleep 0.1; done
    alive || { echo "namespace $name failed to start: $(cat "$err")" >&2; exit 1; }
    sleep 0.3 # still there once this script's process is gone: what rig/ns.sh's holder was not
    alive || { echo "namespace $name: holder died at once: $(cat "$err")" >&2; exit 1; }
    echo "namespace $name up (holder pid $(cat "$pidfile"))" ;;
  down|status) exec "$root/rig/ns.sh" "$1" ;;
  *) echo "usage: RIG_NS=<name> tools/gui/ns.sh up|down|status" >&2; exit 2 ;;
esac

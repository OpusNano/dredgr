#!/usr/bin/env bash
# Run a command with NO route to the internet: a loopback-only network namespace (bubblewrap).
# Everything that could talk to a tracker (Prowlarr, the *arr apps, dredgr under test) must be
# started through this script. The isolation is re-proven inside the namespace on every run
# (rig/contain-check.sh) and the command is not started if any check fails.
#
#   rig/contain.sh <command> [args...]
set -euo pipefail
[ $# -ge 1 ] || { echo "usage: rig/contain.sh <command> [args...]" >&2; exit 2; }
command -v bwrap >/dev/null || { echo "contain: bubblewrap (bwrap) is not installed" >&2; exit 3; }
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec bwrap --unshare-net --die-with-parent --dev-bind / / bash "$here/contain-check.sh" "$@"

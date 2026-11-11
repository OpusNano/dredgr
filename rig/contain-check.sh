#!/usr/bin/env bash
# Runs INSIDE the namespace created by rig/contain.sh. Proves there is no way out, then execs the
# command. Exit 4 means a leak was detected and the command was not started.
set -euo pipefail

# 1. Only the loopback interface may exist in this namespace. /proc/self/net is per-namespace;
#    /sys/class/net is not (it shows the host interfaces through the bind mount), so do not use it.
ifs="$(awk -F: 'NR>2 { gsub(/ /, "", $1); printf "%s ", $1 }' /proc/self/net/dev)"
if [ "$ifs" != "lo " ]; then
  echo "contain: unexpected network interfaces: $ifs" >&2; exit 4
fi

# 2. No IPv4 routes at all (the file holds only its header line).
if [ "$(wc -l < /proc/self/net/route)" -gt 1 ]; then
  echo "contain: IPv4 routing table is not empty" >&2; exit 4
fi

# 3. A real outbound connection must fail, by IP so that DNS is not involved.
for ip in 1.1.1.1 192.0.2.1; do
  if timeout 3 bash -c "exec 3<>/dev/tcp/$ip/443" 2>/dev/null; then
    echo "contain: outbound connection to $ip succeeded, refusing to run" >&2; exit 4
  fi
done

export DREDGR_CONTAINED=1
exec "$@"

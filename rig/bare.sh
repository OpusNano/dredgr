#!/usr/bin/env bash
# dredgr in a bare root, as in a minimal container image (D-308): only the program, the C
# libraries it links (none for a static build), a CA bundle at Debian's path, one zone file and
# /etc/hosts; no shell, no /dev, no /proc. It runs as PID 1 of its own PID namespace. Checks: an
# HTTPS Torznab site added by host name (name from /etc/hosts, trust from the default bundle
# path), a search, SIGTERM ending it with status 0 and the store's journal folded.
#   rig/in.sh rig/bare.sh <dredgr binary>
# Without a CA bundle (BARE_NO_CERTS=1) the add must fail and say why.
set -euo pipefail
[ "${DREDGR_CONTAINED:-}" = 1 ] || { echo "run through rig/in.sh" >&2; exit 2; }
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
bin="$(realpath "$1")"
D="$root/.scratch/bare"; R="$D/root"
rm -rf "$D"; mkdir -p "$R/etc/ssl/certs" "$R/usr/share/zoneinfo/Europe" "$R/data"
cp "$bin" "$R/dredgr"
for lib in $(ldd "$bin" 2>/dev/null | grep -o '/[^ ]*' || true); do
  mkdir -p "$R$(dirname "$lib")"; cp -L "$lib" "$R$lib"
done
cp /usr/share/zoneinfo/Europe/Amsterdam "$R/usr/share/zoneinfo/Europe/"
printf '127.0.0.1 localhost\n127.6.0.9 tracker.test\n' > "$D/hosts"
echo '{"tracker":{"kind":"xml","host":"tracker.test","total":3}}' > "$D/sites.json"
"$root/target/release/dredgr-mock" --listen 127.0.0.1:28100 --tls-listen 0.0.0.0:28443 --tls-dir "$D/tls" \
  --sites "$D/sites.json" > "$D/mock.log" 2>&1 &
mock=$!
trap 'kill $mock 2>/dev/null || true' EXIT
for _ in $(seq 50); do [ -f "$D/tls/ca.pem" ] && break; sleep 0.1; done
[ -n "${BARE_NO_CERTS:-}" ] || cp "$D/tls/ca.pem" "$R/etc/ssl/certs/ca-certificates.crt"
K=0123456789abcdef0123456789abcdef; U=http://127.0.0.1:19696
env -i DREDGR_DATA_DIR=/data DREDGR_API_KEY=$K DREDGR_LISTEN=127.0.0.1:19696 TZ=Europe/Amsterdam \
  bwrap --unshare-pid --unshare-user --uid 0 --gid 0 --as-pid-1 --bind "$R" / --ro-bind "$D/hosts" /etc/hosts \
  /dredgr > "$D/dredgr.out" 2>&1 &
bw=$!
for _ in $(seq 100); do curl -sf $U/ping > /dev/null && break; sleep 0.1; done
pid=$(pgrep -n -f '^/dredgr$') || { cat "$D/dredgr.out"; echo "bare: FAILED, dredgr did not start"; exit 1; }
fail=0
inner=$(awk '/^NSpid/{print $NF}' "/proc/$pid/status")
[ "$inner" = 1 ] || { echo "FAIL: dredgr is pid $inner in its namespace, not 1"; fail=1; }
add=$(curl -s -X POST -H "X-Api-Key: $K" -H 'Content-Type: application/json' \
  -d '{"name":"tracker","kind":"torznab","baseUrl":"https://tracker.test:28443/"}' $U/dredgr/v1/indexers)
if [ -n "${BARE_NO_CERTS:-}" ]; then
  grep -q 'no trusted root certificates' <<< "$add" || { echo "FAIL: add without CA bundle: $add"; fail=1; }
else
  grep -q '"id":1' <<< "$add" || { echo "FAIL: add: $add"; fail=1; }
  items=$(curl -s "$U/1/api?t=search&q=test&apikey=$K" | grep -c '<item>' || true)
  [ "$items" = 3 ] || { echo "FAIL: search gave $items items, not 3"; fail=1; }
fi
kill -TERM "$pid"
status=0; wait $bw || status=$?
[ "$status" = 0 ] || { echo "FAIL: exit status $status after SIGTERM"; fail=1; }
[ ! -e "$R/data/dredgr.db-wal" ] || { echo "FAIL: the store's journal is left"; fail=1; }
grep -q 'zone Europe/Amsterdam' "$D/dredgr.out" || { echo "FAIL: zone not read"; fail=1; }
echo "bare root: $(cd "$R" && find . -type f -not -path './data/*' | sort | tr '\n' ' ')"
cat "$D/dredgr.out"
[ "$fail" = 0 ] && echo "bare: ok" || { echo "bare: FAILED"; exit 1; }

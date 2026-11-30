#!/usr/bin/env bash
# dredgr's Windows build started under Wine (V13-b1, D-442), once with its data directory on
# `C:\` (the Wine prefix's drive_c) and once on a `Z:` path (Wine's view of /): `/ping`, the API
# key asked, a Torznab indexer of the mock added, a search giving the mock's 3 releases, the
# store written where the path says; then Ctrl-C (SIGINT, which Wine hands the console as
# CTRL_C_EVENT) and the exit status reported (V13-b3 checks it strictly).
#   rig/in.sh rig/wine.sh <dredgr.exe>
# The Wine prefix lives in .rig/wine (made on first use, ~20 s); needs Ubuntu's wine64 and
# target/release/dredgr-mock.
set -euo pipefail
[ "${DREDGR_CONTAINED:-}" = 1 ] || { echo "run through rig/in.sh" >&2; exit 2; }
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
exe="$(realpath "$1")"
D="$root/.scratch/wine"
rm -rf "$D/run"; mkdir -p "$D/run"
export WINEPREFIX="$root/.rig/wine" WINEDEBUG=-all WINEDLLOVERRIDES="mscoree,mshtml=" WINEARCH=win64
[ -d "$WINEPREFIX/drive_c" ] || wine64 wineboot -i > "$D/run/wineboot.log" 2>&1
echo '{"tracker":{"kind":"xml","total":3}}' > "$D/run/sites.json"
"$root/target/release/dredgr-mock" --listen 127.0.0.1:28100 --sites "$D/run/sites.json" > "$D/run/mock.log" 2>&1 &
mock=$!
trap 'kill $mock 2>/dev/null || true; wineserver -k 2>/dev/null || true' EXIT
K=0123456789abcdef0123456789abcdef; U=http://127.0.0.1:19696
fail=0
one() { # <Windows data directory> <its Unix path>
  local win="$1" unix="$2" out="$D/run/dredgr-$3.out"
  rm -rf "$unix"
  env DREDGR_DATA_DIR="$win" DREDGR_API_KEY=$K DREDGR_LISTEN=127.0.0.1:19696 wine64 "$exe" > "$out" 2>&1 &
  local w=$!
  local up=0
  for _ in $(seq 300); do curl -sf $U/ping > /dev/null && { up=1; break; }; sleep 0.1; done
  if [ $up = 0 ]; then echo "FAIL ($win): no /ping in 30 s"; tail -5 "$out"; fail=1; kill $w 2>/dev/null || true; wineserver -k || true; return; fi
  [ "$(curl -s -o /dev/null -w '%{http_code}' $U/dredgr/v1/settings)" = 401 ] || { echo "FAIL ($win): settings without the key not 401"; fail=1; }
  local add
  add=$(curl -s -X POST -H "X-Api-Key: $K" -H 'Content-Type: application/json' \
    -d '{"name":"tracker","kind":"torznab","baseUrl":"http://127.0.0.1:28100/site/tracker/"}' $U/dredgr/v1/indexers)
  grep -q '"id":1' <<< "$add" || { echo "FAIL ($win): add: $add"; fail=1; }
  local items
  items=$(curl -s "$U/1/api?t=search&q=test&apikey=$K" | grep -c '<item>' || true)
  [ "$items" = 3 ] || { echo "FAIL ($win): search gave $items items, not 3"; fail=1; }
  [ -f "$unix/dredgr.db" ] || { echo "FAIL ($win): no store at $unix/dredgr.db"; fail=1; }
  kill -INT $w 2>/dev/null || true
  local status=timeout
  for _ in $(seq 100); do kill -0 $w 2>/dev/null || { status=0; wait $w || status=$?; break; }; sleep 0.1; done
  [ "$status" != timeout ] || { kill $w 2>/dev/null || true; wineserver -k || true; }
  echo "$win: ping, key, add, search checked (FAIL lines above if any); after Ctrl-C: exit status $status; $(grep -c . "$out") log line(s), first: $(head -1 "$out" | cut -c1-120)"
}
one 'C:\dredgr-data' "$WINEPREFIX/drive_c/dredgr-data" c
one "Z:${D//\//\\}\\run\\data-z" "$D/run/data-z" z
if [ "$fail" = 0 ]; then echo "wine: ok"; else echo "wine: FAILED"; exit 1; fi

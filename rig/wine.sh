#!/usr/bin/env bash
# dredgr's Windows build under Wine (V13-b1, D-442; V13-b3, D-444). In a console, once with its
# data directory on `C:\` (the Wine prefix's drive_c) and once on a `Z:` path (Wine's view of
# /): `/ping`, the API key asked, a Torznab indexer of the mock added, a search giving the mock's
# 3 releases, the store written where the path says; on `C:\` a restore through the API, which
# serves again in the same process; then Ctrl-C (SIGINT, which Wine hands the console as
# CTRL_C_EVENT): exit status 0, the store closed (its WAL folded in and removed). Then as a
# service through Wine's `sc.exe` (create, start, a search, a restore in the same process, stop,
# start, Wine's shutdown, delete), each stop ending as Ctrl-C does, and a start that fails (its
# port taken) ending the process with the reason in the log.
#   rig/in.sh rig/wine.sh <dredgr.exe>
# The Wine prefix lives in .rig/wine (made on first use, ~20 s); needs Ubuntu's wine64 and
# target/release/dredgr-mock.
set -euo pipefail
[ "${DREDGR_CONTAINED:-}" = 1 ] || { echo "run through rig/in.sh" >&2; exit 2; }
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
exe="$(realpath "$1")"
D="$root/.scratch/wine"
rm -rf "$D/run"; mkdir -p "$D/run" "$root/.rig"
export WINEPREFIX="$root/.rig/wine" WINEDEBUG=-all WINEDLLOVERRIDES="mscoree,mshtml=" WINEARCH=win64
# Ubuntu's wineserver is not on PATH. Persistent (-p): Wine's services.exe, and the service with
# it, would otherwise end a few seconds after the last other Wine process (D-444).
ws="$(command -v wineserver || echo /usr/lib/x86_64-linux-gnu/wine/wineserver)"
"$ws" -k 2>/dev/null || true
"$ws" -p
[ -d "$WINEPREFIX/drive_c" ] || wine64 wineboot -i > "$D/run/wineboot.log" 2>&1
echo '{"tracker":{"kind":"xml","total":3}}' > "$D/run/sites.json"
"$root/target/release/dredgr-mock" --listen 127.0.0.1:28100 --sites "$D/run/sites.json" > "$D/run/mock.log" 2>&1 &
mock=$!
trap 'kill $mock 2>/dev/null || true; wine64 sc delete dredgr > /dev/null 2>&1 || true; "$ws" -k 2>/dev/null || true' EXIT
K=0123456789abcdef0123456789abcdef; U=http://127.0.0.1:19696
fail=0
no() { echo "FAIL ($1): $2"; fail=1; }
up() { # <base URL>: /ping within 30 s
  for _ in $(seq 300); do curl -sf "$1/ping" > /dev/null && return 0; sleep 0.1; done
  return 1
}
add() { # <base URL> <what>
  local out
  out=$(curl -s -X POST -H "X-Api-Key: $K" -H 'Content-Type: application/json' \
    -d '{"name":"tracker","kind":"torznab","baseUrl":"http://127.0.0.1:28100/site/tracker/"}' "$1/dredgr/v1/indexers")
  grep -q '"id":1' <<< "$out" || no "$2" "add: $out"
}
search() { # <base URL> <what>: the mock's 3 releases through indexer 1
  local items
  items=$(curl -s "$1/1/api?t=search&q=test&apikey=$K" | grep -c '<item>' || true)
  [ "$items" = 3 ] || no "$2" "search gave $items items, not 3"
}
count() { grep -c "$1" "$2" 2>/dev/null || true; }
restore() { # <base URL> <what> <log file>: a backup taken and restored; dredgr serves again
  local b="$D/run/backup-${2//[^a-z]/}.zip" before
  curl -sf -H "X-Api-Key: $K" -o "$b" "$1/dredgr/v1/backup" || { no "$2" "GET /backup"; return; }
  before=$(count 'listening on' "$3")
  curl -sf -X POST -H "X-Api-Key: $K" -H 'Content-Type: application/zip' --data-binary @"$b" "$1/dredgr/v1/restore" > /dev/null || { no "$2" "POST /restore"; return; }
  for _ in $(seq 300); do [ "$(count 'listening on' "$3")" -gt "$before" ] && break; sleep 0.1; done
  up "$1" || { no "$2" "no /ping after the restore"; return; }
  search "$1" "$2 after the restore"
}
closed() { # <Unix data directory> <log file> <what>: stopped as on a signal, the store closed
  grep -q 'stopping on signal' "$2" || no "$3" "no 'stopping on signal' in the log"
  [ ! -e "$1/dredgr.db-wal" ] || no "$3" "the store's WAL is still there: not closed"
}
one() { # <Windows data directory> <its Unix path> <name> [restore]
  local win="$1" unix="$2" out="$D/run/dredgr-$3.out"
  rm -rf "$unix"
  env DREDGR_DATA_DIR="$win" DREDGR_API_KEY=$K DREDGR_LISTEN=127.0.0.1:19696 wine64 "$exe" > "$out" 2>&1 &
  local w=$!
  if ! up $U; then no "$win" "no /ping in 30 s"; tail -5 "$out"; kill $w 2>/dev/null || true; { "$ws" -k; "$ws" -p; } || true; return; fi
  [ "$(curl -s -o /dev/null -w '%{http_code}' $U/dredgr/v1/settings)" = 401 ] || no "$win" "settings without the key not 401"
  add $U "$win"
  search $U "$win"
  [ -f "$unix/dredgr.db" ] || no "$win" "no store at $unix/dredgr.db"
  if [ "${4:-}" = restore ]; then
    restore $U "$win" "$out"
    kill -0 $w 2>/dev/null || no "$win" "the process that restored is gone (it serves again in itself)"
  fi
  kill -INT $w 2>/dev/null || true
  local status=timeout
  for _ in $(seq 100); do kill -0 $w 2>/dev/null || { status=0; wait $w || status=$?; break; }; sleep 0.1; done
  [ "$status" != timeout ] || { kill $w 2>/dev/null || true; { "$ws" -k; "$ws" -p; } || true; }
  [ "$status" = 0 ] || no "$win" "after Ctrl-C: exit status $status, not 0"
  closed "$unix" "$out" "$win"
  echo "$win: ping, key, add, search${4:+, restore} checked; after Ctrl-C: exit status $status; $(grep -c . "$out") log line(s)"
}
gone() { # no dredgr.exe process within 20 s
  for _ in $(seq 200); do pgrep -f '^[A-Z]:.*dredgr[.]exe' > /dev/null || return 0; sleep 0.1; done
  return 1
}
service() {
  local unix="$WINEPREFIX/drive_c/dredgr-svc" S=http://127.0.0.1:19697 log
  local exe_win="Z:${exe//\//\\}"
  rm -rf "$unix"
  printf '{"data_dir": "C:\\\\dredgr-svc", "api_key": "%s", "listen": "127.0.0.1:19697"}\n' $K > "$WINEPREFIX/drive_c/dredgr-svc.json"
  log="$unix/logs/dredgr.txt"
  wine64 sc delete dredgr > /dev/null 2>&1 || true
  wine64 sc create dredgr binPath= "$exe_win service --config C:\\dredgr-svc.json" > "$D/run/sc-create.out" 2>&1 || { no service "sc create: $(cat "$D/run/sc-create.out")"; return; }
  wine64 sc start dredgr > "$D/run/sc-start.out" 2>&1 || { no service "sc start: $(cat "$D/run/sc-start.out")"; return; }
  up $S || { no service "no /ping in 30 s"; return; }
  add $S service
  search $S service
  local pid; pid=$(pgrep -f '^[A-Z]:.*dredgr[.]exe' | head -1)
  restore $S service "$log"
  [ "$(pgrep -f '^[A-Z]:.*dredgr[.]exe' | head -1)" = "$pid" ] || no service "a restore changed the service's process"
  wine64 sc stop dredgr > "$D/run/sc-stop.out" 2>&1 || no service "sc stop: $(cat "$D/run/sc-stop.out")"
  gone || no service "still running 20 s after sc stop"
  closed "$unix" "$log" "service stop"
  wine64 sc start dredgr > /dev/null 2>&1 || no service "sc start again"
  up $S || no service "no /ping after the second start"
  search $S "service, second start"
  wine64 sc stop dredgr > /dev/null 2>&1 || no service "sc stop again"
  gone || no service "still running 20 s after the second sc stop"
  # The system's shutdown (pre-shutdown and shutdown controls, the stop's code path): Wine's
  # `wineboot --shutdown` sends services none; `service::tests` calls the handler with them.
  # A start that fails: its port held by another program (a fresh port: the last one's
  # connections wait out TIME_WAIT, which a Linux listener without SO_REUSEADDR cannot bind past).
  printf '{"data_dir": "C:\\\\dredgr-svc", "api_key": "%s", "listen": "127.0.0.1:19698"}\n' $K > "$WINEPREFIX/drive_c/dredgr-svc.json"
  "$root/target/release/dredgr-mock" --listen 127.0.0.1:19698 --sites "$D/run/sites.json" > "$D/run/mock2.log" 2>&1 &
  local holder=$! fails
  for _ in $(seq 50); do grep -q 'listening on' "$D/run/mock2.log" && break; sleep 0.1; done
  grep -q 'listening on' "$D/run/mock2.log" || no service "the port's holder did not start: $(head -1 "$D/run/mock2.log")"
  fails=$(count 'cannot listen on' "$log")
  wine64 sc start dredgr > "$D/run/sc-start-taken.out" 2>&1 || true
  gone || no service "a start on a taken port still runs after 20 s"
  [ "$(count 'cannot listen on' "$log")" -gt "$fails" ] || no service "a start on a taken port: no 'cannot listen on' in the log"
  wine64 sc query dredgr > "$D/run/sc-query-taken.out" 2>&1 || true
  grep -Pzq 'STOPPED[\s\S]*SERVICE_EXIT_CODE *: *1 ' "$D/run/sc-query-taken.out" ||
    no service "a start on a taken port: not reported stopped with exit code 1: $(tr -s ' \n' ' ' < "$D/run/sc-query-taken.out")"
  kill $holder 2>/dev/null || true
  wine64 sc delete dredgr > /dev/null 2>&1 || no service "sc delete"
  echo "service: create, start, add, search, restore (same process), stop, start, search, stop; a start on a taken port reported stopped (exit code 1); delete"
}
one 'C:\dredgr-data' "$WINEPREFIX/drive_c/dredgr-data" c restore
one "Z:${D//\//\\}\\run\\data-z" "$D/run/data-z" z
service
if [ "$fail" = 0 ]; then echo "wine: ok"; else echo "wine: FAILED"; exit 1; fi

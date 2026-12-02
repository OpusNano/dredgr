#!/usr/bin/env bash
# The macOS package as a user installs it (V13-c2, D-448), on the release's macOS runners:
#   tools/release/macos-check.sh <dredgr-...-<arch>-macos.tar.gz>
# install.md's "On macOS" commands as written there: unpacked, installed in /usr/local/bin, the
# data folder closed to other users, dredgr.json with a new key, the plist made the user's and
# bootstrapped into launchd; then /ping and the API key; a stop through launchd ending cleanly
# (last exit code 0, not started again, the store closed: no WAL, "stopping on signal" logged);
# a second start and stop on the same store; a start on a taken port exiting with 1. Removed
# again at the end. Runs only on a throwaway runner: it changes the user's launchd jobs and
# /usr/local/bin.
set -euo pipefail
archive=${1:?usage: tools/release/macos-check.sh <archive.tar.gz>}
archive=$(cd "$(dirname "$archive")" && pwd)/$(basename "$archive")
label=io.github.opusnano.dredgr
job="gui/$(id -u)/$label"
plist=~/Library/LaunchAgents/$label.plist
base=http://127.0.0.1:9696
no() { echo "macos-check: $*" >&2; exit 1; }
status() { curl -s -o /dev/null -w '%{http_code}' --max-time 5 "$@" || true; }
up() {
    for _ in $(seq 150); do
        [ "$(status "$base/ping")" = 200 ] && return 0
        sleep 0.2
    done
    return 1
}
state() { launchctl print "$job" 2>/dev/null | sed -n "s/^[[:space:]]*$1 = //p" | head -1; }
# Waits up to 30 s for the job's process to end after a stop.
stopped() {
    for _ in $(seq 150); do
        [ "$(state state)" = "not running" ] && return 0
        sleep 0.2
    done
    return 1
}

work=$(mktemp -d)
cd "$work"
tar -xzf "$archive"
ls dredgr-*/dredgr.plist >/dev/null || no "the archive has no dredgr.plist"

# install.md, "On macOS", as written there.
sudo mkdir -p /usr/local/bin
sudo install -m 755 dredgr-*/dredgr /usr/local/bin/dredgr
dredgr --version
data="$HOME/Library/Application Support/dredgr"
mkdir -p "$data" ~/Library/LaunchAgents && chmod 700 "$data"
key=$(openssl rand -hex 16); echo "API key: $key"
printf '{\n  "data_dir": "%s",\n  "api_key": "%s",\n  "listen": "127.0.0.1:9696"\n}\n' "$data" "$key" >"$data/dredgr.json"
sed "s|/Users/YOU|$HOME|g" dredgr-*/dredgr.plist >~/Library/LaunchAgents/io.github.opusnano.dredgr.plist
launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/io.github.opusnano.dredgr.plist

[ "$(stat -f %Lp "$data")" = 700 ] || no "the data folder is $(stat -f %Lp "$data"), not 700"
codesign --verify --strict /usr/local/bin/dredgr || no "the installed binary's signature does not verify"
up || no "no /ping answer within 30 s of the bootstrap"
[ "$(status "$base/dredgr/v1/settings")" = 401 ] || no "/dredgr/v1/settings without the key is not 401"
[ "$(status -H "X-Api-Key: $key" "$base/dredgr/v1/settings")" = 200 ] || no "/dredgr/v1/settings with the key is not 200"

log="$data/logs/dredgr.txt"
check_stop() {
    launchctl kill SIGTERM "$job"
    stopped || no "$1: still running 30 s after launchctl kill SIGTERM"
    [ "$(state "last exit code")" = 0 ] || no "$1: last exit code $(state "last exit code"), not 0"
    [ ! -e "$data/dredgr.db-wal" ] || no "$1: the store's WAL is left (not closed)"
    [ "$(grep -c 'stopping on signal' "$log")" = "$2" ] || no "$1: the log does not say it stopped on the signal"
    # KeepAlive's SuccessfulExit false: a clean stop is not followed by a start (launchd waits
    # 10 s before starting a job again).
    sleep 12
    [ "$(state state)" = "not running" ] || no "$1: started again after a clean stop"
}
check_stop "the first stop" 1
launchctl kickstart "$job"
up || no "no /ping answer after a second start on the same store"
check_stop "the second stop" 2
launchctl bootout "$job"

# A start that fails: the port taken. The holder binds as dredgr does (address reuse): the stops
# above leave the port in TIME_WAIT for 30 s, where a plain bind failed and dredgr then started
# (D-470); a listening holder still keeps dredgr's own bind out.
python3 -c 'import socket,time; s=socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind(("127.0.0.1",9696)); s.listen(); time.sleep(60)' &
holder=$!
sleep 1
kill -0 "$holder" 2>/dev/null || no "the port could not be held for the taken-port start"
set +e
# macOS has no `timeout`: perl's alarm ends it if it does not stop by itself.
DREDGR_CONFIG="$data/dredgr.json" perl -e 'alarm 30; exec @ARGV' dredgr >"$work/taken.out" 2>&1
code=$?
set -e
kill "$holder"
[ "$code" = 1 ] || no "a start on a taken port exited with $code, not 1"

rm -f "$plist"
sudo rm -f /usr/local/bin/dredgr
echo "macos-check: installed and run as install.md says: /ping, the key, two clean stops through launchd (exit 0, not restarted, no WAL), a second start, a taken port (1)"

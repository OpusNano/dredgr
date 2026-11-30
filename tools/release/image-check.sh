#!/usr/bin/env bash
# Start dredgr's image and check it as a user would meet it (V12-v, D-C2):
#   tools/release/image-check.sh <image> [platform]
# On a Docker network with no way out (`--internal`; the definitions download off as well), with
# the image's own anonymous /data volume: the process runs as 9696, `/ping` answers, the data
# directory gets its files owned by 9696, `docker stop` ends it cleanly (exit 0) well before
# Docker's 10 s kill. Prints one line per check; exit 1 on the first that fails.
# The release workflow runs it on the amd64 image before anything is pushed.
set -euo pipefail
image=${1:?usage: tools/release/image-check.sh <image> [platform]}
platform=${2:-}
name="dredgr-check-$$"
net="dredgr-check-$$"
key=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')

cleanup() {
    docker rm -f -v "$name" >/dev/null 2>&1 || true
    docker network rm "$net" >/dev/null 2>&1 || true
}
trap cleanup EXIT
fail() { echo "image-check: $*" >&2; docker logs "$name" 2>&1 | tail -20 >&2 || true; exit 1; }

user=$(docker image inspect -f '{{.Config.User}}' "$image")
[ "$user" = "9696:9696" ] || fail "the image's user is '$user', not 9696:9696"
echo "image-check: the image's user is 9696:9696"

docker network create --internal "$net" >/dev/null
docker run -d --name "$name" --network "$net" ${platform:+--platform "$platform"} \
    -e DREDGR_API_KEY="$key" -e DREDGR_DEFINITIONS_URL= "$image" >/dev/null
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$name")
[ -n "$ip" ] || fail "the container has no address"
pong=
for _ in $(seq 100); do
    pong=$(curl -fsS --max-time 2 "http://$ip:9696/ping" 2>/dev/null) && break
    [ "$(docker inspect -f '{{.State.Running}}' "$name")" = true ] || fail "it stopped at start"
    sleep 0.2
done
[ -n "$pong" ] || fail "no answer on http://$ip:9696/ping"
echo "image-check: /ping answers: $pong"

uids=$(docker top "$name" -o pid,uid,comm | awk 'NR > 1 {print $2, $3}')
[ "$(awk '{print $1}' <<<"$uids" | sort -u)" = 9696 ] || fail "processes not all uid 9696: $uids"
echo "image-check: runs as uid 9696 ($(awk '{print $2}' <<<"$uids" | tr '\n' ' '| sed 's/ $//'))"

# The data directory as tar sees it: owner and names (no shell in the image to ask).
listing=$(docker cp "$name:/data" - | tar -tvf - --numeric-owner)
files=$(awk '$6 != "data/" {print $6}' <<<"$listing" | tr '\n' ' ')
[ -n "$files" ] || fail "nothing written in /data"
others=$(awk '$2 != "9696/9696"' <<<"$listing")
[ -z "$others" ] || fail "in /data, not owned by 9696: $others"
echo "image-check: /data written, all 9696's: $files"

start=$(date +%s%N)
docker stop "$name" >/dev/null
ms=$((($(date +%s%N) - start) / 1000000))
code=$(docker inspect -f '{{.State.ExitCode}}' "$name")
[ "$code" = 0 ] || fail "exit code $code after docker stop"
[ "$ms" -lt 9000 ] || fail "docker stop took $ms ms: SIGTERM not acted on"
echo "image-check: docker stop: exit 0 in $ms ms"

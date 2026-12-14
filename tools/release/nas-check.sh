#!/usr/bin/env bash
# Start dredgr's image as a user meets it, as Unraid's template and as TrueNAS SCALE's Compose
# snippet start it, and check it:
#   tools/release/nas-check.sh <image> image|unraid|truenas
# image:   the image alone, with its own anonymous /data volume: the process runs as 9696, `/ping`
#          answers, the data directory gets its files owned by 9696, `docker stop` ends it
#          cleanly (exit 0) well before Docker's 10 s kill. No import. The release workflow runs
#          it on the amd64 image before anything is pushed.
# unraid:  the `docker run` Unraid's dockerMan makes from packaging/unraid/dredgr.xml (its
#          xmlToCommand: every Config, a blank variable passed as `-e NAME=`, TZ and the HOST_*
#          variables, its labels, ExtraParams' `--user 99:100`), the host folder owned 99:100.
# truenas: `docker compose` with the snippet from docs/user/install.md's "TrueNAS SCALE", the
#          host folder owned 568:568.
# Each as a user moving from Prowlarr: the Prowlarr backup the import golden holds copied into
# the host folder and imported (`docker run --rm --user ... import`, as install.md says), then
# started without an API key. Both on a Docker network with no way out (`--internal`, no
# published port; the definitions download off): `/ping` under the backup's URL base answers
# (so no variable of the template or snippet undid an imported setting), the processes run as
# the user given, everything in /data is that user's, the imported key opens the API and every
# indexer of the backup is there (but those made from a definition, below), `docker stop` ends
# it with exit 0. Bind mounts only: a named volume would keep the image's own 9696. Exit 1 on
# the first check that fails. KEEP=1 leaves the container, network and folder for a look.
set -euo pipefail
image=${1:?usage: tools/release/nas-check.sh <image> image|unraid|truenas}
mode=${2:?usage: tools/release/nas-check.sh <image> image|unraid|truenas}
root=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p "$root/.scratch"
backup=$root/verify/golden/prowlarr-$(sed -n 's/^PROWLARR_VERSION=//p' "$root/rig/pins.env")/import/backup.zip
backup_key=importrigkey-not-a-secret-000001
url_base=
if [ "$mode" != image ]; then
    url_base=$(unzip -p "$backup" config.xml | sed -n 's:.*<UrlBase>\(.*\)</UrlBase>.*:\1:p')
    [ -n "$url_base" ] || { echo "nas-check: the backup has no URL base to check" >&2; exit 1; }
fi
case "$mode" in
    image) user=9696:9696 ;;
    unraid) user=99:100 ;;
    truenas) user=568:568 ;;
    *) echo "nas-check: image, unraid or truenas, not $mode" >&2; exit 2 ;;
esac
tag="nas-check-$mode-$$"
dir=$root/.scratch/$tag
name=$tag
net=$tag
as_root=alpine:3

cleanup() {
    if [ "$mode" = truenas ] && [ -f "$dir.compose/compose.yaml" ]; then
        docker compose -p "$tag" --project-directory "$dir.compose" -f "$dir.compose/compose.yaml" -f "$dir.compose/check.yaml" down -v >/dev/null 2>&1 || true
    fi
    docker rm -f -v "$name" >/dev/null 2>&1 || true
    docker network rm "$net" >/dev/null 2>&1 || true
    docker run --rm -v "$root/.scratch:/s" "$as_root" rm -rf "/s/$tag" >/dev/null 2>&1 || true
    rm -rf "$dir.compose"
}
[ -n "${KEEP:-}" ] || trap cleanup EXIT
fail() { echo "nas-check: $*" >&2; docker logs "$name" 2>&1 | tail -20 >&2 || true; exit 1; }

if [ "$mode" != image ]; then
    want=$(python3 -I -c '
import os, sqlite3, sys, tempfile, zipfile
with tempfile.TemporaryDirectory(dir=sys.argv[2]) as d:
    p = os.path.join(d, "db")
    with open(p, "wb") as f:
        f.write(zipfile.ZipFile(sys.argv[1]).read("prowlarr.db"))
    c = sqlite3.connect(p)
    print(c.execute("select count(*) from Indexers where Implementation != ?", ("Cardigann",)).fetchone()[0])
    c.close()
' "$backup" "$root/.scratch")

    # Unraid's dockerMan makes a missing host folder 99:100; a TrueNAS dataset with the Apps preset
    # belongs to apps, 568:568.
    mkdir -p "$dir"
    cp "$backup" "$dir/prowlarr_backup.zip"
    docker run --rm -v "$dir:/d" "$as_root" chown -R "$user" /d
    docker run --rm -v "$dir:/d" "$as_root" chmod 755 /d
    echo "nas-check: $mode: host folder owned $user, the Prowlarr backup in it"

    docker run --rm --user "$user" --network none -e DREDGR_DEFINITIONS_URL= -v "$dir:/data" "$image" import /data/prowlarr_backup.zip >"$dir.import.log" 2>&1 \
        || { tail -20 "$dir.import.log" >&2; rm -f "$dir.import.log"; fail "the import failed"; }
    echo "nas-check: $mode: imported ($(grep -c . "$dir.import.log") lines of report)"
    rm -f "$dir.import.log"
fi

docker network create --internal "$net" >/dev/null
if [ "$mode" = image ]; then
    user_set=$(docker image inspect -f '{{.Config.User}}' "$image")
    [ "$user_set" = "$user" ] || fail "the image's user is '$user_set', not $user"
    echo "nas-check: image: the image's user is $user"
    docker run -d --name "$name" --network "$net" -e DREDGR_API_KEY="$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')" \
        -e DREDGR_DEFINITIONS_URL= "$image" >/dev/null
elif [ "$mode" = unraid ]; then
    mapfile -t args < <(python3 -I - "$root/packaging/unraid/dredgr.xml" "$dir" <<'EOF'
import shlex, sys, xml.etree.ElementTree as ET
t = ET.parse(sys.argv[1]).getroot()
host = sys.argv[2]
out = []
for c in t.findall("Config"):
    kind, target = c.get("Type"), c.get("Target")
    value = (c.text or "").strip() or c.get("Default", "")
    if kind == "Variable":
        out += ["-e", f"{target}={value}"]
    elif kind == "Path":
        assert target == "/data" and value == "/mnt/user/appdata/dredgr", (target, value)
        out += ["-v", f"{host}:{target}:{c.get('Mode')}"]
    elif kind == "Port":
        assert target == value == "9696" and c.get("Mode") == "tcp", (target, value)
    else:
        raise SystemExit(f"a Config of type {kind}")
assert t.findtext("Network") == "bridge"
out += ["-e", "TZ=Europe/Amsterdam", "-e", "HOST_OS=Unraid", "-e", "HOST_HOSTNAME=tower", "-e", "HOST_CONTAINERNAME=dredgr"]
out += ["-l", "net.unraid.docker.managed=dockerman", "-l", "net.unraid.docker.webui=" + t.findtext("WebUI"), "-l", "net.unraid.docker.icon=" + t.findtext("Icon")]
out += ["--pids-limit", "2048"] + shlex.split(t.findtext("ExtraParams") or "")
print("\n".join(out))
EOF
    )
    printf '%s\n' "${args[@]}" | grep -qx -- "--user" || fail "the template's ExtraParams has no --user"
    printf '%s\n' "${args[@]}" | grep -qx -- 'DREDGR_API_KEY=' || fail "the template's API key is not blank by default"
    docker run -d --name "$name" --network "$net" "${args[@]}" -e DREDGR_DEFINITIONS_URL= "$image" >/dev/null
else
    mkdir -p "$dir.compose"
    awk '/^## TrueNAS SCALE/ {s = 1} s && /^```yaml/ {y = 1; next} y && /^```/ {exit} y' "$root/docs/user/install.md" \
        | grep -v DREDGR_API_KEY >"$dir.compose/compose.yaml"
    grep -q 'user: "568:568"' "$dir.compose/compose.yaml" || fail "the snippet has no user: \"568:568\""
    target=$(sed -n 's/^ *- \(.*\):\/data$/\1/p' "$dir.compose/compose.yaml")
    [ -n "$target" ] || fail "the snippet mounts no host folder at /data"
    cat >"$dir.compose/check.yaml" <<EOF
services:
  dredgr:
    image: $image
    container_name: $name
    volumes:
      - $dir:/data
    ports: !reset []
    environment:
      - DREDGR_DEFINITIONS_URL=
    networks: [closed]
networks:
  closed:
    name: $net
    external: true
EOF
    docker compose -p "$tag" --project-directory "$dir.compose" -f "$dir.compose/compose.yaml" -f "$dir.compose/check.yaml" up -d --quiet-pull >/dev/null 2>&1 \
        || fail "docker compose up failed"
    mounts=$(docker inspect -f '{{range .Mounts}}{{.Type}}:{{.Source}}:{{.Destination}} {{end}}' "$name")
    [ "$mounts" = "bind:$dir:/data " ] || fail "mounts: $mounts"
fi

ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$name")
[ -n "$ip" ] || fail "the container has no address"
pong=
for _ in $(seq 100); do
    pong=$(curl -fsS --max-time 2 "http://$ip:9696$url_base/ping" 2>/dev/null) && break
    [ "$(docker inspect -f '{{.State.Running}}' "$name")" = true ] || fail "it stopped at start"
    sleep 0.2
done
[ -n "$pong" ] || fail "no answer on http://$ip:9696$url_base/ping"
echo "nas-check: $mode: $url_base/ping (the imported URL base) answers: $pong"

uids=$(docker top "$name" -o pid,uid,gid | awk 'NR > 1 {print $2 ":" $3}' | sort -u)
[ "$uids" = "$user" ] || fail "processes not all $user: $uids"
echo "nas-check: $mode: runs as $user"

listing=$(docker cp "$name:/data" - | tar -tvf - --numeric-owner)
others=$(awk -v o="${user/:/\/}" '$2 != o' <<<"$listing")
[ -z "$others" ] || fail "in /data, not owned by $user: $others"
echo "nas-check: $mode: /data written, all $user's: $(awk '$6 != "data/" {print $6}' <<<"$listing" | wc -l) entries"

if [ "$mode" != image ]; then
got=$(curl -fsS --max-time 5 -H "X-Api-Key: $backup_key" "http://$ip:9696$url_base/api/v1/indexer" \
    | python3 -I -c 'import json, sys; print(len(json.load(sys.stdin)))') || fail "the imported key does not open /api/v1/indexer"
[ "$got" = "$want" ] || fail "$got indexers, the backup has $want"
echo "nas-check: $mode: the imported key opens the API; the backup's $want indexers needing no definition there"
fi

start=$(date +%s%N)
docker stop "$name" >/dev/null
ms=$((($(date +%s%N) - start) / 1000000))
code=$(docker inspect -f '{{.State.ExitCode}}' "$name")
[ "$code" = 0 ] || fail "exit code $code after docker stop"
echo "nas-check: $mode: docker stop: exit 0 in $ms ms"

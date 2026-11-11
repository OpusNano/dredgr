#!/usr/bin/env bash
# Fetch pinned upstream material into vendor/ (gitignored, never committed).
# Talks to GitHub only. Nothing here contacts a tracker or indexer.
#
#   rig/fetch.sh            # everything
#   rig/fetch.sh prowlarr   # one item: prowlarr | definitions | html5lib-tests
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=rig/pins.env
. "$root/rig/pins.env"
mkdir -p "$root/vendor"

fetch_prowlarr() {
  local dir="$root/vendor/prowlarr/$PROWLARR_VERSION"
  local name="Prowlarr.$PROWLARR_BRANCH.$PROWLARR_VERSION.linux-core-x64.tar.gz"
  if [ -x "$dir/Prowlarr/Prowlarr" ]; then echo "prowlarr $PROWLARR_VERSION: present"; return; fi
  mkdir -p "$dir"
  curl -fsSL --http1.1 --retry 5 --retry-all-errors -C - -o "$dir/$name" \
    "https://github.com/Prowlarr/Prowlarr/releases/download/v$PROWLARR_VERSION/$name"
  echo "$PROWLARR_SHA256  $dir/$name" | sha256sum -c - >/dev/null \
    || { echo "prowlarr: checksum mismatch (got $(sha256sum "$dir/$name" | cut -d' ' -f1))" >&2; exit 1; }
  tar -xzf "$dir/$name" -C "$dir"
  echo "prowlarr $PROWLARR_VERSION: fetched"
}

fetch_definitions() {
  local dir="$root/vendor/indexers"
  if [ ! -d "$dir/.git" ]; then git clone -q https://github.com/Prowlarr/Indexers.git "$dir"; fi
  git -C "$dir" fetch -q origin
  git -C "$dir" checkout -q "$DEFINITIONS_COMMIT"
  echo "definitions: at $(git -C "$dir" rev-parse --short HEAD)"
}

fetch_html5lib_tests() {
  local dir="$root/vendor/html5lib-tests"
  if [ ! -d "$dir/.git" ]; then git clone -q https://github.com/html5lib/html5lib-tests.git "$dir"; fi
  git -C "$dir" fetch -q origin
  git -C "$dir" checkout -q "$HTML5LIB_TESTS_COMMIT"
  echo "html5lib-tests: at $(git -C "$dir" rev-parse --short HEAD)"
}

case "${1:-all}" in
  prowlarr) fetch_prowlarr ;;
  definitions) fetch_definitions ;;
  html5lib-tests) fetch_html5lib_tests ;;
  all) fetch_prowlarr; fetch_definitions; fetch_html5lib_tests ;;
  *) echo "unknown item: $1" >&2; exit 2 ;;
esac

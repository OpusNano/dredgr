#!/usr/bin/env bash
# Test-only material for the GUI's checks into vendor/gui/ (gitignored, never committed, never
# shipped; docs/GUI.md, U-2). Pinned by version and sha256 of the archive; a mismatch aborts and
# leaves nothing in place. Talks to registry.npmjs.org only (a plain HTTPS download of the
# published tarball; no npm, nothing executed). Nothing here contacts a tracker or indexer.
#
#   tools/gui/fetch.sh            # everything (today: axe-core)
#   tools/gui/fetch.sh axe        # axe-core -> vendor/gui/axe-core/<version>/axe.min.js
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# axe-core 4.14.1 (MPL-2.0), the npm registry's latest on 2026-11-18. The sha256 is of the .tgz,
# whose sha512 matched the registry's published integrity when pinned.
AXE_VERSION=4.14.1
AXE_SHA256=e6b0ce02b84d892e2e33e403485e7f3d6c29e2be6df65daf44d89ba564139745

fetch_axe() {
  local dir="$root/vendor/gui/axe-core/$AXE_VERSION" tmp
  if [ -s "$dir/axe.min.js" ]; then echo "axe-core $AXE_VERSION: present"; return; fi
  tmp="$root/.scratch/gui/fetch-axe"
  rm -rf "$tmp"; mkdir -p "$tmp"
  curl -fsSL --retry 5 --retry-all-errors -o "$tmp/axe.tgz" \
    "https://registry.npmjs.org/axe-core/-/axe-core-$AXE_VERSION.tgz"
  echo "$AXE_SHA256  $tmp/axe.tgz" | sha256sum -c - >/dev/null \
    || { echo "axe-core: checksum mismatch (got $(sha256sum "$tmp/axe.tgz" | cut -d' ' -f1))" >&2; rm -rf "$tmp"; exit 1; }
  tar -xzf "$tmp/axe.tgz" -C "$tmp" package/axe.min.js package/LICENSE package/LICENSE-3RD-PARTY.txt
  mkdir -p "$dir"
  mv "$tmp/package/axe.min.js" "$tmp/package/LICENSE" "$tmp/package/LICENSE-3RD-PARTY.txt" "$dir/"
  rm -rf "$tmp"
  echo "axe-core $AXE_VERSION: fetched"
}

case "${1:-all}" in
  axe|all) fetch_axe ;;
  *) echo "unknown item: $1 (axe)" >&2; exit 2 ;;
esac

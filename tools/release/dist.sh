#!/usr/bin/env bash
# A release's files, checked and summed (V12-v, D-C2):
#   tools/release/dist.sh <dir> <version>
# <dir> holds what the build jobs packaged: exactly the eighteen archives of this commit
# (`dredgr-<version>-<commit>-<system>.tar.gz` and `.debug.tar.gz` for x86_64 and aarch64, gnu
# and musl, and armv7, gnueabihf and musleabihf: D-440; `.zip` and `.debug.zip` for
# x86_64-windows: D-445; arm64-macos and x86_64-macos: D-448), nothing else. Writes <dir>/SHA256SUMS (sorted by name), the list install.md's
# `sha256sum --check` reads. Anything missing, extra or of another version or commit: exit 1.
set -euo pipefail
dir=${1:?usage: tools/release/dist.sh <dir> <version>}
version=${2:?usage: tools/release/dist.sh <dir> <version>}
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
commit=$(git -C "$root" rev-parse --short=8 HEAD)
cd "$dir"
rm -f SHA256SUMS

want=()
for system in x86_64-linux-gnu x86_64-linux-musl aarch64-linux-gnu aarch64-linux-musl armv7-linux-gnueabihf armv7-linux-musleabihf arm64-macos x86_64-macos; do
    want+=("dredgr-$version-$commit-$system.tar.gz" "dredgr-$version-$commit-$system.debug.tar.gz")
done
want+=("dredgr-$version-$commit-x86_64-windows.zip" "dredgr-$version-$commit-x86_64-windows.debug.zip")
have=$(find . -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C sort)
expected=$(printf '%s\n' "${want[@]}" | LC_ALL=C sort)
if [ "$have" != "$expected" ]; then
    echo "dist: the files are not the release's ${#want[@]} archives" >&2
    diff <(echo "$expected") <(echo "$have") | sed -n 's/^< /  missing: /p; s/^> /  extra: /p' >&2
    exit 1
fi
for f in "${want[@]}"; do
    case $f in
        *.zip) unzip -tqq "$f" >/dev/null || { echo "dist: $f is not a whole zip file" >&2; exit 1; } ;;
        *) gzip -t "$f" || { echo "dist: $f is not a whole gzip file" >&2; exit 1; } ;;
    esac
done
# shellcheck disable=SC2086 # names without spaces, checked above
sha256sum $expected >SHA256SUMS
echo "dist: SHA256SUMS of $(wc -l <SHA256SUMS) archives, dredgr $version ($commit)"

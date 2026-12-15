#!/usr/bin/env bash
# Fetch pinned upstream material into vendor/ (gitignored, never committed).
# Talks to GitHub, GitLab (LazyLibrarian) and PyPI only. Nothing here contacts a tracker or indexer.
#
#   rig/fetch.sh            # everything
#   rig/fetch.sh prowlarr   # one item: prowlarr | jackett | jackett-definitions | sonarr | radarr | lidarr | whisparr | readarr | definitions | html5lib-tests
#                           #   | sonarr3-src (not in `all`: Sonarr v3's API, read as data only)
#                           #   | prowlarr-src (not in `all`: the native trackers, read as data)
#                           #   | python | mylar | lazylibrarian (not in `all`: apps run only in the rig)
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

# An *arr release archive from GitHub: <app> <Repo> <version> <sha256> <asset name>.
# Extracted into vendor/<app>/<version>/, checked against the pinned sha256 first.
fetch_arr() {
  local app="$1" repo="$2" version="$3" sum="$4" name="$5"
  local dir="$root/vendor/$app/$version" bin
  bin="$dir/${repo}/${repo}"
  if [ -x "$bin" ]; then echo "$app $version: present"; return; fi
  mkdir -p "$dir"
  curl -fsSL --http1.1 --retry 5 --retry-all-errors -C - -o "$dir/$name" \
    "https://github.com/$repo/$repo/releases/download/v$version/$name"
  echo "$sum  $dir/$name" | sha256sum -c - >/dev/null \
    || { echo "$app: checksum mismatch (got $(sha256sum "$dir/$name" | cut -d' ' -f1))" >&2; exit 1; }
  tar -xzf "$dir/$name" -C "$dir"
  echo "$app $version: fetched"
}

# Jackett's release into vendor/jackett/<version>/Jackett/: the reference for trackers Prowlarr
# lacks, run only in the rig's namespace.
fetch_jackett() {
  local dir="$root/vendor/jackett/$JACKETT_VERSION"
  if [ -x "$dir/Jackett/jackett" ]; then echo "jackett $JACKETT_VERSION: present"; return; fi
  jackett_archive
  tar -xzf "$dir/Jackett.Binaries.LinuxAMDx64.tar.gz" -C "$dir"
  echo "jackett $JACKETT_VERSION: fetched"
}

# Only the definitions of the same release, for the tests on machines that cannot run Jackett
# (the release jobs on macOS and Windows among them).
fetch_jackett_definitions() {
  local dir="$root/vendor/jackett/$JACKETT_VERSION"
  if [ -d "$dir/Jackett/Definitions" ]; then echo "jackett $JACKETT_VERSION definitions: present"; return; fi
  jackett_archive
  tar -xzf "$dir/Jackett.Binaries.LinuxAMDx64.tar.gz" -C "$dir" Jackett/Definitions
  echo "jackett $JACKETT_VERSION definitions: fetched"
}

jackett_archive() {
  local dir="$root/vendor/jackett/$JACKETT_VERSION" name="Jackett.Binaries.LinuxAMDx64.tar.gz" got
  mkdir -p "$dir"
  curl -fsSL --http1.1 --retry 5 --retry-all-errors -C - -o "$dir/$name" \
    "https://github.com/Jackett/Jackett/releases/download/v$JACKETT_VERSION/$name"
  # macOS has shasum but no sha256sum.
  if command -v sha256sum >/dev/null; then got=$(sha256sum "$dir/$name"); else got=$(shasum -a 256 "$dir/$name"); fi
  got=${got%% *}
  [ "$got" = "$JACKETT_SHA256" ] || { echo "jackett: checksum mismatch (got $got)" >&2; exit 1; }
}

fetch_sonarr() {
  fetch_arr sonarr Sonarr "$SONARR_VERSION" "$SONARR_SHA256" "Sonarr.$SONARR_BRANCH.$SONARR_VERSION.linux-x64.tar.gz"
}

fetch_radarr() {
  fetch_arr radarr Radarr "$RADARR_VERSION" "$RADARR_SHA256" "Radarr.$RADARR_BRANCH.$RADARR_VERSION.linux-core-x64.tar.gz"
}

fetch_lidarr() {
  fetch_arr lidarr Lidarr "$LIDARR_VERSION" "$LIDARR_SHA256" "Lidarr.$LIDARR_BRANCH.$LIDARR_VERSION.linux-core-x64.tar.gz"
}

fetch_whisparr() {
  fetch_arr whisparr Whisparr "$WHISPARR_VERSION" "$WHISPARR_SHA256" "Whisparr.$WHISPARR_VERSION.linux-x64.tar.gz"
}

fetch_readarr() {
  fetch_arr readarr Readarr "$READARR_VERSION" "$READARR_SHA256" "Readarr.$READARR_BRANCH.$READARR_VERSION.linux-core-x64.tar.gz"
}

# Sonarr v3's source tree (src/ only) into vendor/sonarr-src/3.0.10/: data to read, never built
# or run.
fetch_sonarr3_src() {
  local dir="$root/vendor/sonarr-src/3.0.10" name="src.tar.gz"
  if [ -d "$dir/src/Sonarr.Api.V3" ]; then echo "sonarr 3 source: present"; return; fi
  mkdir -p "$dir"
  curl -fsSL --http1.1 --retry 5 --retry-all-errors -o "$dir/$name" \
    "https://codeload.github.com/Sonarr/Sonarr/tar.gz/$SONARR3_SRC_COMMIT"
  echo "$SONARR3_SRC_SHA256  $dir/$name" | sha256sum -c - >/dev/null \
    || { echo "sonarr 3 source: checksum mismatch (got $(sha256sum "$dir/$name" | cut -d' ' -f1))" >&2; exit 1; }
  tar -xzf "$dir/$name" -C "$dir" --strip-components=1 --wildcards '*/src/*'
  echo "sonarr 3 source: fetched"
}

# Prowlarr's indexer sources (src/NzbDrone.Core/Indexers/ only) into
# vendor/prowlarr-src/<version>/: data to read for the native trackers (custom-code rule), never
# built or run.
fetch_prowlarr_src() {
  local dir="$root/vendor/prowlarr-src/$PROWLARR_VERSION" name="src.tar.gz"
  if [ -d "$dir/src/NzbDrone.Core/Indexers/Definitions" ]; then echo "prowlarr source: present"; return; fi
  mkdir -p "$dir"
  curl -fsSL --http1.1 --retry 5 --retry-all-errors -o "$dir/$name" \
    "https://codeload.github.com/Prowlarr/Prowlarr/tar.gz/$PROWLARR_SRC_COMMIT"
  echo "$PROWLARR_SRC_SHA256  $dir/$name" | sha256sum -c - >/dev/null \
    || { echo "prowlarr source: checksum mismatch (got $(sha256sum "$dir/$name" | cut -d' ' -f1))" >&2; exit 1; }
  tar -xzf "$dir/$name" -C "$dir" --strip-components=1 --wildcards '*/src/NzbDrone.Core/Indexers/*'
  echo "prowlarr source: fetched"
}

# A standalone CPython into vendor/python/<version>/python/: the Python apps' interpreter. Mylar
# imports imghdr, which Python 3.13 removed.
fetch_python() {
  local dir="$root/vendor/python/$PYTHON_VERSION"
  if [ -x "$dir/python/bin/python3" ]; then echo "python $PYTHON_VERSION: present"; return; fi
  checked_archive "$dir" "$PYTHON_SHA256" python \
    "https://github.com/astral-sh/python-build-standalone/releases/download/$PYTHON_BUILD/cpython-$PYTHON_VERSION+$PYTHON_BUILD-x86_64-unknown-linux-gnu-install_only.tar.gz"
  tar -xzf "$dir/a.tar.gz" -C "$dir"
  echo "python $PYTHON_VERSION: fetched"
}

# A Python app's source into vendor/<app>/<version>/app/ and its wheels, each pinned by sha256 in
# rig/<app>.requirements, into vendor/<app>/<version>/venv/: <app> <version> <sha256> <url>.
fetch_pyapp() {
  local app="$1" dir="$root/vendor/$1/$2" py="$root/vendor/python/$PYTHON_VERSION/python/bin/python3"
  if [ -x "$dir/venv/bin/python" ]; then echo "$app $2: present"; return; fi
  fetch_python
  checked_archive "$dir" "$3" "$app" "$4"
  rm -rf "$dir/app" "$dir/venv.part" && mkdir "$dir/app"
  tar -xzf "$dir/a.tar.gz" -C "$dir/app" --strip-components=1
  "$py" -m venv "$dir/venv.part"
  "$dir/venv.part/bin/python" -m pip install -q --disable-pip-version-check --only-binary=:all: --no-deps \
    --require-hashes -r "$root/rig/$app.requirements"
  mv "$dir/venv.part" "$dir/venv"
  echo "$app $2: fetched"
}

# Download <url> to <dir>/a.tar.gz and refuse it unless its sha256 is <sum>: <dir> <sum> <what> <url>.
checked_archive() {
  mkdir -p "$1"
  curl -fsSL --http1.1 --retry 5 --retry-all-errors -o "$1/a.tar.gz" "$4"
  echo "$2  $1/a.tar.gz" | sha256sum -c - >/dev/null \
    || { echo "$3: checksum mismatch (got $(sha256sum "$1/a.tar.gz" | cut -d' ' -f1))" >&2; exit 1; }
}

# The files byte for byte as upstream has them: their `* text=auto` would give CRLF on Windows
# (core.eol native), and the record knows definitions by their bytes' SHA-1.
lf=(-c core.eol=lf -c core.autocrlf=false)

fetch_definitions() {
  local dir="$root/vendor/indexers"
  if [ ! -d "$dir/.git" ]; then git clone -q "${lf[@]}" https://github.com/Prowlarr/Indexers.git "$dir"; fi
  git -C "$dir" fetch -q origin
  git -C "$dir" checkout -q "$DEFINITIONS_COMMIT"
  echo "definitions: at $(git -C "$dir" rev-parse --short HEAD)"
}

fetch_html5lib_tests() {
  local dir="$root/vendor/html5lib-tests"
  if [ ! -d "$dir/.git" ]; then git clone -q "${lf[@]}" https://github.com/html5lib/html5lib-tests.git "$dir"; fi
  git -C "$dir" fetch -q origin
  git -C "$dir" checkout -q "$HTML5LIB_TESTS_COMMIT"
  echo "html5lib-tests: at $(git -C "$dir" rev-parse --short HEAD)"
}

case "${1:-all}" in
  prowlarr) fetch_prowlarr ;;
  jackett) fetch_jackett ;;
  jackett-definitions) fetch_jackett_definitions ;;
  sonarr) fetch_sonarr ;;
  radarr) fetch_radarr ;;
  lidarr) fetch_lidarr ;;
  whisparr) fetch_whisparr ;;
  readarr) fetch_readarr ;;
  arr) fetch_sonarr; fetch_radarr; fetch_lidarr; fetch_whisparr ;;
  sonarr3-src) fetch_sonarr3_src ;;
  prowlarr-src) fetch_prowlarr_src ;;
  definitions) fetch_definitions ;;
  html5lib-tests) fetch_html5lib_tests ;;
  python) fetch_python ;;
  mylar) fetch_pyapp mylar "$MYLAR_VERSION" "$MYLAR_SHA256" \
    "https://codeload.github.com/mylar3/mylar3/tar.gz/refs/tags/v$MYLAR_VERSION"
    # Mylar exits at startup unless every module its requirements.txt lists imports: these two have
    # no wheels (rig/mylar.requirements).
    sed -i '/^pystun\|^user_agent2/d' "$root/vendor/mylar/$MYLAR_VERSION/app/requirements.txt" ;;
  lazylibrarian) fetch_pyapp lazylibrarian "$LAZYLIBRARIAN_COMMIT" "$LAZYLIBRARIAN_SHA256" \
    "https://gitlab.com/LazyLibrarian/LazyLibrarian/-/archive/$LAZYLIBRARIAN_COMMIT/LazyLibrarian.tar.gz" ;;
  all) fetch_prowlarr; fetch_jackett; fetch_sonarr; fetch_radarr; fetch_lidarr; fetch_whisparr; fetch_readarr; fetch_definitions; fetch_html5lib_tests ;;
  *) echo "unknown item: $1" >&2; exit 2 ;;
esac

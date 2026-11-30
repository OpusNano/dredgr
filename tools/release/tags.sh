#!/usr/bin/env bash
# What a release is called (V12-v, D-C2): from the ref the release workflow runs on and the
# workspace version in Cargo.toml, the lines for $GITHUB_OUTPUT:
#   publish=true|false    a tag publishes; a branch (workflow_dispatch) builds and checks only
#   version=<x.y.z>       the workspace version, which names the archives (`dredgr --version`)
#   prerelease=true|false a tag with a suffix (v1.3-rc.1)
#   tags=<image tags>     space-separated: v1.2 gives `1.2 1 latest`, v1.2.1 `1.2.1 1.2 1 latest`,
#                         v1.3-rc.1 only `1.3-rc.1`; none for a branch
# A tag must agree with Cargo.toml (v1.2 with 1.2.0, v1.2.1 with 1.2.1): a release named one
# thing and reporting another (`--version`, the status page, backups) is refused.
# A two-part tag is not semver, so nothing here hands it to a semver parser.
#   tools/release/tags.sh tag v1.2 | tools/release/tags.sh branch main
#   tools/release/tags.sh --test        the cases below
# CARGO_VERSION=<v> stands in for Cargo.toml's (the tests).
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

cargo_version() {
    if [ -n "${CARGO_VERSION:-}" ]; then echo "$CARGO_VERSION"; return; fi
    # The first `version = "..."` of [workspace.package].
    awk '/^\[/{inpkg=($0=="[workspace.package]")} inpkg && /^version *=/{gsub(/.*= *"|".*/,""); print; exit}' "$root/Cargo.toml"
}

derive() {
    local kind=$1 name=$2 version
    version=$(cargo_version)
    [ -n "$version" ] || { echo "tags: no version in Cargo.toml's [workspace.package]" >&2; return 1; }
    case $kind in
        branch)
            printf 'publish=false\nversion=%s\nprerelease=false\ntags=\n' "$version"
            return ;;
        tag) ;;
        *) echo "tags: the ref is a $kind, not a tag or a branch" >&2; return 1 ;;
    esac
    local n='(0|[1-9][0-9]*)'
    if ! [[ $name =~ ^v$n\.$n(\.$n)?(-[0-9A-Za-z][0-9A-Za-z.-]*)?$ ]]; then
        echo "tags: $name is not a release tag (vX.Y, vX.Y.Z, either with -suffix)" >&2
        return 1
    fi
    local x=${BASH_REMATCH[1]} y=${BASH_REMATCH[2]} z=${BASH_REMATCH[4]} pre=${BASH_REMATCH[5]}
    local want="$x.$y.${z:-0}$pre"
    if [ "$want" != "$version" ]; then
        echo "tags: tag $name means version $want, but Cargo.toml says $version; set it and tag again" >&2
        return 1
    fi
    local tags
    if [ -n "$pre" ]; then
        tags="${name#v}"
    else
        tags="$x.$y $x latest"
        [ -z "$z" ] || tags="$x.$y.$z $tags"
    fi
    printf 'publish=true\nversion=%s\nprerelease=%s\ntags=%s\n' "$version" "$([ -n "$pre" ] && echo true || echo false)" "$tags"
}

selftest() {
    local fails=0
    check() { # cargo-version kind name expected-output-or-FAIL
        local got
        got=$(CARGO_VERSION=$1 derive "$2" "$3" 2>/dev/null | tr '\n' ' ') || got=FAIL
        if [ "$got" != "$4" ]; then echo "tags: $2 $3 (Cargo $1): got [$got], want [$4]" >&2; fails=$((fails + 1)); fi
    }
    check 1.2.0 tag v1.2 'publish=true version=1.2.0 prerelease=false tags=1.2 1 latest '
    check 1.2.1 tag v1.2.1 'publish=true version=1.2.1 prerelease=false tags=1.2.1 1.2 1 latest '
    check 1.3.0-rc.1 tag v1.3-rc.1 'publish=true version=1.3.0-rc.1 prerelease=true tags=1.3-rc.1 '
    check 1.3.0-rc.1 tag v1.3.0-rc.1 'publish=true version=1.3.0-rc.1 prerelease=true tags=1.3.0-rc.1 '
    check 10.20.0 tag v10.20 'publish=true version=10.20.0 prerelease=false tags=10.20 10 latest '
    check 0.0.0 branch main 'publish=false version=0.0.0 prerelease=false tags= '
    check 0.0.0 tag v1.2 FAIL      # the version not set before tagging
    check 1.2.0 tag v1.2.0.1 FAIL
    check 1.2.0 tag 1.2 FAIL
    check 1.2.0 tag v1 FAIL
    check 1.2.0 tag v01.2 FAIL
    check 1.2.0 tag v1.2- FAIL
    check 1.2.0 tag 'v1.2 ' FAIL
    check 1.2.0 tag v1.2.0 'publish=true version=1.2.0 prerelease=false tags=1.2.0 1.2 1 latest '
    check 1.2.0 release v1.2 FAIL
    # The real Cargo.toml has a version.
    [ -n "$(CARGO_VERSION='' cargo_version)" ] || { echo "tags: no version read from Cargo.toml" >&2; fails=$((fails + 1)); }
    [ "$fails" -eq 0 ] && echo "tags: all cases pass"
    return "$fails"
}

case "${1:-}" in
    --test) selftest ;;
    tag | branch) derive "$1" "${2:?the ref name}" ;;
    *) echo "usage: tools/release/tags.sh tag|branch <name> | --test" >&2; exit 2 ;;
esac

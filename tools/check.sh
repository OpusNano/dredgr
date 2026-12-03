#!/usr/bin/env bash
# The checks, as one command.
#
#   tools/check.sh --quick [base [log-prefix]]
#       A step's check: a session runs it after committing, before pushing; tools/loop.sh
#       after each step. Only what the changes since `base` (default origin/<current branch>,
#       else origin/main; the working tree and untracked files included) can break: the dev
#       tests (nextest) of the workspace crates they touch and of the crates depending on them,
#       with clippy -D warnings on the same crates; shellcheck on changed shell scripts; first the
#       scope check over the whole tree (tools/scope.sh). No doc tests, no G3. Logs in
#       <prefix>.scope, .test, .clippy, .sh (default .scratch/quick).
#   tools/check.sh [log-prefix]
#       The full check, only when the owner asks for one, never per step: the
#       dev tests of the workspace (nextest, then the doc tests; `cargo test` where nextest is
#       not installed), clippy with -D warnings, then G3, the install-size check (tools/g3.sh, reported, never a
#       failure). Logs in <prefix>.test, .clippy, .g3 (default .scratch/check).
#   tools/check.sh --stamped           # exit 0 (G3's saved lines on stdout) if the full check
#                                      # already passed on exactly this tree; else 1
#   tools/check.sh --quick-stamped base  # exit 0 if a quick check covering what changed since
#                                      # base, or the full check, passed on exactly this tree
#
# Exit 0 passed, 1 tests failed, 2 clippy failed, 3 shellcheck failed, 4 scope check failed (the
# last two quick only).
# A pass on a clean working tree (nothing changed, nothing untracked) leaves a stamp in .rig/check/:
# a key of HEAD's tree, the toolchain (rustc, clippy, nextest) and RUSTFLAGS; then G3's output
# (`stamp`, full) or the crates tested and SHELLCHECK (`quick`). tools/loop.sh skips its own run when the stamp
# says this tree passed. Any doubt runs the checks: a changed or dirty tree, another toolchain,
# anything in vendor/ newer than the stamp. Temporary files in .scratch/tmp; the tests run
# under the usual 1,024 open-file limit whatever the shell's.
set -u
cd "$(dirname "$0")/.." || exit 1
stamp=.rig/check/stamp
qstamp=.rig/check/quick

# The key of the tree as it is, or nothing when it is not clean.
key() {
    [ -z "$(git status --porcelain)" ] || return 0
    {
        git rev-parse 'HEAD^{tree}'
        rustc -vV
        cargo clippy -V 2>&1
        cargo nextest --version 2>/dev/null | head -n 1
        echo "RUSTFLAGS=${RUSTFLAGS:-}"
    } | sha256sum | cut -d' ' -f1
}
# A stamp file whose first line is this tree's key and that nothing fetched since outdates.
fresh() {
    [ -f "$1" ] || return 1
    local k
    k=$(key)
    [ -n "$k" ] && [ "$(head -n 1 "$1")" = "$k" ] || return 1
    [ -z "$(find vendor -newer "$1" -print -quit 2>/dev/null)" ]
}

# Files changed since base: committed, staged, unstaged and untracked.
changed() {
    { git diff --name-only "$1" --; git ls-files --others --exclude-standard; } | sort -u
}
# The workspace crates (cargo package names) the changes since base can break, one a line, or
# ALL. The touched ones, then each one depending on a touched one (a change can break a
# dependent's build or tests).
crates() {
    local f touched=() all=
    while IFS= read -r f; do
        case $f in
        Cargo.toml | Cargo.lock | .cargo/* | rust-toolchain* | clippy.toml | build.rs) all=1 ;;
        crates/*/*) touched+=("$(pkg "crates/$(cut -d/ -f2 <<<"$f")")") ;;
        xtask/*) touched+=(xtask) ;;
        # What the tests read (grep read_to_string, include_str!, include_bytes!): the native
        # goldens and EXPLAINED.toml only xtask's replays; the user docs dredgr-server's tests.
        verify/golden/*/native/* | verify/EXPLAINED.toml) touched+=(xtask) ;;
        docs/user/*) touched+=(dredgr-server) ;;
        verify/* | coverage/* | rig/*) all=1 ;; # other goldens, the coverage record, rig/defs, pins
        esac
    done < <(changed "$1")
    if [ -n "$all" ]; then echo ALL; return; fi
    [ ${#touched[@]} -gt 0 ] || return 0
    cargo metadata --no-deps --format-version 1 --offline 2>/dev/null | jq -r --argjson t \
        "$(printf '%s\n' "${touched[@]}" | jq -R . | jq -s .)" '
        [.packages[] | {name, deps: [.dependencies[] | select(.path != null) | .name]}] as $p
        | def up($s): ($s + [$p[] | select(any(.deps[]; . as $d | $s | index($d))) | .name] | unique)
              as $n | if $n == $s then $s else up($n) end;
        up($t | unique)[]'
}
pkg() { sed -n 's/^name *= *"\(.*\)"/\1/p' "$1/Cargo.toml" | head -n 1; }

if [ "${1:-}" = "--stamped" ]; then
    fresh "$stamp" || exit 1
    tail -n +2 "$stamp"
    exit 0
fi

mkdir -p .scratch/tmp .rig/check
export TMPDIR=$PWD/.scratch/tmp
files=$(ulimit -Sn)
{ [ "$files" = unlimited ] || [ "$files" -gt 1024 ]; } && ulimit -Sn 1024

if [ "${1:-}" = "--quick-stamped" ]; then
    fresh "$stamp" && exit 0
    fresh "$qstamp" || exit 1
    had=$(tail -n +2 "$qstamp")
    need=$(crates "${2:?base}")
    # A changed shell script needs the stamp's shellcheck pass, whatever the crates.
    if changed "$2" | grep -qE '\.sh$'; then
        grep -qxF SHELLCHECK <<<"$had" || exit 1
    fi
    grep -qxF ALL <<<"$had" && exit 0
    [ "$need" != ALL ] || exit 1
    while IFS= read -r c; do
        [ -z "$c" ] || grep -qxF -- "$c" <<<"$had" || exit 1
    done <<<"$need"
    exit 0
fi

if [ "${1:-}" = "--quick" ]; then
    base=${2:-}
    if [ -z "$base" ]; then
        base=origin/$(git branch --show-current)
        git rev-parse -q --verify "$base^{commit}" >/dev/null || base=origin/main
    fi
    log=${3:-.scratch/quick}
    mkdir -p "$(dirname "$log")"
    git rev-parse -q --verify "$base^{commit}" >/dev/null || { echo "check: no such base: $base"; exit 1; }
    rm -f "$qstamp"
    before=$(key)
    if ! tools/scope.sh tree "$base" >"$log.scope" 2>&1; then
        echo "check: scope check fails (see $log.scope)"
        exit 4
    fi
    echo "check: scope clean"
    need=$(crates "$base")
    scripts=$(changed "$base" | grep -E '\.sh$' | while IFS= read -r f; do [ -f "$f" ] && echo "$f"; done)
    if [ -n "$scripts" ]; then
        if ! command -v shellcheck >/dev/null; then
            echo "check: shellcheck is not installed (changed: $(tr '\n' ' ' <<<"$scripts"))"
            exit 3
        fi
        # shellcheck disable=SC2086 # one path a line, none with spaces
        if ! (cd "$(git rev-parse --show-toplevel)" && shellcheck -x $scripts) >"$log.sh" 2>&1; then
            echo "check: shellcheck fails (see $log.sh)"
            exit 3
        fi
        echo "check: shellcheck clean ($(wc -l <<<"$scripts") scripts)"
        need=$(printf '%s\n' "$need" SHELLCHECK | sed '/^$/d')
    fi
    rust=$(grep -vxF SHELLCHECK <<<"$need")
    if [ -z "$rust" ]; then
        echo "check: no Rust crate touched since $base: nothing to test"
    else
        if [ "$rust" = ALL ]; then sel=(--workspace); else sel=(); while IFS= read -r c; do sel+=(-p "$c"); done <<<"$rust"; fi
        echo "check: quick, since $(git rev-parse --short "$base"): ${sel[*]}"
        if cargo nextest --version >/dev/null 2>&1; then
            tests() { cargo nextest run --no-tests=pass "${sel[@]}"; }
        else
            tests() { cargo test "${sel[@]}"; }
        fi
        if ! tests >"$log.test" 2>&1; then
            echo "check: tests fail (see $log.test)"
            exit 1
        fi
        grep -E '^ +Summary ' "$log.test" | tail -n 1
        if ! cargo clippy "${sel[@]}" --all-targets -- -D warnings >"$log.clippy" 2>&1; then
            echo "check: clippy fails (see $log.clippy)"
            exit 2
        fi
        echo "check: clippy clean"
    fi
    if [ -n "$before" ] && [ "$(key)" = "$before" ]; then
        { echo "$before"; [ -z "$need" ] || echo "$need"; } >"$qstamp.new" && mv "$qstamp.new" "$qstamp"
        echo "check: quick passed, stamped for tree $(git rev-parse --short 'HEAD^{tree}')"
    else
        echo "check: quick passed (tree not clean: no stamp)"
    fi
    exit 0
fi

log=${1:-.scratch/check}
mkdir -p "$(dirname "$log")"
rm -f "$stamp"
before=$(key)
if cargo nextest --version >/dev/null 2>&1; then
    tests() { cargo nextest run --workspace && cargo test --workspace --doc; }
else
    tests() { cargo test --workspace; }
fi
if ! tests >"$log.test" 2>&1; then
    echo "check: tests fail (see $log.test)"
    exit 1
fi
grep -E '^ +Summary ' "$log.test" | tail -n 1
if ! cargo clippy --workspace --all-targets -- -D warnings >"$log.clippy" 2>&1; then
    echo "check: clippy fails (see $log.clippy)"
    exit 2
fi
echo "check: clippy clean"
tools/g3.sh >"$log.g3" 2>&1
tail -n 1 "$log.g3"
# Stamped only when the tree that passed is still the one there.
if [ -n "$before" ] && [ "$(key)" = "$before" ]; then
    { echo "$before"; cat "$log.g3"; } >"$stamp.new" && mv "$stamp.new" "$stamp"
    echo "check: passed, stamped for tree $(git rev-parse --short 'HEAD^{tree}')"
else
    echo "check: passed (tree not clean: no stamp)"
fi

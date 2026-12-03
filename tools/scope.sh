#!/usr/bin/env bash
# The scope check: the repo holds only what anyone needs to build, test and verify dredgr. How we
# work on it, a particular machine's setup, logs, state and results measured on one machine live
# outside it.
#
#   tools/scope.sh tree [base]       # every tracked file, as in the working tree; files new
#                                    # since base (a commit) also get the size limit
#   tools/scope.sh push <revs>...    # what the commits in <revs> (git log arguments, such as
#                                    # old..new) add: new files and added lines
#
# Refused:
# - a path whose first component is not in the list below (a new top-level entry is a decision:
#   add it here in the same commit);
# - results, logs and state: bench results (bench/), the loop's .loop/ and STOP, the rig's .rig/,
#   .scratch/, a soak's run directory, *.log (also compressed), perf data;
# - a new file over 512 KiB (a log or a dump, most likely);
# - a home directory in a line: /home/<name>/ or /Users/<name>/;
# - a line containing a private pattern: one fixed string a line, matched without regard to case,
#   from ~/.config/dredgr/private-patterns (another file: DREDGR_PRIVATE_PATTERNS; # comments and
#   blank lines skipped). The names and addresses of the machines dredgr is worked on, so they
#   stay out of the repo without being listed in it. No file: no such check.
# No rule for private address ranges in general: the tests use them on purpose.
# verify/golden/ is skipped: only `cargo xtask` recording runs write it, from the rig.
# The tree check passes over bench/ until the bench results move out of the repo.
# Exit 0 clean, 1 refused (each hit on stderr).
set -u
cd "$(git rev-parse --show-toplevel)" || exit 1

top='.cargo .github .gitignore AGENTS.md Cargo.lock Cargo.toml Dockerfile LICENSE NOTICE README.md coverage crates docs gui packaging rig tools verify xtask'
results='^bench/|(^|/)\.loop/|(^|/)STOP$|(^|/)\.rig/|(^|/)\.scratch/|(^|/)soak/[^/]+/|\.log(\.[A-Za-z0-9]+)?$|(^|/)perf\.data(\.old)?$|\.perf$|(^|/)perf-[0-9]+\.map$'
home='/home/[a-z_][a-z0-9_.-]*/|/Users/[A-Za-z0-9._-]*[a-z][A-Za-z0-9._-]*/' # a placeholder in capitals (/Users/YOU/) passes
max=$((512 * 1024))
skip=':(exclude)verify/golden'

patterns=$(mktemp) || exit 1
trap 'rm -f "$patterns"' EXIT
pfile=${DREDGR_PRIVATE_PATTERNS:-$HOME/.config/dredgr/private-patterns}
[ -r "$pfile" ] && grep -vE '^[[:space:]]*(#|$)' "$pfile" >"$patterns"

bad=0
hit() { echo "scope: $1" >&2; bad=1; }

# Paths, one a line, against the top-level list and the result paths.
check_paths() {
    local p first
    while IFS= read -r p; do
        [ -n "$p" ] || continue
        case $p in verify/golden/*) continue ;; esac
        first=${p%%/*}
        grep -qxF -- "$first" <<<"${top// /$'\n'}" || hit "$p: '$first' is not a top-level path of the repo (tools/scope.sh lists them)"
        grep -qE -- "$results" <<<"$p" && hit "$p: results, logs or state belong outside the repo"
    done
}
# "path<TAB>size" lines against the size limit.
check_sizes() {
    local p s
    while IFS=$'\t' read -r p s; do
        [ -n "$p" ] || continue
        case $p in verify/golden/*) continue ;; esac
        [ "$s" -le "$max" ] || hit "$p: $s bytes, over the $max-byte limit for a new file"
    done
}
# "where: line" hits of the content rules, from grep -n style input on stdin.
check_lines() { # what
    local l
    while IFS= read -r l; do hit "$1: ${l:0:200}"; done
}

case ${1:-} in
tree)
    check_paths < <(git ls-files | grep -v '^bench/')
    if [ -n "${2:-}" ]; then
        check_sizes < <(git diff --no-renames --diff-filter=A --name-only "$2" -- . "$skip" |
            while IFS= read -r f; do [ -f "$f" ] && printf '%s\t%s\n' "$f" "$(stat -c %s -- "$f")"; done)
    fi
    check_lines "home directory" < <(git grep -nIE -- "$home" -- . "$skip" ':(exclude)bench')
    [ -s "$patterns" ] && check_lines "private pattern" < <(git grep -nIiF -f "$patterns" -- . "$skip" ':(exclude)bench')
    ;;
push)
    shift
    [ $# -gt 0 ] || { echo "usage: tools/scope.sh push <revs>..." >&2; exit 2; }
    check_paths < <(git log --no-renames --diff-filter=A --name-only --format= "$@" -- | sort -u)
    check_sizes < <(git log --no-renames --diff-filter=A --raw --no-abbrev --format= "$@" -- . "$skip" |
        while read -r _ _ _ blob _ p; do printf '%s\t%s\n' "$p" "$(git cat-file -s "$blob")"; done)
    added=$(git log -p --no-renames --no-color --format= "$@" -- . "$skip" | grep -aE '^\+' | grep -avE '^\+\+\+ ')
    check_lines "home directory in an added line" < <(grep -aE -- "$home" <<<"$added" | sort -u)
    [ -s "$patterns" ] && check_lines "private pattern in an added line" < <(grep -aiF -f "$patterns" <<<"$added" | sort -u)
    ;;
*)
    echo "usage: tools/scope.sh tree [base] | push <revs>..." >&2
    exit 2
    ;;
esac
exit "$bad"

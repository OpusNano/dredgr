#!/usr/bin/env bash
# A release job's machine: GitHub's Ubuntu 24.04 runner, x86_64 or arm64, made
# ready for `cargo xt package`, `cargo xtask package` (the profile-guided builds train in the rig)
# and the tests. The Rust toolchain comes from the workflow (dtolnay/rust-toolchain).
#   tools/release/setup.sh [armv7|windows]
# `armv7`: the 32-bit ARM builds on the x86_64 runner, as on a Linux host: Ubuntu's
# cross gcc (linker, the glibc build's C, binutils), qemu-user to run them, and zig, the static
# build's C compiler (tools/cc-armv7-musl), from ziglang.org at a pinned checksum.
# `windows`: the Windows build on the x86_64 runner, as on a Linux host: Ubuntu's
# mingw-w64 (linker, the C), Wine to start the package (rig/wine.sh), zip.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
extra=${1:-}
case $extra in "" | armv7 | windows) ;; *) echo "usage: tools/release/setup.sh [armv7|windows]" >&2; exit 2 ;; esac

# The rig's namespace is bubblewrap's (rig/contain.sh); the static builds' C goes through
# musl-gcc (x86_64, and arm64 natively: the job sets CC_aarch64_unknown_linux_musl).
# A stalled mirror or a held dpkg lock fails within minutes, not at the job's limit (the wine64
# install sat 34 and 15 minutes in two runs of four): an install that runs out of
# time shows its log's end and is tried once more; each says when it is done and how long it took.
apt=(-o Acquire::Retries=3 -o Acquire::http::Timeout=30 -o DPkg::Lock::Timeout=300 -o Dpkg::Use-Pty=0)
apt_install() {
    local log="$root/.scratch/apt.log" try status start
    mkdir -p "$root/.scratch"
    for try in 1 2; do
        start=$SECONDS
        # shellcheck disable=SC2024 # the log is the user's, in .scratch
        sudo DEBIAN_FRONTEND=noninteractive timeout 600 apt-get "${apt[@]}" install -y --no-install-recommends "$@" >"$log" 2>&1 &&
            { echo "setup: installed $* in $((SECONDS - start)) s"; return 0; }
        status=$?
        echo "setup: installing $* ended with $status after $((SECONDS - start)) s (try $try); the log's end:" >&2
        tail -n 30 "$log" >&2
        [ "$status" = 124 ] || return 1
        sudo dpkg --configure -a >/dev/null 2>&1 || true
    done
    return 1
}
sudo timeout 300 apt-get "${apt[@]}" update -qq
apt_install bubblewrap musl-tools
if [ "$extra" = windows ]; then
    apt_install gcc-mingw-w64-x86-64-posix mingw-w64-x86-64-dev wine64 zip
    # Ubuntu 24.04's wine64 (9.0) ships only /usr/lib/wine/wine64 and wineserver64; its `wine`
    # package's wrapper runs the first with WINELOADER set, as this one does. Newer Ubuntus
    # put wine64 on PATH.
    if ! command -v wine64 >/dev/null && [ -x /usr/lib/wine/wine64 ]; then
        # shellcheck disable=SC2016 # the wrapper's own expansions, written as they are
        printf '#!/bin/sh\nexport WINELOADER="${WINELOADER:-/usr/lib/wine/wine64}"\nexec /usr/lib/wine/wine64 "$@"\n' |
            sudo tee /usr/local/bin/wine64 >/dev/null
        sudo chmod 755 /usr/local/bin/wine64
    fi
    if ! command -v wineserver >/dev/null && [ ! -x /usr/lib/x86_64-linux-gnu/wine/wineserver ] && [ -x /usr/lib/wine/wineserver64 ]; then
        sudo ln -s /usr/lib/wine/wineserver64 /usr/local/bin/wineserver
    fi
    command -v wine64 >/dev/null || { echo "setup: Ubuntu's wine64 gave no wine64 command" >&2; exit 1; }
    timeout 120 wine64 --version
fi
if [ "$extra" = armv7 ]; then
    apt_install gcc-arm-linux-gnueabihf libc6-dev-armhf-cross qemu-user qemu-user-binfmt
    # A test that runs its own binary again (alloc's, the static build) needs the kernel to hand
    # ARM programs to qemu-arm, as a host with qemu-user-binfmt does.
    [ -e /proc/sys/fs/binfmt_misc/qemu-arm ] || sudo systemctl restart systemd-binfmt
    [ -e /proc/sys/fs/binfmt_misc/qemu-arm ] || { echo "setup: no binfmt entry for qemu-arm" >&2; exit 1; }
    # SQLite's and ring's C must keep 64-bit time on armhf: Ubuntu's cross gcc
    # defaults to `_TIME_BITS=64` since the 24.04 time_t move; a toolchain without it is refused.
    printf '#include <time.h>\n_Static_assert(sizeof(time_t) == 8, "32-bit time_t");\n' |
        arm-linux-gnueabihf-gcc -x c -c -o /dev/null - || { echo "setup: arm-linux-gnueabihf-gcc gives a 32-bit time_t" >&2; exit 1; }
    zig_version=0.16.0
    zig_sum=70e49664a74374b48b51e6f3fdfbf437f6395d42509050588bd49abe52ba3d00
    zig_dir="$root/.scratch/zig"
    mkdir -p "$zig_dir"
    curl -fsSL --retry 3 -o "$zig_dir/zig.tar.xz" "https://ziglang.org/download/$zig_version/zig-x86_64-linux-$zig_version.tar.xz"
    echo "$zig_sum  $zig_dir/zig.tar.xz" | sha256sum --check --quiet -
    tar -xJf "$zig_dir/zig.tar.xz" -C "$zig_dir" --strip-components=1
    rm "$zig_dir/zig.tar.xz"
    echo "$zig_dir" >>"${GITHUB_PATH:-/dev/null}"
    "$zig_dir/zig" version
fi
# The x86_64 profile-guided glibc build traces its start-up's page faults with perf
# (xtask/src/pgo.rs): perf for the running kernel, allowed to sample the user's own processes.
if [ -z "$extra" ] && [ "$(uname -m)" = x86_64 ]; then
    apt_install linux-tools-common "linux-tools-$(uname -r)"
    sudo sysctl -q -w kernel.perf_event_paranoid=2
    perf --version
fi
# Ubuntu 24.04's AppArmor refuses unprivileged user namespaces, which bwrap needs.
if [ -e /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]; then
    sudo sysctl -q -w kernel.apparmor_restrict_unprivileged_userns=0
fi
bwrap --unshare-net --die-with-parent --dev-bind / / true || { echo "setup: bwrap cannot make a namespace here" >&2; exit 1; }

# The archives are named after the commit (`git rev-parse --short`): the same length on every
# job, whatever each clone's object count makes git pick.
git -C "$root" config core.abbrev 8

# The upstream definitions (the training's corpus, the tests) and html5lib's tests (the tests):
# from GitHub, at rig/pins.env's commits.
"$root/rig/fetch.sh" definitions
"$root/rig/fetch.sh" html5lib-tests

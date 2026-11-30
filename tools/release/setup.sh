#!/usr/bin/env bash
# A release job's machine (V12-v, D-C2): GitHub's Ubuntu 24.04 runner, x86_64 or arm64, made
# ready for `cargo xt package`, `cargo xtask package` (the profile-guided builds train in the rig)
# and the tests. The Rust toolchain comes from the workflow (dtolnay/rust-toolchain).
#   tools/release/setup.sh [armv7]
# `armv7` (D-440): the 32-bit ARM builds on the x86_64 runner, as on the bench machine (D-437): Ubuntu's
# cross gcc (linker, the glibc build's C, binutils), qemu-user to run them, and zig, the static
# build's C compiler (tools/cc-armv7-musl), from ziglang.org at a pinned checksum.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
armv7=${1:-}
case $armv7 in "" | armv7) ;; *) echo "usage: tools/release/setup.sh [armv7]" >&2; exit 2 ;; esac

# The rig's namespace is bubblewrap's (rig/contain.sh); the static builds' C goes through
# musl-gcc (x86_64, and arm64 natively: the job sets CC_aarch64_unknown_linux_musl).
sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends bubblewrap musl-tools >/dev/null
if [ -n "$armv7" ]; then
    sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends gcc-arm-linux-gnueabihf libc6-dev-armhf-cross qemu-user >/dev/null
    # SQLite's and ring's C must keep 64-bit time on armhf (D-439 (2)): Ubuntu's cross gcc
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

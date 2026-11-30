#!/usr/bin/env bash
# A release job's machine (V12-v, D-C2): GitHub's Ubuntu 24.04 runner, x86_64 or arm64, made
# ready for `cargo xt package`, `cargo xtask package` (the profile-guided builds train in the rig)
# and the tests. The Rust toolchain comes from the workflow (dtolnay/rust-toolchain).
#   tools/release/setup.sh
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# The rig's namespace is bubblewrap's (rig/contain.sh); the static builds' C goes through
# musl-gcc (x86_64, and arm64 natively: the job sets CC_aarch64_unknown_linux_musl).
sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends bubblewrap musl-tools >/dev/null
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

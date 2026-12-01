#!/usr/bin/env bash
# `kvm-guest` for the initramfs of card Z20 of phase asahi (E9, P7 of
# hv/docs/plans/phase-asahi/DESIGN.md): the small guest that the KVM of the
# Linux at EL2 runs on the machine `apple-m1`
# (crates/vmlab-hv-tests/tests/asahi/kvm-guest.c), built static for aarch64
# with Arm's GNU toolchain, the release that scripts/guest-toolchains.sh
# pins (as scripts/asahi-perf.sh builds perf). Nothing here is committed:
# the toolchain and the build go to the directory given, a cache.
#
# Usage: hv/scripts/asahi-kvm-guest.sh <directory>
# Prints the path of the static kvm-guest.
set -euo pipefail

dir=${1:?give a directory}
[ "$dir" != "/" ] || { echo "asahi-kvm-guest: refusing /" >&2; exit 1; }
mkdir -p "$dir"
dir=$(realpath "$dir")
[ -n "$dir" ] && [ -d "$dir" ] && [ "$dir" != "/" ] || exit 1
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
source=$here/../crates/vmlab-hv-tests/tests/asahi/kvm-guest.c

# The toolchain, from the pins of scripts/guest-toolchains.sh.
pins=$(cd "$here/../.." && pwd)/scripts/guest-toolchains.sh
tc_version=$(sed -n 's/^AARCH64_GCC_VERSION="\(.*\)"$/\1/p' "$pins")
tc_sum=$(sed -n 's/^AARCH64_GCC_SHA256="\(.*\)"$/\1/p' "$pins")
[ -n "$tc_version" ] && [ -n "$tc_sum" ] || { echo "asahi-kvm-guest: no AARCH64_GCC pins in $pins" >&2; exit 1; }
tc_name=arm-gnu-toolchain-$tc_version-x86_64-aarch64-none-linux-gnu

# fetch <url> <file> <sha256>
fetch() {
	[ -n "$2" ] || exit 1
	if ! echo "$3  $2" | sha256sum -c --status 2>/dev/null; then
		curl -sSfL -o "$2.part" "$1"
		if ! echo "$3  $2.part" | sha256sum -c --status; then
			echo "asahi-kvm-guest: the sha256 of $1 is not the pinned one" >&2
			rm -f -- "$2.part"
			exit 1
		fi
		mv -- "$2.part" "$2"
	fi
}

fetch "https://developer.arm.com/-/media/Files/downloads/gnu/$tc_version/binrel/$tc_name.tar.xz" "$dir/$tc_name.tar.xz" "$tc_sum"
if [ ! -x "$dir/$tc_name/bin/aarch64-none-linux-gnu-gcc" ]; then
	case "$dir/$tc_name" in "$dir"/arm-gnu-toolchain-?*) rm -rf -- "$dir/$tc_name" ;; *) exit 1 ;; esac
	tar -xJf "$dir/$tc_name.tar.xz" -C "$dir"
fi

"$dir/$tc_name/bin/aarch64-none-linux-gnu-gcc" -static -O2 -Wall -Werror -o "$dir/kvm-guest" "$source" >&2
[ -x "$dir/kvm-guest" ] || { echo "asahi-kvm-guest: no kvm-guest in $dir" >&2; exit 1; }
echo "$dir/kvm-guest"

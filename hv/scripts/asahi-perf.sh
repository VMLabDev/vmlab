#!/usr/bin/env bash
# `perf` for the initramfs of card Z6 of phase asahi (N13, P7 of
# hv/docs/plans/phase-asahi/DESIGN.md): the tool of the Linux tree that
# scripts/asahi-linux.sh pins, built static for aarch64 with Arm's GNU
# toolchain, the release that scripts/guest-toolchains.sh pins for AAVMF
# and scripts/asahi-uboot.sh builds U-Boot with (helios has no other
# aarch64 C library). Built without the optional libraries: `perf stat` and
# `perf record` need none of them. Nothing here is committed: the sources
# and the build go to the directory given, a cache.
#
# Usage: hv/scripts/asahi-perf.sh <directory>
# Prints the path of the static perf.
set -euo pipefail

dir=${1:?give a directory}
[ "$dir" != "/" ] || { echo "asahi-perf: refusing /" >&2; exit 1; }
mkdir -p "$dir"
dir=$(realpath "$dir")
[ -n "$dir" ] && [ -d "$dir" ] && [ "$dir" != "/" ] || exit 1
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

# The Linux source of scripts/asahi-linux.sh, by its pins.
linux=$(sed -n 's/^linux=\(.*\)$/\1/p' "$here/asahi-linux.sh")
linux_sum=$(sed -n 's/^linux_sum=\(.*\)$/\1/p' "$here/asahi-linux.sh")
[ -n "$linux" ] && [ -n "$linux_sum" ] || { echo "asahi-perf: no Linux pins in asahi-linux.sh" >&2; exit 1; }

# The toolchain, from the pins of scripts/guest-toolchains.sh.
pins=$(cd "$here/../.." && pwd)/scripts/guest-toolchains.sh
tc_version=$(sed -n 's/^AARCH64_GCC_VERSION="\(.*\)"$/\1/p' "$pins")
tc_sum=$(sed -n 's/^AARCH64_GCC_SHA256="\(.*\)"$/\1/p' "$pins")
[ -n "$tc_version" ] && [ -n "$tc_sum" ] || { echo "asahi-perf: no AARCH64_GCC pins in $pins" >&2; exit 1; }
tc_name=arm-gnu-toolchain-$tc_version-x86_64-aarch64-none-linux-gnu

# fetch <url> <file> <sha256>
fetch() {
	[ -n "$2" ] || exit 1
	if ! echo "$3  $2" | sha256sum -c --status 2>/dev/null; then
		curl -sSfL -o "$2.part" "$1"
		if ! echo "$3  $2.part" | sha256sum -c --status; then
			echo "asahi-perf: the sha256 of $1 is not the pinned one" >&2
			rm -f -- "$2.part"
			exit 1
		fi
		mv -- "$2.part" "$2"
	fi
}

fetch "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-$linux.tar.xz" "$dir/linux-$linux.tar.xz" "$linux_sum"
fetch "https://developer.arm.com/-/media/Files/downloads/gnu/$tc_version/binrel/$tc_name.tar.xz" "$dir/$tc_name.tar.xz" "$tc_sum"
src=$dir/linux-$linux
if [ ! -f "$src/tools/perf/Makefile" ]; then
	case "$src" in "$dir"/linux-?*) rm -rf -- "$src" ;; *) exit 1 ;; esac
	tar -xJf "$dir/linux-$linux.tar.xz" -C "$dir"
fi
if [ ! -x "$dir/$tc_name/bin/aarch64-none-linux-gnu-gcc" ]; then
	case "$dir/$tc_name" in "$dir"/arm-gnu-toolchain-?*) rm -rf -- "$dir/$tc_name" ;; *) exit 1 ;; esac
	tar -xJf "$dir/$tc_name.tar.xz" -C "$dir"
fi

build=$dir/build
mkdir -p "$build"
# Every optional library off; the build's feature checks find none of them
# in the toolchain's sysroot anyway, and say so less loudly this way.
make -C "$src/tools/perf" O="$build" ARCH=arm64 \
	CROSS_COMPILE="$dir/$tc_name/bin/aarch64-none-linux-gnu-" \
	LDFLAGS=-static WERROR=0 \
	NO_LIBELF=1 NO_LIBTRACEEVENT=1 NO_LIBPYTHON=1 NO_LIBPERL=1 NO_SLANG=1 \
	NO_GTK2=1 NO_LIBUNWIND=1 NO_LIBDW=1 NO_LIBBPF=1 NO_JEVENTS=1 \
	NO_LIBCRYPTO=1 NO_LIBNUMA=1 NO_LIBCAP=1 NO_ZLIB=1 NO_LZMA=1 NO_ZSTD=1 \
	NO_BABELTRACE=1 NO_LIBLLVM=1 NO_CAPSTONE=1 NO_DEMANGLE=1 NO_AUXTRACE=1 \
	NO_LIBDEBUGINFOD=1 NO_SDT=1 NO_SHELLCHECK=1 \
	-j"$(nproc)" perf >&2
[ -x "$build/perf" ] || { echo "asahi-perf: no perf in $build" >&2; exit 1; }
echo "$build/perf"

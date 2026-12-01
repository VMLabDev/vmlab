#!/usr/bin/env bash
# U-Boot for the Apple M1 machine (phase asahi, P7 and M7 of
# hv/docs/plans/phase-asahi/DESIGN.md, card Z5): U-Boot 2025.10, pinned by
# sha256, built from `apple_m1_defconfig`, and appended to an m1n1 Mach-O
# as Asahi installs it: the tree of the J274, then `u-boot-nodtb.bin`
# gzipped. m1n1 enters U-Boot as it enters a kernel, with the tree in x0.
# Nothing here is committed: the sources and the build go to the directory
# given, a cache.
#
# U-Boot is built with Arm's GNU toolchain, the release that
# scripts/guest-toolchains.sh pins for AAVMF (version and sha256 from
# there), not with clang and ld.lld: ld.lld places U-Boot's `.bss`, which
# its linker script lays over `.rela.dyn` as an OVERLAY, at address 0, and
# the Linux image header then gives a size smaller than the image, which
# m1n1 refuses (finding of card Z5).
#
# Usage: scripts/asahi-uboot.sh <directory> <m1n1.macho> <t8103-j274.dtb>
# Prints the path of the Mach-O with its payloads.
set -euo pipefail

dir=${1:?give a directory}
m1n1=${2:?give the m1n1 Mach-O}
dtb=${3:?give the tree of the J274}
[ "$dir" != "/" ] || { echo "asahi-uboot: refusing /" >&2; exit 1; }
[ -s "$m1n1" ] || { echo "asahi-uboot: no m1n1 Mach-O at $m1n1" >&2; exit 1; }
[ -s "$dtb" ] || { echo "asahi-uboot: no tree at $dtb" >&2; exit 1; }
mkdir -p "$dir"
dir=$(realpath "$dir")
[ -n "$dir" ] && [ -d "$dir" ] && [ "$dir" != "/" ] || exit 1

version=2025.10
sum=5414ee86562abc5ed524c6dc5e092511ad281441020a88e7027de6e83fd16116
tarball=$dir/u-boot-v$version.tar.gz
src=$dir/u-boot-$version
build=$dir/build

if ! echo "$sum  $tarball" | sha256sum -c --status 2>/dev/null; then
	curl -sSfL -o "$tarball.part" "https://github.com/u-boot/u-boot/archive/refs/tags/v$version.tar.gz"
	if ! echo "$sum  $tarball.part" | sha256sum -c --status; then
		echo "asahi-uboot: the sha256 of the U-Boot v$version source is not the pinned one" >&2
		rm -f -- "$tarball.part"
		exit 1
	fi
	mv -- "$tarball.part" "$tarball"
fi
if [ ! -f "$src/Makefile" ]; then
	case "$src" in "$dir"/u-boot-?*) rm -rf -- "$src" ;; *) exit 1 ;; esac
	tar -xzf "$tarball" -C "$dir"
fi

# The toolchain, from the pins of scripts/guest-toolchains.sh.
pins=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/scripts/guest-toolchains.sh
tc_version=$(sed -n 's/^AARCH64_GCC_VERSION="\(.*\)"$/\1/p' "$pins")
tc_sum=$(sed -n 's/^AARCH64_GCC_SHA256="\(.*\)"$/\1/p' "$pins")
[ -n "$tc_version" ] && [ -n "$tc_sum" ] || { echo "asahi-uboot: no AARCH64_GCC pins in $pins" >&2; exit 1; }
tc_name=arm-gnu-toolchain-$tc_version-x86_64-aarch64-none-linux-gnu
tc_tarball=$dir/$tc_name.tar.xz
if ! echo "$tc_sum  $tc_tarball" | sha256sum -c --status 2>/dev/null; then
	curl -sSfL -o "$tc_tarball.part" "https://developer.arm.com/-/media/Files/downloads/gnu/$tc_version/binrel/$tc_name.tar.xz"
	if ! echo "$tc_sum  $tc_tarball.part" | sha256sum -c --status; then
		echo "asahi-uboot: the sha256 of $tc_name is not the pinned one" >&2
		rm -f -- "$tc_tarball.part"
		exit 1
	fi
	mv -- "$tc_tarball.part" "$tc_tarball"
fi
if [ ! -x "$dir/$tc_name/bin/aarch64-none-linux-gnu-gcc" ]; then
	case "$dir/$tc_name" in "$dir"/arm-gnu-toolchain-?*) rm -rf -- "$dir/$tc_name" ;; *) exit 1 ;; esac
	tar -xJf "$tc_tarball" -C "$dir"
fi

make_uboot() {
	make -C "$src" O="$build" CROSS_COMPILE="$dir/$tc_name/bin/aarch64-none-linux-gnu-" "$@" >&2
}
[ -f "$build/.config" ] || make_uboot apple_m1_defconfig
make_uboot -j"$(nproc)" u-boot-nodtb.bin
[ -s "$build/u-boot-nodtb.bin" ] || { echo "asahi-uboot: no u-boot-nodtb.bin" >&2; exit 1; }

out=$dir/m1n1-uboot.macho
gzip -9nc "$build/u-boot-nodtb.bin" > "$dir/u-boot-nodtb.bin.gz"
cat "$m1n1" "$dtb" "$dir/u-boot-nodtb.bin.gz" > "$out.part"
mv -- "$out.part" "$out"
echo "$out"

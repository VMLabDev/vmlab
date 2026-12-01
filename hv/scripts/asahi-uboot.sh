#!/usr/bin/env bash
# U-Boot for the Apple M1 machine (phase asahi, P7 and M7 of
# hv/docs/plans/phase-asahi/DESIGN.md, card Z5): U-Boot 2025.10, pinned by
# sha256, built from `apple_m1_defconfig` with clang and ld.lld (the host
# has no GNU cross compiler, M8), and appended to an m1n1 Mach-O as Asahi
# installs it: the tree of the J274, then `u-boot-nodtb.bin` gzipped. m1n1
# enters U-Boot as it enters a kernel, with the tree in x0. Nothing here is
# committed: the source and the build go to the directory given, a cache.
#
# The cross tools that U-Boot names by its CROSS_COMPILE prefix are LLVM's,
# under GNU names in a directory of the cache. U-Boot asks clang for the
# GNU assembler; -fintegrated-as keeps it on clang's own.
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

mkdir -p "$dir/bin"
for tool in objcopy ar nm strip objdump readelf; do
	ln -sf "$(command -v "llvm-$tool")" "$dir/bin/aarch64-linux-gnu-$tool"
done
ln -sf "$(command -v ld.lld)" "$dir/bin/aarch64-linux-gnu-ld"
ln -sf "$(command -v ld.lld)" "$dir/bin/aarch64-linux-gnu-ld.bfd"
export PATH=$dir/bin:$PATH

make_uboot() {
	make -C "$src" O="$build" CROSS_COMPILE=aarch64-linux-gnu- \
		CC="clang --target=aarch64-linux-gnu" LD=ld.lld HOSTCC=cc \
		KCFLAGS="-fintegrated-as -Wno-deprecated-non-prototype -fno-stack-protector" KAFLAGS=-fintegrated-as "$@" >&2
}
[ -f "$build/.config" ] || make_uboot apple_m1_defconfig
make_uboot -j"$(nproc)" u-boot-nodtb.bin
[ -s "$build/u-boot-nodtb.bin" ] || { echo "asahi-uboot: no u-boot-nodtb.bin" >&2; exit 1; }

out=$dir/m1n1-uboot.macho
gzip -9nc "$build/u-boot-nodtb.bin" > "$dir/u-boot-nodtb.bin.gz"
cat "$m1n1" "$dtb" "$dir/u-boot-nodtb.bin.gz" > "$out.part"
mv -- "$out.part" "$out"
echo "$out"

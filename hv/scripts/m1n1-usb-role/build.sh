#!/usr/bin/env bash
# m1n1 v1.9.9 with the screen page and the device role of the USB-C ports
# (phase macos-m1, MC6p, card #2813): the pinned source of
# scripts/asahi-m1n1.sh, the patch of hv/scripts/m1n1-screen and the patch
# beside this script, built with `VMLAB_SCREEN=1 VMLAB_USB_ROLE=1`. Nothing
# here is committed: the source and the build go to the directory given.
#
# Usage: scripts/m1n1-usb-role/build.sh <directory>
# Prints the directory of the source tree; the boot object is build/m1n1.bin
# and the Mach-O of the model's test build/m1n1.macho in it.
set -euo pipefail

dir=${1:?give a directory}
[ "$dir" != "/" ] || { echo "m1n1-usb-role: refusing /" >&2; exit 1; }
mkdir -p "$dir"
dir=$(realpath "$dir")
here=$(cd "$(dirname "$0")" && pwd)
version=1.9.9
sum=8a0dc272475d414c383e3301316222a3b49d4b5883e27d9a9c6572ff0fd0ef91
tarball=$dir/m1n1-$version.tar.gz
src=$dir/m1n1-$version

if ! echo "$sum  $tarball" | sha256sum -c --status 2>/dev/null; then
	curl -sSfL -o "$tarball.part" "https://github.com/AsahiLinux/m1n1/archive/refs/tags/v$version.tar.gz"
	if ! echo "$sum  $tarball.part" | sha256sum -c --status; then
		echo "m1n1-usb-role: the sha256 of the m1n1 v$version source is not the pinned one" >&2
		rm -f -- "$tarball.part"
		exit 1
	fi
	mv -- "$tarball.part" "$tarball"
fi

# A fresh tree each time: the tarball is the cache, and the patches apply
# to the tag alone.
case "$src" in "$dir"/m1n1-?*) rm -rf -- "$src" ;; *) exit 1 ;; esac
tar -xzf "$tarball" -C "$dir"
patch -d "$src" -p1 --no-backup-if-mismatch <"$here/../m1n1-screen/vmlab-screen-page.patch" >&2
patch -d "$src" -p1 --no-backup-if-mismatch <"$here/vmlab-usb-role.patch" >&2

# The toolchain as scripts/asahi-m1n1.sh picks it: one with rust-src.
toolchain=${M1N1_RUSTUP_TOOLCHAIN:-$(cd / && rustup show active-toolchain | cut -d' ' -f1)}
sysroot=$(RUSTUP_TOOLCHAIN=$toolchain rustc --print sysroot)
if [ ! -d "$sysroot/lib/rustlib/src/rust/library/core" ]; then
	echo "m1n1-usb-role: the toolchain $toolchain has no rust-src; set M1N1_RUSTUP_TOOLCHAIN" >&2
	exit 1
fi

# The directory name gives the version tag (version.sh): m1n1-1.9.9 is v1.9.9.
make -C "$src" -j"$(nproc)" RELEASE=1 VMLAB_SCREEN=1 VMLAB_USB_ROLE=1 USE_CLANG=1 BUILDSTD=1 \
	ARCH=aarch64-linux-gnu- RUSTUP_TOOLCHAIN="$toolchain" CARGO_TARGET_DIR= >&2
[ -s "$src/build/m1n1.bin" ] || { echo "m1n1-usb-role: no m1n1.bin" >&2; exit 1; }
echo "$src"

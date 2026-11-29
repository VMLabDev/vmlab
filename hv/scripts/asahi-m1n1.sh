#!/usr/bin/env bash
# m1n1 for the Apple M1 machine (phase asahi, P7 of
# hv/docs/plans/phase-asahi/DESIGN.md, card Z1): the source of m1n1 v1.9.9
# (MIT), pinned by sha256, built with clang and ld.lld into a Mach-O. Its
# Rust part is built with `-Z build-std` on a toolchain that has `rust-src`,
# so no aarch64 target needs to be installed. Nothing here is committed:
# the source and the build go to the directory given, which is a cache.
# The Python client of its proxy (proxyclient/, MIT) stays in the source
# tree for the P4 tests.
#
# Usage: scripts/asahi-m1n1.sh <directory>
# Prints the directory of the source tree; the Mach-O is build/m1n1.macho
# in it.
set -euo pipefail

dir=${1:?give a directory}
[ "$dir" != "/" ] || { echo "asahi-m1n1: refusing /" >&2; exit 1; }
mkdir -p "$dir"
dir=$(realpath "$dir")
version=1.9.9
sum=8a0dc272475d414c383e3301316222a3b49d4b5883e27d9a9c6572ff0fd0ef91
tarball=$dir/m1n1-$version.tar.gz
src=$dir/m1n1-$version

if [ -s "$src/build/m1n1.macho" ]; then
	echo "$src"
	exit 0
fi

if ! echo "$sum  $tarball" | sha256sum -c --status 2>/dev/null; then
	curl -sSfL -o "$tarball.part" "https://github.com/AsahiLinux/m1n1/archive/refs/tags/v$version.tar.gz"
	if ! echo "$sum  $tarball.part" | sha256sum -c --status; then
		echo "asahi-m1n1: the sha256 of the m1n1 v$version source is not the pinned one" >&2
		rm -f -- "$tarball.part"
		exit 1
	fi
	mv -- "$tarball.part" "$tarball"
fi

# A fresh tree each time the build did not finish: the tarball is the cache.
case "$src" in "$dir"/m1n1-?*) rm -rf -- "$src" ;; *) exit 1 ;; esac
tar -xzf "$tarball" -C "$dir"

# The toolchain of the host outside this repository, whose
# rust-toolchain.toml pins a stable toolchain without rust-src.
toolchain=${M1N1_RUSTUP_TOOLCHAIN:-$(cd / && rustup show active-toolchain | cut -d' ' -f1)}
sysroot=$(RUSTUP_TOOLCHAIN=$toolchain rustc --print sysroot)
if [ ! -d "$sysroot/lib/rustlib/src/rust/library/core" ]; then
	echo "asahi-m1n1: the toolchain $toolchain has no rust-src; set M1N1_RUSTUP_TOOLCHAIN" >&2
	exit 1
fi

# The directory name gives the version tag (version.sh): m1n1-1.9.9 is v1.9.9.
make -C "$src" -j"$(nproc)" USE_CLANG=1 BUILDSTD=1 ARCH=aarch64-linux-gnu- \
	RUSTUP_TOOLCHAIN="$toolchain" CARGO_TARGET_DIR= >&2
[ -s "$src/build/m1n1.macho" ] || { echo "asahi-m1n1: no m1n1.macho" >&2; exit 1; }
echo "$src"

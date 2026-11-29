#!/usr/bin/env bash
# A Linux kernel with 4K pages and an initramfs for the Apple M1 machine
# (phase asahi, P7 of hv/docs/plans/phase-asahi/DESIGN.md, card Z2), appended
# to an m1n1 Mach-O as its payloads: the kernel, the tree of the J274 and the
# initramfs, and the command line as a variable of m1n1.
#
# Pinned sources: Linux from kernel.org, and busybox-static from the Alpine
# release that the guest assets pin (guest/build-asset.sh): its aarch64 build
# is the initramfs, its x86_64 build gives the kernel build the `bc` that
# the host may lack. The kernel is built with clang and ld.lld (LLVM=1), from
# allnoconfig and the configuration of the tests
# (crates/vmlab-hv-tests/tests/asahi/linux-g1.config). Nothing here is
# committed: the sources and the build go to the directory given, a cache.
#
# Usage: scripts/asahi-linux.sh <directory> <m1n1.macho>
# Prints the path of the Mach-O with its payloads.
set -euo pipefail

dir=${1:?give a directory}
m1n1=${2:?give the m1n1 Mach-O}
[ "$dir" != "/" ] || { echo "asahi-linux: refusing /" >&2; exit 1; }
[ -s "$m1n1" ] || { echo "asahi-linux: no m1n1 Mach-O at $m1n1" >&2; exit 1; }
here=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
config=$here/crates/vmlab-hv-tests/tests/asahi/linux-g1.config
init=$here/crates/vmlab-hv-tests/tests/asahi/init
mkdir -p "$dir"
dir=$(realpath "$dir")
[ -n "$dir" ] && [ -d "$dir" ] && [ "$dir" != "/" ] || exit 1

linux=6.18.36
linux_sum=fbab86c9f471c81075b280cca30bd85d790c060063a1245859b6344b07c9c44e
alpine=https://dl-cdn.alpinelinux.org/alpine/v3.22/main
busybox=busybox-static-1.37.0-r20
busybox_x86_64=488ad6efd04b5a722719e79f8e0dcc2c24afd6758867af3ce41b04839e60c74b
busybox_aarch64=ee469aee2958feffd7f64dd96655704025ff60af614f77a1d7323dc237c34da2
bootargs="earlycon console=ttySAC0,115200 rdinit=/init"

# fetch <url> <file> <sha256>
fetch() {
	if ! echo "$3  $2" | sha256sum -c --status 2>/dev/null; then
		curl -sSfL -o "$2.part" "$1"
		if ! echo "$3  $2.part" | sha256sum -c --status; then
			echo "asahi-linux: the sha256 of $1 is not the pinned one" >&2
			rm -f -- "$2.part"
			exit 1
		fi
		mv -- "$2.part" "$2"
	fi
}

fetch "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-$linux.tar.xz" "$dir/linux-$linux.tar.xz" "$linux_sum"
for arch in x86_64 aarch64; do
	sum=busybox_$arch
	fetch "$alpine/$arch/$busybox.apk" "$dir/$busybox-$arch.apk" "${!sum}"
	if [ ! -x "$dir/busybox-$arch/bin/busybox.static" ]; then
		mkdir -p "$dir/busybox-$arch"
		tar -xzf "$dir/$busybox-$arch.apk" -C "$dir/busybox-$arch" bin/busybox.static 2>/dev/null
	fi
done

# The host tools: bc from busybox when the host has none.
mkdir -p "$dir/hostbin"
if ! command -v bc >/dev/null; then
	# grep reads the whole list: -q would close the pipe early, and the
	# busybox that writes into it fail under pipefail.
	"$dir/busybox-x86_64/bin/busybox.static" --list | grep -x bc >/dev/null || { echo "asahi-linux: busybox has no bc" >&2; exit 1; }
	ln -sf "$dir/busybox-x86_64/bin/busybox.static" "$dir/hostbin/bc"
fi
export PATH=$dir/hostbin:$PATH

src=$dir/linux-$linux
build=$dir/build
if [ ! -f "$src/Makefile" ]; then
	case "$src" in "$dir"/linux-?*) rm -rf -- "$src" ;; *) exit 1 ;; esac
	tar -xJf "$dir/linux-$linux.tar.xz" -C "$dir"
fi

# The configuration: allnoconfig with ours over it, and every line of ours
# must hold in the result.
make_linux() { make -C "$src" O="$build" ARCH=arm64 LLVM=1 "$@" >&2; }
if ! cmp -s "$config" "$build/.g1.config" 2>/dev/null; then
	mkdir -p "$build"
	make_linux allnoconfig
	"$src/scripts/kconfig/merge_config.sh" -m -O "$build" "$build/.config" "$config" >&2
	make_linux olddefconfig
	while IFS= read -r line; do
		case "$line" in CONFIG_*=n) grep -qx "# ${line%=n} is not set" "$build/.config" || grep -qx "$line" "$build/.config" ;; CONFIG_*) grep -qx "$line" "$build/.config" ;; *) true ;; esac ||
			{ echo "asahi-linux: $line does not hold in the configuration" >&2; exit 1; }
	done < "$config"
	cp -- "$config" "$build/.g1.config"
fi
make_linux -j"$(nproc)" Image.gz apple/t8103-j274.dtb

# The initramfs: busybox and the init of the tests.
root=$dir/initramfs
case "$root" in "$dir"/initramfs) rm -rf -- "$root" ;; *) exit 1 ;; esac
mkdir -p "$root/bin" "$root/dev" "$root/proc" "$root/sys"
install -m 0755 "$dir/busybox-aarch64/bin/busybox.static" "$root/bin/busybox"
ln -s busybox "$root/bin/sh"
install -m 0755 "$init" "$root/init"
(cd "$root" && find . | LC_ALL=C sort | cpio -o -H newc --quiet -R 0:0 | gzip -9n) > "$dir/initramfs.cpio.gz"

# The tree of the J274 without its `gpu` alias: m1n1 v1.9.9 stops preparing
# a tree with one when the ADT has no `/arm-io/sgx`, and the machine has no
# GPU (DESIGN.md X4; finding of card Z2).
command -v fdtput >/dev/null || { echo "asahi-linux: fdtput (dtc) is missing" >&2; exit 1; }
cp -- "$build/arch/arm64/boot/dts/apple/t8103-j274.dtb" "$dir/t8103-j274.dtb"
fdtput -d "$dir/t8103-j274.dtb" /aliases gpu

# m1n1 and its payloads, as Asahi appends them, and the command line as a
# variable of m1n1 (`chosen.bootargs`).
out=$dir/m1n1-linux.macho
{
	cat "$m1n1" "$dir/t8103-j274.dtb" "$build/arch/arm64/boot/Image.gz" "$dir/initramfs.cpio.gz"
	printf 'chosen.bootargs=%s\n' "$bootargs"
} > "$out.part"
mv -- "$out.part" "$out"
echo "$out"

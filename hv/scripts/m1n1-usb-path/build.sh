#!/usr/bin/env bash
# m1n1 v1.9.9 for the USB 2.0 path of the J293's USB-C ports (phase
# macos-m1, MC6q, card #2840; MC6s, card #2857). Three builds from the
# pinned source of scripts/asahi-m1n1.sh; nothing here is committed, the
# source and the
# builds go to the directory given.
#
#   build.sh <directory>
#     The page build: the patches of hv/scripts/m1n1-screen,
#     hv/scripts/m1n1-usb-role and the one beside this script, built with
#     `VMLAB_SCREEN=1 VMLAB_USB_ROLE=1 VMLAB_USB_PATH=1`. Its build/m1n1.bin
#     is a boot object for kmutil, and the stage 2 `m1n1/boot.bin` that a
#     stage 1 loads; build/m1n1.macho is for the model's test.
#
#   build.sh <directory> replug
#     The replug build (MC6s, card #2857): the page build with
#     vmlab-usb-replug.patch on top and `VMLAB_USB_REPLUG=1`: A0, then A5,
#     the port controller's soft reset with the PHY off before the PHY's
#     power-on. It restarts the Mac by itself 90 s after the page when no
#     host came (`M1N1_REBOOT_S`, 0 for no restart). Its build/m1n1.bin is
#     the stage 2 `m1n1/boot.bin` of a later try (M1N1-SETUP.md, MC6s).
#
#   M1N1_RECORD_LBAS=<a>,<b>,<c> M1N1_RECORD_TAG=<16 hex digits> build.sh <directory> record
#     The record build (MC6t, card #2861): the replug build with
#     vmlab-record.patch on top. It writes m1n1's console buffer, the page
#     among it, into the three blocks <a>, <b> and <c> of the file that
#     macOS made on VMLABBOOT (the NVMe namespace 1, blocks of 4096 bytes),
#     after it found the header `VMLABREC <tag> <nn>` in each of them, and with a host it watches the enumeration for 20 s and
#     restarts too (M1N1-SETUP.md, MC6t). The block numbers are the Mac's
#     own: give them in the environment, never commit them.
#
#   M1N1_RECORD_LBAS=... M1N1_RECORD_TAG=... build.sh <directory> cold
#     The cold build (MC6t, card #2861): the record build with
#     vmlab-usb-cold.patch on top and `VMLAB_USB_COLD=1`: A0, then A6, the
#     port controller's cold reset `GAID` with the PHY off in place of A5's
#     warm `Gaid`.
#
#   M1N1_RECORD_LBAS=... M1N1_RECORD_TAG=... build.sh <directory> kis
#     The kis build (MC6t, card #2861): the cold build with
#     vmlab-usb-kis.patch on top and `VMLAB_USB_KIS=1`: A0, then A7, the
#     DFU port's wires on the port controller's debug USB for 20 s (for
#     zeus to see it), then A6's cold reset.
#
#   M1N1_RECORD_LBAS=... M1N1_RECORD_TAG=... build.sh <directory> swuf
#     The swuf build (MC6u, card #2863): the record build with
#     vmlab-usb-swuf.patch on top and `VMLAB_USB_SWUF=1`: before A0 the
#     port's data status is watched for 3 s and `SWUF` sent whenever it has
#     a USB 2.0 connection without the device role (the J293 on a USB-C to
#     USB-C cable turns into the data host after m1n1's power state 0).
#
#   M1N1_RECORD_LBAS=... M1N1_RECORD_TAG=... build.sh <directory> nos0
#     The nos0 build (MC6u, card #2863): the swuf build with
#     vmlab-usb-nos0.patch on top and `VMLAB_USB_NOS0=1`: m1n1's
#     usb_init() leaves `hpm0` in the power state iBoot left, in which it is
#     the USB device of a USB-C host.
#
#   M1N1_RECORD_LBAS=... M1N1_RECORD_TAG=... build.sh <directory> proxy
#     The proxy build (MC12h, card #2815): the nos0 build with
#     vmlab-usb-proxy.patch on top and `VMLAB_USB_PROXY=1`: a host that gave
#     the device an address keeps m1n1 in its proxy with no restart (for the
#     m1n1 hypervisor); with no host it restarts as the nos0 build does.
#
#   build.sh <directory> stage1 <partition-uuid>
#     The stage 1: m1n1 as it is at the tag, with `CHAINLOADING=1`, and the
#     variable `chainload=<partition-uuid>;m1n1/boot.bin` after it, which
#     makes it load the stage 2 from that FAT partition of the internal disk
#     (src/payload.c, rust/src/chainload.rs). Writes stage1.bin (the boot
#     object for kmutil) and stage1.macho (the model's) beside the tree. The
#     UUID is the Mac's own: give it on the command line, never commit it.
#
# Prints the directory of the source tree.
set -euo pipefail

dir=${1:?give a directory}
mode=${2:-page}
uuid=${3:-}
[ "$dir" != "/" ] || { echo "m1n1-usb-path: refusing /" >&2; exit 1; }
case "$mode" in
page | replug) ;;
record | cold | kis | swuf | nos0 | proxy)
	[[ "${M1N1_RECORD_LBAS:-}" =~ ^[1-9][0-9]*,[1-9][0-9]*,[1-9][0-9]*$ ]] ||
		{ echo "m1n1-usb-path: record needs M1N1_RECORD_LBAS, three block numbers" >&2; exit 1; }
	[[ "${M1N1_RECORD_TAG:-}" =~ ^[0-9a-f]{16}$ ]] ||
		{ echo "m1n1-usb-path: record needs M1N1_RECORD_TAG, 16 hex digits" >&2; exit 1; }
	;;
stage1)
	[[ "$uuid" =~ ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$ ]] ||
		{ echo "m1n1-usb-path: stage1 needs a partition UUID" >&2; exit 1; }
	;;
*) echo "m1n1-usb-path: the mode is page, replug, record, cold, kis, swuf, nos0, proxy or stage1, not $mode" >&2; exit 1 ;;
esac
mkdir -p "$dir"
dir=$(realpath "$dir")
[ -n "$dir" ] && [ "$dir" != "/" ] || exit 1
here=$(cd "$(dirname "$0")" && pwd)
version=1.9.9
sum=8a0dc272475d414c383e3301316222a3b49d4b5883e27d9a9c6572ff0fd0ef91
tarball=$dir/m1n1-$version.tar.gz
src=$dir/m1n1-$version

if ! echo "$sum  $tarball" | sha256sum -c --status 2>/dev/null; then
	curl -sSfL -o "$tarball.part" "https://github.com/AsahiLinux/m1n1/archive/refs/tags/v$version.tar.gz"
	if ! echo "$sum  $tarball.part" | sha256sum -c --status; then
		echo "m1n1-usb-path: the sha256 of the m1n1 v$version source is not the pinned one" >&2
		rm -f -- "$tarball.part"
		exit 1
	fi
	mv -- "$tarball.part" "$tarball"
fi

# A fresh tree each time: the tarball is the cache, and the patches apply
# to the tag alone.
case "$src" in "$dir"/m1n1-?*) rm -rf -- "$src" ;; *) exit 1 ;; esac
tar -xzf "$tarball" -C "$dir"

# The toolchain as scripts/asahi-m1n1.sh picks it: one with rust-src.
toolchain=${M1N1_RUSTUP_TOOLCHAIN:-$(cd / && rustup show active-toolchain | cut -d' ' -f1)}
sysroot=$(RUSTUP_TOOLCHAIN=$toolchain rustc --print sysroot)
if [ ! -d "$sysroot/lib/rustlib/src/rust/library/core" ]; then
	echo "m1n1-usb-path: the toolchain $toolchain has no rust-src; set M1N1_RUSTUP_TOOLCHAIN" >&2
	exit 1
fi

# The directory name gives the version tag (version.sh): m1n1-1.9.9 is v1.9.9.
build() {
	make -C "$src" -j"$(nproc)" RELEASE=1 USE_CLANG=1 BUILDSTD=1 ARCH=aarch64-linux-gnu- \
		RUSTUP_TOOLCHAIN="$toolchain" CARGO_TARGET_DIR= "$@" >&2
	[ -s "$src/build/m1n1.bin" ] || { echo "m1n1-usb-path: no m1n1.bin" >&2; exit 1; }
}

if [ "$mode" != stage1 ]; then
	patch -d "$src" -p1 --no-backup-if-mismatch <"$here/../m1n1-screen/vmlab-screen-page.patch" >&2
	patch -d "$src" -p1 --no-backup-if-mismatch <"$here/../m1n1-usb-role/vmlab-usb-role.patch" >&2
	patch -d "$src" -p1 --no-backup-if-mismatch <"$here/vmlab-usb-path.patch" >&2
	replug=
	record=()
	reboot=${M1N1_REBOOT_S:-}
	if [ "$mode" != page ]; then
		patch -d "$src" -p1 --no-backup-if-mismatch <"$here/vmlab-usb-replug.patch" >&2
		replug=1
		reboot=${M1N1_REBOOT_S:-90}
		[ "$reboot" != 0 ] || reboot=
	fi
	if [ "$mode" = record ] || [ "$mode" = cold ] || [ "$mode" = kis ] || [ "$mode" = swuf ] || [ "$mode" = nos0 ] || [ "$mode" = proxy ]; then
		patch -d "$src" -p1 --no-backup-if-mismatch <"$here/vmlab-record.patch" >&2
		[ -n "$reboot" ] || { echo "m1n1-usb-path: the record build restarts, M1N1_REBOOT_S is not 0" >&2; exit 1; }
		record=("VMLAB_RECORD_LBAS=$M1N1_RECORD_LBAS" "VMLAB_RECORD_TAG=$M1N1_RECORD_TAG")
	fi
	if [ "$mode" = cold ] || [ "$mode" = kis ]; then
		patch -d "$src" -p1 --no-backup-if-mismatch <"$here/vmlab-usb-cold.patch" >&2
		record+=(VMLAB_USB_COLD=1)
	fi
	if [ "$mode" = kis ]; then
		patch -d "$src" -p1 --no-backup-if-mismatch <"$here/vmlab-usb-kis.patch" >&2
		record+=(VMLAB_USB_KIS=1)
	fi
	if [ "$mode" = swuf ] || [ "$mode" = nos0 ] || [ "$mode" = proxy ]; then
		patch -d "$src" -p1 --no-backup-if-mismatch <"$here/vmlab-usb-swuf.patch" >&2
		record+=(VMLAB_USB_SWUF=1)
	fi
	if [ "$mode" = nos0 ] || [ "$mode" = proxy ]; then
		patch -d "$src" -p1 --no-backup-if-mismatch <"$here/vmlab-usb-nos0.patch" >&2
		record+=(VMLAB_USB_NOS0=1)
	fi
	if [ "$mode" = proxy ]; then
		patch -d "$src" -p1 --no-backup-if-mismatch <"$here/vmlab-usb-proxy.patch" >&2
		record+=(VMLAB_USB_PROXY=1)
	fi
	[ -z "$reboot" ] || [[ "$reboot" =~ ^[1-9][0-9]*$ ]] ||
		{ echo "m1n1-usb-path: M1N1_REBOOT_S is a count of seconds" >&2; exit 1; }
	build VMLAB_SCREEN=1 VMLAB_USB_ROLE=1 VMLAB_USB_PATH=1 ${replug:+VMLAB_USB_REPLUG=1} \
		${reboot:+VMLAB_REBOOT_S=$reboot} "${record[@]}"
else
	build CHAINLOADING=1
	# The variable as m1n1 reads one after its image: a line of text, then
	# zero bytes, where the payload scan stops (src/payload.c).
	for kind in bin macho; do
		out=$dir/stage1.$kind
		{
			cat "$src/build/m1n1.$kind"
			printf 'chainload=%s;m1n1/boot.bin\n' "$uuid"
			head -c 4096 /dev/zero
		} >"$out.part"
		mv -- "$out.part" "$out"
	done
fi
echo "$src"

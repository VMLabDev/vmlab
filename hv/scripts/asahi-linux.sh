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
# The stage `z5` (card Z5) merges linux-z5.config over the configuration of
# the tests: the 16K granule of the kernels of Asahi, with the initramfs of
# g1.
#
# The stage `z6` (card Z6) merges linux-z5.config and then linux-z6.config
# over the configuration of the tests: the 16K kernel at EL2 with the perf
# events and the driver of the Apple core PMU, and the initramfs of g1 with
# the static perf given as the fourth argument (scripts/asahi-perf.sh) in
# /bin.
#
# The stage `z7` (card Z7, K9 of the design) merges linux-z7.config over
# the configuration of the tests, appends no initramfs, and makes an ext4
# image `root.img` in the directory with busybox and the init of card Z7
# (init-z7), which the kernel mounts as its root from the virtio-blk disk.
# mke2fs makes the image from a directory (`-d`), without root.
#
# The stage `z9` (card Z9, K1 of the design) merges linux-z5.config and
# linux-z9.config over the configuration of the tests, with the initramfs
# of g1, and makes the test tree: the tree of the J274 with the test DART
# and the virtio-mmio transport behind its stream 0, which the machine
# places at vmlab-hv's own addresses and names in no ADT node.
#
# The stage `z8` (card Z8, K2 and K3 of the design) merges linux-z5.config
# and linux-z8.config over the configuration of the tests, builds the test
# driver vmlab-rtkit-test.c into drivers/soc/apple of the source, and adds
# to the tree the test coprocessor of the machine: its mailbox
# (`apple,asc-mailbox-v4`) and its ASC (`vmlab,rtkit-test`), at the
# address and on the AIC interrupts of `map::TEST_ASC` in
# crates/vmlab-hv-vmm/src/apple.rs. The initramfs is that of g1.
#
# The stage `z13` (card Z13) merges linux-z5.config and then
# linux-z13.config over the configuration of the tests: the 16K kernel at
# EL2 with the I2C controller and the type C port controllers, and the
# initramfs of g1.
#
# The stage `z11` (card Z11, K4 and K5) merges linux-z5.config and
# linux-z11.config over the configuration of the tests, appends no
# initramfs, and makes a disk image `root.img` in the directory: a GPT
# label (sfdisk, on a file) in blocks of 4096 bytes with one partition
# from block 2048 (8 MiB) that holds an
# ext4 file system with busybox and the init of card Z11 (init-z11). The
# kernel mounts it as its root from the ANS2's disk, `/dev/nvme0n1p1`.
#
# The stage `z12` (card Z12, N14 and N15) merges linux-z5.config and then
# linux-z12.config over the configuration of the tests, on Linux 7.3.7 in
# place of 6.18: 6.18 has no driver of the SMC's RTC (rtc-macsmc) and no
# RTC cell in its tree, and the proof of the row reads the guest's clock
# from it. The 16K kernel at EL2 with the SPMI controller and the PMIC's
# NVMEM, the SMC with its reboot, GPIO, RTC and hwmon drivers, and the
# initramfs of g1.
#
# The stage `z14` (card Z14) merges linux-z5.config and then
# linux-z14.config over the configuration of the tests: the 16K kernel at
# EL2 with the DART, the DWC3 host and the drivers of the USB network
# functions, the initramfs of g1 with the udhcpc script of z7, and the
# test tree: the tree of the J274 with the DWC3 of each type C port and
# its two DARTs, as mainline's t8103.dtsi has them (at 7cd8495c) and
# Linux 6.18 has not, with the generic `snps,dwc3` binding in host mode in
# place of mainline's `apple,t8103-dwc3` glue and type C PHY, which 6.18
# lacks (card Z13, its F2).
#
# The stage `z17` (card Z17) merges linux-z5.config, linux-z14.config and
# then linux-z17.config over the configuration of the tests: the kernel of
# z14 with the `simple-framebuffer` that m1n1 makes of the boot
# framebuffer, the text console on it (`console=tty0` beside the serial
# console, which stays /dev/console), and the USB HID driver of the
# keyboard and the tablet; the initramfs of g1 and the test tree of z14.
#
# The stage `z15` (card Z15, N27 of the design) merges linux-z5.config and
# then linux-z15.config over the configuration of the tests: the 16K
# kernel at EL2 with what vmlab's agent uses, and the initramfs of g1 with
# the init of card Z15 (init-z15) and the agent given as the fourth
# argument (vmlab-agent for aarch64, from guest/build-agent.sh) in
# /usr/sbin. m1n1's variable `chosen.vmlab,agent-uart` names the second
# serial port of the tree, `serial@235208000`, in the Linux tree's
# `/chosen`, where the agent finds its port (raspi:RV3). The Mach-O is the
# `m1n1` of a lab's `board = "j274"` VM (e2e/labs/asahi).
#
# The stage `z20` (card Z20, E9 of the design) merges linux-z5.config and
# linux-z20.config over the configuration of the tests: the 16K kernel at
# EL2 with KVM, and the initramfs of g1 with the static kvm-guest given as
# the fourth argument (scripts/asahi-kvm-guest.sh) in /bin.
#
# The stage `z21` (card Z21, N24 of the design) merges linux-z5.config and
# linux-z21.config over the configuration of the tests: the 16K kernel at
# EL2 with the PCIe host, the DART and the tg3 driver, the initramfs of g1
# with the udhcpc script of z7, and the tree of the J274 as 6.18 has it,
# whose `pcie@690000000` names the three ports, their DARTs and the
# Ethernet function behind port 2.
#
# The stage `z23` (card Z23, I11 of the design) builds the Asahi fork of
# Linux (W5, `AsahiLinux/linux` at the tag asahi-7.3.4-2, GitHub's tarball
# of the tag pinned by sha256) in place of kernel.org's, the kernel of
# stage G3 with the driver of the display coprocessor: linux-z5.config and
# then linux-z23.config over the configuration of the tests, the 16K kernel
# at EL2 with DRM_APPLE, APPLE_RTKIT, APPLE_MAILBOX and APPLE_DART, and the
# initramfs of g1. The tree is the fork's J274 tree without its aliases
# `gpu` and `dcp`, and with the DCP's node, its mailbox and its DART
# disabled, and the GPU's reserved memory: the machine has none of them yet
# (cards Z24 and later, and the GPU's), and
# without the alias `dcp` m1n1 v1.9.9 looks for no display memory in the
# ADT (DESIGN.md I10; card Z23, its U10).
#
# The stage `gz2` (card GZ2 of GS1-GPU.md) is the fork of z23 with the
# GPU's driver DRM_ASAHI, which is Rust (GR6): linux-gz2.config over the
# configurations of z23, and the kernel built with the Rust toolchain
# `$LINUX_RUSTUP_TOOLCHAIN` (default nightly-2026-07-21, which has the
# rust-src component the kernel builds `core` from) and `bindgen` from the
# PATH. Its tree keeps the alias `gpu` and the GPU's reserved memory, which
# m1n1 fills in from the ADT's `/arm-io/sgx`: the machine of the stage has
# `gpu = "agx"`, and m1n1 v1.9.9 stops preparing the tree without the
# `sgx` node (card Z2's finding).
#
# The stage `gz3` (card GZ3 of GS1-GPU.md) is the kernel and the tree of
# gz2, with the guest userland of hv/scripts/asahi-mesa.sh in its
# initramfs: Mesa's asahi driver for aarch64, glibc, and the GL program
# /bin/gz3-gl. The fourth argument is that tree. Given the directory of
# gz2 it reuses its kernel build, and writes its Mach-O beside gz2's as
# m1n1-linux-gz3.macho.
#
# The stage `gz22` (card GZ22 of GS1-GPU.md, GD24) is gz3 with
# linux-gz22.config over the configurations of gz2: the ANS2's driver and
# ext4, so that the guest mounts the image of the Vulkan tests
# (scripts/asahi-deqp-vk.sh) from the NVMe namespace. Its fourth argument,
# its initramfs and its tree are gz3's. It builds in a directory of its
# own, and writes m1n1-linux-gz22.macho.
#
# The stage `gz11` (card GZ11 of GS1-GPU.md) is gz3 with linux-gz11.config
# over the configurations of gz2: the `simple-framebuffer` of the boot
# framebuffer and /dev/fb0, without a text console, so that the program
# gz11-scene copies its picture to the screen. Its fourth argument, its
# initramfs, its tree and its command line are gz3's. It builds in a
# directory of its own, and writes m1n1-linux-gz11.macho.
#
# The stage `gz12` (card GZ12 of GS1-GPU.md) is gz11 with what vmlab's
# agent needs, as z15 has it: linux-z15.config over gz11's configurations,
# the init of z15 and the agent in the initramfs beside gz3's userland, and
# m1n1's variable `chosen.vmlab,agent-uart`. The fourth argument is the
# tree of asahi-mesa.sh, the fifth the aarch64 vmlab-agent. It is the guest
# of the e2e scenario `asahi_gpu`, which runs gz11-scene through `vmlab
# exec`. It builds in a directory of its own, and writes
# m1n1-linux-gz12.macho.
#
# The stage `z24` (card Z24, I9 and I10 of the design) is the kernel and
# the initramfs of z23 with the fork's J274 tree less only the GPU's alias
# and reserved memory and the four DARTs of absent devices: the alias
# `dcp`, the DCP's node, its mailbox and its DART stay as the fork has
# them, so that m1n1 v1.9.9 writes the display memory of the ADT into
# `/reserved-memory`, enables `disp0_dart` and the DCP, and gives the DCP
# `apple,firmware-compat`. Given the directory of z23 it reuses its kernel
# build, and writes its Mach-O beside z23's as m1n1-linux-z24.macho.
#
# The stage `z26` (card Z26, I6 steps 4 and 5 and I13 of the design) is the
# fork of z23 with linux-z26.config over its configurations: DRM's fbdev
# emulation with the text console on `appledrm`, and the USB host and HID
# drivers of z17's keyboard and tablet. Its tree is z24's, with the first
# type C port's DWC3 (`usb@382280000`) as the generic `snps,dwc3` in host
# mode on its core registers alone, without the fork's glue, PHY and role
# switch, which the stage does not build (as z17's tree). The command line
# puts the text console on tty0 beside the serial console, and asks DRM for
# the mode 1280x720 of the display of ours, which is not the boot
# framebuffer's 1024x768: the frame changes with the mode set. The
# initramfs is g1's with /tmp. It builds in a directory of its own, and
# writes m1n1-linux-z26.macho.
#
# The stage `z30` (card Z30) is z26 with linux-z30.config over its
# configurations: the AF_UNIX sockets that Wayland runs on. Its tree and its
# command line are z26's. The fourth argument is the tree of
# hv/scripts/asahi-desktop.sh, the compositor and the client of the card
# with glibc and their libraries, which goes into the initramfs as gz3's
# does. It builds in a directory of its own, and writes
# m1n1-linux-z30.macho.
#
# Usage: scripts/asahi-linux.sh <directory> <m1n1.macho> [g1|z5|z6|z7|z8|z9|z11|z12|z13|z14|z15|z17|z20|z21|z23|z24|z26|z30|gz2|gz3|gz11|gz12|gz22] [perf|kvm-guest|agent|userland] [agent]
# Prints the path of the Mach-O with its payloads.
set -euo pipefail

dir=${1:?give a directory}
m1n1=${2:?give the m1n1 Mach-O}
stage=${3:-g1}
[ "$dir" != "/" ] || { echo "asahi-linux: refusing /" >&2; exit 1; }
[ -s "$m1n1" ] || { echo "asahi-linux: no m1n1 Mach-O at $m1n1" >&2; exit 1; }
here=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
tests=$here/crates/vmlab-hv-tests/tests/asahi
case "$stage" in
g1) configs=("$tests/linux-g1.config") ;;
z5) configs=("$tests/linux-g1.config" "$tests/linux-z5.config") ;;
z6) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z6.config") ;;
z7) configs=("$tests/linux-g1.config" "$tests/linux-z7.config") ;;
z8) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z8.config") ;;
z9) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z9.config") ;;
z11) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z11.config") ;;
z12) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z12.config") ;;
z13) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z13.config") ;;
z14) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z14.config") ;;
z17) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z14.config" "$tests/linux-z17.config") ;;
z15) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z15.config") ;;
z20) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z20.config") ;;
z21) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z21.config") ;;
z23 | z24) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z23.config") ;;
gz2 | gz3) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z23.config" "$tests/linux-gz2.config") ;;
gz11) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z23.config" "$tests/linux-gz2.config" "$tests/linux-gz11.config") ;;
gz12) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z23.config" "$tests/linux-gz2.config" "$tests/linux-gz11.config" "$tests/linux-z15.config") ;;
gz22) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z23.config" "$tests/linux-gz2.config" "$tests/linux-gz22.config") ;;
z26) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z23.config" "$tests/linux-z26.config") ;;
z30) configs=("$tests/linux-g1.config" "$tests/linux-z5.config" "$tests/linux-z23.config" "$tests/linux-z26.config" "$tests/linux-z30.config") ;;
*) echo "asahi-linux: the stage is g1, z5, z6, z7, z8, z9, z11, z12, z13, z14, z15, z17, z20, z21, z23, z24, z26, z30, gz2, gz3, gz11, gz12 or gz22" >&2; exit 1 ;;
esac
perf=${4:-}
case "$stage" in
z6 | z15 | z20)
	[ -x "$perf" ] || { echo "asahi-linux: the stage $stage needs its static program as its fourth argument" >&2; exit 1; }
	perf=$(realpath "$perf")
	[ -n "$perf" ] && [ -f "$perf" ] || exit 1
	;;
gz3 | gz11 | gz12 | gz22)
	[ -x "$perf/bin/gz3-gl" ] || { echo "asahi-linux: the stage $stage needs the tree of asahi-mesa.sh as its fourth argument" >&2; exit 1; }
	perf=$(realpath "$perf")
	[ -n "$perf" ] && [ -d "$perf" ] && [ "$perf" != "/" ] || exit 1
	;;
z30)
	[ -x "$perf/bin/z30-compositor" ] || { echo "asahi-linux: the stage z30 needs the tree of asahi-desktop.sh as its fourth argument" >&2; exit 1; }
	perf=$(realpath "$perf")
	[ -n "$perf" ] && [ -d "$perf" ] && [ "$perf" != "/" ] || exit 1
	;;
esac
agent=
if [ "$stage" = gz12 ]; then
	agent=${5:-}
	[ -x "$agent" ] || { echo "asahi-linux: the stage gz12 needs the aarch64 vmlab-agent as its fifth argument" >&2; exit 1; }
	agent=$(realpath "$agent")
	[ -n "$agent" ] && [ -f "$agent" ] || exit 1
fi
mkdir -p "$dir"
dir=$(realpath "$dir")
[ -n "$dir" ] && [ -d "$dir" ] && [ "$dir" != "/" ] || exit 1

linux=6.18.36
linux_sum=fbab86c9f471c81075b280cca30bd85d790c060063a1245859b6344b07c9c44e
linux_series=v6.x
if [ "$stage" = z12 ]; then
	linux=7.3.7
	linux_sum=c4cbb90c12f90d59e49320b9ab0b5e7b7de0c15dd56ede5bc0c81ba16b30e59d
	linux_series=v7.x
fi
linux_url=https://cdn.kernel.org/pub/linux/kernel/$linux_series/linux-$linux.tar.xz
linux_tar=linux-$linux.tar.xz
# W5: the Asahi fork at its tag (commit 201be96d), as DESIGN.md read it.
if [ "$stage" = z23 ] || [ "$stage" = z24 ] || [ "$stage" = z26 ] || [ "$stage" = z30 ] || [ "$stage" = gz2 ] || [ "$stage" = gz3 ] || [ "$stage" = gz11 ] || [ "$stage" = gz12 ] || [ "$stage" = gz22 ]; then
	linux=asahi-7.3.4-2
	linux_sum=726c1ba2a9e0ba2481f2e73372d5d3849d41a3478f2580d92af66b3fe7722401
	linux_url=https://github.com/AsahiLinux/linux/archive/refs/tags/$linux.tar.gz
	linux_tar=linux-$linux.tar.gz
fi
alpine=https://dl-cdn.alpinelinux.org/alpine/v3.22/main
busybox=busybox-static-1.37.0-r20
busybox_x86_64=488ad6efd04b5a722719e79f8e0dcc2c24afd6758867af3ce41b04839e60c74b
busybox_aarch64=ee469aee2958feffd7f64dd96655704025ff60af614f77a1d7323dc237c34da2
case "$stage" in
g1 | z5 | z6 | z8 | z9 | z12 | z13 | z14 | z15 | z20 | z21 | z23 | z24 | gz2 | gz3 | gz11 | gz12 | gz22) bootargs="earlycon console=ttySAC0,115200 rdinit=/init" ;;
z17) bootargs="earlycon console=tty0 console=ttySAC0,115200 rdinit=/init" ;;
z26 | z30) bootargs="earlycon console=tty0 console=ttySAC0,115200 rdinit=/init video=HDMI-A-1:1280x720@60" ;;
z7) bootargs="earlycon console=ttySAC0,115200 root=/dev/vda rootfstype=ext4 rw rootwait init=/init" ;;
z11) bootargs="earlycon console=ttySAC0,115200 root=/dev/nvme0n1p1 rootfstype=ext4 rw rootwait init=/init" ;;
esac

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

fetch "$linux_url" "$dir/$linux_tar" "$linux_sum"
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
	tar -xf "$dir/$linux_tar" -C "$dir"
fi

# The test driver of card Z8, built beside the RTKit library.
if [ "$stage" = z8 ]; then
	cp -- "$tests/vmlab-rtkit-test.c" "$src/drivers/soc/apple/vmlab-rtkit-test.c"
	grep -qx 'obj-$(CONFIG_APPLE_RTKIT) += vmlab-rtkit-test.o' "$src/drivers/soc/apple/Makefile" ||
		echo 'obj-$(CONFIG_APPLE_RTKIT) += vmlab-rtkit-test.o' >> "$src/drivers/soc/apple/Makefile"
fi

# The configuration: allnoconfig with ours over it, and every line of ours
# must hold in the result. Of two lines for one option the later one wins,
# as in merge_config.sh.
make_linux() { make -C "$src" O="$build" ARCH=arm64 LLVM=1 "$@" >&2; }
# The Rust toolchain of the stage gz2 (GR6), pinned by name: rustup's
# rustc of it, its rust-src, and bindgen. The kernel checks the versions
# (`make rustavailable`).
if [ "$stage" = gz2 ] || [ "$stage" = gz3 ] || [ "$stage" = gz11 ] || [ "$stage" = gz12 ] || [ "$stage" = gz22 ]; then
	toolchain=${LINUX_RUSTUP_TOOLCHAIN:-nightly-2026-07-21}
	command -v rustup >/dev/null || { echo "asahi-linux: the stage gz2 needs rustup" >&2; exit 1; }
	command -v bindgen >/dev/null || { echo "asahi-linux: the stage gz2 needs bindgen (cargo install bindgen-cli)" >&2; exit 1; }
	rustc_bin=$(rustup which --toolchain "$toolchain" rustc)
	sysroot=$("$rustc_bin" --print sysroot)
	[ -d "$sysroot/lib/rustlib/src/rust/library/core" ] ||
		{ echo "asahi-linux: the toolchain $toolchain has no rust-src; set LINUX_RUSTUP_TOOLCHAIN" >&2; exit 1; }
	make_linux() {
		make -C "$src" O="$build" ARCH=arm64 LLVM=1 RUSTC="$rustc_bin" BINDGEN=bindgen \
			RUST_LIB_SRC="$sysroot/lib/rustlib/src/rust/library" "$@" >&2
	}
	make_linux rustavailable
fi
merged=$(cat "${configs[@]}")
if [ "$merged" != "$(cat "$build/.tests.config" 2>/dev/null)" ]; then
	mkdir -p "$build"
	make_linux allnoconfig
	"$src/scripts/kconfig/merge_config.sh" -m -O "$build" "$build/.config" "${configs[@]}" >&2
	make_linux olddefconfig
	while IFS= read -r line; do
		case "$line" in CONFIG_*=n) grep -qx "# ${line%=n} is not set" "$build/.config" || grep -qx "$line" "$build/.config" ;; CONFIG_*) grep -qx "$line" "$build/.config" ;; *) true ;; esac ||
			{ echo "asahi-linux: $line does not hold in the configuration" >&2; exit 1; }
	done < <(printf '%s\n' "$merged" | tac | awk -F= '!/^CONFIG_/ || !seen[$1]++' | tac)
	printf '%s\n' "$merged" > "$build/.tests.config"
fi
make_linux -j"$(nproc)" Image.gz apple/t8103-j274.dtb

# The root of the stage: busybox and the init of the tests, as an
# initramfs (g1) or as the ext4 image of the virtio-blk disk (z7).
root=$dir/initramfs
case "$root" in "$dir"/initramfs) rm -rf -- "$root" ;; *) exit 1 ;; esac
mkdir -p "$root/bin" "$root/dev" "$root/proc" "$root/sys"
install -m 0755 "$dir/busybox-aarch64/bin/busybox.static" "$root/bin/busybox"
ln -s busybox "$root/bin/sh"
payloads=()
case "$stage" in
g1 | z5 | z6 | z8 | z9 | z12 | z13 | z14 | z15 | z17 | z20 | z21 | z23 | z24 | z26 | z30 | gz2 | gz3 | gz11 | gz12 | gz22)
	if [ "$stage" = z15 ] || [ "$stage" = gz12 ]; then
		install -m 0755 "$tests/init-z15" "$root/init"
		mkdir -p "$root/usr/sbin" "$root/etc" "$root/root" "$root/tmp" "$root/run"
		if [ "$stage" = gz12 ]; then
			install -m 0755 "$agent" "$root/usr/sbin/vmlab-agent"
		else
			install -m 0755 "$perf" "$root/usr/sbin/vmlab-agent"
		fi
		echo 'root:x:0:0:root:/root:/bin/sh' > "$root/etc/passwd"
		echo 'root:x:0:' > "$root/etc/group"
	else
		install -m 0755 "$tests/init" "$root/init"
	fi
	if [ "$stage" = z6 ]; then
		install -m 0755 "$perf" "$root/bin/perf"
	fi
	if [ "$stage" = z17 ] || [ "$stage" = z26 ]; then
		mkdir -p "$root/tmp"
	fi
	if [ "$stage" = z14 ] || [ "$stage" = z21 ]; then
		mkdir -p "$root/usr/share/udhcpc" "$root/tmp"
		install -m 0755 "$tests/udhcpc.script" "$root/usr/share/udhcpc/default.script"
	fi
	if [ "$stage" = z20 ]; then
		install -m 0755 "$perf" "$root/bin/kvm-guest"
	fi
	# The userland of gz3: glibc's loader and libraries in /lib, Mesa in
	# /usr/lib, the GL program and GZ4's fault program in /bin.
	if [ "$stage" = gz3 ] || [ "$stage" = gz11 ] || [ "$stage" = gz12 ] || [ "$stage" = gz22 ]; then
		mkdir -p "$root/lib" "$root/usr" "$root/tmp"
		cp -a "$perf/lib/." "$root/lib/"
		cp -a "$perf/usr/." "$root/usr/"
		for program in "$perf"/bin/*; do
			install -m 0755 "$program" "$root/bin/$(basename "$program")"
		done
	fi
	# The userland of z30: glibc's loader and the libraries in /lib, the
	# compositor and the client in /bin.
	if [ "$stage" = z30 ]; then
		mkdir -p "$root/lib" "$root/tmp"
		cp -a "$perf/lib/." "$root/lib/"
		for program in "$perf"/bin/*; do
			install -m 0755 "$program" "$root/bin/$(basename "$program")"
		done
	fi
	(cd "$root" && find . | LC_ALL=C sort | cpio -o -H newc --quiet -R 0:0 | gzip -9n) > "$dir/initramfs.cpio.gz"
	payloads=("$dir/initramfs.cpio.gz")
	;;
z7)
	install -m 0755 "$tests/init-z7" "$root/init"
	mkdir -p "$root/etc" "$root/usr/share/udhcpc"
	install -m 0755 "$tests/udhcpc.script" "$root/usr/share/udhcpc/default.script"
	echo "the root file system of card Z7" > "$root/etc/asahi-z7"
	command -v mke2fs >/dev/null || { echo "asahi-linux: mke2fs (e2fsprogs) is missing" >&2; exit 1; }
	rm -f -- "$dir/root.img"
	mke2fs -q -F -t ext4 -L asahi-z7 -E root_owner=0:0 -d "$root" "$dir/root.img" 32M >&2
	;;
z11)
	install -m 0755 "$tests/init-z11" "$root/init"
	mkdir -p "$root/etc" "$root/tmp"
	echo "the root file system of card Z11" > "$root/etc/asahi-z11"
	command -v mke2fs >/dev/null || { echo "asahi-linux: mke2fs (e2fsprogs) is missing" >&2; exit 1; }
	command -v sfdisk >/dev/null || { echo "asahi-linux: sfdisk (util-linux) is missing" >&2; exit 1; }
	rm -f -- "$dir/root.img" "$dir/root.ext4"
	# Blocks of 4096 bytes: mke2fs's type "small" picks 1024 for 64 MiB,
	# and Linux refuses an ext4 block below the disk's logical block, the
	# ANS2's 4096 ("bad block size 1024").
	mke2fs -q -F -t ext4 -b 4096 -L asahi-z11 -E root_owner=0:0 -d "$root" "$dir/root.ext4" 64M >&2
	# The label in blocks of 4096 bytes, the ANS2's (card Z16): 8 MiB
	# before the partition (block 2048), 64 MiB of it, and room for the
	# backup label after it.
	truncate -s 73M "$dir/root.img"
	printf 'label: gpt\nstart=2048, size=16384, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name=asahi-z11\n' |
		sfdisk -q --sector-size 4096 "$dir/root.img" >&2
	dd if="$dir/root.ext4" of="$dir/root.img" bs=1M seek=8 conv=notrunc status=none
	rm -f -- "$dir/root.ext4"
	;;
esac

# The tree of the J274 without its `gpu` alias: m1n1 v1.9.9 stops preparing
# a tree with one when the ADT has no `/arm-io/sgx`, and the machine has no
# GPU (DESIGN.md X4; finding of card Z2).
command -v fdtput >/dev/null || { echo "asahi-linux: fdtput (dtc) is missing" >&2; exit 1; }
cp -- "$build/arch/arm64/boot/dts/apple/t8103-j274.dtb" "$dir/t8103-j274.dtb"
# The stages gz2 and gz3 keep it: their machine has the GPU (cards GZ2, GZ3).
if [ "$stage" != gz2 ] && [ "$stage" != gz3 ] && [ "$stage" != gz11 ] && [ "$stage" != gz12 ] && [ "$stage" != gz22 ]; then
	fdtput -d "$dir/t8103-j274.dtb" /aliases gpu
fi
# The tree of Linux 7.3.7 (stage z12) also names the type C PHYs by the
# aliases `atcphy0` and `atcphy1`, through which m1n1 v1.9.9 copies the
# PHY's fuses and tunables from the ADT into the tree. Card Z12 removed
# them, because m1n1 panicked at an ADT node with no `compatible`; the
# machine's `atc-phy` nodes have it since card Z16 and the tunables since
# card #1529, and mainline's `phy-apple-atc` of a distribution kernel
# probes only with the tunables, so the aliases stay.

# The fork's tree of stage z23 (card Z23): the DCP's aliases and nodes are
# for the cards that build the DCP (Z24 to Z30). Without the alias `dcp`
# m1n1 v1.9.9 reads no carveouts and no `/vram` from the ADT
# (`dt_set_display`), and with the node, its mailbox and its DART disabled
# no driver probes a device that the machine does not have yet. The fork's
# tree also carries the GPU's three `/reserved-memory` nodes `uat-*` with
# placeholder addresses (0x10, 0x20, 0x30, size 0), which m1n1 fills in
# through the alias `gpu`. Without that alias m1n1 v1.9.9 finds them below
# RAM and not page-aligned and stops preparing the tree ("Failed to
# prepare FDT!", `dt_set_memory`; card Z23, its U10), so they are disabled
# until the GPU's cards (GS1-GPU.md). The fork's tree also enables four
# DARTs of devices that the machine does not have: the SIO coprocessor's
# (`iommu@235004000`), the scaler's (`iommu@263200000`) and the video
# decoder's (`iommu@269010000`), on which apple-dart's probe fails with
# -ENOMEM, and the SEP's (`iommu@2412c0000`), which it takes for a DART of
# page size 1 (card Z23, its U10). They are disabled with the DCP's.
# The stage z24 (card Z24) keeps the DCP's alias and its three nodes: the
# machine has the DCP, its mailbox and its two DARTs. So do z26 and z30.
if [ "$stage" = z23 ] || [ "$stage" = z24 ] || [ "$stage" = z26 ] || [ "$stage" = z30 ]; then
	dtb=$dir/t8103-j274.dtb
	nodes=(/soc/iommu@235004000 /soc/iommu@263200000 /soc/iommu@269010000 /soc/iommu@2412c0000
		/reserved-memory/uat-handoff@10 /reserved-memory/uat-pagetables@20 /reserved-memory/uat-ttbs@30)
	if [ "$stage" = z23 ]; then
		fdtput -d "$dtb" /aliases dcp
		nodes+=(/soc/dcp@231c00000 /soc/mbox@231c08000 /soc/iommu@23130c000)
	fi
	for node in "${nodes[@]}"; do
		fdtget "$dtb" "$node" reg >/dev/null || { echo "asahi-linux: the tree has no $node" >&2; exit 1; }
		fdtput -t s "$dtb" "$node" status disabled
	done
fi
# The stage gz2: the tree of z23 with the GPU. Its reserved memory stays as
# the fork has it, for m1n1 to fill in from `/arm-io/sgx` (`dt_set_gpu`).
# The stages gz3, gz11, gz12 and gz22 have the same tree.
if [ "$stage" = gz2 ] || [ "$stage" = gz3 ] || [ "$stage" = gz11 ] || [ "$stage" = gz12 ] || [ "$stage" = gz22 ]; then
	dtb=$dir/t8103-j274.dtb
	fdtput -d "$dtb" /aliases dcp
	for node in /soc/dcp@231c00000 /soc/mbox@231c08000 /soc/iommu@23130c000 \
		/soc/iommu@235004000 /soc/iommu@263200000 /soc/iommu@269010000 /soc/iommu@2412c0000; do
		fdtget "$dtb" "$node" reg >/dev/null || { echo "asahi-linux: the tree has no $node" >&2; exit 1; }
		fdtput -t s "$dtb" "$node" status disabled
	done
	for node in /soc/gpu@206400000 /soc/mbox@206408000 /reserved-memory/uat-handoff@10; do
		fdtget "$dtb" "$node" reg >/dev/null || { echo "asahi-linux: the tree has no $node" >&2; exit 1; }
	done
fi

# The stage z26 (card Z26): the first type C port's DWC3 of the fork's tree
# as the generic DWC3 in host mode, on its core registers, as z17 has it.
# The stage z30 has the same tree.
if [ "$stage" = z26 ] || [ "$stage" = z30 ]; then
	dtb=$dir/t8103-j274.dtb
	usb=/soc/usb@382280000
	fdtget "$dtb" "$usb" reg >/dev/null || { echo "asahi-linux: the tree has no $usb" >&2; exit 1; }
	fdtput -t s "$dtb" "$usb" compatible snps,dwc3
	fdtput -t x "$dtb" "$usb" reg 3 82280000 0 cd00
	fdtput -t s "$dtb" "$usb" dr_mode host
	for prop in reg-names resets phys phy-names usb-role-switch role-switch-default-mode; do
		if fdtget "$dtb" "$usb" "$prop" >/dev/null 2>&1; then
			fdtput -d "$dtb" "$usb" "$prop"
		fi
	done
fi

# The test coprocessor of card Z8: its mailbox at 0x7_1000_8000 on AIC
# IRQs 876 to 879 (0x36c to 0x36f), and its ASC at 0x7_1000_0000, under
# /soc, whose `ranges` is the identity. The mailbox gets the next free
# phandle.
if [ "$stage" = z8 ]; then
	dtb=$dir/t8103-j274.dtb
	aic=$(fdtget -t x "$dtb" /soc/interrupt-controller@23b100000 phandle)
	phandle=$(dtc -I dtb -O dts "$dtb" 2>/dev/null | sed -n 's/.*phandle = <\(0x[0-9a-f]*\)>;.*/\1/p' |
		while read -r p; do printf '%d\n' "$p"; done | sort -n | tail -n 1)
	phandle=$(printf '%x' $((phandle + 1)))
	mbox=/soc/mbox@710008000
	fdtput -c "$dtb" "$mbox"
	fdtput -t s "$dtb" "$mbox" compatible apple,t8103-asc-mailbox apple,asc-mailbox-v4
	fdtput -t x "$dtb" "$mbox" reg 7 10008000 0 4000
	fdtput -t x "$dtb" "$mbox" interrupt-parent "$aic"
	fdtput -t x "$dtb" "$mbox" interrupts 0 36c 4 0 36d 4 0 36e 4 0 36f 4
	fdtput -t s "$dtb" "$mbox" interrupt-names send-empty send-not-empty recv-empty recv-not-empty
	fdtput -t x "$dtb" "$mbox" '#mbox-cells' 0
	fdtput -t x "$dtb" "$mbox" phandle "$phandle"
	asc=/soc/rtkit-test@710000000
	fdtput -c "$dtb" "$asc"
	fdtput -t s "$dtb" "$asc" compatible vmlab,rtkit-test
	fdtput -t x "$dtb" "$asc" reg 7 10000000 0 4000
	fdtput -t x "$dtb" "$asc" mboxes "$phandle"
fi

# The test tree of card Z9: the test DART (`apple,t8103-dart`, AIC IRQ 874)
# and the virtio-mmio transport of the test device (AIC IRQ 875) on its
# stream 0, at the places of `map::TEST_DART` and `map::TEST_VIRTIO` in
# vmlab-hv-vmm's apple.rs. The DART takes the next free phandle.
if [ "$stage" = z9 ]; then
	dtb=$dir/t8103-j274.dtb
	aic=$(fdtget -t x "$dtb" /soc/interrupt-controller@23b100000 phandle)
	[ -n "$aic" ] || { echo "asahi-linux: the tree has no AIC" >&2; exit 1; }
	max=0
	for handle in $(dtc -q -I dtb -O dts "$dtb" | grep -o 'phandle = <0x[0-9a-f]*>' | grep -o '0x[0-9a-f]*'); do
		if ((handle > max)); then max=$handle; fi
	done
	dart=$(printf '%x' $((max + 1)))
	fdtput -c "$dtb" /iommu@710010000 /virtio@710014000
	fdtput -t s "$dtb" /iommu@710010000 compatible apple,t8103-dart
	fdtput -t x "$dtb" /iommu@710010000 reg 7 10010000 0 4000
	fdtput -t x "$dtb" /iommu@710010000 interrupt-parent "$aic"
	fdtput -t x "$dtb" /iommu@710010000 interrupts 0 36a 4
	fdtput -t x "$dtb" /iommu@710010000 '#iommu-cells' 1
	fdtput -t x "$dtb" /iommu@710010000 phandle "$dart"
	fdtput -t s "$dtb" /virtio@710014000 compatible virtio,mmio
	fdtput -t x "$dtb" /virtio@710014000 reg 7 10014000 0 200
	fdtput -t x "$dtb" /virtio@710014000 interrupt-parent "$aic"
	fdtput -t x "$dtb" /virtio@710014000 interrupts 0 36b 4
	fdtput -t x "$dtb" /virtio@710014000 iommus "$dart" 0
fi

# The test tree of card Z14: under /soc, for each type C port, the DWC3
# (`usb@382280000`, `usb@502280000`, AIC IRQs 777 and 857) and its two
# DARTs (`iommu@382f00000` and `iommu@382f80000`, and at 0x5_02f0_0000
# and 0x5_02f8_0000, AIC IRQs 781 and 861), each in the power domain of
# its port (`ps_atc0_usb`, `ps_atc1_usb`, in the second power manager at
# 0x2_3d28_0000), as mainline's t8103.dtsi has
# them; the DWC3 in host mode with the generic binding. The power domains
# have no phandle in 6.18's tree, which nothing refers them by: each takes
# the next free one, as do the DARTs.
# The stage z17 has the same tree: its keyboard and tablet are on the first
# DWC3.
if [ "$stage" = z14 ] || [ "$stage" = z17 ]; then
	dtb=$dir/t8103-j274.dtb
	aic=$(fdtget -t x "$dtb" /soc/interrupt-controller@23b100000 phandle)
	[ -n "$aic" ] || { echo "asahi-linux: the tree has no AIC" >&2; exit 1; }
	max=0
	for handle in $(dtc -q -I dtb -O dts "$dtb" | grep -o 'phandle = <0x[0-9a-f]*>' | grep -o '0x[0-9a-f]*'); do
		if ((handle > max)); then max=$handle; fi
	done
	# The next free phandle in `handle`, in this shell: a command
	# substitution would lose the count.
	next() { max=$((max + 1)); handle=$(printf '%x' "$max"); }
	pmgr=/soc/power-management@23d280000
	# port: the high word of the addresses, the low words of the DWC3 and
	# its DARTs, its IRQ and its DARTs', and its power state in pmgr.
	for port in "3 82280000 82f00000 82f80000 309 30d 98" "5 02280000 02f00000 02f80000 359 35d a0"; do
		read -r hi usb dart0 dart1 irq dartirq state <<<"$port"
		domain=$pmgr/power-controller@$state
		fdtget "$dtb" "$domain" label >/dev/null || { echo "asahi-linux: the tree has no $domain" >&2; exit 1; }
		power=$(fdtget -t x "$dtb" "$domain" phandle 2>/dev/null || true)
		if [ -z "$power" ]; then
			next
			power=$handle
			fdtput -t x "$dtb" "$domain" phandle "$power"
		fi
		handles=()
		for low in "$dart0" "$dart1"; do
			node=/soc/iommu@$hi$low
			next
			fdtput -c "$dtb" "$node"
			fdtput -t s "$dtb" "$node" compatible apple,t8103-dart
			fdtput -t x "$dtb" "$node" reg "$hi" "$low" 0 4000
			fdtput -t x "$dtb" "$node" interrupt-parent "$aic"
			fdtput -t x "$dtb" "$node" interrupts 0 "$dartirq" 4
			fdtput -t x "$dtb" "$node" '#iommu-cells' 1
			fdtput -t x "$dtb" "$node" power-domains "$power"
			fdtput -t x "$dtb" "$node" phandle "$handle"
			handles+=("$handle")
		done
		node=/soc/usb@$hi$usb
		fdtput -c "$dtb" "$node"
		fdtput -t s "$dtb" "$node" compatible apple,t8103-dwc3 snps,dwc3
		fdtput -t x "$dtb" "$node" reg "$hi" "$usb" 0 cd00
		fdtput -t x "$dtb" "$node" interrupt-parent "$aic"
		fdtput -t x "$dtb" "$node" interrupts 0 "$irq" 4
		fdtput -t s "$dtb" "$node" dr_mode host
		fdtput -t x "$dtb" "$node" iommus "${handles[0]}" 0 "${handles[1]}" 1
		fdtput -t x "$dtb" "$node" power-domains "$power"
	done
fi

# m1n1 and its payloads, as Asahi appends them, and the command line as a
# variable of m1n1 (`chosen.bootargs`).
out=$dir/m1n1-linux.macho
if [ "$stage" = z24 ]; then
	out=$dir/m1n1-linux-z24.macho
fi
if [ "$stage" = z26 ]; then
	out=$dir/m1n1-linux-z26.macho
fi
if [ "$stage" = z30 ]; then
	out=$dir/m1n1-linux-z30.macho
fi
if [ "$stage" = gz3 ]; then
	out=$dir/m1n1-linux-gz3.macho
fi
if [ "$stage" = gz11 ]; then
	out=$dir/m1n1-linux-gz11.macho
fi
if [ "$stage" = gz22 ]; then
	out=$dir/m1n1-linux-gz22.macho
fi
if [ "$stage" = gz12 ]; then
	out=$dir/m1n1-linux-gz12.macho
fi
{
	cat "$m1n1" "$dir/t8103-j274.dtb" "$build/arch/arm64/boot/Image.gz" "${payloads[@]}"
	printf 'chosen.bootargs=%s\n' "$bootargs"
	if [ "$stage" = z15 ] || [ "$stage" = gz12 ]; then
		printf 'chosen.vmlab,agent-uart=%s\n' /soc/serial@235208000
	fi
} > "$out.part"
mv -- "$out.part" "$out"
echo "$out"

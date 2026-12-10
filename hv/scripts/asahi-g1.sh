#!/usr/bin/env bash
# The guest software of stage G1 of phase asahi for `just ci::hv-gate` (P7
# of hv/docs/plans/phase-asahi/DESIGN.md, card Z5): m1n1 v1.9.9, Linux with
# 4K pages (g1) and with 16K pages (z5), each with the initramfs, the 16K
# Linux with the Apple core PMU and a static perf in its initramfs (z6,
# card Z6), the 16K Linux with the I2C controller and the type C port
# controllers (z13, card Z13), and
# U-Boot 2025.10 as m1n1's payload, built from their pinned sources by the
# scripts beside this one into the cache directory given. Card Z8 adds the
# 16K Linux of the stage z8, whose test tree names the test coprocessor.
# Card Z11 adds the 16K Linux of the stage z11 and its disk image, the
# root on the ANS2. Card Z12 adds the 16K Linux 7.3.7 of the stage z12,
# with the drivers of the SPMI controller, the PMIC and the SMC. Card Z14
# adds the 16K Linux of the stage z14, with the DWC3 hosts and the USB
# network functions, whose test tree names the DWC3s and their DARTs. Card Z17 adds the 16K
# Linux of the stage z17, with the simple framebuffer, the text console and
# USB HID. Card Z20 adds the 16K Linux of the stage z20, with KVM
# and the small guest of scripts/asahi-kvm-guest.sh. Card Z21 adds the 16K
# Linux of the stage z21, with the PCIe host and the tg3 driver. Card Z23
# adds the 16K Linux of the stage z23, the Asahi fork with the driver of the
# display coprocessor and the DCP's node disabled. Card Z24 adds the same
# kernel with the fork's tree that keeps the DCP (the stage z24, built in
# the directory of z23). Card Z26 adds the fork with DRM's fbdev emulation
# and USB HID (the stage z26). Card GZ2 adds the 16K Linux of the stage gz2, the
# fork with the Rust GPU driver, which needs the Rust toolchain of that
# stage (scripts/asahi-linux.sh). Card Z16 adds, with
# the agent given, the disk of the Fedora Asahi Remix package with the agent
# in its root and the Mach-O that boots it (scripts/asahi-fedora.sh, the
# Linux 7.3.7 tree of the stage z12 and U-Boot). Its package is pinned by
# URL and sha256 in that script and kept in <directory>/fedora, which the
# gate's cache keeps: once a copy is there, no run downloads it again, and
# each run checks its sha256. Nothing is committed. Card GZ11b adds the Mesa
# userland of scripts/asahi-gs3.sh, kept in the directory asahi-gs3 beside
# the one given (the cache of `just asahi-gz22`), the 16K fork kernel of the
# stage gz11 with that userland in its initramfs, and the reference picture
# of scripts/asahi-gz11-reference.sh, for the seam that `ci::hv-gate-gz11`
# runs on lavapipe in a container. Card GZ20 adds the reference picture of
# its scene (gz20-scene, in the same userland), for the seam that the same
# stage runs after GZ11's, and card GZ29 the reference picture of its
# Vulkan scene (gz29-scene, scripts/asahi-gz29-reference.sh on lavapipe).
# Card GZ28 adds the 16K fork kernel of the stage gz22 with that userland
# and the image of deqp-vk of the same cache, for the gate's sample of the
# Vulkan baseline on lavapipe.
# With --gz11 first it builds m1n1 and those only, so that stage runs alone.
#
# Usage: hv/scripts/asahi-g1.sh [--gz11] <directory> [linux-aarch64 agent]
# Prints the directory `inputs` in it, with m1n1.macho, proxyclient,
# linux.macho, linux16k.macho, linux-z6.macho, linuxz8.macho,
# linux-z12.macho, linux-z13.macho, linux-z11.macho, root-z11.img,
# linux-z14.macho, linux-z17.macho, linux-z20.macho, linux-z21.macho,
# linux-z23.macho, linux-z24.macho, linux-z26.macho, linux-gz2.macho,
# linux-gz11.macho, gz11-reference.ppm, gz20-reference.ppm,
# gz29-reference.ppm, linux-gz22.macho, deqp-vk.img and uboot.macho, and
# with the agent the directory fedora (disk.img, fedora.macho, and
# fedora-gpu.macho with the fork's tree of gz2 and the DCP: GZ11c's L8).
# With --gz11 the directory has m1n1.macho, linux-gz11.macho,
# gz11-reference.ppm, gz20-reference.ppm, gz29-reference.ppm,
# linux-gz22.macho and deqp-vk.img.
set -euo pipefail

only=
if [ "${1:-}" = --gz11 ]; then
	only=gz11
	shift
fi
dir=${1:?give a directory}
agent=${2:-}
[ "$dir" != "/" ] || { echo "asahi-g1: refusing /" >&2; exit 1; }
mkdir -p "$dir"
dir=$(realpath "$dir")
[ -n "$dir" ] && [ -d "$dir" ] && [ "$dir" != "/" ] || exit 1
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

src=$("$here/asahi-m1n1.sh" "$dir/m1n1")
[ -n "$src" ] && [ -s "$src/build/m1n1.macho" ] || exit 1

# Card GZ11b: the userland of the cache beside this one, the stage gz11
# with it, and the reference picture.
gs3=$("$here/asahi-gs3.sh" "$(dirname "$dir")/asahi-gs3")
[ -n "$gs3" ] && [ -x "$gs3/mesa/root/bin/gz11-scene" ] && [ -x "$gs3/mesa/root/bin/gz20-scene" ] && [ -x "$gs3/mesa/root/bin/gz29-scene" ] || exit 1
linuxgz11=$("$here/asahi-linux.sh" "$dir/linux-gz11" "$src/build/m1n1.macho" gz11 "$gs3/mesa/root")
gz11ref=$("$here/asahi-gz11-reference.sh" "$dir/gz11-reference")
# Card GZ20: the reference of the proof scene of GS2, on the same kernel.
gz20ref=$("$here/asahi-gz11-reference.sh" "$dir/gz20-reference" gz20)
[ -n "$linuxgz11" ] && [ -s "$linuxgz11" ] && [ -n "$gz11ref" ] && [ -s "$gz11ref" ] || exit 1
[ -n "$gz20ref" ] && [ -s "$gz20ref" ] || exit 1
# Card GZ29: the reference of the Vulkan scene, on the host's lavapipe.
gz29ref=$("$here/asahi-gz29-reference.sh" "$dir/gz29-reference")
[ -n "$gz29ref" ] && [ -s "$gz29ref" ] || exit 1
# Card GZ28: the 16K fork kernel of the stage gz22 with the same userland,
# and the image of deqp-vk of the same cache, for the gate's sample of the
# Vulkan baseline.
linuxgz22=$("$here/asahi-linux.sh" "$dir/linux-gz22" "$src/build/m1n1.macho" gz22 "$gs3/mesa/root")
[ -n "$linuxgz22" ] && [ -s "$linuxgz22" ] && [ -s "$gs3/deqp/deqp-vk.img" ] || exit 1
inputs=$dir/inputs
mkdir -p "$inputs"
ln -sfn "$src/build/m1n1.macho" "$inputs/m1n1.macho"
ln -sfn "$linuxgz11" "$inputs/linux-gz11.macho"
ln -sfn "$gz11ref" "$inputs/gz11-reference.ppm"
ln -sfn "$gz20ref" "$inputs/gz20-reference.ppm"
ln -sfn "$gz29ref" "$inputs/gz29-reference.ppm"
ln -sfn "$linuxgz22" "$inputs/linux-gz22.macho"
ln -sfn "$gs3/deqp/deqp-vk.img" "$inputs/deqp-vk.img"
if [ "$only" = gz11 ]; then
	echo "$inputs"
	exit 0
fi

linux=$("$here/asahi-linux.sh" "$dir/linux" "$src/build/m1n1.macho" g1)
linux16k=$("$here/asahi-linux.sh" "$dir/linux16k" "$src/build/m1n1.macho" z5)
perf=$("$here/asahi-perf.sh" "$dir/perf")
linuxz6=$("$here/asahi-linux.sh" "$dir/linux-z6" "$src/build/m1n1.macho" z6 "$perf")
linuxz8=$("$here/asahi-linux.sh" "$dir/linuxz8" "$src/build/m1n1.macho" z8)
linuxz12=$("$here/asahi-linux.sh" "$dir/linux-z12" "$src/build/m1n1.macho" z12)
linuxz13=$("$here/asahi-linux.sh" "$dir/linux-z13" "$src/build/m1n1.macho" z13)
linuxz11=$("$here/asahi-linux.sh" "$dir/linux-z11" "$src/build/m1n1.macho" z11)
linuxz14=$("$here/asahi-linux.sh" "$dir/linux-z14" "$src/build/m1n1.macho" z14)
linuxz17=$("$here/asahi-linux.sh" "$dir/linux-z17" "$src/build/m1n1.macho" z17)
kvmguest=$("$here/asahi-kvm-guest.sh" "$dir/kvm-guest")
linuxz20=$("$here/asahi-linux.sh" "$dir/linux-z20" "$src/build/m1n1.macho" z20 "$kvmguest")
linuxz21=$("$here/asahi-linux.sh" "$dir/linux-z21" "$src/build/m1n1.macho" z21)
linuxz23=$("$here/asahi-linux.sh" "$dir/linux-z23" "$src/build/m1n1.macho" z23)
linuxz24=$("$here/asahi-linux.sh" "$dir/linux-z23" "$src/build/m1n1.macho" z24)
linuxz26=$("$here/asahi-linux.sh" "$dir/linux-z26" "$src/build/m1n1.macho" z26)
linuxgz2=$("$here/asahi-linux.sh" "$dir/linux-gz2" "$src/build/m1n1.macho" gz2)
uboot=$("$here/asahi-uboot.sh" "$dir/u-boot" "$src/build/m1n1.macho" "$(dirname "$linux16k")/t8103-j274.dtb")
fedora=
if [ -n "$agent" ]; then
	fedora=$("$here/asahi-fedora.sh" "$dir/fedora" "$src/build/m1n1.macho" "$(dirname "$linuxz12")/t8103-j274.dtb" "$dir/u-boot/u-boot-nodtb.bin.gz" "$agent" "$(dirname "$linuxgz2")/t8103-j274.dtb")
fi

ln -sfn "$src/proxyclient" "$inputs/proxyclient"
ln -sfn "$linux" "$inputs/linux.macho"
ln -sfn "$linux16k" "$inputs/linux16k.macho"
ln -sfn "$linuxz6" "$inputs/linux-z6.macho"
ln -sfn "$linuxz8" "$inputs/linuxz8.macho"
ln -sfn "$linuxz12" "$inputs/linux-z12.macho"
ln -sfn "$linuxz13" "$inputs/linux-z13.macho"
ln -sfn "$linuxz11" "$inputs/linux-z11.macho"
ln -sfn "$(dirname "$linuxz11")/root.img" "$inputs/root-z11.img"
ln -sfn "$linuxz14" "$inputs/linux-z14.macho"
ln -sfn "$linuxz17" "$inputs/linux-z17.macho"
ln -sfn "$linuxz20" "$inputs/linux-z20.macho"
ln -sfn "$linuxz21" "$inputs/linux-z21.macho"
ln -sfn "$linuxz23" "$inputs/linux-z23.macho"
ln -sfn "$linuxz24" "$inputs/linux-z24.macho"
ln -sfn "$linuxz26" "$inputs/linux-z26.macho"
ln -sfn "$linuxgz2" "$inputs/linux-gz2.macho"
ln -sfn "$uboot" "$inputs/uboot.macho"
if [ -n "$fedora" ]; then
	ln -sfn "$fedora" "$inputs/fedora"
fi
echo "$inputs"

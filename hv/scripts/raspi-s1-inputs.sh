#!/usr/bin/env bash
# The inputs of S1 of the Pi 4B (phase raspi, card RC1): the kernel and the
# device tree of raspberrypi/firmware, pinned by commit and sha256, and the
# tree that QEMU's raspi4b hands that kernel with the command line of the
# boot (RF8 loads it as it is), and the same tree with the console also on
# the framebuffer (`console=tty1`, card RC4); and for the Pi 3B (card RC10)
# the tree `bcm2710-rpi-3-b.dtb` and the tree that QEMU's raspi3b hands the
# same kernel. Nothing here is committed: the files go to
# the directory given, which is a cache.
#
# Usage: scripts/raspi-s1-inputs.sh <directory>
set -euo pipefail

dir=${1:?give a directory}
mkdir -p "$dir"
commit=46c2fa49622d28b4d48f2c536f9693831b824f8f
base=https://raw.githubusercontent.com/raspberrypi/firmware/$commit/boot
bootargs="console=ttyAMA0,115200 earlycon=pl011,mmio32,0xfe201000 ignore_loglevel"
bootargs_b1="console=ttyAMA0,115200 earlycon=pl011,mmio32,0x3f201000 ignore_loglevel"

fetch() {
	local name=$1 sum=$2
	if echo "$sum  $dir/$name" | sha256sum -c --status 2>/dev/null; then
		return
	fi
	curl -sSfL -o "$dir/$name.part" "$base/$name"
	if ! echo "$sum  $dir/$name.part" | sha256sum -c --status; then
		echo "raspi-s1: the sha256 of $name is not the pinned one" >&2
		rm -f -- "$dir/$name.part"
		exit 1
	fi
	mv -- "$dir/$name.part" "$dir/$name"
}

fetch kernel8.img 9ccb77e66f5645e495651c6328e6428f590592134bab6256427d20dcae4138fe
fetch bcm2711-rpi-4-b.dtb 9b572c00662cd3acab6a2b1ae5187bfb30faa78c3d3f0ded17e6910a5541d8fb
fetch bcm2710-rpi-3-b.dtb f8c5188a8e16ed64455491898fc9292f5a95e849e7e9909856c4198ff1b38a01
gzip -dc "$dir/kernel8.img" > "$dir/Image"
qemu-system-aarch64 -machine "raspi4b,dumpdtb=$dir/raspi4b.dtb" -kernel "$dir/Image" \
	-dtb "$dir/bcm2711-rpi-4-b.dtb" -append "$bootargs" -display none -serial null \
	> /dev/null 2>&1 || true
if [ ! -s "$dir/raspi4b.dtb" ]; then
	echo "raspi-s1: QEMU dumped no device tree" >&2
	exit 1
fi
qemu-system-aarch64 -machine "raspi3b,dumpdtb=$dir/raspi3b.dtb" -kernel "$dir/Image" \
	-dtb "$dir/bcm2710-rpi-3-b.dtb" -append "$bootargs_b1" -display none -serial null \
	> /dev/null 2>&1 || true
if [ ! -s "$dir/raspi3b.dtb" ]; then
	echo "raspi-s1: QEMU dumped no device tree of the raspi3b" >&2
	exit 1
fi
cp -- "$dir/raspi4b.dtb" "$dir/raspi4b-tty.dtb"
# tty1 first: the last console is the one that ends the early console, and
# the PL011 registers only when its driver binds.
fdtput -t s "$dir/raspi4b-tty.dtb" /chosen bootargs "console=tty1 $bootargs"
echo "$dir"

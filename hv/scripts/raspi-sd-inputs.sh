#!/usr/bin/env bash
# The inputs of S1 of the SD card (phase raspi, card RC2): Raspberry Pi OS
# Lite 64-bit, pinned by URL and sha256 and unpacked, the kernel and the
# device tree of its own boot partition, and the tree that QEMU's raspi4b
# hands that kernel with the command line of the boot (RF8 loads it as it
# is): the console on the PL011 and the root of the image's cmdline.txt,
# without its `resize` (the first boot's resize of the root partition),
# and the Bluetooth node disabled, and the image's own tree with the same
# edits for the VL805 (card RC5), and the tree that QEMU's raspi3b hands the
# same kernel with the image's `bcm2710-rpi-3-b.dtb` and the same edits for
# SDHOST on the Pi 3B (card RC11). Nothing here is committed: the files go to
# the directory given, which is a cache.
#
# Usage: scripts/raspi-sd-inputs.sh <directory>
set -euo pipefail

dir=${1:?give a directory}
mkdir -p "$dir"
name=2026-10-06-raspios-trixie-arm64-lite
url=https://downloads.raspberrypi.com/raspios_lite_arm64/images/raspios_lite_arm64-2026-10-06/$name.img.xz
sum=483db18a48da399b5b7022ffae9a07bc6d99daab30e593aedac09b69ff422843

if ! echo "$sum  $dir/$name.img.xz" | sha256sum -c --status 2>/dev/null; then
	curl -sSfL -o "$dir/$name.img.xz.part" "$url"
	if ! echo "$sum  $dir/$name.img.xz.part" | sha256sum -c --status; then
		echo "raspi-sd: the sha256 of $name.img.xz is not the pinned one" >&2
		rm -f -- "$dir/$name.img.xz.part"
		exit 1
	fi
	mv -- "$dir/$name.img.xz.part" "$dir/$name.img.xz"
	rm -f -- "$dir/$name.img"
fi
if [ ! -s "$dir/$name.img" ]; then
	xz -dkc "$dir/$name.img.xz" > "$dir/$name.img.part"
	mv -- "$dir/$name.img.part" "$dir/$name.img"
fi
image=$dir/$name.img
# The boot partition is the first of the MBR.
start=$(sfdisk -J "$image" | python3 -c 'import json,sys; print(json.load(sys.stdin)["partitiontable"]["partitions"][0]["start"])')
for file in kernel8.img bcm2711-rpi-4-b.dtb bcm2710-rpi-3-b.dtb cmdline.txt; do
	mcopy -o -i "$image@@$((start * 512))" "::$file" "$dir/$file"
done
root=$(tr ' ' '\n' < "$dir/cmdline.txt" | grep '^root=')
# In the base tree the PL011 is serial1, so its tty is ttyAMA1 (the
# firmware's disable-bt swap, RF6, makes it serial0 and ttyAMA0).
# The image waits at its first boot, with no time limit, for a user made
# through its wizard (userconfig.service, which Raspberry Pi Imager's
# userconf.txt answers); the command line masks that unit, and the image
# stays as it is.
bootargs="console=ttyAMA1,115200 earlycon=pl011,mmio32,0xfe201000 $root rootfstype=ext4 fsck.repair=yes rootwait ignore_loglevel systemd.mask=userconfig.service"
if gzip -t "$dir/kernel8.img" 2>/dev/null; then
	gzip -dc "$dir/kernel8.img" > "$dir/Image"
else
	cp -- "$dir/kernel8.img" "$dir/Image"
fi
rm -f -- "$dir/raspi4b.dtb"
qemu-system-aarch64 -machine "raspi4b,dumpdtb=$dir/raspi4b.dtb" -kernel "$dir/Image" \
	-dtb "$dir/bcm2711-rpi-4-b.dtb" -append "$bootargs" -display none -serial null \
	> /dev/null 2>&1 || true
if [ ! -s "$dir/raspi4b.dtb" ]; then
	echo "raspi-sd: QEMU dumped no device tree" >&2
	exit 1
fi
# The board has no radio. The Bluetooth child of the PL011 takes the port as
# a serdev and leaves no tty for a getty on the console; the tree that the
# test hands over disables it, as the firmware stage does (RF6, card RC3).
fdtput -t s "$dir/raspi4b.dtb" /soc/serial@7e201000/bluetooth status disabled
# The tree of S1 of the VL805 (card RC5): the image's own base tree, which
# keeps the PCIe host that QEMU's raspi4b deletes from its tree, with the
# memory and the command line that QEMU writes, `sysrq_always_enabled`, so
# that a SysRq typed on the USB keyboard reaches the kernel's log whatever
# the image's sysctl says, and the Bluetooth node disabled as above.
cp -- "$dir/bcm2711-rpi-4-b.dtb" "$dir/pi4b-usb.dtb.part"
fdtput -p -t x "$dir/pi4b-usb.dtb.part" /memory@0 reg 0 0 3c000000
fdtput -t s "$dir/pi4b-usb.dtb.part" /memory@0 device_type memory
fdtput -t s "$dir/pi4b-usb.dtb.part" /chosen bootargs "$bootargs sysrq_always_enabled"
fdtput -t s "$dir/pi4b-usb.dtb.part" /soc/serial@7e201000/bluetooth status disabled
mv -- "$dir/pi4b-usb.dtb.part" "$dir/pi4b-usb.dtb"
# The tree of S1 of the Pi 3B (card RC11): in the base tree of the Pi 3B the
# PL011 is serial1 too (serial0 is the mini UART), at the B1 base.
bootargs_b1="console=ttyAMA1,115200 earlycon=pl011,mmio32,0x3f201000 $root rootfstype=ext4 fsck.repair=yes rootwait ignore_loglevel systemd.mask=userconfig.service"
rm -f -- "$dir/raspi3b.dtb"
qemu-system-aarch64 -machine "raspi3b,dumpdtb=$dir/raspi3b.dtb" -kernel "$dir/Image" \
	-dtb "$dir/bcm2710-rpi-3-b.dtb" -append "$bootargs_b1" -display none -serial null \
	> /dev/null 2>&1 || true
if [ ! -s "$dir/raspi3b.dtb" ]; then
	echo "raspi-sd: QEMU dumped no device tree of the raspi3b" >&2
	exit 1
fi
fdtput -t s "$dir/raspi3b.dtb" /soc/serial@7e201000/bluetooth status disabled
echo "$dir"

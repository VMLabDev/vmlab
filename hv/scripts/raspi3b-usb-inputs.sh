#!/usr/bin/env bash
# The inputs of S1 of the DWC2 (phase raspi, card RC12): those of S1 of the
# SD card (scripts/raspi-sd-inputs.sh), and from the image's boot partition
# its tree of the Pi 3B and its initial RAM disk (`initramfs8`, which has
# busybox and klibc's ipconfig). The Pi 3B has no SD card yet (SDHOST is
# card RC11), so the test boots the image's kernel into that RAM disk with
# its shell on the console in place of /init. The tree is the one that
# QEMU's raspi3b hands the kernel with that command line, with the radio's
# Bluetooth child off (RU4) and the `local-mac-address` that the firmware
# writes into the LAN9514's network node (RF5), the MAC of the test.
# Nothing here is committed: the files go to the directory given, which is
# a cache.
#
# Usage: scripts/raspi3b-usb-inputs.sh <directory>
set -euo pipefail

dir=$(scripts/raspi-sd-inputs.sh "${1:?give a directory}")
[ -n "$dir" ] && [ -d "$dir" ] || exit 1
image=$(ls "$dir"/*-lite.img)
start=$(sfdisk -J "$image" | python3 -c 'import json,sys; print(json.load(sys.stdin)["partitiontable"]["partitions"][0]["start"])')
for file in bcm2710-rpi-3-b.dtb initramfs8; do
	mcopy -o -i "$image@@$((start * 512))" "::$file" "$dir/$file"
done
bootargs="console=ttyAMA1,115200 earlycon=pl011,mmio32,0x3f201000 ignore_loglevel rdinit=/bin/sh sysrq_always_enabled"
tree=$dir/raspi3b-usb.dtb
rm -f -- "$tree.part"
qemu-system-aarch64 -machine "raspi3b,dumpdtb=$tree.part" -kernel "$dir/Image" \
	-dtb "$dir/bcm2710-rpi-3-b.dtb" -append "$bootargs" -display none -serial null \
	> /dev/null 2>&1 || true
if [ ! -s "$tree.part" ]; then
	echo "raspi3b-usb: QEMU dumped no device tree of the raspi3b" >&2
	exit 1
fi
fdtput -t s "$tree.part" /soc/serial@7e201000/bluetooth status disabled
fdtput -t bx "$tree.part" /soc/usb@7e980000/usb1@1/ethernet@1 local-mac-address b8 27 eb 76 6d 01
mv -- "$tree.part" "$tree"
echo "$dir"

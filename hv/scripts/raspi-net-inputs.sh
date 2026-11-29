#!/usr/bin/env bash
# The inputs of S1 of the GENET (phase raspi, card RC6): those of S1 of the
# SD card (scripts/raspi-sd-inputs.sh), and a tree made from the one that
# QEMU's raspi4b hands the kernel with the GENET node put back. QEMU removes
# `/scb/ethernet@7d580000` because it has no GENET; the node goes back with
# the values of the image's own bcm2711-rpi-4-b.dtb, and with the
# `local-mac-address` that the firmware writes (RF5), the MAC of the test.
# The command line has the root shell of systemd's debug-shell on the
# console in place of its getty, which the test types at, and masks
# systemd-firstboot, whose wizard otherwise waits on the console for an
# answer and holds sysinit.target, and with it NetworkManager, back.
# Nothing here is committed: the files go to the directory given, which is
# a cache.
#
# Usage: scripts/raspi-net-inputs.sh <directory>
set -euo pipefail

dir=$(scripts/raspi-sd-inputs.sh "${1:?give a directory}")
[ -n "$dir" ] && [ -d "$dir" ] || exit 1
tree=$dir/raspi4b-net.dtb
cp -- "$dir/raspi4b.dtb" "$tree"
genet=/scb/ethernet@7d580000
mdio=$genet/mdio@e14
phy=$mdio/ethernet-phy@1
fdtput -c "$tree" "$genet" "$mdio" "$phy"
fdtput -t s "$tree" "$genet" compatible brcm,bcm2711-genet-v5
fdtput -t x "$tree" "$genet" reg 0 0x7d580000 0 0x10000
fdtput -t x "$tree" "$genet" '#address-cells' 1
fdtput -t x "$tree" "$genet" '#size-cells' 1
fdtput -t x "$tree" "$genet" interrupts 0 0x9d 4 0 0x9e 4
fdtput -t s "$tree" "$genet" status okay
fdtput -t s "$tree" "$genet" phy-mode rgmii-rxid
fdtput -t bx "$tree" "$genet" local-mac-address dc a6 32 76 6d 01
fdtput -t s "$tree" "$mdio" compatible brcm,genet-mdio-v5
fdtput -t x "$tree" "$mdio" reg 0xe14 8
fdtput -t s "$tree" "$mdio" reg-names mdio
fdtput -t x "$tree" "$mdio" '#address-cells' 1
fdtput -t x "$tree" "$mdio" '#size-cells' 0
fdtput -t x "$tree" "$phy" reg 1
fdtput -t x "$tree" "$phy" phandle 0x7f000001
fdtput -t x "$tree" "$genet" phy-handle 0x7f000001
fdtput -t s "$tree" /aliases ethernet0 "$genet"
root=$(tr ' ' '\n' < "$dir/cmdline.txt" | grep '^root=')
fdtput -t s "$tree" /chosen bootargs "console=ttyAMA1,115200 earlycon=pl011,mmio32,0xfe201000 $root rootfstype=ext4 fsck.repair=yes rootwait systemd.show_status=0 systemd.mask=systemd-firstboot.service systemd.mask=userconfig.service systemd.mask=serial-getty@ttyAMA1.service systemd.debug_shell=/dev/ttyAMA1"
echo "$dir"

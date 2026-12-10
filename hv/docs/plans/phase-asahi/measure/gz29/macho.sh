#!/bin/bash
# GZ29: fedora-gpu.macho for the manual check (GZ11's L8 and F16), made as
# hv/scripts/asahi-fedora.sh makes it, from the gate's m1n1 and U-Boot and
# the fork's tree of the stage gz11 (the tree of gz2 and gz22), with the
# DCP, its mailbox and its DART enabled, written to $GZ11C_WORK.
#   macho.sh <the gz11 build directory of asahi-linux.sh> <the gate's asahi-g1 cache>
set -eu
b=${GZ11C_WORK:-/home/vmlab/src/stc/b1922}
gz11=${1:?give the gz11 build directory}
cache=${2:?give the asahi-g1 cache}
[ -n "$b" ] && [ "$b" != / ] || exit 1
m1n1=$(ls "$cache"/m1n1/*/build/m1n1.macho | head -1)
uboot=$cache/u-boot/u-boot-nodtb.bin.gz
tree=$gz11/t8103-j274.dtb
for file in "$m1n1" "$uboot" "$tree"; do
	[ -s "$file" ] || { echo "macho: no $file" >&2; exit 1; }
done
out=$b/fedora-gpu.dtb
cp -- "$tree" "$out"
fdtput "$out" /soc/watchdog@23d2b0000 u-boot,noautostart
for node in /soc/dcp@231c00000 /soc/mbox@231c08000 /soc/iommu@23130c000; do
	fdtput -t s "$out" "$node" status okay
done
fdtput -t s "$out" /aliases dcp /soc/dcp@231c00000
{
	cat "$m1n1" "$out" "$uboot"
	printf 'chosen.asahi,efi-system-partition=%s\n' 6a1a3a2b-6f0e-4c55-9d53-1e7b0a5d1511
	printf 'chosen.vmlab,agent-uart=%s\n' /soc/serial@235208000
} > "$b/fedora-gpu.macho"
echo "$b/fedora-gpu.macho"

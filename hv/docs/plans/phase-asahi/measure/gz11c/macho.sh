#!/bin/bash
# GZ11c of hv/docs/plans/phase-asahi/GS1-GPU.md: the Mach-O that boots the
# pinned Fedora image with the fork's tree of the J274 in place of the
# upstream tree of fedora.macho. The upstream tree names the GPU
# `apple,agx-g13g` only and has no alias `gpu`, so Fedora's `asahi` does not
# bind and m1n1 fills in nothing (GZ11c F1). The fork's tree is that of the
# stages gz2 to gz22 of asahi-linux.sh (the GPU kept, the DCP disabled),
# given as $1. With $2 = dcp the DCP, its mailbox and its DART are enabled
# again and the alias `dcp` is put back, as the stages z24 to z30 have them,
# so that Fedora's `apple-dcp` drives the display. m1n1 and U-Boot are the
# hv-gate's builds, and the variables are those of fedora.macho.
#
#   macho.sh <t8103-j274.dtb of gz22> [dcp]   prints b1822/fork[-dcp].macho
set -eu
b=/home/vmlab/src/stc/b1822
c=${ASAHI_G1:-/var/build/cache/vmlab/stc/.ci-cache/asahi-g1}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
tree=${1:?give the tree of gz22}
variant=${2:-}
m1n1=$c/m1n1/m1n1-1.9.9/build/m1n1.macho
uboot=$(ls "$c"/u-boot/*/u-boot-nodtb.bin.gz "$c"/u-boot/u-boot-nodtb.bin.gz 2>/dev/null | head -n 1)
[ -f "$m1n1" ] && [ -f "$uboot" ] || { echo "no m1n1 or U-Boot in $c" >&2; exit 1; }
cmp -n "$(stat -c %s "$m1n1")" "$m1n1" "$c/fedora/fedora.macho" >/dev/null ||
	{ echo "fedora.macho does not start with $m1n1" >&2; exit 1; }
out=$b/fork${variant:+-$variant}
cp -- "$tree" "$out.dtb"
fdtput "$out.dtb" /soc/watchdog@23d2b0000 u-boot,noautostart
if [ "$variant" = dcp ]; then
	for node in /soc/dcp@231c00000 /soc/mbox@231c08000 /soc/iommu@23130c000; do
		fdtput -t s "$out.dtb" "$node" status okay
	done
	fdtput -t s "$out.dtb" /aliases dcp /soc/dcp@231c00000
fi
{
	cat "$m1n1" "$out.dtb" "$uboot"
	tail -c 300 "$c/fedora/fedora.macho" | grep -a -E '^chosen\.'
} > "$out.macho"
echo "$out.macho"

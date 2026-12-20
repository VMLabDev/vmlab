#!/usr/bin/env bash
# The stage 1 and stage 2 of MC6q (card #2840) for the model's test: the
# setup that lets a later build reach the J293 without a visit, as far as
# vmlab-hv's M1 machine can run it. Nothing here is committed: the builds
# and the disk go to the directory given.
#
# - page/: the page build of build.sh; its build/m1n1.bin is the stage 2.
# - stage1.macho: m1n1 v1.9.9 with CHAINLOADING=1 and the variable
#   `chainload=<uuid>;m1n1/boot.bin` (build.sh <dir> stage1 <uuid>).
# - disk.img: a GPT disk in blocks of 4096 bytes, as the M1's own, with one
#   FAT32 partition of 512 MiB whose partition UUID is <uuid>, holding the
#   stage 2 as m1n1/boot.bin. FAT32 needs 65525 clusters or more (a smaller
#   one reads as FAT16, and m1n1's FAT reader calls it corrupted), so the
#   clusters are of one block. The UUID is ours, made up for the test; on the
#   Mac the stage 1 names the Mac's own partition (M1N1-SETUP.md, MC6q).
#
# Usage: hv/scripts/m1n1-usb-path/chain-model.sh <directory>
# Prints the directory. Needs sfdisk, mkfs.fat and mcopy.
set -euo pipefail

dir=${1:?give a directory}
[ "$dir" != "/" ] || { echo "m1n1-usb-path: refusing /" >&2; exit 1; }
mkdir -p "$dir"
dir=$(realpath "$dir")
[ -n "$dir" ] && [ "$dir" != "/" ] || exit 1
here=$(cd "$(dirname "$0")" && pwd)
uuid=0b284000-2840-4284-8284-000000002840
block=4096
first=256
fat_bytes=$((512 << 20))

page=$("$here/build.sh" "$dir/page")
"$here/build.sh" "$dir/stage1" stage1 "$uuid" >/dev/null
cp -- "$dir/stage1/stage1.macho" "$dir/stage1.macho"

fat=$dir/esp.fat
rm -f -- "$fat" "$fat.part"
truncate -s "$fat_bytes" "$fat.part"
mkfs.fat -F 32 -S "$block" -s 1 -n VMLABBOOT "$fat.part" >/dev/null
mmd -i "$fat.part" ::/m1n1
mcopy -i "$fat.part" "$page/build/m1n1.bin" ::/m1n1/boot.bin
mv -- "$fat.part" "$fat"

disk=$dir/disk.img
fat_blocks=$((fat_bytes / block))
rm -f -- "$disk" "$disk.part"
truncate -s $(((first + fat_blocks + 256) * block)) "$disk.part"
sfdisk -q --sector-size "$block" "$disk.part" >&2 <<EOF
label: gpt
start=$first, size=$fat_blocks, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, uuid=$uuid, name="vmlab-boot"
EOF
dd if="$fat" of="$disk.part" bs="$block" seek="$first" conv=notrunc,sparse status=none
mv -- "$disk.part" "$disk"
echo "$dir"

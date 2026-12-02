#!/usr/bin/env bash
# OpenBSD on the Apple M1 machine (phase asahi, card Z22, P8 of
# hv/docs/plans/phase-asahi/DESIGN.md): the published arm64 release,
# unmodified, on a GPT disk of the ANS2, and the Mach-O that boots it
# through m1n1 and U-Boot. Nothing here is committed: the release files and
# the disk go to the directory given, which is a cache.
#
# The files are those of a real M1's install from the ESP: the release's
# EFI loader BOOTAA64.EFI and its installer kernel bsd.rd (with its
# ramdisk), each pinned by sha256 (the release's SHA256 file). The disk, in
# blocks of 4096 bytes as the M1's own, has one partition from block 256
# (1 MiB): an ESP of FAT32 with EFI/BOOT/BOOTAA64.EFI and bsd.rd as /bsd.
# U-Boot starts the loader as the removable-media path; the loader finds no
# OpenBSD disklabel on its disk and takes its kernel from the ESP (`esp0a`,
# `devboot` of the loader's efiboot.c), which is /bsd. What the installer
# of a Mac adds that is Apple's (the APFS stub, iBoot's boot policy, the
# vendor firmware) is absent (D1).
#
# The Mach-O is m1n1 (P7) with the given Linux tree and U-Boot (P7) as its
# payloads, and the variable `chosen.asahi,efi-system-partition`, the ESP's
# partition UUID, as the installer's stage 1 names it.
#
# Usage: hv/scripts/asahi-openbsd.sh <directory> <m1n1.macho> <t8103-j274.dtb> <u-boot-nodtb.bin.gz>
# Prints the directory, with disk.img (raw) and openbsd.macho in it.
set -euo pipefail

dir=${1:?give a directory}
m1n1=${2:?give the m1n1 Mach-O}
dtb=${3:?give the Linux tree of the J274}
uboot=${4:?give U-Boot gzipped}
[ "$dir" != "/" ] || { echo "asahi-openbsd: refusing /" >&2; exit 1; }
mkdir -p "$dir"
dir=$(realpath "$dir")
[ -n "$dir" ] && [ -d "$dir" ] && [ "$dir" != "/" ] || exit 1

release=8.0
url=https://cdn.openbsd.org/pub/OpenBSD/$release/arm64
files=(
	"BOOTAA64.EFI 620f98bfb82f5c4916ddfde0abfa48dc95b5cf108243e22659bcc1a91ca38d0c"
	"bsd.rd c22318dfd4ea2aa93227c00aff939486dcec9e230ff0bdb02adfcf97a8566efc"
)
esp_uuid=6a1a3a2b-6f0e-4c55-9d53-1e7b0a5d1516
esp_bytes=314572800
block=4096

for tool in curl mkfs.fat mcopy mmd sfdisk; do
	command -v "$tool" >/dev/null || { echo "asahi-openbsd: $tool is missing" >&2; exit 1; }
done

for entry in "${files[@]}"; do
	name=${entry% *}
	sum=${entry#* }
	file=$dir/$name
	[ -n "$file" ] || exit 1
	if ! echo "$sum  $file" | sha256sum -c --status 2>/dev/null; then
		curl -sSfL -o "$file.part" "$url/$name"
		if ! echo "$sum  $file.part" | sha256sum -c --status; then
			echo "asahi-openbsd: the sha256 of $name is not the pinned one" >&2
			rm -f -- "$file.part"
			exit 1
		fi
		mv -- "$file.part" "$file"
	fi
done

# The ESP: FAT32 in sectors of 4096 bytes.
esp=$dir/esp.fat
rm -f -- "$esp" "$esp.part"
truncate -s "$esp_bytes" "$esp.part"
mkfs.fat -F 32 -S "$block" -n EFI "$esp.part" >/dev/null
mmd -i "$esp.part" ::/EFI ::/EFI/BOOT
mcopy -i "$esp.part" "$dir/BOOTAA64.EFI" ::/EFI/BOOT/BOOTAA64.EFI
mcopy -i "$esp.part" "$dir/bsd.rd" ::/bsd
mv -- "$esp.part" "$esp"

# The disk.
esp_blocks=$((esp_bytes / block))
first=256
disk=$dir/disk.img
rm -f -- "$disk" "$disk.part"
truncate -s $(( (first + esp_blocks + 256) * block )) "$disk.part"
sfdisk -q --sector-size "$block" "$disk.part" >&2 <<EOF
label: gpt
start=$first, size=$esp_blocks, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, uuid=$esp_uuid, name="EFI"
EOF
dd if="$esp" of="$disk.part" bs="$block" seek="$first" conv=notrunc,sparse status=none
mv -- "$disk.part" "$disk"

out=$dir/openbsd.macho
{
	cat "$m1n1" "$dtb" "$uboot"
	printf 'chosen.asahi,efi-system-partition=%s\n' "$esp_uuid"
} > "$out.part"
mv -- "$out.part" "$out"
echo "$dir"

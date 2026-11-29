#!/usr/bin/env bash
# The SD card images of S1 of the firmware stage (phase raspi, card RC3)
# and of RO4 (card RC9): Raspberry Pi OS Lite 64-bit, Raspberry Pi OS with
# desktop 64-bit and Ubuntu Server for Pi, as published, pinned by URL and
# sha256, unpacked to raw images. Nothing here is committed: the files go to
# the directory given, which is a cache. The download is removed once it is
# unpacked: the sum it had is kept beside the image, and the raw images
# alone are some 14 GiB.
#
# Usage: scripts/raspi-images.sh <directory>
# Prints the directory, which holds raspios.img, raspios-desktop.img and
# ubuntu.img.
set -euo pipefail

dir=${1:?give a directory}
mkdir -p "$dir"

fetch() {
	local name=$1 url=$2 sum=$3
	if [ -s "$dir/$name.img" ] && [ -f "$dir/$name.sha256" ] && [ "$(cat "$dir/$name.sha256")" = "$sum" ]; then
		return
	fi
	if ! echo "$sum  $dir/$name.img.xz" | sha256sum -c --status 2>/dev/null; then
		curl -sSfL -o "$dir/$name.img.xz.part" "$url"
		if ! echo "$sum  $dir/$name.img.xz.part" | sha256sum -c --status; then
			echo "raspi-images: the sha256 of $url is not the pinned one" >&2
			rm -f -- "$dir/$name.img.xz.part"
			exit 1
		fi
		mv -- "$dir/$name.img.xz.part" "$dir/$name.img.xz"
	fi
	# Sparse: the zeros of the images take no space in the cache.
	xz -dc "$dir/$name.img.xz" | dd of="$dir/$name.img.part" bs=1M conv=sparse iflag=fullblock status=none
	mv -- "$dir/$name.img.part" "$dir/$name.img"
	echo "$sum" > "$dir/$name.sha256"
	rm -f -- "$dir/$name.img.xz"
}

fetch raspios \
	https://downloads.raspberrypi.com/raspios_lite_arm64/images/raspios_lite_arm64-2026-10-06/2026-10-06-raspios-trixie-arm64-lite.img.xz \
	483db18a48da399b5b7022ffae9a07bc6d99daab30e593aedac09b69ff422843
fetch raspios-desktop \
	https://downloads.raspberrypi.com/raspios_arm64/images/raspios_arm64-2026-10-06/2026-10-06-raspios-trixie-arm64.img.xz \
	976766570bee2aaf3047dd78649cfe82abb8fe9687b7f15030cd533ba4e9f7a9
fetch ubuntu \
	https://cdimage.ubuntu.com/releases/26.04.1/release/ubuntu-26.04.1-preinstalled-server-arm64+raspi.img.xz \
	d59ef9c6e85b906995501f166d00726ab80b59be7b65cdeac0fa31b996053e13
echo "$dir"

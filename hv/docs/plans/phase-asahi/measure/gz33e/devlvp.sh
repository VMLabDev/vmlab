#!/bin/bash
# GZ33e (#2224): the device tests named by $1 on lavapipe in a throwaway archlinux container (MD15), from b2224/dev (b2224-devbuild.sh), the source mounted read-only at its own path for the corpus files. Output in b2224/dev/lavapipe-<$2>.log.
set -eu
b=/home/vmlab/src/stc/b2224
[ -n "$b" ] && [ "$b" != / ] || exit 1
w=$b/dev
virgl=$(cat "$w/virgl.txt")
docker run --rm --device /dev/udmabuf -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" -e FILTER="$1" -e BIN="${3:-}" -e OUT="lavapipe-$2.log" \
	-v "$w:/w" -v "$virgl:/virgl:ro" -v "$b/src:$b/src:ro" \
	archlinux:latest bash -c 'set -eu
		pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader libepoxy libdrm mesa > /w/pacman.log
		pacman -Q vulkan-swrast mesa vulkan-icd-loader > /w/versions-lavapipe.txt
		status=0
		LD_LIBRARY_PATH=/virgl VMLAB_HV_TEST_REQUIRE_VULKAN=1 RUST_TEST_THREADS=1 \
			VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1) \
			/w/devices-tests${BIN:-} "$FILTER" --nocapture > "/w/$OUT" 2>&1 || status=$?
		echo "exit $status" >> "/w/$OUT"
		chown -R "$HOST_UID:$HOST_GID" /w'
tail -5 "$w/lavapipe-$2.log"

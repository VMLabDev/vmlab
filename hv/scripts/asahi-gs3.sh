#!/usr/bin/env bash
# The guest side of asahi GS3 kept in a cache (GP-i of
# hv/docs/plans/phase-asahi/GS1-GPU.md, card GZ22): the Mesa userland of
# scripts/asahi-mesa.sh, with the Vulkan driver and gs3-vk, and the image
# of the Vulkan tests of scripts/asahi-deqp-vk.sh, built into
# <cache>/<key>, where the key is a hash of the two scripts, the sources of
# the programs of asahi-mesa.sh (which hold the pins of Mesa and of
# VK-GL-CTS) and the container image. A changed pin or script builds into a
# new directory; an unchanged one finds its directory complete and builds
# nothing. Run as `.ci-cache/asahi-gs3` it sits beside the `asahi-g1` of
# `ci::hv-gate`.
#
#   hv/scripts/asahi-gs3.sh <cache>
#
# Prints the directory of the key, with `mesa/root` (the tree for the
# stage gz22 of scripts/asahi-linux.sh) and `deqp/deqp-vk.img`. Older keys
# are left for the owner of the cache to remove.
set -euo pipefail

cache=${1:-}
if [ -z "$cache" ] || [ "$cache" = "/" ]; then
	echo "usage: $0 <cache>" >&2
	exit 2
fi
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
[ -n "$here" ] && [ -d "$here" ] || exit 1
mkdir -p "$cache"
cache=$(cd "$cache" && pwd)
[ -n "$cache" ] && [ -d "$cache" ] && [ "$cache" != "/" ] || exit 1

image=${ASAHI_MESA_IMAGE:-debian:trixie}
key=$(
	{
		echo "$image"
		cat "$here/asahi-mesa.sh" "$here/asahi-deqp-vk.sh"
		find "$here/asahi-mesa" -type f | LC_ALL=C sort | xargs cat
	} | sha256sum | cut -c1-16
)
dir=$cache/$key
if [ ! -f "$dir/complete" ]; then
	mkdir -p "$dir"
	"$here/asahi-mesa.sh" "$dir/mesa" >/dev/null
	"$here/asahi-deqp-vk.sh" "$dir/deqp" >/dev/null
	[ -x "$dir/mesa/root/bin/gs3-vk" ] && [ -s "$dir/deqp/deqp-vk.img" ] || exit 1
	touch "$dir/complete"
fi
echo "$dir"

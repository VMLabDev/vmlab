#!/usr/bin/env bash
# The reference picture of asahi GZ29 (hv/docs/plans/phase-asahi/GS1-GPU.md,
# row GZ29, the known picture through Vulkan): the program
# asahi-mesa/gz29-scene.c, the same source as the guest's, built for the
# host and run with `--reference` on the host's Vulkan, Mesa's lavapipe, in
# an Ubuntu 24.04 container (the Mesa of the CI runner's software Vulkan,
# GZ13-REPORT.md, as asahi-gz11-reference.sh). By MD15 no software Vulkan
# is installed on the host; the container is given no device of the host.
#
#   hv/scripts/asahi-gz29-reference.sh <work-dir>
#
# Prints the path of the picture, <work-dir>/reference.ppm. The program's
# output, with the driver that names llvmpipe, is in <work-dir>/reference.log
# and the package versions in versions.txt.
set -euo pipefail

IMAGE=${ASAHI_GZ29_IMAGE:-ubuntu:24.04}

work=${1:-}
here=$(cd "$(dirname "$0")" && pwd)
if [ -z "$work" ] || [ "$work" = "/" ]; then
	echo "usage: $0 <work-dir>" >&2
	exit 2
fi
mkdir -p "$work"
work=$(cd "$work" && pwd)
[ -n "$work" ] && [ -d "$work" ] && [ "$work" != "/" ] || exit 1
[ -n "$here" ] && [ -d "$here" ] || exit 1
for file in gz29-scene.c gz29-scene.vert gz29-scene.frag gz29-scene.comp; do
	cp "$here/asahi-mesa/$file" "$work/$file"
done
rm -f -- "$work/reference.ppm"

docker run --rm --network host \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
export DEBIAN_FRONTEND=noninteractive
apt-get update -q >/w/apt.log 2>&1
apt-get install -y -q --no-install-recommends gcc libc6-dev libvulkan-dev \
	glslang-tools mesa-vulkan-drivers >>/w/apt.log 2>&1
dpkg-query -W mesa-vulkan-drivers libvulkan-dev glslang-tools >/w/versions.txt
for stage in vert frag comp; do
	glslangValidator -V --target-env vulkan1.1 --vn "gz29_scene_$stage" \
		-o "/w/gz29-scene.$stage.h" "/w/gz29-scene.$stage" >/dev/null
done
gcc -O2 -Wall -Werror -o /w/scene /w/gz29-scene.c -I/w -lvulkan
icd=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1)
[ -n "$icd" ] && [ -f "$icd" ] || { echo "no lavapipe ICD" >&2; exit 1; }
VK_DRIVER_FILES="$icd" MESA_SHADER_CACHE_DISABLE=true HOME=/tmp \
	/w/scene --reference /w/reference.ppm >/w/reference.log 2>&1 || { cat /w/reference.log >&2; exit 1; }
grep -q "gz29-scene: driver llvmpipe" /w/reference.log && grep -q "gz29-scene: done" /w/reference.log ||
	{ echo "the reference did not render on lavapipe" >&2; cat /w/reference.log >&2; exit 1; }
'
[ -s "$work/reference.ppm" ] || { echo "no reference picture" >&2; exit 1; }
echo "$work/reference.ppm"

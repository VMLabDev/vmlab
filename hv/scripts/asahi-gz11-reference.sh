#!/usr/bin/env bash
# The reference picture of asahi GZ11 (hv/docs/plans/phase-asahi/GS1-GPU.md,
# row GZ11): the program asahi-mesa/gz11-scene.c, the same source as the
# guest's, built for the host and run with `--reference` on the host's
# software Vulkan, Mesa's zink on lavapipe, in an Ubuntu 24.04 container
# (the Mesa of the CI runner's software Vulkan, GZ13-REPORT.md). The
# container is given no device of the host.
#
#   hv/scripts/asahi-gz11-reference.sh <work-dir>
#
# Prints the path of the picture, <work-dir>/reference.ppm. The program's
# output, with the GL_RENDERER that names zink and llvmpipe, is in
# <work-dir>/reference.log and the package versions in versions.txt.
set -euo pipefail

IMAGE=${ASAHI_GZ11_IMAGE:-ubuntu:24.04}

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
cp "$here/asahi-mesa/gz11-scene.c" "$work/gz11-scene.c"
rm -f -- "$work/reference.ppm"

docker run --rm --network host \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
export DEBIAN_FRONTEND=noninteractive
apt-get update -q >/w/apt.log 2>&1
apt-get install -y -q --no-install-recommends gcc libc6-dev pkgconf \
	libegl-dev libgles-dev libgbm-dev libdrm-dev \
	libegl-mesa0 libgl1-mesa-dri mesa-vulkan-drivers >>/w/apt.log 2>&1
dpkg-query -W libgl1-mesa-dri mesa-vulkan-drivers libegl-mesa0 >/w/versions.txt
mkdir -p /w/inc/drm-uapi
ln -sf /usr/include/libdrm/drm_fourcc.h /w/inc/drm-uapi/drm_fourcc.h
gcc -O2 -Wall -Werror -o /w/gz11-scene /w/gz11-scene.c -I/w/inc \
	$(pkg-config --cflags libdrm) -lEGL -lGLESv2 -lgbm
icd=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1)
[ -n "$icd" ] && [ -f "$icd" ] || { echo "no lavapipe ICD" >&2; exit 1; }
LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=zink VK_DRIVER_FILES="$icd" \
	MESA_SHADER_CACHE_DISABLE=true HOME=/tmp \
	/w/gz11-scene --reference /w/reference.ppm >/w/reference.log 2>&1
grep -q "GL_RENDERER zink.*llvmpipe" /w/reference.log ||
	{ echo "the reference did not render on zink over lavapipe" >&2; cat /w/reference.log >&2; exit 1; }
'
[ -s "$work/reference.ppm" ] || { echo "no reference picture" >&2; exit 1; }
echo "$work/reference.ppm"

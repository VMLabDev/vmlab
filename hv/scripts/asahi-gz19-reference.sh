#!/usr/bin/env bash
# The reference pictures of asahi GZ19 (hv/docs/plans/phase-asahi/GS1-GPU.md,
# row GZ19): the program asahi-mesa/gz19-gst.c, the same source as the
# guest's, built for the host and run with `--reference` on the host's
# software GL, Mesa's llvmpipe, in an Ubuntu 24.04 container. The
# container is given no device of the host.
#
#   hv/scripts/asahi-gz19-reference.sh <work-dir>
#
# Prints the work folder, which holds gs.ppm and tess.ppm. The program's
# output, with the GL_RENDERER that names llvmpipe, is in
# <work-dir>/reference.log and the package versions in versions.txt.
set -euo pipefail

IMAGE=${ASAHI_GZ19_IMAGE:-ubuntu:24.04}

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
cp "$here/asahi-mesa/gz19-gst.c" "$work/gz19-gst.c"
rm -f -- "$work/gs.ppm" "$work/tess.ppm"

docker run --rm --network host \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
export DEBIAN_FRONTEND=noninteractive
apt-get update -q >/w/apt.log 2>&1
apt-get install -y -q --no-install-recommends gcc libc6-dev \
	libegl-dev libgles-dev libegl-mesa0 libgl1-mesa-dri >>/w/apt.log 2>&1
dpkg-query -W libgl1-mesa-dri libegl-mesa0 >/w/versions.txt
gcc -O2 -Wall -Werror -o /w/gz19-gst /w/gz19-gst.c -lEGL -lGLESv2
LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe MESA_SHADER_CACHE_DISABLE=true HOME=/tmp \
	/w/gz19-gst --reference /w >/w/reference.log 2>&1 ||
	{ cat /w/reference.log >&2; exit 1; }
grep -q "GL_RENDERER llvmpipe" /w/reference.log ||
	{ echo "the reference did not render on llvmpipe" >&2; cat /w/reference.log >&2; exit 1; }
'
[ -s "$work/gs.ppm" ] && [ -s "$work/tess.ppm" ] || { echo "no reference picture" >&2; exit 1; }
echo "$work"

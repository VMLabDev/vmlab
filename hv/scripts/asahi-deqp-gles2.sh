#!/usr/bin/env bash
# The GLES 2 shader tests of asahi GZ8b (row GZ8 of
# hv/docs/plans/phase-asahi/GS1-GPU.md, its seam): `deqp-gles2` of
# VK-GL-CTS at the pin of GZ8's corpus (the tag opengl-es-cts-3.2.14.1,
# commit 067e8832, the pin of hv/scripts/agx-deqp.sh) cross-built for
# aarch64 for the surfaceless platform of EGL, with its data, as an ext4
# image that the guest mounts from the NVMe namespace of the machine
# (`/dev/nvme0n1`, no partition), as asahi-deqp-vk.sh's image is.
#
#   hv/scripts/asahi-deqp-gles2.sh <work-dir>
#
# Prints the path of the image. Its root holds /deqp-gles2/deqp-gles2, the
# data beside it (/deqp-gles2/gles2), /deqp-gles2/lib with the libraries
# of the program that are neither glibc nor GL (glibc and Mesa's libEGL.so.1
# and libGLESv2.so.2 come from the initramfs of hv/scripts/asahi-mesa.sh;
# the program is linked against the GL stubs of the distribution, which
# have the same sonames), /caselists with the cases of
# dEQP-GLES2.functional.shaders of the must-pass list `gles2-main` in
# files of at most 200 cases (`<nnn>.txt`, in the list's order, and
# `groups.txt`, the case count of each group of the shaders), and
# /run-gles2.sh, the runner that the guest calls with the numbers of the
# files (hv/scripts/asahi-deqp-gles2/run-gles2.sh, ours). Everything runs
# in a Debian container (docker) with the arm64 cross compiler, as
# asahi-mesa.sh's build does; the container is given no device of the
# host. Nothing of the tests enters the repo.
set -euo pipefail

CTS_TAG=opengl-es-cts-3.2.14.1
CTS_COMMIT=067e8832
IMAGE=${ASAHI_MESA_IMAGE:-debian:trixie}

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
cp "$here/asahi-deqp-gles2/run-gles2.sh" "$work/run-gles2.sh"

docker run --rm --network host \
	-e CTS_TAG="$CTS_TAG" -e CTS_COMMIT="$CTS_COMMIT" \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
export DEBIAN_FRONTEND=noninteractive
dpkg --add-architecture arm64
apt-get update -q >/w/apt.log 2>&1
apt-get install -y -q --no-install-recommends \
	build-essential crossbuild-essential-arm64 ca-certificates git curl \
	cmake ninja-build python3 python3-lxml pkgconf e2fsprogs \
	libegl-dev:arm64 libgles-dev:arm64 >>/w/apt.log 2>&1
if [ ! -d /w/cts ]; then
	git clone -q --depth 1 --branch "$CTS_TAG" \
		https://github.com/KhronosGroup/VK-GL-CTS.git /w/cts
fi
case "$(git -c safe.directory=/w/cts -C /w/cts rev-parse HEAD)" in
"$CTS_COMMIT"*) ;;
*) echo "VK-GL-CTS is not at $CTS_COMMIT" >&2; exit 1 ;;
esac
git config --global --add safe.directory "*"
if [ ! -f /w/cts-fetched ]; then
	(cd /w/cts && python3 external/fetch_sources.py >/w/cts-fetch.log 2>&1)
	touch /w/cts-fetched
fi
lib=/usr/lib/aarch64-linux-gnu
if [ ! -f /w/cts-build/build.ninja ]; then
	rm -rf /w/cts-build
	PKG_CONFIG_LIBDIR=$lib/pkgconfig:/usr/share/pkgconfig \
	cmake -S /w/cts -B /w/cts-build -G Ninja -DCMAKE_BUILD_TYPE=Release \
		-DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=aarch64 \
		-DCMAKE_C_COMPILER=aarch64-linux-gnu-gcc \
		-DCMAKE_CXX_COMPILER=aarch64-linux-gnu-g++ \
		-DCMAKE_FIND_ROOT_PATH=/usr/aarch64-linux-gnu \
		-DCMAKE_FIND_ROOT_PATH_MODE_PROGRAM=NEVER \
		-DCMAKE_FIND_ROOT_PATH_MODE_LIBRARY=ONLY \
		-DCMAKE_FIND_ROOT_PATH_MODE_INCLUDE=ONLY \
		-DCMAKE_FIND_ROOT_PATH_MODE_PACKAGE=ONLY \
		-DGLES2_LIBRARIES=$lib/libGLESv2.so -DGLES3_LIBRARIES=$lib/libGLESv2.so \
		-DGLES2_INCLUDE_PATH=/usr/include -DGLES3_INCLUDE_PATH=/usr/include \
		-DDEQP_TARGET=surfaceless \
		>/w/cts-cmake.log 2>&1
fi
ninja -C /w/cts-build -j 8 deqp-gles2 >/w/cts-ninja.log 2>&1
out=/w/cts-build/modules/gles2
rm -rf /w/root
mkdir -p /w/root/deqp-gles2/lib /w/root/caselists
cp "$out/deqp-gles2" /w/root/deqp-gles2/deqp-gles2
aarch64-linux-gnu-strip --strip-unneeded /w/root/deqp-gles2/deqp-gles2
cp -a "$out/gles2" /w/root/deqp-gles2/gles2
# The libraries of the program that are neither glibc nor GL, from the
# distribution. The guest gives Mesa for libEGL.so.1 and libGLESv2.so.2.
for name in $(aarch64-linux-gnu-readelf -d /w/root/deqp-gles2/deqp-gles2 | sed -n "s/.*(NEEDED).*\[\(.*\)\]/\1/p"); do
	case "$name" in
	libc.so.* | libm.so.* | libdl.so.* | libpthread.so.* | librt.so.* | ld-linux-*) continue ;;
	libEGL.so.* | libGLESv2.so.* | libGLESv3.so.*) continue ;;
	esac
	src=""
	for d in /usr/aarch64-linux-gnu/lib $lib /lib/aarch64-linux-gnu; do
		if [ -e "$d/$name" ]; then src="$d/$name"; break; fi
	done
	[ -n "$src" ] || { echo "no $name for deqp-gles2" >&2; exit 1; }
	cp "$(realpath "$src")" "/w/root/deqp-gles2/lib/$name"
done
# The cases of the shader groups of the must-pass list, in files of 200.
mustpass=/w/cts/external/openglcts/data/gl_cts/data/mustpass/gles/aosp_mustpass/main/gles2-main.txt
grep "^dEQP-GLES2\.functional\.shaders\." "$mustpass" >/w/shaders.txt
[ -s /w/shaders.txt ] || { echo "no shader cases in $mustpass" >&2; exit 1; }
split -l 200 -d -a 3 --additional-suffix=.txt /w/shaders.txt /w/root/caselists/
cut -d. -f4 /w/shaders.txt | uniq -c | awk "{ print \$2, \$1 }" >/w/root/caselists/groups.txt
cp /w/run-gles2.sh /w/root/run-gles2.sh
chmod 755 /w/root/run-gles2.sh
# The image: ext4 in blocks of 4096 bytes, the logical block of the ANS2
# (card Z11), with a quarter more room than the files take.
kib=$(du -sk /w/root | cut -f1)
rm -f /w/deqp-gles2.img
mke2fs -q -F -t ext4 -b 4096 -L deqp-gles2 -E root_owner=0:0 -d /w/root \
	/w/deqp-gles2.img "$((kib + kib / 4 + 16384))k"
du -sh /w/root/deqp-gles2/deqp-gles2 /w/root/deqp-gles2/gles2 /w/root/deqp-gles2/lib /w/root/caselists /w/deqp-gles2.img >/w/sizes.txt
'
echo "$work/deqp-gles2.img"

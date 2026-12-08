#!/usr/bin/env bash
# GZ21 of hv/docs/plans/phase-asahi/GS1-GPU.md (GU14, GD22): Mesa's Vulkan
# driver for the AGX (src/asahi/vulkan) at the pin of GW2, built for the
# host beside Mesa's asahi drm-shim, and deqp-vk of VK-GL-CTS at the pin of
# GW8 for the surfaceless target.
#
#   build.sh <work-dir>
#
# Everything runs in an archlinux container (docker), as hv/scripts/agx-deqp.sh
# does for the GL driver. The container is given no device of the host.
# The surfaceless target of the CTS asks for GLES libraries at configure
# time, which libglvnd gives: deqp-vk uses none of them. Nothing of Mesa or
# of the CTS enters the repo. JOBS sets the build width.
set -eu

MESA_TAG=mesa-26.3.1
MESA_COMMIT=fec8830e
CTS_TAG=opengl-es-cts-3.2.14.1
CTS_COMMIT=067e8832
IMAGE=${GZ21_IMAGE:-archlinux:latest}
JOBS=${JOBS:-16}

work=${1:-}
if [ -z "$work" ] || [ "$work" = "/" ]; then
	echo "usage: $0 <work-dir>" >&2
	exit 2
fi
mkdir -p "$work"
work=$(cd "$work" && pwd)
[ -n "$work" ] && [ -d "$work" ] && [ "$work" != "/" ] || exit 1

docker run --rm --network host --name "gz21-build-$$" \
	-e MESA_TAG="$MESA_TAG" -e MESA_COMMIT="$MESA_COMMIT" \
	-e CTS_TAG="$CTS_TAG" -e CTS_COMMIT="$CTS_COMMIT" -e JOBS="$JOBS" \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
pacman -Syu --noconfirm --needed >/w/pacman-build.log 2>&1 \
	base-devel git meson ninja cmake python-mako python-yaml \
	python-packaging python-ply llvm clang libclc spirv-llvm-translator \
	spirv-tools spirv-headers libdrm glslang zstd expat libpng zlib \
	vulkan-icd-loader vulkan-headers libglvnd
pacman -Q llvm clang glslang spirv-tools vulkan-icd-loader gcc >/w/versions-build.txt
git config --global --add safe.directory "*"
if [ ! -d /w/mesa ]; then
	git clone -q --depth 1 --branch "$MESA_TAG" \
		https://gitlab.freedesktop.org/mesa/mesa.git /w/mesa
fi
case "$(git -C /w/mesa rev-parse HEAD)" in
"$MESA_COMMIT"*) ;;
*) echo "mesa is not at $MESA_COMMIT" >&2; exit 1 ;;
esac
if [ ! -f /w/inst/lib/libvulkan_asahi.so ]; then
	rm -rf /w/build-vk
	meson setup /w/build-vk /w/mesa --buildtype=debugoptimized \
		--prefix=/w/inst --libdir=lib \
		-Dplatforms= -Dglx=disabled -Degl=disabled -Dgbm=disabled \
		-Dopengl=false -Dgles1=disabled -Dgles2=disabled -Dglvnd=disabled \
		-Dgallium-drivers= -Dvulkan-drivers=asahi -Dtools=drm-shim \
		-Dvalgrind=disabled -Dlibunwind=disabled -Dlmsensors=disabled \
		-Dxmlconfig=disabled -Dzstd=disabled -Dllvm=enabled \
		-Dmesa-clc=enabled >/w/meson-vk.log 2>&1
	ninja -j "$JOBS" -C /w/build-vk install >/w/ninja-vk.log 2>&1
fi
if [ ! -d /w/cts ]; then
	git clone -q --depth 1 --branch "$CTS_TAG" \
		https://github.com/KhronosGroup/VK-GL-CTS.git /w/cts
fi
case "$(git -C /w/cts rev-parse HEAD)" in
"$CTS_COMMIT"*) ;;
*) echo "VK-GL-CTS is not at $CTS_COMMIT" >&2; exit 1 ;;
esac
if [ ! -x /w/cts-build/external/vulkancts/modules/vulkan/deqp-vk ]; then
	(cd /w/cts && python3 external/fetch_sources.py >/w/cts-fetch.log 2>&1)
	cmake -S /w/cts -B /w/cts-build -G Ninja -DCMAKE_BUILD_TYPE=Release \
		-DDEQP_TARGET=surfaceless >/w/cts-cmake.log 2>&1
	ninja -j "$JOBS" -C /w/cts-build deqp-vk >/w/cts-ninja.log 2>&1
fi
echo built
'

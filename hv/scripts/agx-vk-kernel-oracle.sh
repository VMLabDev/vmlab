#!/usr/bin/env bash
# The kernel sampling corpus of asahi #1843 (R2 of GZ23-REPORT.md), by the
# harness of GD22: Mesa's Vulkan driver for the AGX (honeykrisp) at the pin
# of GW2, built for the host beside Mesa's asahi drm-shim, makes a compute
# pipeline for each sampling kernel of agx-oracle/vkc/ and records the
# copies of vkCmdCopyImageToBuffer, which it runs as its own read-back
# kernel (agx-oracle/vk_kernel.c). With AGX_MESA_DEBUG=shaders,internal its
# compiler prints each program, the driver's internal ones too, which
# agx-oracle/vk_split.py cuts into the corpus that the translator's harness
# reads (hv/crates/vmlab-hv-agx/tests/vk_kernel.rs). A second copy of the
# same format class reuses the driver's cached pipeline and prints nothing.
#
#   hv/scripts/agx-vk-kernel-oracle.sh <work-dir> [<corpus-out>]
#
# The work directory may be agx-vk-oracle.sh's: its Mesa build is kept.
# Everything runs in an archlinux container (docker) that is given no
# device of the host: no GPU is opened and no software Vulkan runs (MD15).
# Nothing of Mesa enters the repo but the corpus. JOBS sets the build width.
set -eu

MESA_TAG=mesa-26.3.1
MESA_COMMIT=fec8830e
IMAGE=${AGX_ORACLE_IMAGE:-archlinux:latest}
JOBS=${JOBS:-8}

work=${1:-}
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
out=${2:-$repo/hv/crates/vmlab-hv-agx/tests/corpus/vk_kernel.jsonl}

if [ -z "$work" ] || [ "$work" = "/" ]; then
	echo "usage: $0 <work-dir> [<corpus-out>]" >&2
	exit 2
fi
if [ -z "$out" ] || [ "$out" = "/" ]; then
	echo "refusing an empty corpus path" >&2
	exit 2
fi
mkdir -p "$work"
work=$(cd "$work" && pwd)
[ -n "$work" ] && [ -d "$work" ] && [ "$work" != "/" ] || exit 1
[ -n "$here" ] && [ -d "$here" ] || exit 1
rm -rf "$work/vkc"
cp -r "$here/agx-oracle/vkc" "$work/vkc"
cp "$here/agx-oracle/vk_kernel.c" "$here/agx-oracle/vk_split.py" "$work/"

docker run --rm --network host \
	-e MESA_TAG="$MESA_TAG" -e MESA_COMMIT="$MESA_COMMIT" -e JOBS="$JOBS" \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
pacman -Syu --noconfirm --needed >/w/pacman.log 2>&1 \
	base-devel git meson ninja python python-mako python-yaml \
	python-packaging python-ply llvm clang libclc spirv-llvm-translator \
	spirv-tools spirv-headers libdrm glslang zstd expat zlib \
	vulkan-icd-loader vulkan-headers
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
rm -rf /w/spvc
mkdir -p /w/spvc
: >/w/spvc/log
set --
for f in /w/vkc/*.comp; do
	n=$(basename "$f" .comp)
	glslangValidator -V --target-env vulkan1.3 -o "/w/spvc/$n.spv" "$f" >>/w/spvc/log
	set -- "$@" "$n" "/w/spvc/$n.spv"
done
cc -O1 -o /w/vk_kernel /w/vk_kernel.c -lvulkan
icd=$(ls /w/inst/share/vulkan/icd.d/asahi_icd.*.json)
LD_PRELOAD=/w/inst/lib/libasahi_noop_drm_shim.so VK_DRIVER_FILES="$icd" \
	AGX_MESA_DEBUG=shaders,internal MESA_SHADER_CACHE_DISABLE=true \
	/w/vk_kernel "$@" copy >/w/vk_kernel.out 2>&1
python3 /w/vk_split.py /w/vk_kernel.out /w/vkc /w/vk_kernel.jsonl compute
'
mkdir -p "$(dirname "$out")"
cp "$work/vk_kernel.jsonl" "$out"
echo "corpus: $out ($(wc -l <"$out") programs)"

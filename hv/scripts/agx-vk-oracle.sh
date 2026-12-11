#!/usr/bin/env bash
# The harness of GD22 for asahi GZ23 (hv/docs/plans/phase-asahi/GS1-GPU.md):
# Mesa's Vulkan driver for the AGX (honeykrisp) at the pin of GW2, built for
# the host beside Mesa's asahi drm-shim, makes a graphics pipeline for each
# sampling fragment shader of agx-oracle/vk/ (agx-oracle/vk_sample.c). With
# AGX_MESA_DEBUG=shaders its compiler prints each program, which
# agx-oracle/vk_split.py cuts into the corpus that the translator's harness
# reads (hv/crates/vmlab-hv-agx/tests/vk_sample.rs).
#
#   hv/scripts/agx-vk-oracle.sh <work-dir> [<corpus-out>]
#
# SHADERS names the folder of agx-oracle/ that holds the fragment shaders:
# vk (the default, GZ23 and GZ24), vk-sparse (GZ27b, whose corpus is
# tests/corpus/vk_sparse.jsonl) or vk-sg (GZ28x, tests/corpus/vk_sg.jsonl,
# whose vs_*.vert are vertex shaders).
#
# Everything runs in an archlinux container (docker) that is given no
# device of the host: no GPU is opened and no software Vulkan runs (MD15).
# Nothing of Mesa enters the repo but the corpus. JOBS sets the build width.
set -eu

MESA_TAG=mesa-26.3.1
MESA_COMMIT=fec8830e
IMAGE=${AGX_ORACLE_IMAGE:-archlinux:latest}
JOBS=${JOBS:-8}
SHADERS=${SHADERS:-vk}

work=${1:-}
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
case "$SHADERS" in
vk) corpus=vk_sample.jsonl ;;
vk-sparse) corpus=vk_sparse.jsonl ;;
vk-sg) corpus=vk_sg.jsonl ;;
*)
	echo "SHADERS is vk, vk-sparse or vk-sg" >&2
	exit 2
	;;
esac
out=${2:-$repo/hv/crates/vmlab-hv-agx/tests/corpus/$corpus}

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
rm -rf "$work/vk"
cp -r "$here/agx-oracle/$SHADERS" "$work/vk"
cp "$here/agx-oracle/vk/quad.vert" "$work/vk/quad.vert"
cp "$here/agx-oracle/vk_sample.c" "$here/agx-oracle/vk_split.py" "$work/"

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
rm -rf /w/spv
mkdir -p /w/spv
glslangValidator -V --target-env vulkan1.3 -o /w/spv/quad.vert.spv /w/vk/quad.vert >/w/spv/log
set --
for f in /w/vk/*.frag; do
	n=$(basename "$f" .frag)
	glslangValidator -V --target-env vulkan1.3 -o "/w/spv/$n.spv" "$f" >>/w/spv/log
	set -- "$@" "$n" "/w/spv/$n.spv"
done
for f in /w/vk/vs_*.vert; do
	[ -e "$f" ] || continue
	n=$(basename "$f" .vert)
	glslangValidator -V --target-env vulkan1.3 -o "/w/spv/$n.spv" "$f" >>/w/spv/log
	set -- "$@" "$n" "/w/spv/$n.spv"
done
cc -O1 -o /w/vk_sample /w/vk_sample.c -lvulkan
icd=$(ls /w/inst/share/vulkan/icd.d/asahi_icd.*.json)
LD_PRELOAD=/w/inst/lib/libasahi_noop_drm_shim.so VK_DRIVER_FILES="$icd" \
	AGX_MESA_DEBUG=shaders MESA_SHADER_CACHE_DISABLE=true \
	/w/vk_sample /w/spv/quad.vert.spv "$@" >/w/vk_sample.out 2>&1
python3 /w/vk_split.py /w/vk_sample.out /w/vk /w/vk_sample.jsonl
'
mkdir -p "$(dirname "$out")"
cp "$work/vk_sample.jsonl" "$out"
echo "corpus: $out ($(wc -l <"$out") programs)"

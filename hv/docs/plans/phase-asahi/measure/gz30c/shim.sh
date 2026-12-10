#!/usr/bin/env bash
# GZ30c of hv/docs/plans/phase-asahi/GS1-GPU.md (GU15 for zink, L3 of
# GZ30-REPORT.md): the programs that zink's GLES 2 shaders make Mesa's
# Vulkan driver for the AGX write, in the harness of GZ8
# (hv/scripts/agx-deqp.sh): deqp-gles2 on Mesa's asahi drm-shim with
# AGX_MESA_DEBUG=shaders, for the cases of dEQP-GLES2.functional.shaders of
# the must-pass list, once through zink (MESA_LOADER_DRIVER_OVERRIDE=zink
# on the Vulkan driver) and once on the GL driver, for the count beside it.
#
#   shim.sh <work-dir> <source-dir> [gl|zink ...]
#
# <source-dir> holds shimrun.py, count.py of measure/gz21 and fence-shim.c
# of hv/scripts/agx-oracle. <work-dir> may hold a clone of Mesa at the pin
# (mesa/) and of VK-GL-CTS with its fetched sources (cts/); what is missing
# is cloned. Everything runs in an archlinux container (docker) that is
# given no device of the host: no GPU is opened and no software Vulkan runs
# on helios (MD15). The drm-shim executes nothing, so the pass rate means
# nothing; only the programs are kept, as counts (count.py) and corpora.
# JOBS sets the width.
set -eu

MESA_TAG=mesa-26.3.1
MESA_COMMIT=fec8830e
CTS_TAG=opengl-es-cts-3.2.14.1
CTS_COMMIT=067e8832
IMAGE=${GZ30C_IMAGE:-archlinux:latest}

work=${1:?give the work directory}
src=${2:?give the directory of shimrun.py, count.py and fence-shim.c}
shift 2
[ "$work" != / ] && [ -n "$work" ] || exit 1
mkdir -p "$work"
work=$(realpath "$work")
src=$(realpath "$src")
[ -n "$work" ] && [ -d "$work" ] && [ "$work" != / ] || exit 1
[ -n "$src" ] && [ -d "$src" ] && [ "$src" != / ] || exit 1
JOBS=${JOBS:-16}
drivers=${*:-zink gl}

mkdir -p "$work/shim"
cp "$src/shimrun.py" "$src/count.py" "$src/fence-shim.c" "$work/shim/"

docker run --rm --network host --name "gz30c-shim-$$" \
	-e MESA_TAG="$MESA_TAG" -e MESA_COMMIT="$MESA_COMMIT" \
	-e CTS_TAG="$CTS_TAG" -e CTS_COMMIT="$CTS_COMMIT" \
	-e JOBS="$JOBS" -e DRIVERS="$drivers" \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
pacman -Syu --noconfirm --needed >/w/pacman.log 2>&1 \
	base-devel git meson ninja cmake python python-mako python-yaml \
	python-packaging python-ply llvm clang libclc spirv-llvm-translator \
	spirv-tools spirv-headers libdrm glslang zstd expat libpng zlib \
	vulkan-icd-loader vulkan-headers
pacman -Q llvm clang glslang spirv-tools vulkan-icd-loader libdrm gcc >/w/versions.txt
git config --global --add safe.directory "*"
if [ ! -d /w/mesa ]; then
	git clone -q --depth 1 --branch "$MESA_TAG" \
		https://gitlab.freedesktop.org/mesa/mesa.git /w/mesa
fi
case "$(git -C /w/mesa rev-parse HEAD)" in
"$MESA_COMMIT"*) ;;
*) echo "mesa is not at $MESA_COMMIT" >&2; exit 1 ;;
esac
if [ ! -f /w/inst/lib/libvulkan_asahi.so ] || [ ! -f /w/inst/lib/libEGL.so.1 ]; then
	rm -rf /w/build
	meson setup /w/build /w/mesa --buildtype=debugoptimized \
		--prefix=/w/inst --libdir=lib \
		-Dplatforms= -Dglx=disabled -Degl=enabled -Dgbm=disabled \
		-Dopengl=true -Dgles1=disabled -Dgles2=enabled -Dglvnd=disabled \
		-Dgallium-drivers=asahi,zink -Dvulkan-drivers=asahi -Dtools=drm-shim \
		-Dvalgrind=disabled -Dlibunwind=disabled -Dlmsensors=disabled \
		-Dxmlconfig=disabled -Dzstd=disabled -Dllvm=enabled \
		-Dmesa-clc=enabled >/w/meson.log 2>&1
	ninja -j "$JOBS" -C /w/build install >/w/ninja.log 2>&1
fi
if [ ! -d /w/cts ]; then
	git clone -q --depth 1 --branch "$CTS_TAG" \
		https://github.com/KhronosGroup/VK-GL-CTS.git /w/cts
	(cd /w/cts && python3 external/fetch_sources.py >/w/cts-fetch.log 2>&1)
fi
case "$(git -C /w/cts rev-parse HEAD)" in
"$CTS_COMMIT"*) ;;
*) echo "VK-GL-CTS is not at $CTS_COMMIT" >&2; exit 1 ;;
esac
deqp=/w/cts-build/modules/gles2/deqp-gles2
if [ ! -x "$deqp" ]; then
	cmake -S /w/cts -B /w/cts-build -G Ninja -DCMAKE_BUILD_TYPE=Release \
		-DDEQP_TARGET=surfaceless -DCMAKE_PREFIX_PATH=/w/inst \
		-DCMAKE_C_FLAGS=-I/w/inst/include -DCMAKE_CXX_FLAGS=-I/w/inst/include \
		"-DCMAKE_EXE_LINKER_FLAGS=-L/w/inst/lib -Wl,-rpath-link,/w/inst/lib" \
		>/w/cts-cmake.log 2>&1
	ninja -j "$JOBS" -C /w/cts-build deqp-gles2 >/w/cts-ninja.log 2>&1
fi
cc -shared -fPIC -O2 -o /w/shim/fence-shim.so /w/shim/fence-shim.c
# The list alone: src/ beside it holds the lists of the cases left out.
mkdir -p /w/shim/mustpass
cp /w/cts/external/openglcts/data/gl_cts/data/mustpass/gles/aosp_mustpass/main/gles2-main.txt /w/shim/mustpass/
mustpass=/w/shim/mustpass
export EGL_PLATFORM=surfaceless LD_LIBRARY_PATH=/w/inst/lib
export LD_PRELOAD="/w/shim/fence-shim.so /w/inst/lib/libasahi_noop_drm_shim.so"
export VK_DRIVER_FILES=$(ls /w/inst/share/vulkan/icd.d/asahi_icd.*.json | head -1)
export MESA_SHADER_CACHE_DISABLE=true
export DEQP_ARGS="--deqp-surface-type=pbuffer --deqp-surface-width=256 --deqp-surface-height=256"
: >/w/shim/renderer.txt
: >/w/shim/times.txt
for d in $DRIVERS; do
	case "$d" in
	gl) export MESA_LOADER_DRIVER_OVERRIDE=asahi ;;
	zink) export MESA_LOADER_DRIVER_OVERRIDE=zink ;;
	*) echo "the driver is gl or zink, not $d" >&2; exit 2 ;;
	esac
	# The renderer that the run of the driver gets.
	(cd /w/cts-build/modules/gles2 && ./deqp-gles2 --deqp-case=dEQP-GLES2.info.renderer \
		$DEQP_ARGS --deqp-log-filename=/w/shim/renderer-"$d".qpa >/dev/null 2>&1) || true
	grep -m1 -A1 "<Text>" /w/shim/renderer-"$d".qpa | tr -d "\n" | sed "s/^/$d: /" >>/w/shim/renderer.txt
	echo >>/w/shim/renderer.txt
	start=$(date +%s)
	AGX_MESA_DEBUG=shaders python3 /w/shim/shimrun.py "$deqp" "$mustpass" \
		/w/shim/programs "$JOBS" "$d=dEQP-GLES2.functional.shaders."
	echo "$d: $(( $(date +%s) - start )) s" >>/w/shim/times.txt
	python3 /w/shim/count.py "$d" /w/shim/programs/"$d" /w/shim/programs/"$d".results \
		/w/shim/"$d".json /w/shim/"$d".jsonl
done
'
echo "$work/shim"

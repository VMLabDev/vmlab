#!/usr/bin/env bash
# The second corpus of GZ8 (hv/docs/plans/phase-asahi/GS1-GPU.md, GU6): the
# programs that Mesa's GL driver for the AGX writes for the shader groups of
# the GLES 2 conformance suite, dEQP-GLES2.functional.shaders.*.
#
#   hv/scripts/agx-deqp.sh <work-dir> [<corpus-out.jsonl.gz>]
#
# <work-dir> is that of hv/scripts/agx-oracle.sh: its Mesa clone at the pin
# of GW2 is used again. Everything runs in an archlinux container (docker):
# Mesa's GL and EGL with the asahi driver, built a second time beside the
# oracle's static build; VK-GL-CTS at the tag below with its deqp-gles2 for
# the surfaceless platform; and deqp-gles2 run on Mesa's asahi drm-shim with
# AGX_MESA_DEBUG=shaders, which makes Mesa's compiler print each program it
# writes in its own disassembly syntax, bytes included. The container is
# given no device of the host, so no GPU is opened. The drm-shim executes no
# draw, so the pass rate of this run means nothing and is not kept: only
# the programs are (agx-oracle/deqp.py). Mesa's asahi drm-shim stubs the
# syncobj ioctls, so agx-oracle/fence-shim.c, ours, is preloaded to give the
# GL driver a signalled sync file for each fence. Nothing of Mesa or of the CTS enters
# the repo but the corpus, the output of Mesa's compiler as a running
# program.
#
# AGX_DEQP_SUITE=gles31-compute (GZ15, GU8 and GU10) builds deqp-gles31 in
# the same tree and runs dEQP-GLES31.functional.compute.* instead, written
# by default to tests/corpus/deqp31cs.jsonl.gz. Its pass rate means
# nothing either: the drm-shim runs no dispatch.
set -eu

MESA_TAG=mesa-26.3.1
MESA_COMMIT=fec8830e
CTS_TAG=opengl-es-cts-3.2.14.1
CTS_COMMIT=067e8832
IMAGE=${AGX_ORACLE_IMAGE:-archlinux:latest}
SUITE=${AGX_DEQP_SUITE:-gles2}
case "$SUITE" in
gles2)
	MODULE=gles2 CASES='dEQP-GLES2.functional.shaders.*' NAME=deqp ;;
gles31-compute)
	MODULE=gles31 CASES='dEQP-GLES31.functional.compute.*' NAME=deqp31cs ;;
*)
	echo "AGX_DEQP_SUITE is gles2 or gles31-compute, not $SUITE" >&2
	exit 2 ;;
esac

work=${1:-}
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
out=${2:-$repo/hv/crates/vmlab-hv-agx/tests/corpus/$NAME.jsonl.gz}

if [ -z "$work" ] || [ "$work" = "/" ]; then
	echo "usage: $0 <work-dir> [<corpus-out>]" >&2
	exit 2
fi
mkdir -p "$work"
work=$(cd "$work" && pwd)
[ -n "$work" ] && [ -d "$work" ] || exit 1
[ -n "$here" ] && [ -d "$here" ] || exit 1
cp "$here/agx-oracle/fence-shim.c" "$work/fence-shim.c"

docker run --rm --network host \
	-e MESA_TAG="$MESA_TAG" -e MESA_COMMIT="$MESA_COMMIT" \
	-e CTS_TAG="$CTS_TAG" -e CTS_COMMIT="$CTS_COMMIT" \
	-e MODULE="$MODULE" -e CASES="$CASES" -e NAME="$NAME" \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
pacman -Syu --noconfirm --needed >/w/pacman-gl.log 2>&1 \
	base-devel git meson ninja cmake python-mako python-yaml \
	python-packaging python-ply llvm clang libclc spirv-llvm-translator \
	spirv-tools spirv-headers libdrm glslang zstd expat libpng zlib
if [ ! -d /w/mesa ]; then
	git clone -q --depth 1 --branch "$MESA_TAG" \
		https://gitlab.freedesktop.org/mesa/mesa.git /w/mesa
fi
case "$(git -c safe.directory=/w/mesa -C /w/mesa rev-parse HEAD)" in
"$MESA_COMMIT"*) ;;
*) echo "mesa is not at $MESA_COMMIT" >&2; exit 1 ;;
esac
if [ ! -f /w/inst/lib/libEGL.so.1 ]; then
	rm -rf /w/build-gl
	meson setup /w/build-gl /w/mesa --buildtype=debugoptimized \
		--prefix=/w/inst --libdir=lib \
		-Dplatforms= -Dglx=disabled -Degl=enabled -Dgbm=disabled \
		-Dopengl=true -Dgles1=disabled -Dgles2=enabled -Dglvnd=disabled \
		-Dgallium-drivers=asahi -Dvulkan-drivers= -Dtools=drm-shim \
		-Dvalgrind=disabled -Dlibunwind=disabled -Dlmsensors=disabled \
		-Dxmlconfig=disabled -Dzstd=disabled -Dllvm=enabled \
		-Dmesa-clc=enabled >/w/meson-gl.log 2>&1
	ninja -C /w/build-gl install >/w/ninja-gl.log 2>&1
fi
if [ ! -d /w/cts ]; then
	git clone -q --depth 1 --branch "$CTS_TAG" \
		https://github.com/KhronosGroup/VK-GL-CTS.git /w/cts
fi
case "$(git -c safe.directory=/w/cts -C /w/cts rev-parse HEAD)" in
"$CTS_COMMIT"*) ;;
*) echo "VK-GL-CTS is not at $CTS_COMMIT" >&2; exit 1 ;;
esac
if [ ! -x "/w/cts-build/modules/$MODULE/deqp-$MODULE" ]; then
	(cd /w/cts && git config --global --add safe.directory "*" &&
		python3 external/fetch_sources.py >/w/cts-fetch.log 2>&1)
	[ -f /w/cts-build/build.ninja ] || cmake -S /w/cts -B /w/cts-build -G Ninja -DCMAKE_BUILD_TYPE=Release \
		-DDEQP_TARGET=surfaceless -DCMAKE_PREFIX_PATH=/w/inst \
		-DCMAKE_C_FLAGS=-I/w/inst/include -DCMAKE_CXX_FLAGS=-I/w/inst/include \
		-DCMAKE_EXE_LINKER_FLAGS=-L/w/inst/lib \
		>/w/cts-cmake.log 2>&1
	ninja -C /w/cts-build "deqp-$MODULE" >/w/cts-ninja.log 2>&1
fi
cc -shared -fPIC -O2 -o /w/fence-shim.so /w/fence-shim.c
cd "/w/cts-build/modules/$MODULE"
env EGL_PLATFORM=surfaceless LD_LIBRARY_PATH=/w/inst/lib \
	LD_PRELOAD="/w/fence-shim.so /w/build-gl/src/asahi/drm-shim/libasahi_noop_drm_shim.so" \
	MESA_LOADER_DRIVER_OVERRIDE=asahi AGX_MESA_DEBUG=shaders \
	"./deqp-$MODULE" "--deqp-case=$CASES" \
	--deqp-surface-type=pbuffer --deqp-surface-width=64 \
	--deqp-surface-height=64 --deqp-log-filename="/w/$NAME.qpa" \
	--deqp-watchdog=disable >"/w/$NAME.out" 2>"/w/$NAME.err" || true
'
if [ -z "$out" ] || [ "$out" = "/" ]; then
	echo "refusing an empty corpus path" >&2
	exit 2
fi
mkdir -p "$(dirname "$out")"
python3 "$here/agx-oracle/deqp.py" "$work/$NAME.out" "$work/$NAME.jsonl"
gzip -n -9 -c "$work/$NAME.jsonl" >"$out"
echo "corpus: $out"

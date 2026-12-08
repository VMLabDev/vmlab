#!/usr/bin/env bash
# GZ21 of hv/docs/plans/phase-asahi/GS1-GPU.md (GU14, GU15, GD22): deqp-vk
# of build.sh on Mesa's Vulkan driver for the AGX, on Mesa's asahi drm-shim,
# for the groups of GZ28, with AGX_MESA_DEBUG=shaders, which makes Mesa's
# compiler print the NIR and the disassembly of each program that it
# writes. The small groups run a second time with ASAHI_MESA_DEBUG=trace,
# which makes the driver's own decoder print each control stream that it
# submits.
#
#   shim.sh <work-dir> <source-dir> [<group> ...]
#
# <work-dir> is that of build.sh. Everything runs in an archlinux container
# (docker) that is given no device of the host, so no GPU is opened and no
# software Vulkan runs on helios (MD15). The drm-shim executes no draw: the
# pass rate of this run means nothing, only the programs and the streams
# are kept, as counts (count.py, streams.py). JOBS sets the width.
set -eu

work=${1:?give the work directory of build.sh}
src=${2:?give the directory of shimrun.py}
shift 2
[ "$work" != / ] && [ -n "$work" ] || exit 1
work=$(realpath "$work")
src=$(realpath "$src")
[ -d "$work" ] && [ "$work" != / ] || exit 1
[ -d "$src" ] && [ "$src" != / ] || exit 1
JOBS=${JOBS:-16}
groups=${*:-smoke draw compute glsl texture query_pool geometry tessellation}

mkdir -p "$work/shim"
cp "$src/shimrun.py" "$src/count.py" "$src/streams.py" "$work/shim/"

docker run --rm --network host --name "gz21-shim-$$" \
	-e JOBS="$JOBS" -e GROUPS_="$groups" \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" archlinux:latest bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w/shim" EXIT
pacman -Syu --noconfirm --needed >/w/shim/pacman.log 2>&1 \
	python vulkan-icd-loader libdrm spirv-tools expat zlib zstd llvm-libs libpng libglvnd
pacman -Q vulkan-icd-loader libdrm spirv-tools >/w/shim/versions.txt
deqp=/w/cts-build/external/vulkancts/modules/vulkan/deqp-vk
mustpass=/w/cts/external/vulkancts/mustpass/main/vk-default
export VK_DRIVER_FILES=$(ls /w/inst/share/vulkan/icd.d/asahi_icd.*.json | head -1)
export LD_PRELOAD=/w/inst/lib/libasahi_noop_drm_shim.so
export MESA_SHADER_CACHE_DISABLE=true
prefix() {
	case "$1" in
	smoke) echo dEQP-VK.api.smoke. ;;
	draw) echo dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.basic_draw.,dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.indexed_draw.,dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.indirect_draw. ;;
	compute) echo dEQP-VK.compute.pipeline.basic. ;;
	*) echo "dEQP-VK.$1." ;;
	esac
}
for g in $GROUPS_; do
	AGX_MESA_DEBUG=shaders python3 /w/shim/shimrun.py "$deqp" "$mustpass" \
		/w/shim/programs "$JOBS" "$g=$(prefix "$g")"
	python3 /w/shim/count.py "$g" /w/shim/programs/"$g" /w/shim/programs/"$g".results \
		/w/shim/"$g".json /w/shim/"$g".jsonl
	case "$g" in
	smoke | draw | compute)
		ASAHI_MESA_DEBUG=trace AGXDECODE_DUMP_FILE=stderr python3 /w/shim/shimrun.py "$deqp" "$mustpass" \
			/w/shim/streams "$JOBS" "$g=$(prefix "$g")"
		python3 /w/shim/streams.py "$g" /w/shim/streams/"$g" /w/shim/"$g".streams.json
		;;
	esac
done
'
echo "$work/shim"

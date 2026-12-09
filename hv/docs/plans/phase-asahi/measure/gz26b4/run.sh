#!/bin/bash
# GZ26b4 of hv/docs/plans/phase-asahi/GS1-GPU.md (spilled attachments: the
# order, copy mode, blending and samples). Run as vmlab on helios from the
# checkout of the branch.
#
#   run.sh lavapipe        the render tests of apple::agx on lavapipe (MD15),
#                          in the archlinux container of measure/gz6/run.sh
#   run.sh assets          builds the assets of the seams and runs nothing
#   run.sh seam <mode>     the seam of `gs3-vk <mode>` (blend32, samples32,
#                          eight32) on lavapipe in the archlinux container
#                          (`render_device = "software"`, as
#                          scripts/asahi-gz11-lavapipe.sh)
#   run.sh debug <mode>    the same with AGX_MESA_DEBUG=shaders in the guest
#                          and vmlab-hv's GPU log at debug, which prints the
#                          programs that write or read spilled render targets
#
# The assets go to b1901/assets (the Mesa userland with gs3-vk, m1n1 and the
# kernel of the stage gz22; a folder of assets of another card may be copied
# there first, the scripts build on what they find). The output goes to
# b1901/results/<what>-<time>.log. GZ26B4_DIR is another work folder.
# lavapipe and the seams need the virgl cache of `just ci::hv-lint` under
# VMLAB_TARGET_ROOT, or VIRGL.
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ26B4_DIR:-/home/vmlab/src/stc/b1901}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)" || exit 1
git log --oneline -1
mkdir -p "$b/results"
what=${1:-seam}
mode=${2:-blend32}
log=$b/results/$what-$mode-$(date +%Y%m%d-%H%M%S).log
cache=${VMLAB_TARGET_ROOT:?set VMLAB_TARGET_ROOT}/.ci-cache
virgl=${VIRGL:-$cache/$(python3 build/hv.py cache-key | cut -d= -f2)}
[ -d "$virgl/lib" ] || { echo "no virgl cache at $virgl" >&2; exit 1; }
if [ "$what" = lavapipe ]; then
	GZ26B2C_DIR=$b bash hv/docs/plans/phase-asahi/measure/gz26b2c/run.sh lavapipe
	exit $?
fi
cd hv || exit 1
d=$b/assets
mkdir -p "$d"
src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
[ -x "$userland/bin/gs3-vk" ] || exit 1
gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
[ -s "$gpu" ] || exit 1
disk=$d/empty.img
[ -s "$disk" ] || truncate -s 64M "$disk" || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8 PKG_CONFIG_PATH=$virgl/lib/pkgconfig
cargo build -q --release -p vmlab-hv || exit 1
tests=$(cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run --message-format=json |
	python3 -c 'import json, sys; print([m["executable"] for m in map(json.loads, sys.stdin) if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "s1_apple"][-1])')
[ -x "$tests" ] || exit 1
echo "assets: $gpu"
case "$mode" in
blend32) test=eight_rgba32f_attachments_on_mesa_honeykrisp_blend_into_their_spilled_memory ;;
samples32) test=eight_multisampled_rgba32f_attachments_on_mesa_honeykrisp_spill_every_sample ;;
eight32) test=eight_rgba32f_attachments_on_mesa_honeykrisp_spill_and_are_rendered ;;
*) echo "run.sh lavapipe | assets | seam <mode> | debug <mode>" >&2; exit 2 ;;
esac
debug=
case "$what" in
assets) exit 0 ;;
seam) ;;
debug) debug=1 ;;
*) echo "run.sh lavapipe | assets | seam <mode> | debug <mode>" >&2; exit 2 ;;
esac
devices=()
[ -e /dev/udmabuf ] && devices=(--device /dev/udmabuf)
start=$(date +%s)
docker run --rm "${devices[@]}" -e DEBUG="$debug" -e TEST="$test" \
	-v "$virgl/lib:/virgl:ro" -v "$gpu:/in/linux.macho:ro" -v "$disk:/in/disk.img:ro" \
	-v "$b/target/release/vmlab-hv:/in/vmlab-hv:ro" -v "$tests:/in/s1_apple:ro" \
	archlinux:latest bash -euc '
pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader libepoxy libdrm mesa \
	libpulse libpipewire libx11 libva >/dev/null 2>&1
pacman -Q vulkan-swrast vulkan-icd-loader mesa
icd=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1)
if [ -n "$DEBUG" ]; then
	export VMLAB_HV_TEST_APPLE_GZ26B3_MESA_DEBUG=1
	export VMLAB_HV_LOG=warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::agx=debug
fi
cd /tmp
LD_LIBRARY_PATH=/virgl VK_DRIVER_FILES="$icd" VMLAB_HV_BIN=/in/vmlab-hv \
	VMLAB_HV_TEST_APPLE_GZ22_LINUX=/in/linux.macho VMLAB_HV_TEST_APPLE_GZ22_DEQP=/in/disk.img \
	VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE=software \
	timeout 3600 /in/s1_apple --exact "$TEST" --nocapture --test-threads 1
' >"$log" 2>&1
r=$?
echo "$what $mode exit $r in $(($(date +%s) - start)) s, log $log"

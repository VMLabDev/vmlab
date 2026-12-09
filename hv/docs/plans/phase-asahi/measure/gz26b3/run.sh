#!/bin/bash
# GZ26b3 of hv/docs/plans/phase-asahi/GS1-GPU.md (the seam of spilled
# attachments: eight RGBA32F colour attachments). Run as vmlab on helios
# from the checkout of the branch. Builds the assets in b1857/assets (the
# Mesa userland with gs3-vk, m1n1 and the kernel of the stage gz22; a
# folder of assets of another card may be copied there first, the scripts
# build on what they find), and runs the seam on renderD129 through RADV's
# ICD alone, under C2's lock for at most 30 minutes. The seam does not
# read the image of the Vulkan tests: the ANS2's disk is an empty raw
# image.
#
#   run.sh assets    builds the assets and runs nothing
#   run.sh seam      the seam, gs3-vk eight32
#   run.sh debug     the seam with AGX_MESA_DEBUG=shaders in the guest and
#                    vmlab-hv's GPU log at debug, which prints the programs
#                    that write spilled render targets and their PBEs
#
# The output goes to b1857/results/<what>-<time>.log. GZ26B3_DIR is
# another work folder.
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ26B3_DIR:-/home/vmlab/src/stc/b1857}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv" || exit 1
git log --oneline -1
d=$b/assets
mkdir -p "$d" "$b/results"
src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
[ -x "$userland/bin/gs3-vk" ] || exit 1
gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
[ -s "$gpu" ] || exit 1
disk=$d/empty.img
[ -s "$disk" ] || truncate -s 64M "$disk" || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run || exit 1
echo "assets: $gpu"
what=${1:-seam}
test=eight_rgba32f_attachments_on_mesa_honeykrisp_spill_and_are_rendered
case "$what" in
assets) exit 0 ;;
seam) ;;
debug)
	export VMLAB_HV_TEST_APPLE_GZ26B3_MESA_DEBUG=1
	export VMLAB_HV_LOG=warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::agx=debug
	;;
*) echo "run.sh assets | seam | debug" >&2; exit 2 ;;
esac
log=$b/results/$what-$(date +%Y%m%d-%H%M%S).log
start=$(date +%s)
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ22_DEQP="$disk" \
	VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE=/dev/dri/renderD129 \
	VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
	cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 \
	"$test" >"$log" 2>&1
r=$?
# A run that the timeout ends can leave its machine: only ours, by path.
pkill -f "^$b/target/release/vmlab-hv "
echo "$what exit $r in $(($(date +%s) - start)) s, log $log"

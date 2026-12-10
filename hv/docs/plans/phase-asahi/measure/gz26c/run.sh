#!/bin/bash
# GZ26c of hv/docs/plans/phase-asahi/GS1-GPU.md (the seam of a suspended
# multisampled render pass, and the render pass and multiview baselines).
# Run as vmlab on helios from the checkout of the branch.
#
#   run.sh assets      builds the assets and runs nothing
#   run.sh seam        the seam, gs3-vk suspend
#   run.sh renderpass  the baseline of renderpasses.renderpass1.suballocation.simple
#   run.sh multiview   the baseline of multiview.masks
#
# The assets go to b1846/assets (the Mesa userland with gs3-vk, the image
# of deqp-vk with the case lists of the card, m1n1 and the kernel of the
# stage gz22; a folder of assets of another card may be copied there
# first, the scripts build on what they find). Each test runs on
# renderD129 through RADV's ICD alone, under C2's lock for at most 30
# minutes. The output goes to b1846/results/<what>-<time>.log, and a
# baseline's lines by case (`@R` and `@H`) to <what>-<time>.txt beside it.
# GZ26C_DIR is another work folder.
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ26C_DIR:-/home/vmlab/src/stc/b1846}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)" || exit 1
git log --oneline -1
mkdir -p "$b/results"
what=${1:-seam}
stamp=$(date +%Y%m%d-%H%M%S)
log=$b/results/$what-$stamp.log
cd hv || exit 1
d=$b/assets
mkdir -p "$d"
src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
[ -x "$userland/bin/gs3-vk" ] || exit 1
deqp=$(scripts/asahi-deqp-vk.sh "$d/deqp") || exit 1
[ -s "$deqp" ] || exit 1
gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
[ -s "$gpu" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run || exit 1
echo "assets: $gpu $deqp"
case "$what" in
assets) exit 0 ;;
seam) test=a_multisampled_render_pass_on_mesa_honeykrisp_is_suspended_resumed_and_read_back ;;
renderpass) test=the_deqp_vk_renderpass_cases_of_gz26c_each_give_a_result ;;
multiview) test=the_deqp_vk_multiview_cases_of_gz26c_each_give_a_result ;;
*) echo "run.sh assets | seam | renderpass | multiview" >&2; exit 2 ;;
esac
start=$(date +%s)
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ22_DEQP="$deqp" \
	VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE=/dev/dri/renderD129 \
	VMLAB_HV_TEST_APPLE_GZ26C_OUT="$b/results/$what-$stamp.txt" \
	VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
	cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 \
	"$test" >"$log" 2>&1
r=$?
# A run that the timeout ends can leave its machine: only ours, by path.
pkill -f "^$b/target/release/vmlab-hv "
echo "$what exit $r in $(($(date +%s) - start)) s, log $log"

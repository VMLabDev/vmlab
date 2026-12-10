#!/bin/bash
# GZ28 of hv/docs/plans/phase-asahi/GS1-GPU.md (the baseline of the Vulkan
# tests). Run as vmlab on helios from the checkout of the branch.
#
#   run.sh assets                    builds the assets and runs nothing
#   run.sh <list> [<from> <count> [<every>]]
#                                    the cases of the case list <list> of
#                                    the image (api.smoke, glsl, ...), from
#                                    the case <from> for <count> cases, one
#                                    in <every> of them
#   run.sh sample                    the gate's sample (all must pass)
#
# GZ28_NAMES=<file> takes only the cases of <list> that the file names, one
# a line (GZ28c's rerun of the cases of one cause).
# The assets go to b1921/assets (the Mesa userland, the image of deqp-vk
# with the case lists of GZ28, m1n1 and the kernel of the stage gz22; a
# folder of assets of another card may be copied there first, the scripts
# build on what they find; a run builds only what is missing). Each run is on renderD129 through RADV's ICD
# alone, under C2's lock for at most 30 minutes. The output goes to
# b1921/results/<list>-<from>-<time>.log, and the lines by case (`@R`, `@T` and
# `@H`) to the .txt beside it. GZ28_DIR is another work folder. GZ28_CASES
# is a file of case names: only the cases of <list> that it names run.
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ28_DIR:-/home/vmlab/src/stc/b1921}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)" || exit 1
git log --oneline -1
mkdir -p "$b/results"
what=${1:-api.smoke}
from=${2:-0}
count=${3:-}
every=${4:-1}
stamp=$(date +%Y%m%d-%H%M%S)
log=$b/results/$what-$from-$stamp.log
cd hv || exit 1
d=$b/assets
mkdir -p "$d"
# The asset scripts run with `assets` only: a run takes what is there.
deqp=$d/deqp/deqp-vk.img
gpu=$d/linux-gz22/m1n1-linux-gz22.macho
if [ "$what" = assets ] || [ ! -s "$deqp" ] || [ ! -s "$gpu" ]; then
	src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
	userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
	deqp=$(scripts/asahi-deqp-vk.sh "$d/deqp") || exit 1
	gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
fi
[ -s "$deqp" ] && [ -s "$gpu" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run || exit 1
echo "assets: $gpu $deqp"
case "$what" in
assets) exit 0 ;;
sample) test=the_deqp_vk_sample_of_gz28_passes ;;
*) test=the_deqp_vk_cases_of_gz28_each_give_a_result ;;
esac
start=$(date +%s)
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ22_DEQP="$deqp" \
	VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE=/dev/dri/renderD129 \
	VMLAB_HV_TEST_APPLE_GZ28_LIST="$what" VMLAB_HV_TEST_APPLE_GZ28_FROM="$from" \
	VMLAB_HV_TEST_APPLE_GZ28_COUNT="$count" VMLAB_HV_TEST_APPLE_GZ28_EVERY="$every" \
	VMLAB_HV_TEST_APPLE_GZ28_NAMES="${GZ28_NAMES:-}" \
	VMLAB_HV_TEST_APPLE_GZ28_CASES="${GZ28_CASES:-}" \
	VMLAB_HV_TEST_APPLE_GZ28_OUT="$b/results/$what-$from-$stamp.txt" \
	VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
	cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 \
	--exact "$test" >"$log" 2>&1
r=$?
# A run that the timeout ends can leave its machine: only ours, by path.
pkill -f "^$b/target/release/vmlab-hv "
echo "$what $from exit $r in $(($(date +%s) - start)) s, log $log"

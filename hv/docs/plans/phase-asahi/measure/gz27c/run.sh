#!/bin/bash
# GZ27c of hv/docs/plans/phase-asahi/GS1-GPU.md (row GZ27, the seam and the
# baselines of sparse resources). Run as vmlab on helios from the checkout
# of the branch. Builds the assets of `just asahi-gz27c` in b1840/assets
# (the Mesa userland with gs3-vk, deqp-vk's image with the sparse case
# lists, m1n1 and the kernel of the stage gz22), then runs on renderD129
# through RADV's ICD alone, under C2's lock for at most 30 minutes:
#
#   run.sh assets                    builds the assets and runs nothing
#   run.sh seam                      the seam, gs3-vk sparse
#   run.sh baseline <list> [from n]  the cases of the case list <list> of the
#                                    image, from case <from> for n cases
#
# A baseline appends its `@R` and `@H` lines to b1840/results/<list>.txt
# (GZ27C_OUT names another file). The output of each run goes to
# b1840/results/<what>-<time>.log. GZ27C_DIR is another work folder.
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ27C_DIR:-/home/vmlab/src/stc/b1840}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv" || exit 1
git log --oneline -1
d=$b/assets
mkdir -p "$d" "$b/results"
src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
[ -x "$userland/bin/gs3-vk" ] || exit 1
deqp=$(scripts/asahi-deqp-vk.sh "$d/deqp") || exit 1
gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
[ -s "$gpu" ] && [ -s "$deqp" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run || exit 1
echo "assets: $gpu $deqp"
what=${1:-seam}
case "$what" in
assets) exit 0 ;;
seam) test=a_sparse_image_and_a_sparse_buffer_on_mesa_honeykrisp ;;
baseline) test=the_deqp_vk_sparse_cases_of_gz27c ;;
*) echo "run.sh assets | seam | baseline <list> [from n]" >&2; exit 2 ;;
esac
list=${2:-sparse_resources.image_sparse_residency.2d}
log=$b/results/$what-$(date +%Y%m%d-%H%M%S).log
start=$(date +%s)
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ22_DEQP="$deqp" \
	VMLAB_HV_TEST_APPLE_GZ27C_LIST="$list" \
	VMLAB_HV_TEST_APPLE_GZ27C_FROM="${3:-}" VMLAB_HV_TEST_APPLE_GZ27C_COUNT="${4:-}" \
	VMLAB_HV_TEST_APPLE_GZ27C_OUT="${GZ27C_OUT:-$b/results/$list.txt}" \
	VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
	cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 \
	"$test" >"$log" 2>&1
r=$?
# A run that the timeout ends can leave its machine: only ours, by path.
pkill -f "^$b/target/release/vmlab-hv "
echo "$what exit $r in $(($(date +%s) - start)) s, log $log"

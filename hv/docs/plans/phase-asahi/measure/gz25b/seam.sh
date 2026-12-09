#!/bin/bash
# GZ25b of hv/docs/plans/phase-asahi/GS1-GPU.md (S2 of GZ25-REPORT.md): the
# guest seams on helios. Builds the Mesa userland with gs3-vk (its
# occlusion frames) and gz25-oq, deqp-vk's image with the case list of
# query_pool.occlusion_query, and the kernel of the stage gz22 in
# $GZ25B_DIR (b1880), and runs each test of the row on renderD129 through
# RADV's ICD alone, under C2's lock for at most 30 minutes:
#
#   seam.sh build                  builds and runs nothing
#   seam.sh                        the Vulkan seam, the GL seam, the baseline
#   seam.sh <test> [from n]        one test; the baseline from case <from>
#                                  for n cases
#
# The baseline appends its `@R` and `@H` lines to
# $GZ25B_DIR/results/occlusion_query.txt (GZ25B_OUT names another file),
# and with GZ25B_PRINT set prints each case and its log. Run as vmlab from
# the checkout of the branch. The output of each run goes to
# $GZ25B_DIR/results/<test>-<time>.log.
# check-shell-paths: no-errexit the exit status of each run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ25B_DIR:-/home/vmlab/src/stc/b1880}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv" || exit 1
git log --oneline -1
mkdir -p "$b/assets" "$b/results"
gs3=$(scripts/asahi-gs3.sh "$b/cache") || exit 1
[ -x "$gs3/mesa/root/bin/gz25-oq" ] || exit 1
src=$(scripts/asahi-m1n1.sh "$b/assets/m1n1") || exit 1
gpu=$(scripts/asahi-linux.sh "$b/assets/linux-gz22" "$src/build/m1n1.macho" gz22 "$gs3/mesa/root") || exit 1
[ -s "$gpu" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run || exit 1
[ "${1:-}" = build ] && exit 0
# GZ25B_LOG is vmlab-hv's log filter of the runs (the tests' default when
# unset).
[ -n "${GZ25B_LOG:-}" ] && export VMLAB_HV_LOG=$GZ25B_LOG
for t in ${1:-occlusion_queries_and_draws_that_kernels_write gles3_occlusion_queries the_deqp_vk_occlusion_query_cases_of_gz25b}; do
	log=$b/results/$t-$(date +%Y%m%d-%H%M%S).log
	start=$(date +%s)
	VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
		VMLAB_HV_TEST_APPLE_GZ22_DEQP="$gs3/deqp/deqp-vk.img" \
		VMLAB_HV_TEST_APPLE_GZ25B_FROM="${2:-}" VMLAB_HV_TEST_APPLE_GZ25B_COUNT="${3:-}" \
		VMLAB_HV_TEST_APPLE_GZ25B_OUT="${GZ25B_OUT:-$b/results/occlusion_query.txt}" \
		VMLAB_HV_TEST_APPLE_GZ25B_PRINT="${GZ25B_PRINT:-}" \
		VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
		flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
		cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 "$t" \
		>"$log" 2>&1
	r=$?
	# A run that the timeout ends can leave its machine: only ours, by path.
	pkill -f "^$b/target/release/vmlab-hv "
	echo "$t exit $r in $(($(date +%s) - start)) s, log $log"
done

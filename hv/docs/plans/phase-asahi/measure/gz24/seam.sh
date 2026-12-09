#!/bin/bash
# GZ24 of hv/docs/plans/phase-asahi/GS1-GPU.md: the guest seams on helios.
# Builds the Mesa userland with gs3-vk (its picked frame) and gz24-pick,
# deqp-vk's image with the case list of descriptor_indexing, and the kernel
# of the stage gz22 in $GZ24_DIR (b1852), and runs each test of the row on
# renderD129 through RADV's ICD alone, under C2's lock for at most 30
# minutes: the Vulkan pick, the GL pick and the dEQP baseline; $1 names one
# test instead, and `build` stops after the builds. GZ24_LOG is vmlab-hv's log filter of the runs (the default
# of the tests when unset; `...,vmlab_hv_devices::apple::agx=debug` adds
# the time of each frame by part, the probe among them). Run as vmlab from
# the checkout of the branch. The output of each run goes to
# $GZ24_DIR/results/<test>-<time>.log.
# check-shell-paths: no-errexit the exit status of each run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ24_DIR:-/home/vmlab/src/stc/b1852}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv" || exit 1
git log --oneline -1
mkdir -p "$b/assets" "$b/results"
gs3=$(scripts/asahi-gs3.sh "$b/cache") || exit 1
[ -x "$gs3/mesa/root/bin/gz24-pick" ] || exit 1
src=$(scripts/asahi-m1n1.sh "$b/assets/m1n1") || exit 1
gpu=$(scripts/asahi-linux.sh "$b/assets/linux-gz22" "$src/build/m1n1.macho" gz22 "$gs3/mesa/root") || exit 1
[ -s "$gpu" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run || exit 1
[ "${1:-}" = build ] && exit 0
[ -n "${GZ24_LOG:-}" ] && export VMLAB_HV_LOG=$GZ24_LOG
for t in ${1:-a_pick_of_64_textures_by_descriptor_indexing an_array_of_samplers_indexed_by_a_uniform the_deqp_vk_descriptor_indexing_baseline_of_gz24}; do
	log=$b/results/$t-$(date +%Y%m%d-%H%M%S).log
	VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
		VMLAB_HV_TEST_APPLE_GZ22_DEQP="$gs3/deqp/deqp-vk.img" \
		VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
		flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
		cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 "$t" \
		>"$log" 2>&1
	r=$?
	pkill -f "^$b/target/release/vmlab-hv "
	echo "$t exit $r, log $log"
done

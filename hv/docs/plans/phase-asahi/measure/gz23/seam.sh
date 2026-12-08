#!/bin/bash
# GZ23 of hv/docs/plans/phase-asahi/GS1-GPU.md: the guest seams on helios.
# Builds the Mesa userland with gs3-vk (and its textured frame), deqp-vk's
# image and the kernel of the stage gz22 in b1814, and runs the textured
# seam, then the dEQP baseline, each on renderD129 through RADV's ICD
# alone, under C2's lock for at most 30 minutes. Run as vmlab from a
# checkout of the card in b1814/src; $1 names one test instead.
set -eu
export PATH=$HOME/.cargo/bin:$PATH
b=/home/vmlab/src/stc/b1814
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd $b/src/hv
gs3=$(scripts/asahi-gs3.sh "$b/cache")
src=$(scripts/asahi-m1n1.sh "$b/assets/m1n1")
gpu=$(scripts/asahi-linux.sh "$b/assets/linux-gz22" "$src/build/m1n1.macho" gz22 "$gs3/mesa/root")
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv
for t in ${1:-a_textured_mipmapped_quad_with_two_samplers the_deqp_vk_baseline_of_gz23}; do
	VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
		VMLAB_HV_TEST_APPLE_GZ22_DEQP="$gs3/deqp/deqp-vk.img" \
		VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
		flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
		cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 "$t"
done

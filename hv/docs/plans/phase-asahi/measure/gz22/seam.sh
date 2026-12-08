#!/bin/bash
# GZ22 of hv/docs/plans/phase-asahi/GS1-GPU.md: the guest seam on helios.
# Builds the Mesa userland with the Vulkan driver and gs3-vk, deqp-vk's
# image and the kernel of the stage gz22 in b1795, and runs the seam test
# on renderD129 through RADV's ICD alone, under C2's lock for at most 30
# minutes. Run as vmlab from a checkout of the card in b1795/src; $1 names
# another test.
set -eu
export PATH=$HOME/.cargo/bin:$PATH
b=/home/vmlab/src/stc/b1795
cd $b/src/hv
gs3=$(scripts/asahi-gs3.sh "$b/cache")
src=$(scripts/asahi-m1n1.sh "$b/assets/m1n1")
gpu=$(scripts/asahi-linux.sh "$b/assets/linux-gz22" "$src/build/m1n1.macho" gz22 "$gs3/mesa/root")
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
  VMLAB_HV_TEST_APPLE_GZ22_DEQP="$gs3/deqp/deqp-vk.img" \
  VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
  flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
  cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 "${1:-a_vulkan_triangle_on_mesa_honeykrisp}"

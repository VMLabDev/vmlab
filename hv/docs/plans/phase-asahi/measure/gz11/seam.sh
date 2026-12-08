#!/bin/bash
# GZ11 of hv/docs/plans/phase-asahi/GS1-GPU.md: the seam on helios. Builds
# the assets of `just asahi-gz11` from their pins in b1760/assets, the
# reference picture on zink over lavapipe in a container, and runs the seam
# test on renderD129 through RADV's ICD alone, under C2's lock for at most
# 30 minutes. Run as vmlab from the checkout of the branch; $1 names
# another test.
set -eu
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=/home/vmlab/src/stc/b1760
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv"
git log --oneline -1
d=$b/assets
src=$(scripts/asahi-m1n1.sh "$d/m1n1")
userland=$(scripts/asahi-mesa.sh "$d/mesa")
[ -x "$userland/bin/gz11-scene" ]
gpu=$(scripts/asahi-linux.sh "$d/linux-gz11" "$src/build/m1n1.macho" gz11 "$userland")
reference=$(scripts/asahi-gz11-reference.sh "$d/gz11-reference")
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv
echo "assets ready: $gpu $reference"
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ11_LINUX="$gpu" \
  VMLAB_HV_TEST_APPLE_GZ11_REFERENCE="$reference" \
  VMLAB_HV_TEST_APPLE_GZ11_SCREENSHOT=$b/screenshot.ppm \
  VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
  flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
  cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 "${1:-the_known_picture_of_mesa_asahi}"
echo "seam exit $?"

#!/bin/bash
# GZ16d of hv/docs/plans/phase-asahi/GS1-GPU.md (row GZ16, the seam): a
# compute shader in the guest writes an image and the next frame draws it.
# Run as vmlab on helios from the checkout of the branch. Builds the assets
# of `just asahi-gz16d` in b1816/assets (the same as measure/gz15b/run.sh
# with GZ15B_DIR=b1816), then runs the seam test on renderD129 through
# RADV's ICD alone, under C2's lock for at most 30 minutes. GZ16D_DEBUG is
# the guest's ASAHI_MESA_DEBUG, nocompress when unset; GZ16D_DEBUG= (empty)
# runs Mesa's default, which compresses the images. The output of the run goes to
# b1816/results/seam-<time>.log.
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ16D_DIR:-/home/vmlab/src/stc/b1816}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv" || exit 1
git log --oneline -1
d=$b/assets
mkdir -p "$d" "$b/results"
src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
[ -x "$userland/bin/gz16-img" ] || exit 1
gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
[ -s "$gpu" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
log=$b/results/seam-$(date +%Y%m%d-%H%M%S).log
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ16D_DEBUG="${GZ16D_DEBUG-nocompress}" \
	VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
	cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 \
	a_compute_shader_writes_an_image_on_mesa_asahi >"$log" 2>&1
r=$?
pkill -f "^$b/target/release/vmlab-hv "
echo "seam exit $r, log $log"

#!/bin/bash
# GZ9b of hv/docs/plans/phase-asahi/GS1-GPU.md: the render tests of
# apple::agx (the blended scene of GZ9b among them) on RADV renderD129,
# RADV's ICD alone, under C2's lock for at most 25 minutes. Run as vmlab
# through `stc run card-1769`, in the checkout of the branch; $1 names
# other tests. The log of the last run is radv.log beside this file.
set -eu
cd "$(git rev-parse --show-toplevel)"
export CARGO_TARGET_DIR=/var/build/cache/vmlab/stc/card-1769/hv RUSTFLAGS="--cfg vmlab_ci_no_kvm --cfg vmlab_ci_no_host_assets"
cargo test -q -p vmlab-hv-devices --lib --no-run 2>&1 | tail -3
ls -l /dev/dri/ | grep render
export VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json VMLAB_HV_TEST_AGX_RENDER_NODE=/dev/dri/renderD129 VMLAB_HV_TEST_REQUIRE_VULKAN=1
flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1500 cargo test -q -p vmlab-hv-devices --lib "${1:-apple::agx::render_tests}" -- --test-threads 1 --nocapture 2>&1 | grep -v '^\.*$' | tail -60

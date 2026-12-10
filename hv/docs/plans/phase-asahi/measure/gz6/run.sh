#!/usr/bin/env bash
# GZ6 of hv/docs/plans/phase-asahi/GS1-GPU.md: the render tests of the host
# renderer, GZ5's and GZ6's (the guest's background and end-of-tile programs
# of Mesa's compiler through the translator), on the software Vulkan, and
# the same tests on the host GPU. A copy of measure/gz5/run.sh whose virgl
# cache can be named by VIRGL. Builds the test
# binary of vmlab-hv-devices with the flags of `just ci::hv-test` and runs
# the tests of `apple::agx` with VMLAB_HV_TEST_REQUIRE_VULKAN set, so a
# missing device fails instead of skipping. Run as the account vmlab from
# the root of a checkout, after `just ci::hv-lint` built the virgl cache.
#
#   run.sh <work-dir>
#
# Helios has no software Vulkan (GZ1-REPORT.md, F2), so lavapipe runs in a
# throwaway archlinux:latest container with Arch's vulkan-swrast and
# /dev/udmabuf passed in. The host GPU is renderD129 only (C2), through
# RADV's ICD alone, under the lock win3d-gpu-AMD1.lock for at most 30
# minutes.
set -eu

checkout=$(pwd -P)
work=${1:?give a work directory}
[ "$work" != / ] && [ -n "$work" ] || exit 1
mkdir -p "$work"
work=$(realpath "$work")
[ -d "$work" ] && [ "$work" != / ] || exit 1
lock=/home/vmlab/src/stc/win3d-gpu-AMD1.lock

if [ -n "${VMLAB_TARGET_ROOT:-}" ]; then
    cache=$VMLAB_TARGET_ROOT/.ci-cache
    target=$VMLAB_TARGET_ROOT/hv
else
    cache=$PWD/.ci-cache
    target=$PWD/target
fi
virgl=${VIRGL:-$cache/$(python3 build/hv.py cache-key | cut -d= -f2)}
[ -d "$virgl/lib" ] || { echo "no virgl cache at $virgl: run just ci::hv-lint first" >&2; exit 1; }

CARGO_TARGET_DIR=$target PKG_CONFIG_PATH=$virgl/lib/pkgconfig \
    RUSTFLAGS="--cfg vmlab_ci_no_kvm --cfg vmlab_ci_no_host_assets" \
    cargo test -p vmlab-hv-devices --lib --no-run --message-format=json > "$work/build.json"
bin=$(python3 -c '
import json, sys
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "vmlab_hv_devices":
        print(m["executable"])
' "$work/build.json" | tail -1)
[ -n "$bin" ] || { echo "no test binary" >&2; exit 1; }
cp "$bin" "$work/devices-tests"
git rev-parse HEAD > "$work/commit.txt"

# Cargo embeds absolute manifest paths in the AGX tests that read corpora.
# Mount the checkout at the same path so those lookups work on lavapipe.
docker run --rm --device /dev/udmabuf -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
    -v "$checkout:$checkout:ro" -v "$work:/w" -v "$virgl/lib:/virgl:ro" \
    archlinux:latest bash -c 'set -eu
        pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader libepoxy libdrm mesa > /w/pacman.log
        pacman -Q vulkan-swrast vulkan-icd-loader > /w/versions-arch.txt
        status=0
        LD_LIBRARY_PATH=/virgl VMLAB_HV_TEST_REQUIRE_VULKAN=1 RUST_TEST_THREADS=1 \
            VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1) \
            /w/devices-tests apple::agx --nocapture > /w/lavapipe.log 2>&1 || status=$?
        echo "exit $status" >> /w/lavapipe.log
        chown -R "$HOST_UID:$HOST_GID" /w'

# The same tests on the host GPU, the render node of the description.
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
    VMLAB_HV_TEST_AGX_RENDER_NODE=/dev/dri/renderD129 VMLAB_HV_TEST_REQUIRE_VULKAN=1 \
    LD_LIBRARY_PATH=$virgl/lib RUST_TEST_THREADS=1 \
    flock -w 3600 "$lock" timeout 1800 "$work/devices-tests" apple::agx::render_tests --nocapture \
    > "$work/radv.log" 2>&1 || echo "radv exit $?" >> "$work/radv.log"
pacman -Q mesa vulkan-radeon vulkan-icd-loader > "$work/versions.txt" 2>&1 || true
echo "$work"

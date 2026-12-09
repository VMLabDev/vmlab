#!/bin/bash
# GZ25 of hv/docs/plans/phase-asahi/GS1-GPU.md: the tests of apple::agx
# (the occlusion queries and the draws that kernels write of GZ25 among
# them) on lavapipe, in the container of measure/gz6/run.sh, built from the
# checkout this runs in, into the work folder b1861 on helios, with the
# shared virgl cache. The checkout is mounted at its own path, where the
# tests read the corpus. No host GPU is used (MD15). Run as vmlab from the
# root of the checkout.
set -eu
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=/home/vmlab/src/stc/b1861
src=$PWD
[ -f "$src/hv/crates/vmlab-hv-devices/Cargo.toml" ] || { echo "run from the root of a checkout" >&2; exit 1; }
work=$b/host
[ -n "$work" ] && [ "$work" != / ] || exit 1
mkdir -p "$work"
git log --oneline -1
virgl=/var/build/cache/vmlab/stc/.ci-cache/$(python3 build/hv.py cache-key | cut -d= -f2)
[ -d "$virgl/lib" ] || { echo "no virgl cache at $virgl" >&2; exit 1; }
CARGO_BUILD_JOBS=8 CARGO_TARGET_DIR=$b/vt/hv PKG_CONFIG_PATH=$virgl/lib/pkgconfig \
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
docker run --rm --device /dev/udmabuf -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
    -v "$work:/w" -v "$src:$src:ro" -v "$virgl/lib:/virgl:ro" archlinux:latest bash -c 'set -eu
        pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader libepoxy libdrm mesa > /w/pacman.log
        pacman -Q vulkan-swrast vulkan-icd-loader > /w/versions-arch.txt
        status=0
        LD_LIBRARY_PATH=/virgl VMLAB_HV_TEST_REQUIRE_VULKAN=1 RUST_TEST_THREADS=1 \
            VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1) \
            /w/devices-tests apple::agx --nocapture > /w/lavapipe.log 2>&1 || status=$?
        echo "exit $status" >> /w/lavapipe.log
        chown -R "$HOST_UID:$HOST_GID" /w'
tail -5 "$work/lavapipe.log"

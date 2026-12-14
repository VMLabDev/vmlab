#!/usr/bin/env bash
# card #2254: lvp-test.sh <filter>: the lib tests of vmlab-hv-devices that match the filter on lavapipe in a throwaway archlinux container (MD15), a Vulkan device required.
# check-shell-paths: no-errexit the exit status is reported
set -u
b=/home/vmlab/src/stc/b2254
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src/hv" || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
bin=$(cargo test -q --release -p vmlab-hv-devices --lib --no-run --message-format=json | python3 -c '
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "vmlab_hv_devices":
        print(m["executable"])
' | tail -1)
[ -x "$bin" ] || exit 1
mkdir -p "$b/lvp"
docker run --rm -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" -e FILTER="$1" \
	-v "$b/lvp:/out" -v "$b/src:$b/src:ro" -v "$bin:/in/tests:ro" archlinux:latest bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /out" EXIT
pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader libepoxy libdrm mesa \
	virglrenderer libpulse libpipewire libx11 libva >/out/pacman.log 2>&1
pacman -Q vulkan-swrast vulkan-icd-loader mesa >/out/versions-lavapipe.txt
icd=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1)
cd /tmp
VK_DRIVER_FILES="$icd" VMLAB_HV_TEST_REQUIRE_VULKAN=1 /in/tests --test-threads 1 --nocapture "$FILTER"
' >"$b/lvp/test-$(echo "$1" | tr -c 'A-Za-z0-9_\n' '_').log" 2>&1
r=$?
echo "lvp-test $1 exit $r"
exit $r

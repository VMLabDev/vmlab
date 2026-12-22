#!/usr/bin/env bash
# MD15 keeps software Vulkan off the host. Mount only the libtest binary
# and its virgl dependency, with no host devices or guest assets.
set -euo pipefail
tests=$(realpath "${1:?give the vmlab-hv-devices test binary}")
virgl=$(realpath "${2:?give the virgl lib directory}")
[ -x "$tests" ] && [ -d "$virgl" ] || exit 1

docker run --rm -v "$tests:/in/devices:ro" -v "$virgl:/virgl:ro" \
	archlinux:latest bash -euc '
pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader libepoxy libdrm mesa \
	libpulse libpipewire libx11 libva >/dev/null
pacman -Q vulkan-swrast vulkan-icd-loader
icds=(/usr/share/vulkan/icd.d/lvp_icd*.json)
[[ -f "${icds[0]}" ]] || { echo "no lavapipe ICD" >&2; exit 1; }
cd /tmp
echo "agx-render: 0 listed exceptions"
LD_LIBRARY_PATH=/virgl VK_DRIVER_FILES="${icds[0]}" VMLAB_HV_TEST_REQUIRE_VULKAN=1 \
	/in/devices apple::agx::render_tests:: --nocapture --test-threads 1
'

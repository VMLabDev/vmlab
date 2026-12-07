#!/usr/bin/env bash
# GZ1 of hv/docs/plans/phase-asahi/GS1-GPU.md: build gz1probe and run it on
# helios, on the host GPU and on the CI's software Vulkan. Writes the logs
# into the work directory given. Run as the account vmlab.
#
#   run.sh <work-dir> <source-dir>
#
# The host GPU is renderD129 only (C2 of card #1683), through RADV's ICD
# alone, so no other driver opens a device, under the lock
# win3d-gpu-AMD1.lock for at most 30 minutes. The software Vulkan is
# lavapipe of Ubuntu 24.04's mesa-vulkan-drivers, the package that
# `ci::hv-test-native-deps-install` installs on the CI runner
# (build/hv-pins.toml, group `test`), in a throwaway ubuntu:24.04 container.
set -eu

work=${1:?give a work directory}
src=${2:?give the directory of gz1probe.c}
[ "$work" != / ] && [ -n "$work" ] || exit 1
mkdir -p "$work"
work=$(realpath "$work")
src=$(realpath "$src")
[ -d "$work" ] && [ "$work" != / ] || exit 1
[ -d "$src" ] && [ "$src" != / ] || exit 1
lock=/home/vmlab/src/stc/win3d-gpu-AMD1.lock

for f in gz1probe.c fill.comp bda.comp; do
    cp "$src/$f" "$work/$f"
done
cd "$work"
glslangValidator --version | head -1 > versions.txt
glslangValidator -V --target-env vulkan1.2 -o fill.spv fill.comp > /dev/null
glslangValidator -V --target-env vulkan1.2 -o bda.spv bda.comp > /dev/null
gcc -O2 -Wall -o gz1probe gz1probe.c -lvulkan
pacman -Q linux-cachyos mesa vulkan-radeon vulkan-icd-loader >> versions.txt 2>&1 || true
uname -r >> versions.txt

# GU2 needs no GPU.
./gz1probe pages > pages.log

# GH1 to GH5 and GU1 on the host GPU.
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
    flock -w 3600 "$lock" timeout 1800 ./gz1probe facts drm:129 "$work" > radv.log 2>&1 || echo "radv exit $?" >> radv.log

# The same on lavapipe, as CI has it, with /dev/udmabuf passed in. The
# host's Vulkan headers are newer than Ubuntu's and are only headers: the
# loader is Ubuntu's.
docker run --rm --network host --device /dev/udmabuf -v "$work:/gz1" \
    -v /usr/include/vulkan:/hostinc/vulkan:ro -v /usr/include/vk_video:/hostinc/vk_video:ro \
    ubuntu:24.04 bash -c 'set -eu
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -q > /dev/null
        apt-get install -y -q --no-install-recommends gcc libc6-dev libvulkan-dev mesa-vulkan-drivers > /dev/null
        dpkg-query -W mesa-vulkan-drivers libvulkan1 > /gz1/versions-ubuntu.txt
        gcc -O2 -I/hostinc -o /tmp/gz1probe /gz1/gz1probe.c -lvulkan
        VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1) \
            /tmp/gz1probe facts llvmpipe /gz1' > lavapipe.log 2>&1 || echo "lavapipe exit $?" >> lavapipe.log
echo "$work"

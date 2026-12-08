#!/usr/bin/env bash
# GZ21 of hv/docs/plans/phase-asahi/GS1-GPU.md (GU16): build gz21probe and
# its shaders and run them on helios, on the host GPU and on two software
# Vulkans. Writes the logs into the work directory given. Run as the
# account vmlab.
#
#   probe.sh <work-dir> <source-dir>
#
# The host GPU is renderD129 only (C2), through RADV's ICD alone, so no
# other driver opens a device, under the lock win3d-gpu-AMD1.lock for at
# most 30 minutes. Helios has no software Vulkan (MD15), so lavapipe runs
# twice in throwaway containers: Arch's vulkan-swrast in archlinux:latest,
# the container of measure/gz6/run.sh, and Ubuntu 24.04's
# mesa-vulkan-drivers, the package of the CI runner (build/hv-pins.toml,
# group `test`). GZ21_SKIP_RADV=1 leaves the host GPU out.
set -eu

work=${1:?give a work directory}
src=${2:?give the directory of gz21probe.c}
[ "$work" != / ] && [ -n "$work" ] || exit 1
mkdir -p "$work"
work=$(realpath "$work")
src=$(realpath "$src")
[ -d "$work" ] && [ "$work" != / ] || exit 1
[ -d "$src" ] && [ "$src" != / ] || exit 1
lock=/home/vmlab/src/stc/win3d-gpu-AMD1.lock

for f in gz21probe.c full.vert flat.frag index.frag mrt.frag local.frag; do
    cp "$src/$f" "$work/$f"
done
cd "$work"
glslangValidator --version | head -1 > versions.txt
glsl() {
    out=$1
    shift
    glslangValidator -V --target-env vulkan1.3 -o "$out" "$@" > /dev/null
}
glsl full.vert.spv full.vert
glsl full-layer.vert.spv -DLAYER full.vert
glsl flat.frag.spv flat.frag
glsl index.frag.spv index.frag
glsl mrt.frag.spv mrt.frag
glsl local.frag.spv local.frag
: > spirv.log
for m in *.spv; do
    status=ok
    spirv-val --target-env vulkan1.3 "$m" >> spirv.log 2>&1 || status=INVALID
    echo "$m = $status" >> spirv.log
done
gcc -O2 -Wall -o gz21probe gz21probe.c -lvulkan
pacman -Q linux-cachyos mesa vulkan-radeon vulkan-icd-loader glslang spirv-tools >> versions.txt 2>&1 || true
uname -r >> versions.txt

# The host GPU.
if [ -z "${GZ21_SKIP_RADV:-}" ]; then
    VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
        flock -w 3600 "$lock" timeout 1800 ./gz21probe drm:129 "$work" > radv.log 2>&1 || echo "radv exit $?" >> radv.log
fi

# Lavapipe of Arch, as measure/gz6/run.sh has it. The probe is the host's
# binary: the container is the same distribution.
docker run --rm -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
    -v "$work:/w" archlinux:latest bash -c 'set -eu
        pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader > /w/pacman.log
        pacman -Q vulkan-swrast vulkan-icd-loader llvm-libs > /w/versions-arch.txt
        status=0
        VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1) \
            /w/gz21probe llvmpipe /w > /w/lavapipe-arch.log 2>&1 || status=$?
        [ "$status" = 0 ] || echo "lavapipe exit $status" >> /w/lavapipe-arch.log
        chown -R "$HOST_UID:$HOST_GID" /w'

# Lavapipe of Ubuntu 24.04, as the CI runner has it. The host's Vulkan
# headers are newer than Ubuntu's and are only headers: the loader is
# Ubuntu's.
docker run --rm --network host -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
    -v "$work:/w" \
    -v /usr/include/vulkan:/hostinc/vulkan:ro -v /usr/include/vk_video:/hostinc/vk_video:ro \
    ubuntu:24.04 bash -c 'set -eu
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -q > /dev/null
        apt-get install -y -q --no-install-recommends gcc libc6-dev libvulkan-dev mesa-vulkan-drivers > /dev/null
        dpkg-query -W mesa-vulkan-drivers libvulkan1 > /w/versions-ubuntu.txt
        gcc -O2 -I/hostinc -o /tmp/gz21probe /w/gz21probe.c -lvulkan
        status=0
        VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1) \
            /tmp/gz21probe llvmpipe /w > /w/lavapipe-ubuntu.log 2>&1 || status=$?
        [ "$status" = 0 ] || echo "lavapipe exit $status" >> /w/lavapipe-ubuntu.log
        chown -R "$HOST_UID:$HOST_GID" /w'
echo "$work"

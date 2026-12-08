#!/usr/bin/env bash
# GZ13 of hv/docs/plans/phase-asahi/GS1-GPU.md: build gz13probe and its
# kernels and run them on helios, on the host GPU and on two software
# Vulkans. Writes the logs into the work directory given. Run as the
# account vmlab.
#
#   run.sh <work-dir> <source-dir>
#
# The host GPU is renderD129 only (C2), through RADV's ICD alone, so no
# other driver opens a device, under the lock win3d-gpu-AMD1.lock for at
# most 30 minutes. Helios has no software Vulkan (GZ1-REPORT.md, F2), so
# lavapipe runs twice in throwaway containers: Arch's vulkan-swrast in
# archlinux:latest, the container of measure/gz6/run.sh, and Ubuntu 24.04's
# mesa-vulkan-drivers, the package of the CI runner (build/hv-pins.toml,
# group `test`). GZ13_SKIP_RADV=1 leaves the host GPU out.
set -eu

work=${1:?give a work directory}
src=${2:?give the directory of gz13probe.c}
[ "$work" != / ] && [ -n "$work" ] || exit 1
mkdir -p "$work"
work=$(realpath "$work")
src=$(realpath "$src")
[ -d "$work" ] && [ "$work" != / ] || exit 1
[ -d "$src" ] && [ "$src" != / ] || exit 1
lock=/home/vmlab/src/stc/win3d-gpu-AMD1.lock

for f in gz13probe.c limits.comp plain.comp atomics.comp layout.comp order.comp prefix.comp image.comp; do
    cp "$src/$f" "$work/$f"
done
cd "$work"
glslangValidator --version | head -1 > versions.txt
spirv-as --version | head -1 >> versions.txt
glsl() {
    out=$1
    shift
    glslangValidator -V --target-env vulkan1.3 -o "$out" "$@" > /dev/null
}
glsl limits.spv limits.comp
glsl limits-32k.spv -DBYTES=32768 limits.comp
glsl plain.spv plain.comp
glsl atomics-address.spv atomics.comp
glsl atomics-workgroup.spv -DMEM_WG atomics.comp
glsl layout-address.spv layout.comp
glsl layout-address-coherent.spv -DQUAL=coherent layout.comp
glsl layout-workgroup.spv -DMEM_WG layout.comp
glsl layout-workgroup-32k.spv -DMEM_WG -DBYTES=32768 layout.comp
for width in 8 16 32; do
    for bar in 0 1 2; do
        glsl "order-$width-$bar.spv" "-DWIDTH=$width" "-DBAR=$bar" order.comp
    done
    for first in 8 16 32; do
        glsl "order-$width-1-after$first.spv" "-DWIDTH=$width" -DBAR=1 "-DFIRST=$first" order.comp
        glsl "order-$width-1-after$first-coherent.spv" "-DWIDTH=$width" -DBAR=1 "-DFIRST=$first" -DQUAL=coherent order.comp
    done
done
glsl prefix-address-plain.spv prefix.comp
glsl prefix-address-single.spv -DQUAL=coherent prefix.comp
glsl prefix-address-alternate.spv -DQUAL=coherent -DALTERNATE prefix.comp
glsl prefix-workgroup-single.spv -DSLOTS_WG prefix.comp
glsl prefix-workgroup-alternate.spv -DSLOTS_WG -DALTERNATE prefix.comp
glsl image-float.spv -DKIND=image2D image.comp
glsl image-int.spv -DKIND=iimage2D image.comp
glsl image-uint.spv -DKIND=uimage2D image.comp
# GLSL has no atomic subtraction. The add of 7 becomes OpAtomicISub.
for m in atomics-address atomics-workgroup; do
    spirv-dis -o "$m.spvasm" "$m.spv"
    sed -i -E '/OpAtomicIAdd .*%uint_7$/s/OpAtomicIAdd/OpAtomicISub/' "$m.spvasm"
    [ "$(grep -c 'OpAtomicISub' "$m.spvasm")" = 1 ] || { echo "no OpAtomicISub in $m" >&2; exit 1; }
    spirv-as --target-env vulkan1.3 -o "$m.spv" "$m.spvasm"
done
: > spirv.log
for m in *.spv; do
    status=ok
    spirv-val --target-env vulkan1.3 --scalar-block-layout "$m" >> spirv.log 2>&1 || status=INVALID
    # The instructions that the report names, counted.
    echo "$m = $status, $(spirv-dis "$m" | grep -cE 'OpControlBarrier') OpControlBarrier, $(spirv-dis "$m" | grep -cE 'OpAtomic') OpAtomic" >> spirv.log
done
spirv-dis atomics-address.spv | grep -oE 'OpAtomic[A-Za-z]+' | sort | uniq -c > atomics.txt
gcc -O2 -Wall -o gz13probe gz13probe.c -lvulkan
pacman -Q linux-cachyos mesa vulkan-radeon vulkan-icd-loader glslang spirv-tools >> versions.txt 2>&1 || true
uname -r >> versions.txt

# The host GPU.
if [ -z "${GZ13_SKIP_RADV:-}" ]; then
    VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
        flock -w 3600 "$lock" timeout 1800 ./gz13probe drm:129 "$work" > radv.log 2>&1 || echo "radv exit $?" >> radv.log
fi

# Lavapipe of Arch, as measure/gz6/run.sh has it. The probe is the host's
# binary: the container is the same distribution.
docker run --rm -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" -e GZ13_GROUPS="${GZ13_GROUPS:-}" \
    -v "$work:/w" archlinux:latest bash -c 'set -eu
        pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader > /w/pacman.log
        pacman -Q vulkan-swrast vulkan-icd-loader llvm-libs > /w/versions-arch.txt
        status=0
        VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1) \
            /w/gz13probe llvmpipe /w > /w/lavapipe-arch.log 2>&1 || status=$?
        [ "$status" = 0 ] || echo "lavapipe exit $status" >> /w/lavapipe-arch.log
        chown -R "$HOST_UID:$HOST_GID" /w'

# Lavapipe of Ubuntu 24.04, as the CI runner has it. The host's Vulkan
# headers are newer than Ubuntu's and are only headers: the loader is
# Ubuntu's.
docker run --rm --network host -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
    -e GZ13_GROUPS="${GZ13_GROUPS:-}" -v "$work:/w" \
    -v /usr/include/vulkan:/hostinc/vulkan:ro -v /usr/include/vk_video:/hostinc/vk_video:ro \
    ubuntu:24.04 bash -c 'set -eu
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -q > /dev/null
        apt-get install -y -q --no-install-recommends gcc libc6-dev libvulkan-dev mesa-vulkan-drivers > /dev/null
        dpkg-query -W mesa-vulkan-drivers libvulkan1 > /w/versions-ubuntu.txt
        gcc -O2 -I/hostinc -o /tmp/gz13probe /w/gz13probe.c -lvulkan
        status=0
        VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1) \
            /tmp/gz13probe llvmpipe /w > /w/lavapipe-ubuntu.log 2>&1 || status=$?
        [ "$status" = 0 ] || echo "lavapipe exit $status" >> /w/lavapipe-ubuntu.log
        chown -R "$HOST_UID:$HOST_GID" /w'
echo "$work"

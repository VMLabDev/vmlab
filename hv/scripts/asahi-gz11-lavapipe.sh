#!/usr/bin/env bash
# The seam of asahi GZ11 on the software Vulkan (card GZ11b, L1 of
# hv/docs/plans/phase-asahi/GZ11-REPORT.md): the test
# the_known_picture_of_mesa_asahi_reaches_the_screen_and_matches_the_reference
# of vmlab-hv-tests' s1_apple, and after it the seam of GZ20 (the proof of
# GS2), the_proof_scene_of_gs2_on_mesa_asahi_reaches_the_screen_and_matches_the_reference,
# and the seam of GZ29 (the proof of GS3, the known picture through Vulkan),
# the_vulkan_picture_of_honeykrisp_reaches_the_screen_and_matches_the_reference,
# and the gate's sample of the Vulkan baseline of GZ28,
# the_deqp_vk_sample_of_gz28_passes (the fork kernel of the stage gz22 with
# the image of deqp-vk as its disk), with the agx GPU of the description on
# `render_device = "software"`, run in a throwaway archlinux:latest
# container with Arch's lavapipe (vulkan-swrast) as the only Vulkan driver.
# By MD15 no software Vulkan is installed on the host: the container is the
# only place it runs, as in measure/gz6/run.sh. The container gets
# /dev/udmabuf when the host has it (the import of guest RAM, GZ1), and no
# other device. It runs as root, so the test's VM permit counts in the
# container's /tmp only; `ci::hv-gate` runs it after its other tests.
#
#   hv/scripts/asahi-gz11-lavapipe.sh <inputs> <vmlab-hv> <s1_apple test binary> <virgl lib> <out>
#
# <inputs> is the directory that scripts/asahi-g1.sh prints, with
# linux-gz11.macho, gz11-reference.ppm, gz20-reference.ppm,
# gz29-reference.ppm, linux-gz22.macho and deqp-vk.img. <virgl lib> is the lib directory
# of the virglrenderer cache of `ci::hv-virgl-build`, which vmlab-hv links.
# Writes <out>/seam.log (also to stdout), <out>/versions.txt with the
# packages of the container, <out>/screenshot.ppm,
# <out>/gz20-screenshot.ppm and <out>/gz29-screenshot.ppm, and exits with
# the tests' status.
set -euo pipefail

inputs=${1:?give the inputs of asahi-g1.sh}
hv=${2:?give vmlab-hv}
tests=${3:?give the s1_apple test binary}
virgl=${4:?give the virgl lib directory}
out=${5:?give an output directory}
[ -n "$out" ] && [ "$out" != / ] || exit 1
mkdir -p "$out"
out=$(realpath "$out")
[ -d "$out" ] && [ "$out" != / ] || exit 1
linux=$(realpath "$inputs/linux-gz11.macho")
reference=$(realpath "$inputs/gz11-reference.ppm")
reference20=$(realpath "$inputs/gz20-reference.ppm")
reference29=$(realpath "$inputs/gz29-reference.ppm")
linux22=$(realpath "$inputs/linux-gz22.macho")
deqp=$(realpath "$inputs/deqp-vk.img")
hv=$(realpath "$hv")
tests=$(realpath "$tests")
virgl=$(realpath "$virgl")
for file in "$linux" "$reference" "$reference20" "$reference29" "$linux22" "$deqp" "$hv" "$tests"; do
	[ -s "$file" ] || { echo "asahi-gz11-lavapipe: no $file" >&2; exit 1; }
done
[ -d "$virgl" ] || { echo "asahi-gz11-lavapipe: no $virgl" >&2; exit 1; }
rm -f -- "$out/seam.log" "$out/versions.txt" "$out/screenshot.ppm" "$out/gz20-screenshot.ppm" "$out/gz29-screenshot.ppm"
devices=()
if [ -e /dev/udmabuf ]; then
	devices=(--device /dev/udmabuf)
fi

status=0
docker run --rm "${devices[@]}" \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$out:/out" -v "$virgl:/virgl:ro" \
	-v "$linux:/in/linux-gz11.macho:ro" -v "$reference:/in/gz11-reference.ppm:ro" \
	-v "$reference20:/in/gz20-reference.ppm:ro" -v "$reference29:/in/gz29-reference.ppm:ro" \
	-v "$linux22:/in/linux-gz22.macho:ro" -v "$deqp:/in/deqp-vk.img:ro" \
	-v "$hv:/in/vmlab-hv:ro" -v "$tests:/in/s1_apple:ro" \
	archlinux:latest bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /out" EXIT
# Lavapipe and the loader, and the libraries that vmlab-hv links.
pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader libepoxy libdrm mesa \
	libpulse libpipewire libx11 libva >/out/pacman.log 2>&1
if LD_LIBRARY_PATH=/virgl ldd /in/vmlab-hv | grep "not found"; then
	echo "vmlab-hv lacks a library in the container" >&2
	exit 1
fi
pacman -Q vulkan-swrast vulkan-icd-loader mesa >/out/versions.txt
icd=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1)
[ -n "$icd" ] && [ -f "$icd" ] || { echo "no lavapipe ICD" >&2; exit 1; }
cd /tmp
LD_LIBRARY_PATH=/virgl VK_DRIVER_FILES="$icd" \
	VMLAB_HV_BIN=/in/vmlab-hv \
	VMLAB_HV_TEST_APPLE_GZ11_LINUX=/in/linux-gz11.macho \
	VMLAB_HV_TEST_APPLE_GZ11_REFERENCE=/in/gz11-reference.ppm \
	VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE=software \
	VMLAB_HV_TEST_APPLE_GZ11_SCREENSHOT=/out/screenshot.ppm \
	VMLAB_HV_TEST_APPLE_GZ20_REFERENCE=/in/gz20-reference.ppm \
	VMLAB_HV_TEST_APPLE_GZ20_SCREENSHOT=/out/gz20-screenshot.ppm \
	VMLAB_HV_TEST_APPLE_GZ29_REFERENCE=/in/gz29-reference.ppm \
	VMLAB_HV_TEST_APPLE_GZ29_SCREENSHOT=/out/gz29-screenshot.ppm \
	VMLAB_HV_TEST_APPLE_GZ22_LINUX=/in/linux-gz22.macho \
	VMLAB_HV_TEST_APPLE_GZ22_DEQP=/in/deqp-vk.img \
	/in/s1_apple --exact the_known_picture_of_mesa_asahi_reaches_the_screen_and_matches_the_reference \
	the_proof_scene_of_gs2_on_mesa_asahi_reaches_the_screen_and_matches_the_reference \
	the_vulkan_picture_of_honeykrisp_reaches_the_screen_and_matches_the_reference \
	the_deqp_vk_sample_of_gz28_passes \
	--nocapture --test-threads 1
' 2>&1 | tee "$out/seam.log" || status=$?
echo "asahi-gz11-lavapipe: exit $status" | tee -a "$out/seam.log"
exit "$status"

#!/usr/bin/env bash
# The Vulkan tests of asahi GS3 for the guest (GP-i and GD24 of
# hv/docs/plans/phase-asahi/GS1-GPU.md, card GZ22): `deqp-vk` of VK-GL-CTS
# at the pin of GW8 (the tag opengl-es-cts-3.2.14.1, commit 067e8832, the
# pin of hv/scripts/agx-deqp.sh) cross-built for aarch64 for Linux without
# a window system (the target `vulkan_headless`: the platform of `lnx` with
# the headless WSI only, which loads libvulkan.so.1; the target `default`
# without X11 or Wayland has no Vulkan platform), with its
# data and the case lists of GZ28, as an ext4 image that the guest mounts
# from the NVMe namespace of the machine (`/dev/nvme0n1`, no partition).
#
#   hv/scripts/asahi-deqp-vk.sh <work-dir>
#
# Prints the path of the image. Its root holds /deqp-vk/deqp-vk, the data
# beside it (/deqp-vk/vulkan), /deqp-vk/lib with the libraries of the
# program that glibc does not provide (glibc and the Vulkan loader come
# from the initramfs of hv/scripts/asahi-mesa.sh), and /caselists with one
# file per group of GZ28, the names taken from the must-pass list
# `vk-default` of the tree; card GZ27c adds the two sparse groups of its
# baselines (`sparse_resources.image_sparse_residency.2d` and
# `sparse_resources.buffer.ssbo`), and card GZ26c the render pass and
# multiview groups of its baselines
# (`renderpasses.renderpass1.suballocation.simple` and `multiview.masks`),
# card GZ31 the fifteen groups of its sample baseline, and card GZ33d the
# groups of its sample that neither GZ28 nor GZ31 sampled.
# Everything runs in a Debian container (docker)
# with the arm64 cross compiler, as asahi-mesa.sh's build does; the
# container is given no device of the host. Nothing of the tests enters
# the repo.
set -euo pipefail

CTS_TAG=opengl-es-cts-3.2.14.1
CTS_COMMIT=067e8832
IMAGE=${ASAHI_MESA_IMAGE:-debian:trixie}

work=${1:-}
if [ -z "$work" ] || [ "$work" = "/" ]; then
	echo "usage: $0 <work-dir>" >&2
	exit 2
fi
mkdir -p "$work"
work=$(cd "$work" && pwd)
[ -n "$work" ] && [ -d "$work" ] && [ "$work" != "/" ] || exit 1

docker run --rm --network host \
	-e CTS_TAG="$CTS_TAG" -e CTS_COMMIT="$CTS_COMMIT" \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
export DEBIAN_FRONTEND=noninteractive
dpkg --add-architecture arm64
apt-get update -q >/w/apt.log 2>&1
apt-get install -y -q --no-install-recommends \
	build-essential crossbuild-essential-arm64 ca-certificates git curl \
	cmake ninja-build python3 python3-lxml pkgconf e2fsprogs >>/w/apt.log 2>&1
if [ ! -d /w/cts ]; then
	git clone -q --depth 1 --branch "$CTS_TAG" \
		https://github.com/KhronosGroup/VK-GL-CTS.git /w/cts
fi
case "$(git -c safe.directory=/w/cts -C /w/cts rev-parse HEAD)" in
"$CTS_COMMIT"*) ;;
*) echo "VK-GL-CTS is not at $CTS_COMMIT" >&2; exit 1 ;;
esac
git config --global --add safe.directory "*"
if [ ! -f /w/cts-fetched ]; then
	(cd /w/cts && python3 external/fetch_sources.py >/w/cts-fetch.log 2>&1)
	touch /w/cts-fetched
fi
if [ ! -f /w/cts-build/build.ninja ] || ! grep -q "^DEQP_TARGET:.*=vulkan_headless$" /w/cts-build/CMakeCache.txt; then
	rm -rf /w/cts-build
	cmake -S /w/cts -B /w/cts-build -G Ninja -DCMAKE_BUILD_TYPE=Release \
		-DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=aarch64 \
		-DCMAKE_C_COMPILER=aarch64-linux-gnu-gcc \
		-DCMAKE_CXX_COMPILER=aarch64-linux-gnu-g++ \
		-DCMAKE_FIND_ROOT_PATH=/usr/aarch64-linux-gnu \
		-DCMAKE_FIND_ROOT_PATH_MODE_PROGRAM=NEVER \
		-DCMAKE_FIND_ROOT_PATH_MODE_LIBRARY=ONLY \
		-DCMAKE_FIND_ROOT_PATH_MODE_INCLUDE=ONLY \
		-DCMAKE_FIND_ROOT_PATH_MODE_PACKAGE=ONLY \
		-DDEQP_TARGET=vulkan_headless \
		>/w/cts-cmake.log 2>&1
fi
ninja -C /w/cts-build -j 8 deqp-vk >/w/cts-ninja.log 2>&1
out=/w/cts-build/external/vulkancts/modules/vulkan
rm -rf /w/root
mkdir -p /w/root/deqp-vk/lib /w/root/caselists
cp "$out/deqp-vk" /w/root/deqp-vk/deqp-vk
aarch64-linux-gnu-strip --strip-unneeded /w/root/deqp-vk/deqp-vk
cp -a "$out/vulkan" /w/root/deqp-vk/vulkan
# The libraries of the program that are not glibc, from the distribution.
for name in $(aarch64-linux-gnu-readelf -d /w/root/deqp-vk/deqp-vk | sed -n "s/.*(NEEDED).*\[\(.*\)\]/\1/p"); do
	case "$name" in
	libc.so.* | libm.so.* | libdl.so.* | libpthread.so.* | librt.so.* | ld-linux-*) continue ;;
	esac
	src=""
	for d in /usr/aarch64-linux-gnu/lib /usr/lib/aarch64-linux-gnu /lib/aarch64-linux-gnu; do
		if [ -e "$d/$name" ]; then src="$d/$name"; break; fi
	done
	[ -n "$src" ] || { echo "no $name for deqp-vk" >&2; exit 1; }
	cp "$(realpath "$src")" "/w/root/deqp-vk/lib/$name"
done
# The case lists of GZ28, by group, from the must-pass list vk-default, and
# those of descriptor_indexing for the baseline of GZ24 and of
# query_pool.occlusion_query for that of GZ25b, and those of
# renderpasses.renderpass1.suballocation.simple and multiview.masks for
# GZ26c (the tree also holds a renderpass.txt of the old names, which
# vk-default.txt does not list and deqp-vk does not run).
mustpass=/w/cts/external/vulkancts/mustpass/main/vk-default
for group in api.smoke \
	draw.dynamic_rendering.primary_cmd_buff.basic_draw \
	draw.dynamic_rendering.primary_cmd_buff.indexed_draw \
	draw.dynamic_rendering.primary_cmd_buff.indirect_draw \
	compute.pipeline.basic glsl texture query_pool geometry tessellation \
	sparse_resources.image_sparse_residency.2d sparse_resources.buffer.ssbo \
	descriptor_indexing query_pool.occlusion_query \
	renderpasses.renderpass1.suballocation.simple multiview.masks; do
	cat "$mustpass"/*.txt | grep -F "dEQP-VK.$group." >"/w/root/caselists/$group.txt" || true
	[ -s "/w/root/caselists/$group.txt" ] || { echo "no cases of $group" >&2; exit 1; }
done
# The groups of GZ31 (the sample baseline of the groups GZ28 left out), by
# their names at the pin and from the folders of vk-default too (`pipeline`
# and `image` are lists in folders): `api` without `api.smoke`, which GZ28
# ran; `pipeline.monolithic` alone, the other seven folders of `pipeline`
# running the same tests with another way of building the pipeline;
# `renderpasses` (named `renderpass` on the card) without its `dynamic_rendering`,
# which is the list `renderpasses.dynamic_rendering` (the
# `dynamic_rendering` of the card).
for group in api pipeline.monolithic image memory ssbo ubo binding_model synchronization \
	spirv_assembly renderpasses renderpasses.dynamic_rendering robustness rasterization \
	fragment_operations clipping; do
	cat "$mustpass"/*.txt "$mustpass"/*/*.txt | grep -F "dEQP-VK.$group." |
		grep -v -F -e "dEQP-VK.api.smoke." -e "dEQP-VK.renderpasses.dynamic_rendering." |
		awk "!seen[\$0]++" >"/w/root/caselists/$group.txt" || true
	if [ "$group" = renderpasses.dynamic_rendering ]; then
		cat "$mustpass"/*.txt | grep -F "dEQP-VK.$group." >"/w/root/caselists/$group.txt" || true
	fi
	[ -s "/w/root/caselists/$group.txt" ] || { echo "no cases of $group" >&2; exit 1; }
done
# The groups of GZ33d (the groups that neither GZ28 nor GZ31 sampled and
# that the Asahi driver exposes), whole, from the folders of vk-default
# too. They replace the partial lists above of the same name (texture,
# glsl and the others GZ28 took whole are the same list again).
for group in shader_object transform_feedback synchronization2 ycbcr compute subgroups \
	wsi draw texture glsl sparse_resources query_pool memory_model reconvergence \
	drm_format_modifiers tessellation graphicsfuzz dynamic_state multiview geometry \
	descriptor_indexing info device_group depth imageless_framebuffer; do
	cat "$mustpass"/*.txt "$mustpass"/*/*.txt | grep -F "dEQP-VK.$group." |
		awk "!seen[\$0]++" >"/w/root/caselists/$group.txt" || true
	[ -s "/w/root/caselists/$group.txt" ] || { echo "no cases of $group" >&2; exit 1; }
done
# The image: ext4 in blocks of 4096 bytes, the logical block of the ANS2
# (card Z11), with a quarter more room than the files take.
kib=$(du -sk /w/root | cut -f1)
rm -f /w/deqp-vk.img
mke2fs -q -F -t ext4 -b 4096 -L deqp-vk -E root_owner=0:0 -d /w/root \
	/w/deqp-vk.img "$((kib + kib / 4 + 16384))k"
du -sh /w/root/deqp-vk/deqp-vk /w/root/deqp-vk/vulkan /w/root/deqp-vk/lib /w/root/caselists /w/deqp-vk.img >/w/sizes.txt
'
echo "$work/deqp-vk.img"

#!/bin/bash
# GZ26b2d of hv/docs/plans/phase-asahi/GS1-GPU.md (multisampled textures in a draw,
# fragment-shader stores, layered and depth or stencil multisampled targets). Run
# as vmlab on helios from the checkout of the branch.
#
#   run.sh lavapipe  the render tests of apple::agx on lavapipe (MD15), in
#                    the archlinux container of measure/gz6/run.sh
#   run.sh assets    builds the assets of the seam and runs nothing
#   run.sh seam      the seam, gs3-vk samples (local read)
#   run.sh radv      the multisampled render tests of apple::agx on RADV,
#                    renderD129, under the same lock (2 samples, which
#                    lavapipe lacks)
#
# The assets go to b1903/assets (the Mesa userland with gs3-vk, m1n1 and
# the kernel of the stage gz22; a folder of assets of another card may be
# copied there first, the scripts build on what they find). The seam runs
# on renderD129 through RADV's ICD alone, under C2's lock for at most 30
# minutes. The output goes to b1903/results/<what>-<time>.log.
# GZ26B2D_DIR is another work folder. lavapipe needs the virgl cache of
# `just ci::hv-lint` under VMLAB_TARGET_ROOT, or VIRGL. The checkout is
# mounted read-only at its own path, where the tests that read a corpus
# file at run time find it.
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ26B2D_DIR:-/home/vmlab/src/stc/b1903}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)" || exit 1
git log --oneline -1
mkdir -p "$b/results"
what=${1:-seam}
log=$b/results/$what-$(date +%Y%m%d-%H%M%S).log
if [ "$what" = lavapipe ]; then
	cache=${VMLAB_TARGET_ROOT:?set VMLAB_TARGET_ROOT}/.ci-cache
	virgl=${VIRGL:-$cache/$(python3 build/hv.py cache-key | cut -d= -f2)}
	[ -d "$virgl/lib" ] || { echo "no virgl cache at $virgl" >&2; exit 1; }
	w=$b/lavapipe
	mkdir -p "$w"
	CARGO_TARGET_DIR=$b/target-lvp PKG_CONFIG_PATH=$virgl/lib/pkgconfig CARGO_BUILD_JOBS=8 \
		RUSTFLAGS="--cfg vmlab_ci_no_kvm --cfg vmlab_ci_no_host_assets" \
		cargo test -p vmlab-hv-devices --lib --no-run \
		--message-format=json >"$w/build.json" || exit 1
	bin=$(python3 -c '
import json, sys
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "vmlab_hv_devices":
        print(m["executable"])
' "$w/build.json" | tail -1)
	[ -n "$bin" ] || exit 1
	cp "$bin" "$w/devices-tests" || exit 1
	docker run --rm --device /dev/udmabuf -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
		-v "$w:/w" -v "$virgl/lib:/virgl:ro" -v "$PWD:$PWD:ro" archlinux:latest bash -c 'set -eu
		pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader libepoxy libdrm mesa > /w/pacman.log
		pacman -Q vulkan-swrast vulkan-icd-loader > /w/versions-arch.txt
		status=0
		LD_LIBRARY_PATH=/virgl VMLAB_HV_TEST_REQUIRE_VULKAN=1 RUST_TEST_THREADS=1 \
			VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1) \
			/w/devices-tests apple::agx --nocapture > /w/lavapipe.log 2>&1 || status=$?
		echo "exit $status" >> /w/lavapipe.log
		chown -R "$HOST_UID:$HOST_GID" /w'
	cp "$w/lavapipe.log" "$log"
	tail -n 3 "$log"
	echo "lavapipe log $log"
	exit 0
fi
if [ "$what" = radv ]; then
	start=$(date +%s)
	CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8 cargo test -q -p vmlab-hv-devices --lib --no-run || exit 1
	VMLAB_HV_TEST_AGX_RENDER_NODE=/dev/dri/renderD129 VMLAB_HV_TEST_REQUIRE_VULKAN=1 \
		VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
		CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8 \
		flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
		cargo test -q -p vmlab-hv-devices --lib -- --nocapture --test-threads 1 \
		apple::agx::render_tests::a_multisampled apple::agx::render_tests::a_layered_multisampled \
		apple::agx::render_tests::a_draw_fetches_every_sample >"$log" 2>&1
	r=$?
	echo "$what exit $r in $(($(date +%s) - start)) s, log $log"
	exit 0
fi
cd hv || exit 1
d=$b/assets
mkdir -p "$d"
src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
[ -x "$userland/bin/gs3-vk" ] || exit 1
gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
[ -s "$gpu" ] || exit 1
disk=$d/empty.img
[ -s "$disk" ] || truncate -s 64M "$disk" || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run || exit 1
echo "assets: $gpu"
case "$what" in
assets) exit 0 ;;
seam) test=a_multisampled_image_on_mesa_honeykrisp_is_read_back_sample_by_sample ;;
*) echo "run.sh lavapipe | radv | assets | seam" >&2; exit 2 ;;
esac
start=$(date +%s)
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ22_DEQP="$disk" \
	VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE=/dev/dri/renderD129 \
	VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
	cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 \
	"$test" >"$log" 2>&1
r=$?
# A run that the timeout ends can leave its machine: only ours, by path.
pkill -f "^$b/target/release/vmlab-hv "
echo "$what exit $r in $(($(date +%s) - start)) s, log $log"

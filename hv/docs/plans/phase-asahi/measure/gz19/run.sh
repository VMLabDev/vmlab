#!/bin/bash
# GZ19 of hv/docs/plans/phase-asahi/GS1-GPU.md: the geometry shader and
# tessellation seam and the dEQP GLES 3.1 geometry_shading and tessellation
# baselines in the guest on helios. Run as vmlab from the checkout of the
# branch. Builds the assets of `just asahi-gz19` in b1804/assets (`assets`
# as $1 builds them and runs nothing), then, on renderD129 through RADV's
# ICD alone, under C2's lock for at most 30 minutes: `seam` as $1 runs the
# seam test of gz19-gst; else the baseline test on the cases named by the
# arguments (names or prefixes ending in `.`, else both groups). The
# results of the baseline are appended to b1804/results/gz19.txt (GZ19_OUT
# another file), the output of the run to b1804/results/run-<time>.log.
# GZ19_DIR is another work folder. GZ19_ASSETS=keep takes the assets of
# an earlier run as they are, for a group run in parts, each part one hold
# of the lock. GZ19_DEBUG is the guest's
# ASAHI_MESA_DEBUG for the cases (else nocompress, as gz19-gst runs), and
# GZ19_CONFIG dEQP's EGL config of the pbuffer (else rgba8888d24s8ms0, the
# config of the must-pass lists; empty for dEQP's default), and GZ19_SIZE
# the width and height of the pbuffer (else 256, as those lists run).
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ19_DIR:-/home/vmlab/src/stc/b1804}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv" || exit 1
git log --oneline -1
d=$b/assets
mkdir -p "$d" "$b/results"
if [ "${GZ19_ASSETS:-}" = keep ]; then
	# The assets of an earlier run, not built again (a group in parts).
	gpu=$d/linux-gz22/m1n1-linux-gz22.macho
	deqp=$d/deqp-gles31/deqp-gles31.img
	reference=$d/gz19-reference
else
	src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
	userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
	[ -x "$userland/bin/gz19-gst" ] || exit 1
	reference=$(scripts/asahi-gz19-reference.sh "$d/gz19-reference") || exit 1
	deqp=$(scripts/asahi-deqp-gles31.sh "$d/deqp-gles31") || exit 1
	gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
fi
[ -s "$gpu" ] && [ -s "$deqp" ] && [ -s "$reference/gs.ppm" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
echo "assets: $gpu $deqp $reference"
[ "${1:-}" = assets ] && exit 0
hvlog=${VMLAB_HV_LOG:-warn,vmlab_hv_vmm::apple=info,vmlab_hv_vmm::vcpu::emulated=info,vmlab_hv_devices::apple::agx=info}
if [ "${1:-}" = seam ]; then
	test=a_geometry_shader_and_a_tessellated_patch_on_mesa_asahi
	# The seam logs the GPU model at debug level: the parts of each job (GU12).
	hvlog=warn,vmlab_hv_vmm::apple=info,vmlab_hv_vmm::vcpu::emulated=info,vmlab_hv_devices::apple::agx=debug
	set --
else
	test=the_deqp_gles31_geometry_and_tessellation_cases
fi
log=$b/results/run-$(date +%Y%m%d-%H%M%S).log
start=$(date +%s)
# A run that the timeout ends can leave its machine: it is stopped, only
# ours by path, after the lock's hold. The timeout is the whole hold.
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ19_DEQP="$deqp" \
	VMLAB_HV_TEST_APPLE_GZ19_REFERENCE="$reference" \
	VMLAB_HV_TEST_APPLE_GZ19_PICTURES="$b/results/pictures" \
	VMLAB_HV_TEST_APPLE_GZ19_CASES="${*:-}" \
	VMLAB_HV_TEST_APPLE_GZ19_DEBUG="${GZ19_DEBUG-nocompress}" \
	VMLAB_HV_TEST_APPLE_DEQP_CONFIG="${GZ19_CONFIG-rgba8888d24s8ms0}" \
	VMLAB_HV_TEST_APPLE_DEQP_SIZE="${GZ19_SIZE-256}" \
	VMLAB_HV_TEST_APPLE_GZ19_OUT="${GZ19_OUT:-$b/results/gz19.txt}" \
	VMLAB_HV_LOG="$hvlog" VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
	cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 \
	"$test" >"$log" 2>&1
r=$?
pkill -f "^$b/target/release/vmlab-hv "
echo "exit $r ($test) in $(($(date +%s) - start)) s, log $log"

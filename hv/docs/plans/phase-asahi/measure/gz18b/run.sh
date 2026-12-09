#!/bin/bash
# GZ18b of hv/docs/plans/phase-asahi/GZ18-REPORT.md (S2): the transform
# feedback seam and the dEQP GLES 3 baseline in the guest on helios. Run as
# vmlab from the checkout of the branch. Builds the assets of
# `just asahi-gz18b` in b1860/assets (`assets` as $1 builds them and runs
# nothing), then, on renderD129 through RADV's ICD alone, under C2's lock
# for at most 30 minutes: `xfb` as $1 runs the seam test of gz18-xfb; else
# the baseline test on the cases named by the arguments (names or prefixes
# ending in `.`, else dEQP-GLES3.functional.transform_feedback.). The
# results of the baseline are appended to b1860/results/gz18b.txt
# (GZ18B_OUT another file), the output of the run to
# b1860/results/run-<time>.log. GZ18B_DIR is another work folder.
# GZ18B_DEBUG is the guest's ASAHI_MESA_DEBUG for the cases (else
# nocompress, as gz18-xfb runs).
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ18B_DIR:-/home/vmlab/src/stc/b1860}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv" || exit 1
git log --oneline -1
d=$b/assets
mkdir -p "$d" "$b/results"
src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
[ -x "$userland/bin/gz18-xfb" ] || exit 1
deqp=$(scripts/asahi-deqp-gles31.sh "$d/deqp-gles3" gles3) || exit 1
gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
[ -s "$gpu" ] && [ -s "$deqp" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
echo "assets: $gpu $deqp"
[ "${1:-}" = assets ] && exit 0
# The seam logs the GPU model at debug level: the parts of each job (GU12).
hvlog=${VMLAB_HV_LOG:-warn,vmlab_hv_vmm::apple=info,vmlab_hv_vmm::vcpu::emulated=info,vmlab_hv_devices::apple::agx=info}
if [ "${1:-}" = xfb ]; then
	test=a_gles_transform_feedback_on_mesa_asahi
	hvlog=warn,vmlab_hv_vmm::apple=info,vmlab_hv_vmm::vcpu::emulated=info,vmlab_hv_devices::apple::agx=debug
	set --
else
	test=the_deqp_gles3_transform_feedback_cases
fi
log=$b/results/run-$(date +%Y%m%d-%H%M%S).log
start=$(date +%s)
# A run that the timeout ends can leave its machine: it is stopped, only
# ours by path, after the lock's hold. The timeout is the whole hold.
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ18B_DEQP="$deqp" \
	VMLAB_HV_TEST_APPLE_GZ18B_CASES="${*:-}" \
	VMLAB_HV_TEST_APPLE_GZ18B_DEBUG="${GZ18B_DEBUG-nocompress}" \
	VMLAB_HV_TEST_APPLE_GZ18B_OUT="${GZ18B_OUT:-$b/results/gz18b.txt}" \
	VMLAB_HV_LOG="$hvlog" VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
	cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 \
	"$test" >"$log" 2>&1
r=$?
pkill -f "^$b/target/release/vmlab-hv "
echo "exit $r ($test) in $(($(date +%s) - start)) s, log $log"

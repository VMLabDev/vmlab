#!/bin/bash
# GZ15b of hv/docs/plans/phase-asahi/GZ15-REPORT.md (S2): the dEQP GLES 3.1
# baseline in the guest on helios. Run as vmlab from the checkout of the
# branch. Builds the assets of `just asahi-gz15b` in b1811/assets (`assets`
# as $1 builds them and runs nothing), then runs the seam test on
# renderD129 through RADV's ICD alone, under C2's lock for at most 30
# minutes, on the cases named by $1 (names or prefixes ending in `.`, else
# dEQP-GLES31.functional.compute.). The results are appended to
# b1811/results/gz15b.txt, the output of the run to
# b1811/results/run-<time>.log. GZ15B_DIR is another work folder, GZ15B_OUT
# another file of results.
# GZ15B_DEBUG is the guest's ASAHI_MESA_DEBUG (GZ16d: nocompress).
# GZ15B_EACH=1 runs each argument in a machine of its own, all in one hold
# of the lock: vmlab-hv logs a refusal of the renderer once per process,
# so a case whose kernel an earlier case already had refused shows its
# refusal only in a fresh machine.
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ15B_DIR:-/home/vmlab/src/stc/b1811}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv" || exit 1
git log --oneline -1
d=$b/assets
mkdir -p "$d" "$b/results"
src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
[ -x "$userland/bin/gz14-cs" ] || exit 1
deqp=$(scripts/asahi-deqp-gles31.sh "$d/deqp-gles31") || exit 1
gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
[ -s "$gpu" ] && [ -s "$deqp" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
echo "assets: $gpu $deqp"
[ "${1:-}" = assets ] && exit 0
log=$b/results/run-$(date +%Y%m%d-%H%M%S).log
start=$(date +%s)
if [ "${GZ15B_EACH:-}" = 1 ]; then each=1; else each=0; set -- "${*:-}"; fi
# A run that the timeout ends can leave its machine: it is stopped, only
# ours by path, before the lock is let go. The timeout is the whole hold.
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ15B_DEQP="$deqp" \
	VMLAB_HV_TEST_APPLE_GZ15B_DEBUG="${GZ15B_DEBUG:-}" \
	VMLAB_HV_TEST_APPLE_GZ15B_OUT="${GZ15B_OUT:-$b/results/gz15b.txt}" \
	VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 bash -c '
		b=$1; shift
		r=0
		for cases in "$@"; do
			echo "== cases: $cases"
			VMLAB_HV_TEST_APPLE_GZ15B_CASES=$cases cargo test --release -p vmlab-hv-tests \
				--test s1_apple -- --nocapture --test-threads 1 \
				the_deqp_gles31_cases_run_on_mesa_asahi || r=1
			pkill -f "^$b/target/release/vmlab-hv " && sleep 2
		done
		exit $r' run "$b" "$@" >"$log" 2>&1
r=$?
pkill -f "^$b/target/release/vmlab-hv "
echo "exit $r ($each: a machine per argument) in $(($(date +%s) - start)) s, log $log"

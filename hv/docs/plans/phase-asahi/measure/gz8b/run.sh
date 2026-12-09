#!/bin/bash
# GZ8b of hv/docs/plans/phase-asahi/GS1-GPU.md: the dEQP GLES 2 baseline in
# the guest on helios. Uses the assets of `just asahi-gz8b` built in
# b1761/assets and runs the seam test on renderD129 through RADV's ICD
# alone, under C2's lock for at most 30 minutes a run, on the case files
# <first> to <last>, <per> files a run. Run as vmlab from the checkout of
# the branch. The results are appended to <work>/results/gz8b.txt (and
# gz8b.txt.hv.log), the output of each run to <work>/results/run-<n>.log.
# A crash of vmlab-hv (B3 of GZ8-REPORT.md) is kept: the test's temporary
# directory is under <work>/tmp, every file in it is hard-linked into
# <work>/keep/<directory> while the run goes (the fatal signal handler
# writes into files it opens at the start, so a link made then holds the
# report after the test removes the directory), and the core goes to
# systemd-coredump (coredumpctl).
# GZ8B_MESA_DEBUG is the guest's ASAHI_MESA_DEBUG (nocompress) and GZ8B_OUT
# another directory of results.
# check-shell-paths: no-errexit a run that fails is counted and the next run goes on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ8B_WORK:-/home/vmlab/src/stc/b1833}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
first=${1:?first file} last=${2:?last file} per=${3:-1}
cd "$(git rev-parse --show-toplevel)/hv"
git log --oneline -1
d=$b/assets
gpu=$d/linux-gz22/m1n1-linux-gz22.macho
deqp=$d/deqp-gles2/deqp-gles2.img
[ -s "$gpu" ] && [ -s "$deqp" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv
results=${GZ8B_OUT:-$b/results}
mkdir -p "$results" "$b/tmp" "$b/keep"
ulimit -c unlimited
export TMPDIR=$b/tmp
# keep: link each new file of a test directory into keep/ every second.
(
	while :; do
		for f in "$b"/tmp/hv-s1-apple-gz8b-*/* "$b"/tmp/hv-s1-apple-gz8b-*/.crash-*; do
			[ -f "$f" ] || continue
			k=$b/keep/$(basename "$(dirname "$f")")
			mkdir -p "$k"
			[ -e "$k/$(basename "$f")" ] || ln "$f" "$k/" 2>/dev/null
		done
		sleep 1
	done
) &
keeper=$!
trap 'kill $keeper' EXIT
n=$first
while [ "$n" -le "$last" ]; do
	files=""
	for i in $(seq "$n" $((n + per - 1))); do
		[ "$i" -le "$last" ] && files="$files $i"
	done
	start=$(date +%s)
	# A run that the timeout ends can leave its machine: it is stopped,
	# only ours by path, before the lock is let go.
	VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
		VMLAB_HV_TEST_APPLE_GZ8B_DEQP="$deqp" VMLAB_HV_TEST_APPLE_GZ8B_FILES="${files# }" \
		VMLAB_HV_TEST_APPLE_GZ8B_OUT="$results/gz8b.txt" \
		VMLAB_HV_TEST_APPLE_GZ8B_MESA_DEBUG="${GZ8B_MESA_DEBUG:-}" \
		VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
		flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock bash -c '
			timeout 1800 cargo test --release -p vmlab-hv-tests --test s1_apple -- \
				--nocapture --test-threads 1 the_deqp_gles2_shader_cases_run_on_mesa_asahi
			r=$?
			pkill -f "^$1/target/release/vmlab-hv " && sleep 2
			exit $r' run "$b" >"$results/run-$n.log" 2>&1
	echo "files${files}: exit $? in $(($(date +%s) - start)) s"
	# Another user of the lock that waits takes it before the next run.
	sleep 15
	n=$((n + per))
done

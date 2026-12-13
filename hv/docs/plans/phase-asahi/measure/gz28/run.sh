#!/bin/bash
# GZ28 of hv/docs/plans/phase-asahi/GS1-GPU.md (the baseline of the Vulkan
# tests). Run as vmlab on helios from the checkout of the branch.
#
#   run.sh assets                    builds the assets and runs nothing
#   run.sh <list> [<from> <count> [<every>]]
#                                    the cases of the case list <list> of
#                                    the image (api.smoke, glsl, ...), from
#                                    the case <from> for <count> cases, one
#                                    in <every> of them
#   run.sh sample                    the gate's sample (all must pass)
#
# GZ28_NAMES=<file> takes only the cases of <list> that the file names, one
# a line (GZ28c's rerun of the cases of one cause).
# The assets go to b1921/assets (the Mesa userland, the image of deqp-vk
# with the case lists of GZ28, m1n1 and the kernel of the stage gz22; a
# folder of assets of another card may be copied there first, the scripts
# build on what they find; a run builds only what is missing). Each run is on renderD129 through RADV's ICD
# alone, under C2's lock for at most 30 minutes. The output goes to
# b1921/results/<list>-<from>-<time>.log, and the lines by case (`@R`, `@T` and
# `@H`) to the .txt beside it. GZ28_DIR is another work folder. GZ28_CASES
# is a file of case names: only the cases of <list> that it names run.
# GZ28_LAVAPIPE=1 runs the same cases on lavapipe in a throwaway archlinux
# container instead, no host GPU and no lock (MD15, card #1958), as
# measure/gz27c/run.sh lavapipe does; GZ28_LOG is vmlab-hv's log filter
# (VMLAB_HV_LOG) on either side, GZ28_TIMEOUT the seconds of a lavapipe run;
# VMLAB_HV_AGX_RENDER_STEPS pins the budget of a render's steps on either
# side (GZ32a; into the container since GZ32l, #2165);
# GZ28_PRINT=1 prints each case's output and the end of its .qpa log into
# the run's log (card #1969); VMLAB_HV_TEST_APPLE_GZ28_IMAGES=1 (with
# GZ28_BATCH=1) records the images a case logs as `@I` lines, into the
# lavapipe container too since GZ32p (#2189); GZ28_VALIDATE=1 adds Khronos validation with
# GPU-assisted checks to a lavapipe run, its messages in results/vvl-<time>.txt.
# GZ28_BATCH is the count of cases run by one start of deqp-vk, from a
# case file (GZ31x, #2131): 0, the default, runs the whole slice in one
# start, and 1 starts deqp-vk once a case, as every run before GZ31x did
# (and as VMLAB_HV_TEST_APPLE_GZ28_IMAGES needs). A case that ends its start (a crash, a lost
# device) is named, and the cases after it run in a new start (`@N` lines).
# The guest console takes the kernel's emergencies alone while the cases
# run (GZ31n, #2107): the kernel's lines of a case are its `@K` lines, and a
# kernel line that still cut a line of the console is an `@C` line, which
# the run names at its end with the cases that gave no result.
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ28_DIR:-/home/vmlab/src/stc/b1921}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)" || exit 1
git log --oneline -1
mkdir -p "$b/results"
what=${1:-api.smoke}
from=${2:-0}
count=${3:-}
every=${4:-1}
stamp=$(date +%Y%m%d-%H%M%S)
log=$b/results/$what-$from-$stamp.log
cd hv || exit 1
d=$b/assets
mkdir -p "$d"
# The asset scripts run with `assets` only: a run takes what is there.
deqp=$d/deqp/deqp-vk.img
gpu=$d/linux-gz22/m1n1-linux-gz22.macho
if [ "$what" = assets ] || [ ! -s "$deqp" ] || [ ! -s "$gpu" ]; then
	src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
	userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
	deqp=$(scripts/asahi-deqp-vk.sh "$d/deqp") || exit 1
	gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
fi
[ -s "$deqp" ] && [ -s "$gpu" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run || exit 1
echo "assets: $gpu $deqp"
case "$what" in
assets) exit 0 ;;
sample) test=the_deqp_vk_sample_of_gz28_passes ;;
*) test=the_deqp_vk_cases_of_gz28_each_give_a_result ;;
esac
start=$(date +%s)
# GZ31n: the cases without a result and the lines the kernel cut, by name.
lost() {
	[ -f "$1" ] || return 0
	echo "$(grep -c ' NoResult$' "$1") cases without a result, $(grep -c '^@C ' "$1") lines cut by the kernel, in $1"
	grep -e ' NoResult$' -e '^@C ' "$1"
}
[ -z "${GZ28_LOG:-}" ] || export VMLAB_HV_LOG="$GZ28_LOG"
if [ "${GZ28_LAVAPIPE:-0}" = 1 ]; then
	# Lavapipe exists in the container only (MD15): the machine's GPU is
	# the description's `render_device = "software"`.
	tests=$(cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run \
		--message-format=json | python3 -c '
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "s1_apple":
        print(m["executable"])
' | tail -1)
	[ -x "$tests" ] || exit 1
	names=/dev/null
	[ -z "${GZ28_NAMES:-}" ] || names=$(realpath "$GZ28_NAMES")
	cases=/dev/null
	[ -z "${GZ28_CASES:-}" ] || cases=$(realpath "$GZ28_CASES")
	devices=()
	[ -e /dev/udmabuf ] && devices=(--device /dev/udmabuf)
	docker run --rm "${devices[@]}" -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
		-e LIST="$what" -e FROM="$from" -e COUNT="$count" -e EVERY="$every" \
		-e TEST="$test" -e GZ28_TIMEOUT="${GZ28_TIMEOUT:-1800}" -e OUT="lavapipe-$what-$from-$stamp.txt" -e STAMP="$stamp" \
		-e VALIDATE="${GZ28_VALIDATE:-}" -e HVLOG="${VMLAB_HV_LOG:-}" \
		-e RENDER_STEPS="${VMLAB_HV_AGX_RENDER_STEPS:-}" \
		-e VMLAB_HV_TEST_APPLE_GZ28_PRINT="${GZ28_PRINT:-}" \
		-e VMLAB_HV_TEST_APPLE_GZ28_IMAGES="${VMLAB_HV_TEST_APPLE_GZ28_IMAGES:-}" \
		-e VMLAB_HV_TEST_APPLE_GZ28_BATCH="${GZ28_BATCH:-0}" \
		-e NAMES="${GZ28_NAMES:+/in/names.txt}" -e CASES="${GZ28_CASES:+/in/cases.txt}" \
		-v "$b/results:/out" -v "$(realpath "$gpu"):/in/linux.macho:ro" \
		-v "$(realpath "$deqp"):/in/deqp.img:ro" -v "$names:/in/names.txt:ro" \
		-v "$cases:/in/cases.txt:ro" \
		-v "$b/target/release/vmlab-hv:/in/vmlab-hv:ro" -v "$tests:/in/s1_apple:ro" \
		archlinux:latest bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /out" EXIT
pacman -Sy --noconfirm --needed vulkan-swrast vulkan-icd-loader libepoxy libdrm mesa \
	virglrenderer libpulse libpipewire libx11 libva >/out/pacman.log 2>&1
if ldd /in/vmlab-hv | grep "not found"; then exit 1; fi
pacman -Q vulkan-swrast vulkan-icd-loader mesa >/out/versions-lavapipe.txt
icd=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1)
if [ -n "$VALIDATE" ]; then
	pacman -S --noconfirm --needed vulkan-validation-layers >>/out/pacman.log 2>&1
	export VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation
	export VK_KHRONOS_VALIDATION_ENABLES=VK_VALIDATION_FEATURE_ENABLE_GPU_ASSISTED_EXT
	export VK_KHRONOS_VALIDATION_GPUAV_ENABLE=true
	export VK_KHRONOS_VALIDATION_DEBUG_ACTION=VK_DBG_LAYER_ACTION_LOG_MSG
	export VK_KHRONOS_VALIDATION_REPORT_FLAGS=error,warn
	export VK_KHRONOS_VALIDATION_LOG_FILENAME=/out/vvl-$STAMP.txt
fi
[ -z "$HVLOG" ] || export VMLAB_HV_LOG="$HVLOG"
[ -z "$RENDER_STEPS" ] || export VMLAB_HV_AGX_RENDER_STEPS="$RENDER_STEPS"
cd /tmp
VK_DRIVER_FILES="$icd" VMLAB_HV_BIN=/in/vmlab-hv \
	VMLAB_HV_TEST_APPLE_GZ22_LINUX=/in/linux.macho VMLAB_HV_TEST_APPLE_GZ22_DEQP=/in/deqp.img \
	VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE=software VMLAB_HV_TEST_APPLE_GZ28_LIST="$LIST" \
	VMLAB_HV_TEST_APPLE_GZ28_FROM="$FROM" VMLAB_HV_TEST_APPLE_GZ28_COUNT="$COUNT" \
	VMLAB_HV_TEST_APPLE_GZ28_EVERY="$EVERY" VMLAB_HV_TEST_APPLE_GZ28_NAMES="$NAMES" \
	VMLAB_HV_TEST_APPLE_GZ28_CASES="$CASES" VMLAB_HV_TEST_APPLE_GZ28_OUT="/out/$OUT" \
	timeout "${GZ28_TIMEOUT:-1800}" /in/s1_apple --nocapture --test-threads 1 --exact "$TEST"
' >"$log" 2>&1
	r=$?
	lost "$b/results/lavapipe-$what-$from-$stamp.txt"
	echo "lavapipe $what $from exit $r in $(($(date +%s) - start)) s, log $log"
	exit "$r"
fi
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ22_DEQP="$deqp" \
	VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE=/dev/dri/renderD129 \
	VMLAB_HV_TEST_APPLE_GZ28_LIST="$what" VMLAB_HV_TEST_APPLE_GZ28_FROM="$from" \
	VMLAB_HV_TEST_APPLE_GZ28_COUNT="$count" VMLAB_HV_TEST_APPLE_GZ28_EVERY="$every" \
	VMLAB_HV_TEST_APPLE_GZ28_NAMES="${GZ28_NAMES:-}" \
	VMLAB_HV_TEST_APPLE_GZ28_CASES="${GZ28_CASES:-}" \
	VMLAB_HV_TEST_APPLE_GZ28_PRINT="${GZ28_PRINT:-}" \
	VMLAB_HV_TEST_APPLE_GZ28_BATCH="${GZ28_BATCH:-0}" \
	VMLAB_HV_TEST_APPLE_GZ28_OUT="$b/results/$what-$from-$stamp.txt" \
	VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
	cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 \
	--exact "$test" >"$log" 2>&1
r=$?
# A run that the timeout ends can leave its machine: only ours, by path.
pkill -f "^$b/target/release/vmlab-hv "
lost "$b/results/$what-$from-$stamp.txt"
echo "$what $from exit $r in $(($(date +%s) - start)) s, log $log"

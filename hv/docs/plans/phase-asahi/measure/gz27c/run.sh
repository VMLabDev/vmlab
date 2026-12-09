#!/bin/bash
# GZ27c of hv/docs/plans/phase-asahi/GS1-GPU.md (row GZ27, the seam and the
# baselines of sparse resources). Run as vmlab on helios from the checkout
# of the branch. Builds the assets of `just asahi-gz27c` in b1840/assets
# (the Mesa userland with gs3-vk, deqp-vk's image with the sparse case
# lists, m1n1 and the kernel of the stage gz22), then runs on renderD129
# through RADV's ICD alone, under C2's lock for at most 30 minutes:
#
#   run.sh assets                    builds the assets and runs nothing
#   run.sh seam                      the seam, gs3-vk sparse
#   run.sh baseline <list> [from n]  the cases of the case list <list> of the
#                                    image, from case <from> for n cases
#   run.sh lavapipe <list> [from n]  the same cases on lavapipe in a throwaway
#                                    archlinux container, no host GPU and no
#                                    lock (MD15, card #1882); GZ27C_VALIDATE=1
#                                    adds Khronos validation with GPU-assisted
#                                    checks, its messages in results/vvl-<time>.txt
#
# GZ27C_LOG is vmlab-hv's log filter (VMLAB_HV_LOG) of a run, on either side.
#
# A baseline appends its `@R` and `@H` lines to b1840/results/<list>.txt
# (GZ27C_OUT names another file). The output of each run goes to
# b1840/results/<what>-<time>.log. GZ27C_DIR is another work folder.
# check-shell-paths: no-errexit the exit status of the run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ27C_DIR:-/home/vmlab/src/stc/b1840}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv" || exit 1
git log --oneline -1
d=$b/assets
mkdir -p "$d" "$b/results"
src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
[ -x "$userland/bin/gs3-vk" ] || exit 1
deqp=$(scripts/asahi-deqp-vk.sh "$d/deqp") || exit 1
gpu=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
[ -s "$gpu" ] && [ -s "$deqp" ] || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
tests=$(cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run \
	--message-format=json | python3 -c '
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "s1_apple":
        print(m["executable"])
' | tail -1)
[ -x "$tests" ] || exit 1
echo "assets: $gpu $deqp"
what=${1:-seam}
case "$what" in
assets) exit 0 ;;
seam) test=a_sparse_image_and_a_sparse_buffer_on_mesa_honeykrisp ;;
baseline | lavapipe) test=the_deqp_vk_sparse_cases_of_gz27c ;;
*) echo "run.sh assets | seam | baseline <list> [from n] | lavapipe <list> [from n]" >&2; exit 2 ;;
esac
list=${2:-sparse_resources.image_sparse_residency.2d}
log=$b/results/$what-$(date +%Y%m%d-%H%M%S).log
start=$(date +%s)
if [ "$what" = lavapipe ]; then
	# Lavapipe exists in the container only (MD15): the machine's GPU is
	# the description's `render_device = "software"`.
	out=$b/results/lavapipe-$list.txt
	devices=()
	[ -e /dev/udmabuf ] && devices=(--device /dev/udmabuf)
	docker run --rm "${devices[@]}" -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
		-e FROM="${3:-}" -e COUNT="${4:-}" -e LIST="$list" -e TEST="$test" \
		-e VALIDATE="${GZ27C_VALIDATE:-}" -e STAMP="$(date +%Y%m%d-%H%M%S)" \
		-e HVLOG="${GZ27C_LOG:-}" \
		-v "$b/results:/out" -v "$(realpath "$gpu"):/in/linux.macho:ro" \
		-v "$(realpath "$deqp"):/in/deqp.img:ro" \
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
cd /tmp
VK_DRIVER_FILES="$icd" VMLAB_HV_BIN=/in/vmlab-hv \
	VMLAB_HV_TEST_APPLE_GZ22_LINUX=/in/linux.macho VMLAB_HV_TEST_APPLE_GZ22_DEQP=/in/deqp.img \
	VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE=software VMLAB_HV_TEST_APPLE_GZ27C_LIST="$LIST" \
	VMLAB_HV_TEST_APPLE_GZ27C_FROM="$FROM" VMLAB_HV_TEST_APPLE_GZ27C_COUNT="$COUNT" \
	VMLAB_HV_TEST_APPLE_GZ27C_OUT="/out/lavapipe-$LIST.txt" \
	timeout 3600 /in/s1_apple --nocapture --test-threads 1 "$TEST"
' >"$log" 2>&1
	r=$?
	echo "$what exit $r in $(($(date +%s) - start)) s, log $log, results $out"
	exit "$r"
fi
[ -z "${GZ27C_LOG:-}" ] || export VMLAB_HV_LOG="$GZ27C_LOG"
VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gpu" \
	VMLAB_HV_TEST_APPLE_GZ22_DEQP="$deqp" \
	VMLAB_HV_TEST_APPLE_GZ27C_LIST="$list" \
	VMLAB_HV_TEST_APPLE_GZ27C_FROM="${3:-}" VMLAB_HV_TEST_APPLE_GZ27C_COUNT="${4:-}" \
	VMLAB_HV_TEST_APPLE_GZ27C_OUT="${GZ27C_OUT:-$b/results/$list.txt}" \
	VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
	cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 \
	"$test" >"$log" 2>&1
r=$?
# A run that the timeout ends can leave its machine: only ours, by path.
pkill -f "^$b/target/release/vmlab-hv "
echo "$what exit $r in $(($(date +%s) - start)) s, log $log"

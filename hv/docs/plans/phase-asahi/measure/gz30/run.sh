#!/bin/bash
# GZ30 of hv/docs/plans/phase-asahi/GS1-GPU.md: GL through the Vulkan driver
# (zink), measured beside Mesa's GL driver for the AGX. Run as vmlab on
# helios from the checkout of the branch.
#
#   run.sh assets                      builds the assets and runs nothing
#   run.sh scene <gl|zink>             the seams of GZ11 and GZ20
#   run.sh version                     the versions that both drivers
#                                      state (gz30-version, GU19)
#   run.sh gles2 <gl|zink> <first> <last> [<per>]
#                                      the dEQP GLES 2 case files of GZ8b
#                                      <first> to <last>, <per> files a boot
#
# `zink` sets VMLAB_HV_TEST_APPLE_GZ30_DRIVER=zink: the guest runs each GL
# program with MESA_LOADER_DRIVER_OVERRIDE=zink. The assets go to
# b1953/assets (m1n1, the Mesa userland, the kernels of the stages gz11
# and gz22, the image of deqp-gles2 and the references of GZ11 and GZ20);
# a folder of assets of another card may be copied there first, a run
# builds only what is missing. Each run is on renderD129 through RADV's
# ICD alone, under C2's lock for at most 30 minutes. The output goes to
# b1953/results: <what>-<driver>-<from>-<time>.log, and for gles2 the lines
# by case to gles2-<driver>.txt with vmlab-hv's GPU lines (the frames by
# part at debug level) in gles2-<driver>.txt.hv.log. GZ30_DIR is another
# work folder.
# check-shell-paths: no-errexit the exit status of a run is reported, not acted on
set -u
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ30_DIR:-/home/vmlab/src/stc/b1953}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)" || exit 1
git log --oneline -1
mkdir -p "$b/results"
what=${1:-assets}
driver=${2:-gl}
case "$driver" in
gl) zink= ;;
zink) zink=zink ;;
*) echo "the driver is gl or zink" >&2; exit 2 ;;
esac
cd hv || exit 1
d=$b/assets
mkdir -p "$d"
src=$(scripts/asahi-m1n1.sh "$d/m1n1") || exit 1
userland=$(scripts/asahi-mesa.sh "$d/mesa") || exit 1
deqp=$d/deqp-gles2/deqp-gles2.img
[ -s "$deqp" ] || deqp=$(scripts/asahi-deqp-gles2.sh "$d/deqp-gles2") || exit 1
gz22=$d/linux-gz22/m1n1-linux-gz22.macho
[ -s "$gz22" ] || gz22=$(scripts/asahi-linux.sh "$d/linux-gz22" "$src/build/m1n1.macho" gz22 "$userland") || exit 1
gz11=$d/linux-gz11/m1n1-linux-gz11.macho
# The kernel of gz11 is built again when its initramfs lacks gz30-version.
[ -s "$gz11" ] && [ -e "$d/linux-gz11/initramfs/bin/gz30-version" ] ||
	gz11=$(scripts/asahi-linux.sh "$d/linux-gz11" "$src/build/m1n1.macho" gz11 "$userland") || exit 1
ref11=$d/gz11-reference/reference.ppm
[ -s "$ref11" ] || ref11=$(scripts/asahi-gz11-reference.sh "$d/gz11-reference") || exit 1
ref20=$d/gz20-reference/reference.ppm
[ -s "$ref20" ] || ref20=$(scripts/asahi-gz11-reference.sh "$d/gz20-reference" gz20) || exit 1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv || exit 1
cargo test -q --release -p vmlab-hv-tests --test s1_apple --no-run || exit 1
echo "assets: $gz11 $gz22 $deqp $ref11 $ref20"
stamp=$(date +%Y%m%d-%H%M%S)
run() {
	# A run that the timeout ends can leave its machine: only ours, by path.
	VMLAB_HV_BIN=$b/target/release/vmlab-hv VMLAB_HV_TEST_APPLE_GZ30_DRIVER="$zink" \
		VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE=/dev/dri/renderD129 \
		VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
		flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
		cargo test --release -p vmlab-hv-tests --test s1_apple -- --nocapture --test-threads 1 "$@"
	r=$?
	pkill -f "^$b/target/release/vmlab-hv "
	return "$r"
}
case "$what" in
assets) exit 0 ;;
version)
	log=$b/results/version-$stamp.log
	VMLAB_HV_TEST_APPLE_GZ11_LINUX="$gz11" run the_gl_versions_of_the_gl_driver_and_of_zink >"$log" 2>&1
	echo "version exit $? log $log"
	;;
scene)
	log=$b/results/scene-$driver-$stamp.log
	start=$(date +%s)
	VMLAB_HV_TEST_APPLE_GZ11_LINUX="$gz11" VMLAB_HV_TEST_APPLE_GZ11_REFERENCE="$ref11" \
		VMLAB_HV_TEST_APPLE_GZ20_REFERENCE="$ref20" \
		VMLAB_HV_TEST_APPLE_GZ11_SCREENSHOT="$b/results/gz11-$driver.ppm" \
		VMLAB_HV_TEST_APPLE_GZ20_SCREENSHOT="$b/results/gz20-$driver.ppm" \
		run the_known_picture_of_mesa_asahi the_proof_scene_of_gs2 >"$log" 2>&1
	echo "scene $driver exit $? in $(($(date +%s) - start)) s, log $log"
	;;
gles2)
	first=${3:?first file} last=${4:?last file} per=${5:-2}
	n=$first
	while [ "$n" -le "$last" ]; do
		files=""
		for i in $(seq "$n" $((n + per - 1))); do
			[ "$i" -le "$last" ] && files="$files $i"
		done
		log=$b/results/gles2-$driver-$n-$stamp.log
		start=$(date +%s)
		VMLAB_HV_TEST_APPLE_GZ22_LINUX="$gz22" VMLAB_HV_TEST_APPLE_GZ8B_DEQP="$deqp" \
			VMLAB_HV_TEST_APPLE_GZ8B_FILES="${files# }" \
			VMLAB_HV_TEST_APPLE_GZ8B_OUT="$b/results/gles2-$driver.txt" \
			VMLAB_HV_LOG=warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::agx=info,vmlab_hv_devices::apple::agx::vulkan=debug \
			run the_deqp_gles2_shader_cases_run_on_mesa_asahi >"$log" 2>&1
		echo "gles2 $driver files${files}: exit $? in $(($(date +%s) - start)) s, log $log"
		# Another user of the lock that waits takes it before the next run.
		sleep 15
		n=$((n + per))
	done
	;;
*) echo "run.sh assets | version | scene <gl|zink> | gles2 <gl|zink> <first> <last> [<per>]" >&2; exit 2 ;;
esac

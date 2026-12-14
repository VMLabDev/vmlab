#!/bin/bash
# GZ34d (#2274): the device tests named by $1 on RADV renderD129, RADV's ICD alone, from b2274/dev (devbuild.sh), under win3d-gpu-AMD1.lock (a wait of at most 60 minutes, a hold of at most 25). Output in b2274/dev/radv-<$2>.log. Run on helios as vmlab.
set -eu
b=/home/vmlab/src/stc/b2274
[ -n "$b" ] && [ "$b" != / ] || exit 1
w=$b/dev
virgl=$(cat "$w/virgl.txt")
status=0
LD_LIBRARY_PATH=$virgl VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	VMLAB_HV_TEST_AGX_RENDER_NODE=/dev/dri/renderD129 VMLAB_HV_TEST_REQUIRE_VULKAN=1 RUST_TEST_THREADS=1 \
	flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1500 \
	"$w/devices-tests${3:-}" "$1" --nocapture > "$w/radv-$2.log" 2>&1 || status=$?
echo "exit $status" >> "$w/radv-$2.log"
tail -5 "$w/radv-$2.log"

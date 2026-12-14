#!/usr/bin/env bash
# GZ33w (#2265): rerun.sh <names> <tag> [<batch>]: the cases of b2265/<names> of binding_model on lavapipe in the container (MD15), one start of deqp-vk a case (GZ28_BATCH=<batch>, 1 by default), with the lines of GX16 and the frame's line of the probe by part (GU35) in the log (warn, and debug for the renderer).
# check-shell-paths: no-errexit the exit status of the run is recorded, not acted on
set -u
b=/home/vmlab/src/stc/b2265
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
s=$(date +%s)
GZ28_LAVAPIPE=1 GZ28_BATCH=${3:-1} GZ28_TIMEOUT=7200 GZ28_DIR=$b GZ28_NAMES=$b/$1 \
	GZ28_LOG=warn,vmlab_hv_devices::apple::agx::vulkan=debug,vmlab_hv_devices::apple::agx::compute=debug \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 '' 1 > "$b/rerun-$2.out" 2>&1
r=$?
echo "$2 names=$1 exit=$r wall=$(( $(date +%s) - s )) $(git log --oneline -1 | cut -c1-9) $(date -Is) $(ls -t $b/results/lavapipe-binding_model-0-*.txt 2>/dev/null | head -1)" >> "$b/reruns.txt"

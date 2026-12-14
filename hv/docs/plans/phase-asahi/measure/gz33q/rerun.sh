#!/usr/bin/env bash
# GZ33q (#2252): rerun.sh <names> <tag> [<log filter>] [<group>]: the cases of b2252/<names> of <group> (pipeline.monolithic) on lavapipe in the container (MD15), one start of deqp-vk a case, printed (GZ28_PRINT=1).
# check-shell-paths: no-errexit the exit status of the run is recorded, not acted on
set -u
b=/home/vmlab/src/stc/b2252
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
s=$(date +%s)
GZ28_PRINT=${GZ28_PRINT-1} GZ28_LAVAPIPE=1 GZ28_BATCH=${GZ28_BATCH-1} GZ28_TIMEOUT=3600 GZ28_DIR=$b GZ28_NAMES=$b/$1 GZ28_LOG=${3:-} \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh ${4:-pipeline.monolithic} 0 '' 1 > "$b/rerun-$2.out" 2>&1
r=$?
echo "$2 names=$1 exit=$r wall=$(( $(date +%s) - s )) $(git log --oneline -1 | cut -c1-9) dirty=$(git diff --quiet && echo no || echo yes) $(date -Is)" >> "$b/reruns.txt"

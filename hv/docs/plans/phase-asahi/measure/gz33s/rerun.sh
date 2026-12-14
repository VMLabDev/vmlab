#!/usr/bin/env bash
# card #2254: rerun.sh <list> <batch> <names-file> <tag>: the named cases of the list on lavapipe in the container (MD15), GZ28_BATCH=<batch>. The summary in b2254/reruns.txt.
# check-shell-paths: no-errexit the exit status of each run is recorded
set -u
b=/home/vmlab/src/stc/b2254
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
s=$(date +%s)
GZ28_LAVAPIPE=1 GZ28_BATCH=$2 GZ28_TIMEOUT=${T:-3600} GZ28_DIR=$b GZ28_NAMES=$3 GZ28_PRINT=${P:-} \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh "$1" 0 '' 1 >"$b/rerun-$4.out" 2>&1
r=$?
echo "$4 $1 batch=$2 exit=$r wall=$(($(date +%s) - s)) $(date -Is) $(ls -t "$b"/results/lavapipe-"$1"-0-*.txt 2>/dev/null | head -1)" >>"$b/reruns.txt"

#!/usr/bin/env bash
# GZ33h (#2227): b2227-rerun.sh <names> <tag> [<batch>]: the cases of b2227/<names> (one a line) of transform_feedback on lavapipe in the container (MD15), GZ28_BATCH=<batch> (1 by default). Log in b2227/rerun-<tag>.out, summary in b2227/reruns.txt.
# check-shell-paths: no-errexit the exit status of the run is recorded, not acted on
set -u
b=/home/vmlab/src/stc/b2227
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
s=$(date +%s)
GZ28_LAVAPIPE=1 GZ28_BATCH=${3:-1} GZ28_TIMEOUT=3600 GZ28_DIR=$b GZ28_NAMES=$b/$1 \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh transform_feedback 0 '' 1 > "$b/rerun-$2.out" 2>&1
r=$?
echo "$2 names=$1 batch=${3:-1} exit=$r wall=$(( $(date +%s) - s )) $(git log --oneline -1 | cut -c1-9) $(date -Is) $(ls -t $b/results/lavapipe-transform_feedback-0-*.txt 2>/dev/null | head -1)" >> "$b/reruns.txt"

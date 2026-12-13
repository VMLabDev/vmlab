#!/usr/bin/env bash
# GZ33p (#2248): b2248-rerun.sh <names> <tag> [<log filter>]: the cases of b2248/<names> (one a line) of transform_feedback on lavapipe in the container (MD15), one start of deqp-vk a case, each case's output and the end of its .qpa log printed (GZ28_PRINT=1). Log in b2248/rerun-<tag>.out, summary in b2248/reruns.txt.
# check-shell-paths: no-errexit the exit status of the run is recorded, not acted on
set -u
b=/home/vmlab/src/stc/b2248
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
s=$(date +%s)
GZ28_PRINT=${GZ28_PRINT-1} GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=3600 GZ28_DIR=$b GZ28_NAMES=$b/$1 GZ28_LOG=${3:-} \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh transform_feedback 0 '' 1 > "$b/rerun-$2.out" 2>&1
r=$?
echo "$2 names=$1 exit=$r wall=$(( $(date +%s) - s )) $(git log --oneline -1 | cut -c1-9) dirty=$(git diff --quiet && echo no || echo yes) $(date -Is) $(ls -t $b/results/lavapipe-transform_feedback-0-*.txt 2>/dev/null | head -1)" >> "$b/reruns.txt"

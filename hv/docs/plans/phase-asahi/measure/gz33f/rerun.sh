#!/usr/bin/env bash
# GZ33f (#2225): b2225-rerun.sh <names> <tag> [<batch>]: the cases of b2225/<names> (one a line) of sparse_resources on lavapipe in the container (MD15), GZ28_BATCH=<batch> (1, one start of deqp-vk a case, by default). GZ28_LOG passes through. Log in b2225/rerun-<tag>.out, summary in b2225/reruns.txt.
# check-shell-paths: no-errexit the exit status is recorded
set -u
b=/home/vmlab/src/stc/b2225
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
s=$(date +%s)
GZ28_LAVAPIPE=1 GZ28_BATCH=${3:-1} GZ28_TIMEOUT=3600 GZ28_DIR=$b GZ28_NAMES=$b/$1 \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh sparse_resources 0 '' 1 > "$b/rerun-$2.out" 2>&1
r=$?
echo "$2 names=$1 batch=${3:-1} exit=$r wall=$(( $(date +%s) - s )) $(git log --oneline -1 | cut -c1-9) $(date -Is) $(ls -t $b/results/lavapipe-sparse_resources-0-*.txt 2>/dev/null | head -1)" >> "$b/reruns.txt"

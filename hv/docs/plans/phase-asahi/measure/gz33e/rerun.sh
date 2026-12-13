#!/usr/bin/env bash
# GZ33e (#2224): b2224-rerun.sh <batch> <tag>: the 36 cases of C1 of GZ33d (b2224/names-c1.txt) on lavapipe in the container (MD15), GZ28_BATCH=<batch>. Log in b2224/rerun-<tag>.out, summary in b2224/reruns.txt.
# check-shell-paths: no-errexit the exit status is recorded
set -u
b=/home/vmlab/src/stc/b2224
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
s=$(date +%s)
GZ28_LAVAPIPE=1 GZ28_BATCH=$1 GZ28_TIMEOUT=3600 GZ28_DIR=$b GZ28_NAMES=$b/names-c1.txt \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh sparse_resources 0 '' 1 > "$b/rerun-$2.out" 2>&1
r=$?
echo "$2 batch=$1 exit=$r wall=$(( $(date +%s) - s )) $(date -Is) $(ls -t $b/results/lavapipe-sparse_resources-0-*.txt 2>/dev/null | head -1)" >> "$b/reruns.txt"

#!/usr/bin/env bash
# GZ33o (#2245): b2245-rerun.sh <group>...: the failed cases of the sample (b2245/names-fail.txt) again, one start of deqp-vk a case (GZ28_BATCH=1), on lavapipe in the container (MD15). The summary in b2245/reruns.txt.
# check-shell-paths: no-errexit each run's exit status is recorded, the next group runs anyway
set -u
b=/home/vmlab/src/stc/b2245
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
for g in "$@"; do
	s=$(date +%s)
	GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=${T:-7200} GZ28_DIR=$b GZ28_NAMES=$b/names-fail.txt \
		hv/docs/plans/phase-asahi/measure/gz28/run.sh "$g" 0 '' 1 >"$b/rerun-$g.out" 2>&1
	r=$?
	echo "$g exit=$r wall=$(($(date +%s) - s)) $(date -Is) $(ls -t "$b"/results/lavapipe-"$g"-0-*.txt 2>/dev/null | head -1)" >>"$b/reruns.txt"
done

#!/usr/bin/env bash
# GZ33o (#2245): b2245-run.sh: one worker; takes the next slice off b2245/queue.txt (queue.sh) until it is empty or b2245/stop exists, and runs it by measure/gz28/run.sh on lavapipe in the container (MD15), one start of deqp-vk for the slice (GZ28_BATCH=0, #2131). Several workers run side by side, each with its own container. The summary in b2245/runs.txt.
# check-shell-paths: no-errexit each run's exit status is recorded, the next slice runs anyway
set -u
b=/home/vmlab/src/stc/b2245
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
while [ ! -e "$b/stop" ]; do
	slice=$(flock "$b/queue.txt" sh -c 'head -1 "$0"; sed -i 1d "$0"' "$b/queue.txt")
	[ -n "$slice" ] || break
	set -- $slice
	s=$(date +%s)
	GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=${T:-7200} GZ28_DIR=$b \
		hv/docs/plans/phase-asahi/measure/gz28/run.sh "$1" "$2" "$3" "$4" >"$b/run-$1-$2.out" 2>&1
	r=$?
	echo "$1 from=$2 count=$3 every=$4 exit=$r wall=$(($(date +%s) - s)) $(date -Is) $(ls -t "$b"/results/lavapipe-"$1"-"$2"-*.txt 2>/dev/null | head -1)" >>"$b/runs.txt"
done

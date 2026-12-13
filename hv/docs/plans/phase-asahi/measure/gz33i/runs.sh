#!/bin/bash
# GZ33i (#2228): C9 alone (one start), then the GZ33d samples of ycbcr and query_pool again (one start a slice), on lavapipe in the container (MD15). Summary in b2228/runs.txt.
# check-shell-paths: no-errexit each run's exit status is recorded, the next run goes on
set -u
b=/home/vmlab/src/stc/b2228
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
echo dEQP-VK.query_pool.concurrent_queries.primary_command_buffer > $b/names-c9.txt
one() { # tag group every batch names
	s=$(date +%s)
	GZ28_LAVAPIPE=1 GZ28_BATCH=$4 GZ28_TIMEOUT=3600 GZ28_DIR=$b GZ28_NAMES=$5 \
		hv/docs/plans/phase-asahi/measure/gz28/run.sh "$2" 0 '' "$3" > "$b/run-$1.out" 2>&1
	echo "$1 $2 every=$3 batch=$4 exit=$? wall=$(( $(date +%s) - s )) $(git log --oneline -1 | cut -c1-9) $(ls -t $b/results/lavapipe-$2-0-*.txt | head -1)" >> $b/runs.txt
}
one c9 query_pool 1 1 $b/names-c9.txt
one sample-ycbcr ycbcr 208 0 ''
one sample-query_pool query_pool 61 0 ''
echo done >> $b/runs.txt

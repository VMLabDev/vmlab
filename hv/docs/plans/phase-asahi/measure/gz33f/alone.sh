#!/usr/bin/env bash
# GZ33f (#2225): b2225-alone.sh: each case of b2225/names-c6.txt in a boot of its own (b2225-rerun.sh), then the sparse_resources sample of GZ33d (one in 64 from case 0, one start of deqp-vk, measure/gz33d/run.sh's method). Summary in b2225/reruns.txt.
# check-shell-paths: no-errexit each run's exit status is recorded
set -u
b=/home/vmlab/src/stc/b2225
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b" || exit 1
i=0
while read -r name; do
	i=$((i + 1))
	echo "$name" > "names-alone-$i.txt"
	/home/vmlab/src/stc/b2225-rerun.sh "names-alone-$i.txt" "alone-$i"
done < names-c6.txt
cd "$b/src" || exit 1
s=$(date +%s)
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=3600 GZ28_DIR=$b \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh sparse_resources 0 '' 64 > "$b/run-sample.out" 2>&1
r=$?
echo "sample every=64 batch=0 exit=$r wall=$(( $(date +%s) - s )) $(git log --oneline -1 | cut -c1-9) $(date -Is) $(ls -t $b/results/lavapipe-sparse_resources-0-*.txt | head -1)" >> "$b/reruns.txt"

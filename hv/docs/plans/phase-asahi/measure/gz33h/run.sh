#!/usr/bin/env bash
# GZ33h (#2227): b2227-run.sh <group>...: the GZ33d sample of each group (one in ceil(N/300) from case 0) on lavapipe in the container (MD15), one start of deqp-vk for the slice. Summary in b2227/runs.txt.
# check-shell-paths: no-errexit the exit status of each run is recorded, not acted on
set -u
b=/home/vmlab/src/stc/b2227
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
for g in "$@"; do
	n=$(grep -c '^dEQP-VK\.' "$b/assets/deqp/root/caselists/$g.txt")
	every=$(( (n + 299) / 300 ))
	s=$(date +%s)
	GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=3600 GZ28_DIR=$b \
		hv/docs/plans/phase-asahi/measure/gz28/run.sh "$g" 0 '' "$every" > "$b/run-$g.out" 2>&1
	r=$?
	echo "$g cases=$n every=$every exit=$r wall=$(( $(date +%s) - s )) $(git log --oneline -1 | cut -c1-9) $(date -Is) $(ls -t $b/results/lavapipe-$g-0-*.txt 2>/dev/null | head -1)" >> "$b/runs.txt"
done

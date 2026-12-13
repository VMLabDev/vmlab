#!/bin/bash
# GZ33g (#2226): sample.sh <commit> <group>...: GZ33d's sample of each group (one in ceil(N/300) from case 0, measure/gz33d/run.sh) on lavapipe in the container (MD15), one start of deqp-vk for the slice (GZ28_BATCH=0), on <commit>; the summary in b2226/samples.txt. Run on helios as b2226-sample.sh.
# check-shell-paths: no-errexit each run's exit status is recorded, the next group runs anyway
set -u
b=/home/vmlab/src/stc/b2226
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
git -C /home/vmlab/src/stc/vmlab fetch -q origin "+refs/heads/card-2226:refs/remotes/origin/card-2226"
git fetch -q /home/vmlab/src/stc/vmlab "refs/remotes/origin/card-2226" || exit 1
git checkout -q -f --detach "$1" || exit 1
shift
for g in "$@"; do
	n=$(grep -c '^dEQP-VK\.' "$b/assets/deqp/root/caselists/$g.txt")
	every=$(( (n + 299) / 300 ))
	s=$(date +%s)
	GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=3600 GZ28_DIR=$b \
		hv/docs/plans/phase-asahi/measure/gz28/run.sh "$g" 0 '' "$every" > "$b/sample-$g.out" 2>&1
	r=$?
	echo "$g cases=$n every=$every exit=$r wall=$(( $(date +%s) - s )) $(date -Is) $(ls -t $b/results/lavapipe-$g-0-*.txt 2>/dev/null | head -1)" >> "$b/samples.txt"
done

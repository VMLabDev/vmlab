#!/bin/bash
# GZ33g (#2226): lvp.sh <tag> <commit> [nopatch]: the 6 memory_model cases of C4 of GZ33d (names.txt) on lavapipe in the container (MD15), one start of deqp-vk a case (GZ28_BATCH=1), on <commit>, with the measurement patch dump.patch (each translated kernel and draw program as @H lines) unless nopatch; log in b2226/run-<tag>.out. Run on helios as b2226-lvp.sh.
# check-shell-paths: no-errexit the run's exit status is recorded in the log, and the patch is taken off after it
set -u
b=/home/vmlab/src/stc/b2226
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
git -C /home/vmlab/src/stc/vmlab fetch -q origin "+refs/heads/card-2226:refs/remotes/origin/card-2226"
git fetch -q /home/vmlab/src/stc/vmlab "refs/remotes/origin/card-2226" || exit 1
git checkout -q -f --detach "$2" || exit 1
m=hv/docs/plans/phase-asahi/measure/gz33g
[ "${3:-}" = nopatch ] || git apply "$m/dump.patch" || exit 1
cp "$m/names.txt" "$b/names.txt"
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=3600 GZ28_DIR=$b GZ28_NAMES=$b/names.txt \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh memory_model 0 '' 1 > "$b/run-$1.out" 2>&1
echo "exit=$? $(date -Is)" >> "$b/run-$1.out"
git checkout -q -f .

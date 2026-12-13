#!/bin/bash
# GZ33t (#2258): run.sh <tag> <radv|lvp> [<commit> [<list>:<names> ...]]: the 3 cases of K6 and K8 of GZ33n (memory_model:names-memory_model.txt and rasterization:names-rasterization.txt, or the pairs given: rasterization:names-lines.txt is the 24 Bresenham cases of no_stipple), one start of deqp-vk a case (GZ28_BATCH=1), on <commit> (the checkout as it is when empty): radv on renderD129 under the lock (measure/gz28/run.sh, at most 30 minutes a hold), lvp on lavapipe in the container (MD15). Log in b2258/run-<tag>.out. Run on helios as vmlab.
# check-shell-paths: no-errexit the exit status of each list is recorded in the log
set -u
b=/home/vmlab/src/stc/b2258
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
if [ -n "${3:-}" ]; then
	git -C /home/vmlab/src/stc/vmlab fetch -q origin "+refs/heads/card-2258:refs/remotes/origin/card-2258"
	git fetch -q /home/vmlab/src/stc/vmlab "refs/remotes/origin/card-2258" || exit 1
	git checkout -q -f --detach "$3" || exit 1
fi
m=hv/docs/plans/phase-asahi/measure/gz33t
lvp=0
[ "$2" = lvp ] && lvp=1
out=$b/run-$1.out
: > "$out"
shift 3 2>/dev/null || shift $#
[ $# -gt 0 ] || set -- memory_model:names-memory_model.txt rasterization:names-rasterization.txt
for pair in "$@"; do
	list=${pair%%:*}
	names=${pair#*:}
	cp "$m/$names" "$b/$names"
	GZ28_LAVAPIPE=$lvp GZ28_BATCH=1 GZ28_TIMEOUT=1800 GZ28_DIR=$b GZ28_NAMES=$b/$names \
		hv/docs/plans/phase-asahi/measure/gz28/run.sh "$list" 0 '' 1 >> "$out" 2>&1
	echo "$list $names exit=$? $(git log --oneline -1 | cut -c1-9) $(date -Is)" >> "$out"
done

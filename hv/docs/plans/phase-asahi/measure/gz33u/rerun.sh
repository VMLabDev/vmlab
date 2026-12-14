#!/usr/bin/env bash
# GZ33u (#2259): rerun.sh <commit> <tag> [patch]: the 4 cases of names-<list>.txt (api, image, binding_model) on lavapipe in the container (MD15), one start of deqp-vk a case, on <commit>, with the measurement patch dump.patch applied when the third argument is patch; logs in b2259/rerun-<tag>-<list>.out, a line each in b2259/reruns.txt.
# check-shell-paths: no-errexit the exit status of each run is recorded, not acted on
set -u
b=/home/vmlab/src/stc/b2259
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
git checkout -q -f --detach "$1" || exit 1
m=$b/src/hv/docs/plans/phase-asahi/measure/gz33u
cp "$m"/names-*.txt "$m/dump.patch" "$b/" || exit 1
[ "${3:-}" = patch ] && { git apply "$b/dump.patch" || exit 1; }
for l in api image binding_model; do
	s=$(date +%s)
	GZ28_PRINT=1 GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=3600 GZ28_DIR=$b GZ28_NAMES=$b/names-$l.txt \
		hv/docs/plans/phase-asahi/measure/gz28/run.sh $l 0 '' 1 > "$b/rerun-$2-$l.out" 2>&1
	r=$?
	echo "$2 $l exit=$r wall=$(( $(date +%s) - s )) $(git log --oneline -1 | cut -c1-9) patch=${3:-no} $(date -Is)" >> "$b/reruns.txt"
done
git checkout -q -f .

#!/bin/bash
# GZ33a (#2204): lvp.sh <tag> <commit> [nopatch]: the 7 copies of B1 of GZ32p on lavapipe in the container (MD15), one start a case, on <commit> with the measurement patch dump.patch (copied to b2204/gz33a-dump.patch; the words of each R11G11B10 image a kernel finds, as @H lines) unless nopatch; log in b2204/run-<tag>.out. Run on helios as b2204-lvp.sh.
# check-shell-paths: no-errexit the run's exit status is recorded in the log, and the patch is taken off after it
set -u
b=/home/vmlab/src/stc/b2204
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
git checkout -q -f --detach "$2" || exit 1
[ "${3:-}" = nopatch ] || git apply "$b/gz33a-dump.patch" || exit 1
n=$b/src/hv/docs/plans/phase-asahi/measure/gz32p/names-b1-api.txt
cp "$n" "$b/names-b1-api.txt"
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=3600 GZ28_DIR=$b GZ28_NAMES=$b/names-b1-api.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 '' 1 > "$b/run-$1.out" 2>&1
echo "exit=$? $(date -Is)" >> "$b/run-$1.out"
git checkout -q -f .

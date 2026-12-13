#!/usr/bin/env bash
# GZ33k (#2235): b2235-run.sh <tag> <list> <every> [<names> [<batch>]]: on renderD129 through RADV under the lock (measure/gz28/run.sh, at most 30 minutes a hold), the cases of the case list <list> one in <every> from case 0, or only those that the file b2235/<names> names (one a line). GZ28_BATCH=<batch> (0, one start of deqp-vk, by default). Log in b2235/run-<tag>.out, summary in b2235/runs.txt.
# check-shell-paths: no-errexit the exit status is recorded
set -u
b=/home/vmlab/src/stc/b2235
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
names=
[ -z "${4:-}" ] || names=$b/$4
s=$(date +%s)
GZ28_BATCH=${5:-0} GZ28_DIR=$b GZ28_NAMES=$names \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh "$2" 0 '' "$3" > "$b/run-$1.out" 2>&1
r=$?
echo "$1 list=$2 every=$3 names=${4:-} batch=${5:-0} exit=$r wall=$(( $(date +%s) - s )) $(git log --oneline -1 | cut -c1-9) $(date -Is) $(ls -t $b/results/$2-0-*.txt 2>/dev/null | head -1)" >> "$b/runs.txt"

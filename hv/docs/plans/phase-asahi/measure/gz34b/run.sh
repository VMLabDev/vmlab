#!/usr/bin/env bash
# GZ34b (#2270): run.sh <tag> <list> <from> <count> <every> [<names> [<batch>]]: on renderD129 through RADV under the lock (measure/gz28/run.sh, at most 30 minutes a hold), the cases of the case list <list> one in <every> from case <from> for <count> cases of the sample (empty: to the end), or only those that the file b2270/<names> names (one a line). GZ28_BATCH=<batch> (0, one start of deqp-vk, by default). Log in b2270/run-<tag>.out, summary in b2270/runs.txt.
# check-shell-paths: no-errexit the exit status is recorded
set -u
b=/home/vmlab/src/stc/b2270
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
names=
[ -z "${6:-}" ] || names=$b/$6
s=$(date +%s)
GZ28_BATCH=${7:-0} GZ28_DIR=$b GZ28_NAMES=$names \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh "$2" "$3" "$4" "$5" >"$b/run-$1.out" 2>&1
r=$?
echo "$1 list=$2 from=$3 count=$4 every=$5 names=${6:-} batch=${7:-0} exit=$r wall=$(($(date +%s) - s)) $(git log --oneline -1 | cut -c1-9) $(date -Is) $(ls -t "$b"/results/"$2"-"$3"-*.txt 2>/dev/null | head -1)" >>"$b/runs.txt"

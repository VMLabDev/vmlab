#!/usr/bin/env bash
# GZ34b (#2270): queue.sh: runs the lines of b2270/queue.txt in order, one run.sh each (`<tag> <list> <from> <count> <every> [<names> [<batch>]]`), each one hold of the lock of at most 30 minutes. The count of lines done is in b2270/queue.done, so lines can be added while it runs. It stops at the file b2270/stop, at the end of the queue, and at a run whose log names a lost device or an Xid.
# check-shell-paths: no-errexit each run's status is in runs.txt
set -u
b=/home/vmlab/src/stc/b2270
here=$(dirname "$(realpath "$0")")
[ -f "$b/queue.done" ] || echo 0 >"$b/queue.done"
while [ ! -e "$b/stop" ]; do
	done_n=$(cat "$b/queue.done")
	line=$(sed -n "$((done_n + 1))p" "$b/queue.txt")
	[ -n "$line" ] || break
	# shellcheck disable=SC2086
	"$here/run.sh" $line
	echo $((done_n + 1)) >"$b/queue.done"
	tag=${line%% *}
	log=$(grep -o "log $b/results/[^ ]*\.log" "$b/run-$tag.out" | tail -1 | cut -c5-)
	if [ -n "$log" ] && grep -q -e 'DEVICE_LOST' -e '[Dd]evice lost' -e '\bXid\b' "$log"; then
		echo "stopped: a lost device or an Xid in $log" >>"$b/runs.txt"
		break
	fi
done
echo "queue ended at line $(cat "$b/queue.done") $(date -Is)" >>"$b/runs.txt"

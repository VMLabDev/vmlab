#!/usr/bin/env bash
# GZ33o (#2245): b2245-queue.sh <group>:<every>[:<from>]...: puts the slices of the second sample of each group on b2245/queue.txt, one line `<group> <from> <count> <every>`.
# The sample takes the cases <from>, <from>+<every>, ... of the list, with <from> = <every>/2 (rounded down) unless given, so that it holds none of the cases of GZ31 or GZ33d (which started at 0 with the same <every>). A slice is at most 500 cases of the sample (S cases, env).
set -eu
b=/home/vmlab/src/stc/b2245
s=${S:-500}
for ge in "$@"; do
	g=${ge%%:*}
	rest=${ge#*:}
	every=${rest%%:*}
	n=$(grep -c '^dEQP-VK\.' "$b/assets/deqp/root/caselists/$g.txt")
	from=$((every / 2))
	[ "$rest" = "$every" ] || from=${rest#*:}
	while [ "$from" -lt "$n" ]; do
		echo "$g $from $s $every" >>"$b/queue.txt"
		from=$((from + s * every))
	done
done
wc -l "$b/queue.txt"

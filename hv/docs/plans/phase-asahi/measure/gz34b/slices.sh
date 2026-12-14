#!/usr/bin/env bash
# GZ34b (#2270): slices.sh <prefix> <group>:<every>:<from>:<size>...: puts the slices of a sample on b2270/queue.txt, one line `<tag> <group> <from> <size> <every>` a slice of at most <size> cases of the sample, the cases <from>, <from>+<every>, ... of the group's case list. GZ33d's sample is <from> 0, GZ33o's <every>/2 (rounded down) unless its table gives another.
set -eu
b=/home/vmlab/src/stc/b2270
p=$1
shift
for a in "$@"; do
	IFS=: read -r g every from size <<<"$a"
	n=$(grep -c '^dEQP-VK\.' "$b/assets/deqp/root/caselists/$g.txt")
	i=0
	while [ "$from" -lt "$n" ]; do
		echo "$p-$g-$every-$i $g $from $size $every" >>"$b/queue.txt"
		from=$((from + size * every))
		i=$((i + 1))
	done
done
wc -l "$b/queue.txt"

#!/usr/bin/env bash
# GZ33n (#2244): b2244-fetch.sh <name> <tag regex>: packs the results of the runs of runs.txt whose tag matches into b2244/out/<name>.txt.gz (b2244-pack.sh) and prints its size in bytes (b2244-chunk.sh reads it in pieces).
set -eu
b=/home/vmlab/src/stc/b2244
mkdir -p "$b/out"
mapfile -t files < <(awk -v re="$2" '$1 ~ re {print $NF}' "$b/runs.txt" | grep '\.txt$')
[ "${#files[@]}" -gt 0 ] || exit 1
/home/vmlab/src/stc/b2244-pack.sh "$b/out/$1.txt.gz" "${files[@]}"
stat -c %s "$b/out/$1.txt.gz"

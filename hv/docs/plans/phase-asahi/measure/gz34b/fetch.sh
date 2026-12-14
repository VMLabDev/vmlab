#!/usr/bin/env bash
# GZ34b (#2270): fetch.sh <name> <tag regex>: packs the results of the runs of runs.txt whose tag matches into b2270/out/<name>.txt.gz (pack.sh) and prints its size in bytes (chunk.sh reads it in pieces).
set -eu
b=/home/vmlab/src/stc/b2270
mkdir -p "$b/out"
mapfile -t files < <(awk -v re="$2" '$1 ~ re {print $NF}' "$b/runs.txt" | grep '\.txt$')
[ "${#files[@]}" -gt 0 ] || exit 1
"$(dirname "$(realpath "$0")")/pack.sh" "$b/out/$1.txt.gz" "${files[@]}"
stat -c %s "$b/out/$1.txt.gz"

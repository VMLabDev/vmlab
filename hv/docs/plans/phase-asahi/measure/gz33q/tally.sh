#!/bin/bash
# GZ33q (#2252): tally.sh <result .txt>...: the count of each result of each case file, and the cases that do not pass or are not supported.
set -eu
for f in "$@"; do
  echo "== $f"
  grep '^@R' "$f" | awk '{print $3}' | sort | uniq -c
  grep '^@R' "$f" | grep -v ' Pass (\| NotSupported (' || true
done

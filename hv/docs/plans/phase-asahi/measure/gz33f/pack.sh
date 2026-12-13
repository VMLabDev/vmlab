#!/usr/bin/env bash
# GZ33f (#2225): b2225-pack.sh: the result files of the runs of b2225/reruns.txt by tag, gzipped into b2225/pack as the report names them, and their @R lines.
set -eu
b=/home/vmlab/src/stc/b2225
cd "$b"
mkdir -p pack
file() { grep "^$1 " reruns.txt | tail -1 | sed 's/.* //'; }
cp "$(file first)" pack/e2-c2c6.txt
cp "$(file c6dbg)" pack/e2-c6-trace.txt
cp "$(file c6fix-trace)" pack/e4-c6-trace.txt
cp "$(file c26fix)" pack/e4-c2c6.txt
: > pack/e4-c6-alone.txt
for i in 1 2 3 4 5; do cat "$(file alone-$i)" >> pack/e4-c6-alone.txt; done
if grep -q '^sample ' reruns.txt; then cp "$(file sample)" pack/e4-sample.txt; fi
for f in pack/*.txt; do echo "== $f"; grep -h '^@R' "$f" | sed 's/^@R //' | awk '{print $2}' | sort | uniq -c; done

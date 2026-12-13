#!/bin/bash
# GZ33p (#2248): b2248-count.sh <log>: for each case of a GZ28 run log printed with GZ28_PRINT=1, the runs of failing primitives and what the first one found.
set -eu
[ -s "$1" ] || exit 1
python3 - "$1" <<'PY'
import re, sys
case = None
prims = {}
first = {}
for line in open(sys.argv[1], errors="replace"):
    m = re.match(r"== (dEQP-VK\S+) ==", line)
    if m:
        case = m.group(1)
        prims.setdefault(case, [])
        continue
    m = re.search(r"Primitive (\d+) failed: expected rotation of \[(.*?)\] but found \[(.*?)\]", line)
    if m and case:
        n = int(m.group(1))
        prims[case].append(n)
        first.setdefault(case, (n, m.group(2), m.group(3)))
for case, v in prims.items():
    runs = []
    for x in sorted(set(v)):
        if runs and x == runs[-1][1] + 1:
            runs[-1][1] = x
        else:
            runs.append([x, x])
    print(case, "failing primitives:", len(v), "runs:", runs, "first:", first.get(case))
PY

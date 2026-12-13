#!/usr/bin/env python3
"""GZ32p (#2189): the RADV rerun of the cases lavapipe could not judge, beside
their lavapipe result and their last RADV result.

    compare.py <measure dir> <names file> <RADV lines>...

<names file> is one of `measure/gz32p/names-*.txt`. The RADV lines are those
of `measure/gz28/run.sh` (plain or gzip); a later file's result replaces an
earlier one's (the runs one start a case come after the run of the slice).
Prints one Markdown row a case: the case, its lavapipe result (GZ32n or
GZ32o) in the run of its slice and in a start of its own (`-` where it had
none), its last RADV result and
the file of it, the result now and its first line of vmlab-hv.
"""

import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "gz28"))
import table  # noqa: E402

# The RADV records of the cases, in the order the cards ran.
RADV = [
    "gz31/api.txt.gz",  # GZ31, #2071
    "gz31/c1-rerun.txt.gz",  # GZ31a
    "gz31b/image_clearing.txt.gz",  # GZ31b
    "gz31b/c2-rerun.txt.gz",
    "gz31/gz31c-api.txt.gz",  # GZ31c
    "gz31d/api.txt.gz",  # GZ31d
    "gz31/c2-gz31e.txt.gz",  # GZ31e
    "gz31/c6-rerun.txt.gz",
    "gz31/gz31f-rasterization.txt.gz",  # GZ31f
    "gz31/gz31h-renderpasses.txt.gz",  # GZ31h
    "gz31/gz31h-renderpasses.dynamic_rendering.txt.gz",
    "gz31i/api.txt.gz",  # GZ31i
    "gz31w/radv-after.txt.gz",  # GZ31w
]
# The lavapipe records of GZ32n and GZ32o: the run of the slice, and the
# start of its own where a case had one.
LAVAPIPE_RUN = [
    "gz32n/api.txt.gz",
    "gz32o/gz32o-rasterization.txt.gz",
    "gz32o/gz32o-renderpasses.txt.gz",
    "gz32o/gz32o-renderpasses.dynamic_rendering.txt.gz",
]
LAVAPIPE_ALONE = [
    "gz32n/rerun-api.txt.gz",
    "gz32o/gz32o-rerun-one-a-start.txt.gz",
]


def word(result):
    return result.split(" ")[0] if result else "-"


def load(measure, files):
    res, first, where = {}, {}, {}
    for rel in files:
        r, f = table.read(os.path.join(measure, rel) if not os.path.isabs(rel) else rel)
        for n, v in r.items():
            res[n] = v
            where[n] = rel
            # The first line goes with the record that gave the result.
            first[n] = f.get(n, "")
    return res, first, where


def main():
    measure, names, paths = sys.argv[1], sys.argv[2], sys.argv[3:]
    cases = [n.strip() for n in open(names) if n.strip()]
    radv, _, rwhere = load(measure, RADV)
    run, _, _ = load(measure, LAVAPIPE_RUN)
    alone, _, _ = load(measure, LAVAPIPE_ALONE)
    now, nfirst, _ = load(measure, [os.path.abspath(p) for p in paths])
    print("| Case | lavapipe, run / alone | Last RADV | RADV now | First line of vmlab-hv now |")
    print("|---|---|---|---|---|")
    for n in cases:
        last = f"{word(radv.get(n))} ({rwhere[n]})" if n in radv else "-"
        line = table.mask(nfirst.get(n, "")) or "(none)"
        line = line.replace("apple/agx@N: ", "").replace("|", "/")
        print(f"| `{n[len('dEQP-VK.'):]}` | {word(run.get(n))} / {word(alone.get(n))} | {last} | {now.get(n, 'missing')} | {line} |")


if __name__ == "__main__":
    main()

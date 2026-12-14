#!/usr/bin/env python3
"""GZ33v (#2260): the counts of the rung 3 subsection of GS1-GPU.md.

    count.py <measure dir>

<measure dir> is `hv/docs/plans/phase-asahi/measure`. Reads the lines of
GZ33n's RADV run (`gz33n/binding_model-80-*.txt.gz`, the sample, and
`gz33n/rerun.txt.gz`, each failure in a start of its own) and prints, for
`binding_model.descriptorset_random`: the results by index kind, the
failures by the first line of vmlab-hv, the number of keys below zero a
line names, the parts of the case names of the failures and of the
`dynindexed` and `runtimesize` cases that pass, and the case times.
Nothing is run and nothing is written.
"""

import collections
import gzip
import json
import os
import re
import statistics
import sys

GROUP = "descriptorset_random."
DEPENDENT = ("dynindexed", "runtimesize")
HIGH = ("sampledimghigh", "storageimghigh", "ialimithigh")
PARTS = ("sets", "index", "ubo", "sbo", "sampled", "image", "iub", "uab", "stage", "ia")


def load(paths):
    """The result, the lines of vmlab-hv and the time of each case."""
    result, lines, time = {}, collections.defaultdict(list), {}
    for path in paths:
        with gzip.open(path, "rt", errors="replace") as f:
            for line in f:
                kind, _, rest = line.rstrip("\n").partition(" ")
                case, _, rest = rest.partition(" ")
                if kind == "@R":
                    result[case] = rest.split()[0]
                elif kind == "@T":
                    time[case] = float(rest.split()[0])
                elif kind == "@H":
                    try:
                        record = json.loads(rest)
                    except ValueError:
                        continue
                    message = record.get("message", "")
                    if record.get("level") == "INFO" and "channel error" not in message:
                        continue
                    # GZ32x's line names a time, not a fault (D5 of GZ33d).
                    if "one call on the thread" in message:
                        continue
                    lines[case].append(message)
    return result, lines, time


def parts(case):
    return case.split(GROUP)[1].split(".")


def cause(message):
    if "below zero" in message:
        return "K1, a key below zero"
    if "did not see" in message:
        return "K1, GX16's count"
    if "Channels" in message or "no field has" in message:
        return "K2"
    if "linear image with mipmaps" in message:
        return "K3"
    return "other: " + message[:80]


def main():
    measure = sys.argv[1]
    sample = [os.path.join(measure, "gz33n", f"binding_model-80-{n}.txt.gz") for n in (0, 40)]
    result, _, time = load(sample)
    _, alone, _ = load([os.path.join(measure, "gz33n", "rerun.txt.gz")])
    cases = [c for c in result if GROUP in c]
    print(f"cases of the sample: {len(cases)}")
    by_kind = collections.Counter((parts(c)[1], result[c]) for c in cases)
    for key in sorted(by_kind):
        print(f"  {key[0]} {key[1]}: {by_kind[key]}")

    fail = sorted(c for c in cases if result[c] == "Fail")
    passed = sorted(c for c in cases if result[c] == "Pass" and parts(c)[1] in DEPENDENT)
    print(f"failures: {len(fail)}, all of {DEPENDENT}: {all(parts(c)[1] in DEPENDENT for c in fail)}")
    print(f"passes of {DEPENDENT}: {len(passed)}")

    causes = collections.defaultdict(list)
    keys = collections.Counter()
    for c in fail:
        first = alone[c][0] if alone.get(c) else "(none)"
        causes[cause(first)].append(c)
        found = re.search(r"(\d+) key\(s\)", first)
        if found:
            keys[int(found.group(1))] += 1
    for name in sorted(causes):
        of = causes[name]
        print(
            f"  {name}: {len(of)}, kernels {sum(parts(c)[8] == 'comp' for c in of)}, "
            f"with a high texture limit {sum(any(h in c for h in HIGH) for c in of)}"
        )
    print(f"keys below zero in a line: {sorted(keys.items())}")

    for n, name in enumerate(PARTS):
        print(
            f"  {name}: fail {dict(collections.Counter(parts(c)[n] for c in fail))}, "
            f"pass {dict(collections.Counter(parts(c)[n] for c in passed))}"
        )
    print(
        f"with a high texture limit: fail {sum(any(h in c for h in HIGH) for c in fail)}, "
        f"pass {sum(any(h in c for h in HIGH) for c in passed)}"
    )

    one_probe = [c for c in cases if result[c] == "Pass" and parts(c)[1] == "unifindexed"]
    for name, of in (("failures", fail), ("passes", passed), ("unifindexed passes", one_probe)):
        times = [time[c] for c in of]
        print(
            f"case time of the {name} ({len(of)}): sum {sum(times):.1f} s, "
            f"median {statistics.median(times):.1f} s, max {max(times):.1f} s"
        )


if __name__ == "__main__":
    main()

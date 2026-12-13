#!/usr/bin/env python3
"""GZ33k (#2235): the long calls, the late jobs and the guest's stalls of runs.

    calls.py [--top N] <run.txt or .txt.gz>...

Each file holds the lines of one run of `measure/gz28/run.sh`. Prints, a
file at a time: the results by word, the case time (the sum of `@T` and
`@S`), the longest calls of the GZ32x line ("one call on the thread ...
ran N jobs in N s") with their case, how many calls passed 10 s and 15 s,
the jobs past the deadline of GZ32w, the guest kernel's lines of a stall
(`rcu_sched detected stalls`, `NMI`, `Call trace`) by case, and every case
that did not pass and was not NotSupported with its first line of vmlab-hv
(as `gz33d/summary.py` picks it) or else the message of `deqp-vk`.
A line goes with the case whose `Test case` line came last (D5 of GZ33d).
"""

import gzip
import json
import re
import sys

CALL = re.compile(r"one call on the thread (\S+) ran (\d+) jobs? in ([0-9.]+) s")
LATE = re.compile(r"took (\d+) ns on the host, past its deadline")
STALL = re.compile(r"rcu_sched detected stalls|NMI backtrace|Call trace")


def read(path):
    opener = gzip.open if path.endswith(".gz") else open
    run = {"results": {}, "first": {}, "secs": 0.0, "calls": [], "late": [], "stalls": {}}
    with opener(path, "rt", errors="replace") as f:
        for line in f:
            parts = line.rstrip("\n").split(" ", 2)
            if len(parts) < 3:
                continue
            tag, name, rest = parts
            if tag == "@R":
                run["results"][name] = rest
            elif tag in ("@T", "@S"):
                try:
                    run["secs"] += float(rest)
                except ValueError:
                    pass
            elif tag == "@H":
                try:
                    msg = json.loads(rest)
                except ValueError:
                    msg = {"message": rest, "level": "?"}
                text = msg.get("message", "")
                m = CALL.search(text)
                if m:
                    run["calls"].append((float(m.group(3)), int(m.group(2)), name))
                m = LATE.search(text)
                if m:
                    run["late"].append((int(m.group(1)) / 1e9, name))
                if name not in run["first"] and (
                    msg.get("level") != "INFO" or "channel error" in text
                ):
                    run["first"][name] = text
            elif tag in ("@K", "@C") and STALL.search(rest):
                run["stalls"][name] = run["stalls"].get(name, 0) + 1
    return run


def main():
    args = sys.argv[1:]
    top = 5
    if args[:1] == ["--top"]:
        top, args = int(args[1]), args[2:]
    for path in args:
        run = read(path)
        words = {}
        for result in run["results"].values():
            word = result.split(" ")[0]
            words[word] = words.get(word, 0) + 1
        calls = sorted(run["calls"], reverse=True)
        print(f"## {path}")
        print(f"results: {words}, case time {run['secs'] / 60:.1f} min")
        print(
            f"calls past 1 s: {len(calls)}, past 10 s: "
            f"{sum(c[0] > 10 for c in calls)}, past 15 s: {sum(c[0] > 15 for c in calls)}"
        )
        for secs, jobs, name in calls[:top]:
            print(f"- {secs:.3f} s, {jobs} job{'s' if jobs > 1 else ''}: {name}")
        print(f"jobs past the deadline: {len(run['late'])}")
        for secs, name in sorted(run["late"], reverse=True)[:top]:
            print(f"- {secs:.3f} s: {name}")
        print(f"stall lines of the guest kernel: {sum(run['stalls'].values())}")
        for name, count in sorted(run["stalls"].items()):
            print(f"- {count}: {name}")
        for name, result in sorted(run["results"].items()):
            word = result.split(" ")[0]
            if word in ("Pass", "NotSupported"):
                continue
            first = run["first"].get(name, "(no line of vmlab-hv) " + result)
            print(f"- {word} {name}: {first[:300]}")
        print()


if __name__ == "__main__":
    main()

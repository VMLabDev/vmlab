#!/usr/bin/env python3
"""GZ33w (#2265): the tables of the rerun of the 67 on lavapipe.

count.py <lavapipe .txt or .txt.gz of measure/gz33w/rerun.sh> [<passes> <deadline s>]

For each case: its result, whether the first line of vmlab-hv (the WARN of
a long call left out, D5 of GZ33d) names rung 3 by GD38, the dependent
places and whether one is in a loop (the upper bound of the chain, GU34),
and its probe passes by part (GU35). Then the chain lengths, the time of a
pass, and the rule of GZ33v's Recommendation: how many cases lie inside
<passes> passes (8) and the deadline (10 s), when a chain of n links costs
n + 1 passes of the time measured.
"""

import gzip
import json
import re
import statistics
import sys
from collections import Counter, defaultdict

PLACES = re.compile(r"GD38: a descriptor offset computed from a texel taken at a computed offset, (\d+) dependent place\(s\)(, in a loop)?")
RUNG4 = re.compile(r"GD38: a descriptor offset computed from an atomic's result, (\d+) place")
DRAW_PASS = re.compile(
    r"a probe pass of (\d+) draw\(s\): translation of the job (\d+) us, setup (\d+) us, host pipeline (\d+) us, run (\d+) us, read-back (\d+) us, table and translation (\d+) us, conversion (\d+) us(, refused)?"
)
KERNEL_PASS = re.compile(r"a probe pass of the launch at 0x[0-9a-f]+: translation of the probe form (\d+) us, run (\d+) us with its host pipeline, table and translation (\d+) us(, refused)?")


def short(name):
    return name.replace("dEQP-VK.binding_model.descriptorset_random.", "")


def main():
    path = sys.argv[1]
    bound = int(sys.argv[2]) if len(sys.argv) > 2 else 8
    deadline_us = float(sys.argv[3]) * 1e6 if len(sys.argv) > 3 else 10e6
    result = {}
    first = {}
    lines = defaultdict(list)
    opener = gzip.open if path.endswith(".gz") else open
    for line in opener(path, "rt", encoding="utf-8", errors="replace"):
        if line.startswith("@R "):
            _, name, res = line.rstrip("\n").split(" ", 2)
            result[name] = res.split(" ")[0]
        elif line.startswith("@H "):
            _, name, body = line.rstrip("\n").split(" ", 2)
            try:
                m = json.loads(body)
            except json.JSONDecodeError:
                continue
            msg = m.get("message", "")
            lines[name].append(msg)
            if m.get("level") == "WARN" and "one call on the thread" not in msg and name not in first:
                first[name] = msg
    rows = []
    for name in sorted(result):
        msgs = lines[name]
        f = first.get(name, "")
        named = "GD38" in f
        places = None
        looped = False
        rung4 = 0
        for msg in [f] + msgs:
            p = PLACES.search(msg)
            if p:
                places = int(p.group(1))
                looped = bool(p.group(2))
                break
        for msg in [f] + msgs:
            r = RUNG4.search(msg)
            if r:
                rung4 = int(r.group(1))
                break
        passes = []
        for msg in msgs:
            d = DRAW_PASS.search(msg)
            if d:
                parts = [int(x) for x in d.groups()[1:8]]
                passes.append(("draw", parts, bool(d.group(9))))
            k = KERNEL_PASS.search(msg)
            if k:
                passes.append(("kernel", [int(k.group(1)), 0, 0, int(k.group(2)), 0, int(k.group(3)), 0], bool(k.group(4))))
        kind = "comp" if ".comp." in name else "frag"
        if "GX16" in f and "took" in f:
            cause = "GX16 misses"
        elif "below zero" in f:
            cause = "below zero"
        elif "computed texture" in f:
            cause = "does not decode"
        elif "linear image with mipmaps" in f:
            cause = "linear with mipmaps"
        elif f:
            cause = "other"
        else:
            cause = "no line"
        rows.append((name, kind, result[name], named, places, looped, rung4, passes, cause, f))
    print(f"{len(rows)} cases: " + ", ".join(f"{k} {v}" for k, v in Counter(r[2] for r in rows).items()))
    print(f"first line names rung 3 by GD38: {sum(r[3] for r in rows)}")
    print("causes of the first line: " + ", ".join(f"{k} {v}" for k, v in Counter(r[8] for r in rows).most_common()))
    print()
    print("| Case | Stage | Result | First line | Places | Loop | Pass (ms) |")
    print("|---|---|---|---|---|---|---|")
    pass_us = {}
    for name, kind, res, named, places, looped, rung4, passes, cause, f in rows:
        total = [sum(p[1]) for p in passes]
        if total:
            pass_us[name] = max(total)
        print(
            f"| `{short(name)}` | {kind} | {res} | {cause}{'' if named else ', not by GD38'} | {places if places is not None else '-'}"
            f"{f' (+{rung4} rung 4)' if rung4 else ''} | {'yes' if looped else 'no'} | {'%.1f' % (max(total) / 1000) if total else '-'} |"
        )
    print()
    chains = Counter(r[4] for r in rows)
    print("chain lengths (dependent places, an upper bound where no place is in a loop):")
    for k in sorted(chains, key=lambda x: (x is None, x)):
        print(f"  {k}: {chains[k]}")
    print(f"  in a loop: {sum(r[5] for r in rows)}")
    print()
    parts = defaultdict(list)
    for r in rows:
        for kind, p, _ in r[7]:
            for label, v in zip(["translation", "setup", "host pipeline", "run", "read-back", "table and translation", "conversion"], p):
                parts[(kind, label)].append(v)
            parts[(kind, "whole pass")].append(sum(p))
    print("time of one probe pass, us (count, median, most):")
    for (kind, label), vs in sorted(parts.items()):
        print(f"  {kind} {label}: {len(vs)}, {statistics.median(vs):.0f}, {max(vs)}")
    print()
    inside = []
    unknown = []
    for name, kind, res, named, places, looped, rung4, passes, cause, f in rows:
        if places is None or name not in pass_us:
            unknown.append(name)
            continue
        need = places + 1
        if looped:
            unknown.append(name)
        elif need <= bound and need * pass_us[name] <= deadline_us:
            inside.append(name)
    print(f"rule of GZ33v: inside {bound} passes and the deadline by the upper bound: {len(inside)} of {len(rows)}; not known (a loop, or no place or pass measured): {len(unknown)}")


if __name__ == "__main__":
    main()

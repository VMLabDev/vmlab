#!/usr/bin/env python3
"""GZ34b (#2270): the RADV run of the GZ33d and GZ33o samples against their lavapipe records.

    compare.py <measure dir> <depth> <sample lines>... [-- <rerun lines>...]

<measure dir> is `hv/docs/plans/phase-asahi/measure`. A case's lavapipe
record is its result in GZ33d or GZ33o (`measure/gz33d`, `measure/gz33o`),
the run alone over the run in a start of many. Its RADV record is its last
result in GZ33n's list of RADV files (`measure/gz33n/compare.py`), GZ33k and
GZ33n. The sample lines are those of `measure/gz28/run.sh` on RADV (plain or
gzip), the rerun lines those of the failures run again one start of
`deqp-vk` a case.

The first line of vmlab-hv of a case is the first `@H` line that is not
INFO, or a channel error, but the WARN of a long call (`one call on the
thread ...`, GZ32x) is skipped (D5 of GZ33d). A case that was run again
alone takes its result and its first line from the rerun.

Prints, in Markdown: per group (the case name cut after `dEQP-VK.` and
<depth> more parts, but `pipeline.monolithic` and
`renderpasses.dynamic_rendering` as the lists are) the results, the case time and the changes against
lavapipe; every case that passes on lavapipe and does not pass on RADV,
with its first line; the failures grouped by their first line with the
numbers masked (a case with no line by the message of deqp-vk); and the
ten longest calls of the GZ32x line with their cases.
"""

import collections
import importlib.util
import os
import sys


def load(measure):
    spec = importlib.util.spec_from_file_location("gz33n", os.path.join(measure, "gz33n", "compare.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def listing(measure, folder, prefix=""):
    d = os.path.join(measure, folder)
    files = sorted(f"{folder}/{f}" for f in os.listdir(d) if f.endswith(".txt.gz") and f.startswith(prefix))
    files = [f for f in files if not f.endswith("/cases.txt.gz")]
    return [f for f in files if "/rerun" not in f] + [f for f in files if "/rerun" in f]


def main():
    args = sys.argv[1:]
    measure, depth = args[0], int(args[1])
    rest = args[2:]
    if "--" in rest:
        i = rest.index("--")
        paths, reruns = rest[:i], rest[i + 1 :]
    else:
        paths, reruns = rest, []
    g33n = load(measure)
    word, mask, read, records = g33n.word, g33n.mask, g33n.read, g33n.records
    lvp, lvp_where = records(measure, listing(measure, "gz33d") + listing(measure, "gz33o"))
    radv, _ = records(measure, g33n.RADV + listing(measure, "gz33k", "radv-") + listing(measure, "gz33n"))

    new, first, secs, calls = {}, {}, collections.Counter(), []
    for p in paths:
        r, f, s, c = read(p)
        new.update(r)
        for k, v in f.items():
            first.setdefault(k, v)
        secs.update(s)
        calls.extend(c)
    alone, alone_first = {}, {}
    for p in reruns:
        r, f, _, c = read(p)
        alone.update(r)
        alone_first.update(f)
        calls.extend(c)

    def final(n):
        return alone.get(n, new[n])

    def line(n):
        f = alone_first.get(n, "") if n in alone else first.get(n, "")
        text = mask(f) or "(no line of vmlab-hv)"
        if not f:
            text += f", {mask(final(n))}"
        return text

    def group(n):
        for two in ("pipeline.monolithic.", "renderpasses.dynamic_rendering."):
            if n.startswith("dEQP-VK." + two):
                return two[:-1]
        return ".".join(n.split(".")[1 : 1 + depth])

    def bad(result):
        return word(result) not in ("Pass", "NotSupported")

    lvp_back = [n for n in sorted(new) if n in lvp and word(lvp[n]) == "Pass" and word(new[n]) != "Pass"]
    lvp_fixed = [n for n in sorted(new) if n in lvp and word(lvp[n]) != "Pass" and word(new[n]) == "Pass"]
    nolvp = [n for n in sorted(new) if n not in lvp]
    print(
        "| Group | Cases | Pass | Fail | NotSupported | Other | Case time "
        "| lavapipe: Pass there, not here | lavapipe: Pass here, not there | No lavapipe record |"
    )
    print("|---|---|---|---|---|---|---|---|---|---|")
    groups = collections.OrderedDict()
    for n in sorted(new):
        groups.setdefault(group(n), collections.Counter())[word(new[n])] += 1

    def per(g, names):
        return sum(1 for n in names if group(n) == g)

    total = collections.Counter()
    for g, c in groups.items():
        total.update(c)
        other = sum(v for k, v in c.items() if k not in g33n.WORDS)
        t = sum(secs[n] for n in new if group(n) == g)
        print(
            f"| {g} | {sum(c.values()):,} | {c['Pass']:,} | {c['Fail']} | {c['NotSupported']:,} | {other} "
            f"| {t / 60:.1f} min | {per(g, lvp_back)} | {per(g, lvp_fixed)} | {per(g, nolvp)} |"
        )
    other = sum(v for k, v in total.items() if k not in g33n.WORDS)
    print(
        f"| **all** | {sum(total.values()):,} | {total['Pass']:,} | {total['Fail']} | {total['NotSupported']:,} "
        f"| {other} | {sum(secs[n] for n in new) / 60:.1f} min | {len(lvp_back)} | {len(lvp_fixed)} | {len(nolvp)} |"
    )
    print()
    print("Pass on lavapipe, not Pass on RADV (in a start of many; alone):")
    print()
    for n in lvp_back:
        a = f"; alone {alone[n]}" if n in alone else ""
        print(f"- `{n}`: {new[n]}{a} (lavapipe: {lvp_where[n]}): {line(n)}")
    print()
    by = collections.defaultdict(list)
    for n in new:
        if bad(new[n]) or (n in alone and bad(alone[n])):
            by[line(n)].append(n)
    print("| Cases | Fail alone | Pass alone | Not run alone | Failed on lavapipe too | Failed in the RADV record | First line of vmlab-hv |")
    print("|---|---|---|---|---|---|---|")
    for text, names in sorted(by.items(), key=lambda i: (-len(i[1]), i[0])):
        fa = sum(1 for n in names if n in alone and bad(alone[n]))
        pa = sum(1 for n in names if n in alone and not bad(alone[n]))
        na = sum(1 for n in names if n not in alone)
        both = sum(1 for n in names if n in lvp and bad(lvp[n]))
        rb = sum(1 for n in names if n in radv and bad(radv[n]))
        print(f"| {len(names)} | {fa} | {pa} | {na} | {both} | {rb} | {text} |")
    print()
    for text, names in sorted(by.items(), key=lambda i: (-len(i[1]), i[0])):
        print(f"- {text}")
        for n in sorted(names):
            print(f"  - `{n}` {new[n]}" + (f"; alone {alone[n]}" if n in alone else ""))
    print()
    print("| Call | Jobs | Thread | Case | Result |")
    print("|---|---|---|---|---|")
    for s, jobs, thread, n in sorted(calls, reverse=True)[:10]:
        print(f"| {s:.3f} s | {jobs} | {thread} | `{n}` | {word(final(n)) if n in new else '?'} |")
    print()
    print(f"{len(calls)} calls past one second, in {len({c[3] for c in calls})} cases.")


if __name__ == "__main__":
    main()

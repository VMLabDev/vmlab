#!/usr/bin/env python3
"""GZ32n (#2174): the rerun of GZ31's sample against each case's last recorded result.

    compare.py <measure dir> <depth> <new lines>...

<measure dir> is `hv/docs/plans/phase-asahi/measure`. Each case's last
recorded result is read from the files of RECORDS, in that order, a later
file's result replacing an earlier one's: the baseline of each group
first (GZ31, GZ31f, GZ31g, GZ31q), then the runs of the cards that fixed
something since, in the order the cards ran. Runs of the code before a
fix (`before`) and runs with a pinned budget of a render's steps
(`budget`) are left out. The new lines are those of `measure/gz28/run.sh`
(plain or gzip, `@R`, `@H`).

Prints, in Markdown: per group (the case name cut after `dEQP-VK.` and
<depth> more parts) the new Pass, Fail, NotSupported and other results;
the cases that went back from Pass, each with its first line of vmlab-hv;
the cases that changed in any other way, by old and new result; and the
cases that did not pass, grouped by their first line of vmlab-hv with the
numbers masked (as `measure/gz28/table.py`).
"""

import collections
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "gz28"))
import table  # noqa: E402

# The order the cards ran (their numbers), each file's results replacing
# those of the files before it.
RECORDS = [
    "gz31/api.txt.gz",  # GZ31, #2071, RADV
    "gz31/pipeline.monolithic.txt.gz",
    "gz31/c1-rerun.txt.gz",  # GZ31a, #2081
    "gz31b/image_clearing.txt.gz",  # GZ31b, #2082
    "gz31b/c2-rerun.txt.gz",
    "gz31/gz31c-api.txt.gz",  # GZ31c, #2083
    "gz31/gz31c-pipeline.monolithic.txt.gz",
    "gz31d/api.txt.gz",  # GZ31d, #2084
    "gz31d/pipeline.monolithic.txt.gz",
    "gz31d/lavapipe-api.txt.gz",
    "gz31d/lavapipe-pipeline.monolithic.txt.gz",
    "gz31/c2-gz31e.txt.gz",  # GZ31e, #2085
    "gz31/c6-rerun.txt.gz",
    "gz31/gz31f-memory.txt.gz",  # GZ31f, #2086
    "gz31/gz31f-ssbo.txt.gz",
    "gz31/gz31f-ubo.txt.gz",
    "gz31/gz31f-pipeline.monolithic.txt.gz",
    "gz31/gz31g-image.txt.gz",  # GZ31g, #2087
    "gz31/gz31g-synchronization.txt.gz",
    "gz31/gz31g-spirv_assembly.txt.gz",
    "gz31i/api.txt.gz",  # GZ31i, #2093
    "gz31i/pipeline.monolithic.txt.gz",
    "gz31i/lavapipe-api.txt.gz",
    "gz31i/lavapipe-pipeline.monolithic.txt.gz",
    "gz31/gz31j-memory.txt.gz",  # GZ31j, #2099
    "gz31/gz31j-pipeline.monolithic.txt.gz",
    "gz31k/gz31k-pipeline.monolithic.txt.gz",  # GZ31k, #2100
    "gz31l/lavapipe-pipeline.monolithic.txt.gz",  # GZ31l, #2101
    "gz31m/lavapipe-pipeline.monolithic.txt.gz",  # GZ31m, #2106
    "gz31o/lavapipe-image.txt.gz",  # GZ31o, #2112
    "gz31o/lavapipe-synchronization.txt.gz",
    "gz31p/lavapipe-image.txt.gz",  # GZ31p, #2113
    "gz31p/lavapipe-spirv_assembly.txt.gz",
    "gz31/gz31q-spirv_assembly-lavapipe.txt.gz",  # GZ31q, #2114
    "gz31/gz31q-spirv_assembly-rerun-lavapipe.txt.gz",
    "gz31r/lavapipe-gz31o-image.txt.gz",  # GZ31r, #2120
    "gz31r/lavapipe-gz31o-synchronization.txt.gz",
    "gz31r/lavapipe-gz31p-image.txt.gz",
    "gz31r/lavapipe-gz31p-spirv_assembly.txt.gz",
    "gz31w/radv-after.txt.gz",  # GZ31w, #2130
    "gz31w/lavapipe-after.txt.gz",
    "gz31/gz31x-api-one-start.txt.gz",  # GZ31x, #2131
    "gz31/gz31x-spirv_assembly-one-start.txt.gz",
    "gz31/gz31y-lavapipe-one-machine.txt.gz",  # GZ31y, #2135
    "gz32d/lavapipe-after.txt.gz",  # GZ32d, #2145
]

WORDS = ["Pass", "Fail", "NotSupported"]


def word(result):
    return result.split(" ")[0]


def main():
    measure, depth, paths = sys.argv[1], int(sys.argv[2]), sys.argv[3:]
    old, where = {}, {}
    for rel in RECORDS:
        results, _ = table.read(os.path.join(measure, rel))
        for name, result in results.items():
            old[name] = result
            where[name] = rel.split("/")[-1]
    new, first = {}, {}
    for p in paths:
        r, f = table.read(p)
        new.update(r)
        for k, v in f.items():
            first.setdefault(k, v)

    groups = collections.OrderedDict()
    for name in sorted(new):
        group = ".".join(name.split(".")[1 : 1 + depth])
        groups.setdefault(group, collections.Counter())[word(new[name])] += 1
    print("| Group | Cases | Pass | Fail | NotSupported | Other | Back from Pass | Fail to Pass | No earlier result |")
    print("|---|---|---|---|---|---|---|---|---|")
    back = [n for n in sorted(new) if n in old and word(old[n]) == "Pass" and word(new[n]) != "Pass"]
    fixed = [n for n in sorted(new) if n in old and word(old[n]) != "Pass" and word(new[n]) == "Pass"]
    unknown = [n for n in sorted(new) if n not in old]

    def per(group, names):
        return sum(1 for n in names if ".".join(n.split(".")[1 : 1 + depth]) == group)

    total = collections.Counter()
    for group, c in groups.items():
        total.update(c)
        other = sum(v for k, v in c.items() if k not in WORDS)
        print(
            f"| {group} | {sum(c.values())} | {c['Pass']} | {c['Fail']} | {c['NotSupported']} | {other} "
            f"| {per(group, back)} | {per(group, fixed)} | {per(group, unknown)} |"
        )
    other = sum(v for k, v in total.items() if k not in WORDS)
    print(
        f"| **all** | {sum(total.values())} | {total['Pass']} | {total['Fail']} | {total['NotSupported']} "
        f"| {other} | {len(back)} | {len(fixed)} | {len(unknown)} |"
    )
    last = collections.Counter(word(old[n]) for n in new if n in old)
    print()
    print(
        f"Last recorded, of the same cases: {last['Pass']} Pass, {last['Fail']} Fail, "
        f"{last['NotSupported']} NotSupported, {sum(v for k, v in last.items() if k not in WORDS)} other."
    )
    print()
    print("Back from Pass:")
    print()
    for n in back:
        line = table.mask(first.get(n, "")) or "(no line of vmlab-hv)"
        print(f"- `{n}`: {new[n]} (was Pass in {where[n]}): {line}")
    print()
    changes = collections.Counter()
    for n in sorted(new):
        if n in old and word(old[n]) != word(new[n]):
            changes[(word(old[n]), word(new[n]))] += 1
    print("| Last recorded | Now | Cases |")
    print("|---|---|---|")
    for (a, b), k in sorted(changes.items(), key=lambda i: -i[1]):
        print(f"| {a} | {b} | {k} |")
    print()
    by = collections.defaultdict(list)
    for name, result in new.items():
        if word(result) in ("Pass", "NotSupported"):
            continue
        text = table.mask(first.get(name, "")) or "(no line of vmlab-hv)"
        by[(word(result), text)].append(name)
    print("| Result | Cases | New since the last record | First line of vmlab-hv in the case |")
    print("|---|---|---|---|")
    for (w, text), names in sorted(by.items(), key=lambda i: -len(i[1])):
        fresh = sum(1 for n in names if n not in old or word(old[n]) != word(new[n]))
        print(f"| {w} | {len(names)} | {fresh} | {text.replace('|', '/')} |")


if __name__ == "__main__":
    main()

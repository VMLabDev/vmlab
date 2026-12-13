#!/usr/bin/env python3
"""GZ33n (#2244): a RADV run of the GZ31 sample and of GZ33d's causes against each case's last records.

    compare.py <measure dir> <depth> <new lines>...

<measure dir> is `hv/docs/plans/phase-asahi/measure`. Each case has two
earlier records: its last RADV result, read from the files of RADV in
their order (a later file replacing an earlier one), and its lavapipe
result in GZ32n, GZ32o or GZ33d (the run alone replacing the run in a
start of many). The new lines are those of `measure/gz28/run.sh` (plain
or gzip: `@R`, `@T`, `@S`, `@H`).

The first line of vmlab-hv of a case is the first `@H` line that is not
INFO, or a channel error, as `measure/gz28/table.py` picks it, but the
WARN of a long call (`one call on the thread ...`, GZ32x) is skipped: it
names a time, not a fault (D5 of GZ33d).

Prints, in Markdown: per group (the case name cut after `dEQP-VK.` and
<depth> more parts) the results, the case time and the changes against
both records; the cases that went back from Pass on RADV, each with its
first line; the changes by old and new result; the cases that did not
pass, grouped by their first line with the numbers masked (a case with
no line by the message of deqp-vk); and the ten longest calls of the
GZ32x line with their cases.
"""

import collections
import gzip
import json
import os
import re
import sys

# The RADV records, in the order the cards ran: GZ31's baseline, then
# the RADV runs of the cards since. Runs of the code before a fix, with a
# pinned budget, or of a probe are left out.
RADV = [
    "gz31/api.txt.gz",  # GZ31, #2071
    "gz31/pipeline.monolithic.txt.gz",
    "gz31/c1-rerun.txt.gz",  # GZ31a, #2081
    "gz31b/image_clearing.txt.gz",  # GZ31b, #2082
    "gz31b/c2-rerun.txt.gz",
    "gz31/gz31c-api.txt.gz",  # GZ31c, #2083
    "gz31/gz31c-pipeline.monolithic.txt.gz",
    "gz31d/api.txt.gz",  # GZ31d, #2084
    "gz31d/pipeline.monolithic.txt.gz",
    "gz31/c2-gz31e.txt.gz",  # GZ31e, #2085
    "gz31/c6-rerun.txt.gz",
    "gz31/gz31f-memory.txt.gz",  # GZ31f, #2086
    "gz31/gz31f-ssbo.txt.gz",
    "gz31/gz31f-ubo.txt.gz",
    "gz31/gz31f-pipeline.monolithic.txt.gz",
    "gz31/gz31f-rasterization.txt.gz",
    "gz31/gz31f-fragment_operations.txt.gz",
    "gz31/gz31f-clipping.txt.gz",
    "gz31/gz31g-image.txt.gz",  # GZ31g, #2087
    "gz31/gz31g-synchronization.txt.gz",
    "gz31/gz31g-spirv_assembly.txt.gz",
    "gz31/gz31h-binding_model.txt.gz",  # GZ31h, #2088
    "gz31/gz31h-renderpasses.txt.gz",
    "gz31/gz31h-renderpasses.dynamic_rendering.txt.gz",
    "gz31/gz31h-robustness.txt.gz",
    "gz31i/api.txt.gz",  # GZ31i, #2093
    "gz31i/pipeline.monolithic.txt.gz",
    "gz31/gz31j-memory.txt.gz",  # GZ31j, #2099
    "gz31/gz31j-pipeline.monolithic.txt.gz",
    "gz31w/radv-after.txt.gz",  # GZ31w, #2130
    "gz32a/radv-s5-robustness.txt.gz",  # GZ32a, #2152
    "gz32p/radv-b1-api.txt.gz",  # GZ32p, #2189
    "gz32p/radv-b5-api.txt.gz",
    "gz32p/radv-q1-rasterization.txt.gz",
    "gz32p/radv-q1-renderpasses.txt.gz",
    "gz32p/radv-q1-renderpasses.dynamic_rendering.txt.gz",
]

# The lavapipe records of the card: GZ32n, GZ32o and GZ33d, each run of
# a case alone after its run in a start of many.
LAVAPIPE = [
    "gz32n/api.txt.gz",
    "gz32n/pipeline.monolithic.txt.gz",
    "gz32n/image.txt.gz",
    "gz32n/memory.txt.gz",
    "gz32n/ssbo.txt.gz",
    "gz32n/ubo.txt.gz",
    "gz32n/synchronization.txt.gz",
    "gz32n/spirv_assembly.txt.gz",
    "gz32n/rerun-api.txt.gz",
    "gz32n/rerun-pipeline.monolithic.txt.gz",
    "gz32o/gz32o-binding_model.txt.gz",
    "gz32o/gz32o-renderpasses.txt.gz",
    "gz32o/gz32o-renderpasses.dynamic_rendering.txt.gz",
    "gz32o/gz32o-robustness.txt.gz",
    "gz32o/gz32o-rasterization.txt.gz",
    "gz32o/gz32o-fragment_operations.txt.gz",
    "gz32o/gz32o-clipping.txt.gz",
    "gz32o/gz32o-rerun-one-a-start.txt.gz",
]
GZ33D = "gz33d"

WORDS = ["Pass", "Fail", "NotSupported"]
LONG = re.compile(r"one call on the thread (\S+) ran ([0-9]+) jobs? in ([0-9.]+) s")


def mask(text):
    text = re.sub(r"0x[0-9a-fA-F]+", "X", text)
    text = re.sub(r"\b[0-9]+(\.[0-9]+)?\b", "N", text)
    return text.replace("|", "/")


def word(result):
    return result.split(" ")[0]


def read(path):
    """The results, first lines, case times and long calls of one file."""
    opener = gzip.open if path.endswith(".gz") else open
    results, first, secs, calls = {}, {}, collections.Counter(), []
    with opener(path, "rt", errors="replace") as f:
        for line in f:
            parts = line.rstrip("\n").split(" ", 2)
            if len(parts) < 3:
                continue
            tag, name, rest = parts
            if tag == "@R":
                results[name] = rest
            elif tag in ("@T", "@S"):
                try:
                    secs[name] += float(rest)
                except ValueError:
                    pass
            elif tag == "@H":
                try:
                    m = json.loads(rest)
                except ValueError:
                    m = {"message": rest, "level": "?"}
                msg = m.get("message", "")
                long = LONG.search(msg)
                if long:
                    calls.append((float(long.group(3)), int(long.group(2)), long.group(1), name))
                    continue
                if name not in first and (m.get("level") != "INFO" or "channel error" in msg):
                    first[name] = msg
    return results, first, secs, calls


def records(measure, files):
    old, where = {}, {}
    for rel in files:
        path = os.path.join(measure, rel)
        if not os.path.exists(path):
            continue
        results = read(path)[0]
        for name, result in results.items():
            old[name] = result
            where[name] = rel
    return old, where


def main():
    measure, depth, paths = sys.argv[1], int(sys.argv[2]), sys.argv[3:]
    radv, radv_where = records(measure, RADV)
    d = os.path.join(measure, GZ33D)
    gz33d = sorted(f"{GZ33D}/{f}" for f in os.listdir(d) if f.endswith(".txt.gz") and f != "cases.txt.gz")
    gz33d = [f for f in gz33d if "/rerun-" not in f] + [f for f in gz33d if "/rerun-" in f]
    lvp, _ = records(measure, LAVAPIPE + gz33d)

    new, first, secs, calls = {}, {}, collections.Counter(), []
    for p in paths:
        r, f, s, c = read(p)
        new.update(r)
        for k, v in f.items():
            first.setdefault(k, v)
        secs.update(s)
        calls.extend(c)

    def group(n):
        return ".".join(n.split(".")[1 : 1 + depth])

    def line(n):
        return mask(first.get(n, "")) or "(no line of vmlab-hv)"

    back = [n for n in sorted(new) if n in radv and word(radv[n]) == "Pass" and word(new[n]) != "Pass"]
    fixed = [n for n in sorted(new) if n in radv and word(radv[n]) != "Pass" and word(new[n]) == "Pass"]
    unknown = [n for n in sorted(new) if n not in radv]
    lvp_back = [n for n in sorted(new) if n in lvp and word(lvp[n]) == "Pass" and word(new[n]) != "Pass"]
    lvp_fixed = [n for n in sorted(new) if n in lvp and word(lvp[n]) != "Pass" and word(new[n]) == "Pass"]

    groups = collections.OrderedDict()
    for n in sorted(new):
        groups.setdefault(group(n), collections.Counter())[word(new[n])] += 1
    print(
        "| Group | Cases | Pass | Fail | NotSupported | Other | Case time | RADV: back from Pass "
        "| RADV: Fail to Pass | No RADV record | lavapipe: Pass there, not here | lavapipe: Pass here, not there |"
    )
    print("|---|---|---|---|---|---|---|---|---|---|---|---|")

    def per(g, names):
        return sum(1 for n in names if group(n) == g)

    total = collections.Counter()
    for g, c in groups.items():
        total.update(c)
        other = sum(v for k, v in c.items() if k not in WORDS)
        t = sum(secs[n] for n in new if group(n) == g)
        print(
            f"| {g} | {sum(c.values())} | {c['Pass']} | {c['Fail']} | {c['NotSupported']} | {other} "
            f"| {t / 60:.1f} min | {per(g, back)} | {per(g, fixed)} | {per(g, unknown)} "
            f"| {per(g, lvp_back)} | {per(g, lvp_fixed)} |"
        )
    other = sum(v for k, v in total.items() if k not in WORDS)
    print(
        f"| **all** | {sum(total.values())} | {total['Pass']} | {total['Fail']} | {total['NotSupported']} "
        f"| {other} | {sum(secs[n] for n in new) / 60:.1f} min | {len(back)} | {len(fixed)} | {len(unknown)} "
        f"| {len(lvp_back)} | {len(lvp_fixed)} |"
    )
    print()
    print("Back from Pass on RADV:")
    print()
    for n in back:
        print(f"- `{n}`: {new[n]} (Pass in {radv_where[n]}): {line(n)}")
    print()
    changes = collections.Counter()
    for n in new:
        if n in radv and word(radv[n]) != word(new[n]):
            changes[(word(radv[n]), word(new[n]))] += 1
    print("| Last RADV record | Now | Cases |")
    print("|---|---|---|")
    for (a, b), k in sorted(changes.items(), key=lambda i: -i[1]):
        print(f"| {a} | {b} | {k} |")
    print()
    by = collections.defaultdict(list)
    for n, result in new.items():
        if word(result) in ("Pass", "NotSupported"):
            continue
        text = line(n)
        if n not in first:
            text += f", {mask(result)}"
        by[(word(result), text)].append(n)
    print("| Result | Cases | Not a failure in the last RADV record | Failed on lavapipe too | First line of vmlab-hv in the case |")
    print("|---|---|---|---|---|")
    for (w, text), names in sorted(by.items(), key=lambda i: (-len(i[1]), i[0])):
        fresh = sum(1 for n in names if n not in radv or word(radv[n]) == "Pass")
        both = sum(1 for n in names if n in lvp and word(lvp[n]) not in ("Pass", "NotSupported"))
        print(f"| {w} | {len(names)} | {fresh} | {both} | {text} |")
    print()
    print("| Call | Jobs | Thread | Case |")
    print("|---|---|---|---|")
    for s, jobs, thread, n in sorted(calls, reverse=True)[:10]:
        print(f"| {s:.3f} s | {jobs} | {thread} | `{n}` |")
    print()
    print(f"{len(calls)} calls past one second, in {len({c[3] for c in calls})} cases.")


if __name__ == "__main__":
    main()

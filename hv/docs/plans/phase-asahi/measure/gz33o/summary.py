#!/usr/bin/env python3
"""GZ33o (#2245): the tables of the second sample, over the slices of every group.

    summary.py [--fails <file>] <run.txt or .txt.gz>...

Each file holds the `@R`, `@T`, `@S` and `@H` lines of one slice of
`measure/gz28/run.sh`, named `[lavapipe-]<group>-<from>-<stamp>.txt[.gz]`
or `<group>.txt.gz`; the slices of one group are added up. A case that
ran in two files counts once, by its last result. Prints, in Markdown:

1. a row per group: cases, Pass, Fail, NotSupported, the other results,
   the case time (the sum of `@T` and `@S`) and the mean per case;
2. every case that did not pass and was not NotSupported, grouped by the
   first line of vmlab-hv in it (as `measure/gz33d/summary.py` picks it),
   numbers masked, with the count of cases per group and the first case.

`--fails <file>` also writes the names of those cases, one a line.
"""

import collections
import gzip
import json
import os
import re
import sys


def mask(text):
    text = re.sub(r"0x[0-9a-fA-F]+", "X", text)
    text = re.sub(r"\b[0-9]+(\.[0-9]+)?\b", "N", text)
    return text.replace("|", "/")


def group_of(path):
    name = os.path.basename(path)
    for suffix in (".gz", ".txt"):
        name = name.removesuffix(suffix)
    name = name.removeprefix("lavapipe-").removeprefix("rerun-")
    m = re.match(r"(.+?)-\d+-\d{8}-\d{6}$", name)
    return m.group(1) if m else name


def read(path, results, first, times):
    opener = gzip.open if path.endswith(".gz") else open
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
                    times[name] += float(rest)
                except ValueError:
                    pass
            elif tag == "@H":
                try:
                    m = json.loads(rest)
                except ValueError:
                    m = {"message": rest, "level": "?"}
                msg = m.get("message", "")
                if name not in first and (
                    m.get("level") != "INFO" or "channel error" in msg
                ):
                    first[name] = msg


def main():
    args = sys.argv[1:]
    fails_out = None
    if args[:1] == ["--fails"]:
        fails_out, args = args[1], args[2:]
    groups = {}
    for path in args:
        g = groups.setdefault(group_of(path), ({}, {}, collections.Counter()))
        read(path, *g)
    rows, causes, examples, failed = [], collections.defaultdict(collections.Counter), {}, []
    words = ["Pass", "Fail", "NotSupported"]
    for group in sorted(groups):
        results, first, times = groups[group]
        if not results:
            continue
        counts = collections.Counter(r.split(" ")[0] for r in results.values())
        rows.append((group, counts, sum(times[n] for n in results)))
        for name, result in results.items():
            word = result.split(" ")[0]
            if word in ("Pass", "NotSupported"):
                continue
            failed.append(name)
            if name in first:
                key = ("vmlab-hv", word, mask(first[name]))
            else:
                message = result.split(" ", 1)[1] if " " in result else ""
                key = ("deqp-vk", word, mask(message.strip("()")))
            causes[key][group] += 1
            examples.setdefault(key, name)
    others = sorted({w for _, c, _ in rows for w in c} - set(words))
    cols = words + others
    print("| Group | Cases | " + " | ".join(cols) + " | Case time | Per case |")
    print("|---|---|" + "---|" * len(cols) + "---|---|")
    total, tsecs = collections.Counter(), 0.0
    for group, counts, secs in rows:
        total.update(counts)
        tsecs += secs
        n = sum(counts.values())
        cells = " | ".join(f"{counts.get(w, 0):,}" for w in cols)
        print(f"| {group} | {n:,} | {cells} | {secs / 60:.1f} min | {secs / n:.2f} s |")
    n = sum(total.values())
    cells = " | ".join(f"{total.get(w, 0):,}" for w in cols)
    print(f"| **all** | {n:,} | {cells} | {tsecs / 60:.1f} min | {tsecs / max(n, 1):.2f} s |")
    print()
    print("| Source | Result | Cases | Groups | Text | First case |")
    print("|---|---|---|---|---|---|")
    for key, where in sorted(causes.items(), key=lambda i: (-sum(i[1].values()), i[0])):
        source, word, text = key
        spread = ", ".join(f"{g} {c}" for g, c in where.most_common())
        print(
            f"| {source} | {word} | {sum(where.values())} | {spread} | {text} | "
            f"`{examples[key].removeprefix('dEQP-VK.')}` |"
        )
    if fails_out:
        with open(fails_out, "w") as f:
            f.write("".join(f"{name}\n" for name in sorted(failed)))


if __name__ == "__main__":
    main()

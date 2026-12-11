#!/usr/bin/env python3
"""GZ28 of hv/docs/plans/phase-asahi/GS1-GPU.md: the tables of the baseline.

    table.py <baseline> [<depth>]

<baseline> holds the `@R <case> <result>` and `@H <case> <line of vmlab-hv>`
lines of `measure/gz28/run.sh` (plain or gzip). Prints, in Markdown, the
results of each group (the case name cut after `dEQP-VK.` and <depth> more
parts, 2 by default), then every case that did not pass with its kind and
the first warning or channel error that vmlab-hv logged in it, grouped by
that text with the numbers masked.

The kinds: `GX15` for a subgroup instruction outside a kernel (refused by
name, GS3's GX15, and since GZ28x2 an instruction of the quad in a fragment
program, whose line names GX15), `model` for any other line of vmlab-hv or none, and
`NotSupported` for a case whose feature the driver does not state.
"""

import collections
import gzip
import json
import re
import sys

GX15 = re.compile(r"simdgroup|subgroup|ballot|shuffle|quad_|GX15")


def read(path):
    opener = gzip.open if path.endswith(".gz") else open
    results, first = {}, {}
    with opener(path, "rt", errors="replace") as f:
        for line in f:
            line = line.rstrip("\n")
            if line.startswith("@R "):
                _, name, result = line.split(" ", 2)
                results[name] = result
            elif line.startswith("@H "):
                _, name, rest = line.split(" ", 2)
                try:
                    m = json.loads(rest)
                except ValueError:
                    m = {"message": rest, "level": "?"}
                msg = m.get("message", "")
                if name not in first and (
                    m.get("level") != "INFO" or "channel error" in msg
                ):
                    first[name] = msg
    return results, first


def mask(text):
    text = re.sub(r"0x[0-9a-f]+", "X", text)
    return re.sub(r"\b[0-9]+\b", "N", text)


def kind(result, line):
    word = result.split(" ")[0]
    if word == "Pass":
        return "Pass"
    if word == "NotSupported":
        return "NotSupported"
    if line and GX15.search(line):
        return "GX15"
    return "model"


def main():
    path = sys.argv[1]
    depth = int(sys.argv[2]) if len(sys.argv) > 2 else 2
    results, first = read(path)
    groups = collections.OrderedDict()
    for name in sorted(results):
        parts = name.split(".")
        group = ".".join(parts[1 : 1 + depth])
        groups.setdefault(group, collections.Counter())[
            results[name].split(" ")[0]
        ] += 1
    words = ["Pass", "Fail", "NotSupported", "QualityWarning", "NoResult"]
    seen = {w for c in groups.values() for w in c}
    words += sorted(seen - set(words))
    words = [w for w in words if w in seen]
    print("| Group | Cases | " + " | ".join(words) + " |")
    print("|---|---|" + "---|" * len(words))
    total = collections.Counter()
    for group, counts in groups.items():
        total.update(counts)
        cells = " | ".join(str(counts.get(w, 0)) for w in words)
        print(f"| {group} | {sum(counts.values())} | {cells} |")
    cells = " | ".join(str(total.get(w, 0)) for w in words)
    print(f"| **all** | {sum(total.values())} | {cells} |")
    print()
    by = collections.defaultdict(list)
    for name, result in results.items():
        k = kind(result, first.get(name))
        if k in ("Pass", "NotSupported"):
            continue
        text = mask(first.get(name, "")) or "(no line of vmlab-hv)"
        by[(k, result.split(" ")[0], text)].append(name)
    print("| Kind | Result | Cases | First line of vmlab-hv in the case |")
    print("|---|---|---|---|")
    for (k, word, text), names in sorted(by.items(), key=lambda i: -len(i[1])):
        text = text.replace("|", "/")
        print(f"| {k} | {word} | {len(names)} | {text} |")


if __name__ == "__main__":
    main()

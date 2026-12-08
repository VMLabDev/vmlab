#!/usr/bin/env python3
"""GZ15b: the baseline tables from the results of measure/gz15b/run.sh.

    table.py <gz15b.txt> [<more.txt>...]

<gz15b.txt> holds the runner's `@R <status> <case> <message>` and
`@C <case> <cases> <status>=<n> ...` lines, and the seam test's
`@H <case> <line of vmlab-hv>` lines. Prints, as Markdown, the counts of
each group of the run, then each case that did not pass with dEQP's
message and the first warning vmlab-hv logged while the case ran (the
renderer's refusal), with the card that the refusal names. vmlab-hv logs
each refusal once per process, so a case whose refusal an earlier case
of the same machine already logged has none in <gz15b.txt>; the other
files (runs of measure/gz15b/run.sh with GZ15B_EACH=1, a machine per
case) give it. The counts are those of <gz15b.txt>.
"""

import collections
import json
import re
import sys

# The card each refusal of the renderer waits for, by its words.
CAUSES = [
    ("which a kernel does not yet", "GZ16", "a kernel samples a texture"),
    ("a loaded image", "GZ16", "an image load"),
    ("smpi:", "GZ16", "an image load (`smpi`)"),
    ("intl:", "GZ16", "the bit interleave of an image address (`intl`)"),
    ("register of the subgroup", "GZ17", "a register of the subgroup"),
    ("no instruction of the table matches", "GZ17",
     "an instruction the decoder does not have"),
]


def cause(line):
    for words, card, what in CAUSES:
        if words in line:
            return card, what
    return "?", "other"


def main(path, *more):
    results = {}
    counts = collections.defaultdict(collections.Counter)
    warnings = collections.defaultdict(list)
    order = []
    for line in open(path):
        line = line.rstrip("\n")
        if line.startswith("@C "):
            parts = line.split()
            case = parts[1]
            group = case.split(".")[3]
            if case in results:
                sys.exit(f"{case} has two results")
            results[case] = True
            order.append(case)
            for word in parts[3:]:
                kind, count = word.split("=")
                counts[group][kind] += int(count)
        elif line.startswith("@H "):
            _, case, rest = line.split(" ", 2)
            record = json.loads(rest)
            if record.get("level") == "WARN":
                warnings[case].append(record["message"])
    fresh = collections.defaultdict(list)
    for extra in more:
        for line in open(extra):
            if line.startswith("@H "):
                _, case, rest = line.rstrip("\n").split(" ", 2)
                record = json.loads(rest)
                if record.get("level") == "WARN":
                    fresh[case].append(record["message"])
    for case, messages in fresh.items():
        if not warnings.get(case):
            warnings[case] = messages
    failed = []
    for line in open(path):
        words = line.rstrip("\n").split(" ", 3)
        if words[0] == "@R":
            failed.append((words[2], words[1], words[3] if len(words) > 3 else ""))
    kinds = sorted({k for c in counts.values() for k in c if k != "Pass"})
    print("| Group | Cases | Pass | " + " | ".join(kinds) + " |")
    print("|---|" + "---|" * (2 + len(kinds)))
    total = collections.Counter()
    for group, c in counts.items():
        cases = sum(c.values())
        total.update(c)
        print(f"| {group} | {cases} | {c['Pass']} | "
              + " | ".join(str(c[k]) for k in kinds) + " |")
    print(f"| **all** | {sum(total.values())} | {total['Pass']} | "
          + " | ".join(str(total[k]) for k in kinds) + " |")
    print()
    print("| Case (under `dEQP-GLES31.functional.compute.`) | dEQP | Refusal of the renderer | Card |")
    print("|---|---|---|---|")
    by_card = collections.Counter()
    distinct = collections.Counter()
    for case, status, message in failed:
        logged = warnings.get(case, [])
        if logged:
            text = re.sub(r"^apple/agx@[0-9a-f]+: the renderer: ", "", logged[0])
            text = re.sub(r"0x[0-9a-f]{6,}", "...", text)
            card, what = cause(logged[0])
            distinct[(card, text)] += 1
        else:
            card, what = "?", "none logged"
        by_card[card] += 1
        short = case.removeprefix("dEQP-GLES31.functional.compute.")
        print(f"| `{short}` | {status}: {message} | {what} | {card} |")
    print()
    print("| Refusal (the first warning of vmlab-hv in the case) | Card | Cases |")
    print("|---|---|---|")
    for (card, text), count in sorted(distinct.items(), key=lambda kv: (kv[0][0], -kv[1])):
        print(f"| {text} | {card} | {count} |")
    print()
    print("Failures by card: " + ", ".join(f"{k} {v}" for k, v in sorted(by_card.items())))

if __name__ == "__main__":
    main(*sys.argv[1:])

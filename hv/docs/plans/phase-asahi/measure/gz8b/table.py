#!/usr/bin/env python3
"""GZ8b: the baseline table from the results of measure/gz8b/run.sh.

    table.py <gz8b.txt> <groups.txt>

<gz8b.txt> holds the runner's `@R <status> <case> <message>` and
`@C <file> <cases> <status>=<n> ...` lines; <groups.txt> the case count of
each group of dEQP-GLES2.functional.shaders in the must-pass list (the
image's caselists/groups.txt). Prints, as Markdown, the counts of each
group and the messages of the cases that did not pass, by group.
"""

import collections
import sys


def main(results_path, groups_path):
    groups = []
    for line in open(groups_path):
        name, count = line.split()
        groups.append((name, int(count)))
    failed = collections.defaultdict(collections.Counter)
    messages = collections.defaultdict(collections.Counter)
    totals = collections.Counter()
    cases = 0
    seen = set()
    for line in open(results_path):
        words = line.rstrip("\n").split(" ", 3)
        if words[0] == "@R":
            status, case = words[1], words[2]
            if case in seen:
                sys.exit(f"{case} has two results")
            seen.add(case)
            group = case.split(".")[3]
            failed[group][status] += 1
            messages[group][(status, words[3] if len(words) > 3 else "")] += 1
        elif words[0] == "@C":
            parts = line.split()
            cases += int(parts[2])
            for word in parts[3:]:
                kind, count = word.split("=")
                totals[kind] += int(count)
    expected = sum(count for _, count in groups)
    if cases != expected:
        sys.exit(f"the results hold {cases} cases, the list {expected}")
    kinds = sorted(k for k in totals if k != "Pass")
    print("| Group | Cases | Pass | " + " | ".join(kinds) + " |")
    print("|---|" + "---|" * (2 + len(kinds)))
    for name, count in groups:
        row = [str(failed[name][k]) for k in kinds]
        passed = count - sum(failed[name].values())
        print(f"| {name} | {count:,} | {passed:,} | " + " | ".join(row) + " |")
    row = [f"{totals[k]:,}" for k in kinds]
    print(f"| **all** | {cases:,} | {totals['Pass']:,} | " + " | ".join(row) + " |")
    print()
    print("| Group | Status | Message | Cases |")
    print("|---|---|---|---|")
    for name, _ in groups:
        for (status, message), count in messages[name].most_common():
            print(f"| {name} | {status} | {message} | {count} |")


if __name__ == "__main__":
    main(*sys.argv[1:])

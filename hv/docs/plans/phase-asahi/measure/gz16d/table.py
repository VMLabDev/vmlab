#!/usr/bin/env python3
"""GZ16d: the tables of the dEQP image load and store baseline.

    table.py <results.txt> [<prefix>]

<results.txt> is what measure/gz15b/run.sh appends (`@R`, `@C` and `@H`
lines). <prefix> is the group of the cases, else
dEQP-GLES31.functional.image_load_store. (GZ18b gives
dEQP-GLES3.functional.transform_feedback.). vmlab-hv logs a refusal of the renderer as a warning once per
process (F9 of GZ15b), but each failed job also logs `a channel error on
pipe N (slot S, value V): <refusal>`, whose value differs from job to job,
so every case names its refusals without a machine of its own. Prints, as
Markdown, the counts of each group, the refusals with the number of failed
cases whose first refusal each is, and every case that did not pass with
dEQP's message and its first refusal. A failed case with no refusal ran
only kernels and draws that the renderer took. When the results hold `@Q`
lines (the runner's error messages from dEQP's log, GZ18c), the table of
cases also gives the first of each case.
"""

import collections
import json
import re
import sys

PREFIX = "dEQP-GLES31.functional.image_load_store."
CHANNEL = re.compile(r"a channel error on pipe \d+ \(slot \d+, value 0x[0-9a-f]+\): (.*)")


def refusal(line):
    """The refusal of an `@H` line, with its addresses and offsets made X."""
    try:
        message = json.loads(line)["message"]
    except (ValueError, KeyError):
        return None
    m = CHANNEL.search(message)
    if m:
        text = m.group(1)
    elif '"level":"WARN"' in line and "the renderer" in message:
        text = message.split(": ", 1)[1]
    else:
        return None
    return re.sub(r"0x[0-9a-f]+", "X", text).replace("the renderer: ", "")


def main(path, prefix=None):
    global PREFIX
    PREFIX = prefix or PREFIX
    counts = collections.defaultdict(collections.Counter)
    failed = {}
    first = {}
    errors = {}
    for line in open(path):
        line = line.rstrip("\n")
        if line.startswith("@C "):
            parts = line.split()
            group = parts[1][len(PREFIX):].split(".")[0]
            for word in parts[3:]:
                kind, n = word.split("=")
                counts[group][kind] += int(n)
                counts["**all**"][kind] += int(n)
        elif line.startswith("@R "):
            _, status, case, message = (line.split(" ", 3) + [""])[:4]
            failed[case] = (status, message)
        elif line.startswith("@Q "):
            _, case, text = (line.split(" ", 2) + [""])[:3]
            errors.setdefault(case, text.replace("|", "/")[:120])
        elif line.startswith("@H "):
            _, case, rest = line.split(" ", 2)
            text = refusal(rest)
            if text and case not in first:
                first[case] = text
    kinds = sorted({k for c in counts.values() for k in c} - {"Pass"})
    print("| Group | Cases | Pass | " + " | ".join(kinds) + " |")
    print("|---|---|---|" + "---|" * len(kinds))
    for group, c in counts.items():
        if group == "**all**":
            continue
        row = [group, str(sum(c.values())), str(c["Pass"])] + [str(c[k]) for k in kinds]
        print("| " + " | ".join(row) + " |")
    c = counts["**all**"]
    row = ["**all**", str(sum(c.values())), str(c["Pass"])] + [str(c[k]) for k in kinds]
    print("| " + " | ".join(row) + " |")
    print()
    by = collections.Counter(first.get(case, "none") for case in failed)
    print("| First refusal of the failed case | Cases |")
    print("|---|---|")
    for text, n in by.most_common():
        print(f"| {text} | {n} |")
    print()
    if errors:
        print(f"| Case (under `{PREFIX}`) | dEQP | First error of dEQP | First refusal |")
        print("|---|---|---|---|")
    else:
        print(f"| Case (under `{PREFIX}`) | dEQP | First refusal |")
        print("|---|---|---|")
    for case, (status, message) in failed.items():
        error = f" {errors.get(case, 'none')} |" if errors else ""
        print(f"| `{case[len(PREFIX):]}` | {status}: {message} |{error} {first.get(case, 'none')} |")


if __name__ == "__main__":
    main(*sys.argv[1:])

#!/usr/bin/env python3
"""GZ27c: the tables of the sparse dEQP baselines.

    table.py <results.txt>

<results.txt> is what the test `the_deqp_vk_sparse_cases_of_gz27c_each_give_a_result`
appends (`run.sh baseline`): `@R <case> <result>` and `@H <case> <line of
vmlab-hv>`. Each failed job logs `a channel error on pipe N (slot S,
value V): <refusal>`, so every case names its refusals in one machine
(GZ16d). A job that the host's device lost, or that the firmware halted
on with a timeout, counts as a fault of the case where no refusal comes
first. Prints, as Markdown, the counts of each group, the refusals and
faults with the number of cases that did not pass whose first each is, and
every case that did not pass with dEQP's message and its first refusal or
fault.
"""

import collections
import json
import re
import sys

PREFIX = "dEQP-VK.sparse_resources."
CHANNEL = re.compile(r"a channel error on pipe \d+ \(slot \d+, value 0x[0-9a-f]+\): (.*)")
TIMEOUT = re.compile(r"the firmware halts on a job of pipe (\d+) with Timeout")


def refusal(line):
    """The refusal or fault of an `@H` line, with its addresses made X."""
    try:
        message = json.loads(line)["message"]
    except (ValueError, KeyError):
        return None
    m = CHANNEL.search(message)
    t = TIMEOUT.search(message)
    if m:
        text = m.group(1)
    elif "the host lost the device" in message:
        text = "the host lost the Vulkan device (VK_ERROR_DEVICE_LOST)"
    elif t:
        text = f"a job of pipe {t.group(1)} ran past the timeout, and the firmware halted on it"
    elif '"level":"WARN"' in line and "the renderer" in message:
        text = message.split(": ", 1)[1]
    else:
        return None
    return re.sub(r"0x[0-9a-f]+", "X", text).replace("the renderer: ", "")


def group_of(case):
    """The group of a case: its case list, and for a buffer case the kind
    of its buffer."""
    parts = case[len(PREFIX):].split(".")
    return ".".join(parts[:2] if parts[0] == "image_sparse_residency" else parts[:3])


def main(path):
    counts = collections.defaultdict(collections.Counter)
    results = {}
    first = {}
    for line in open(path):
        line = line.rstrip("\n")
        if line.startswith("@R "):
            _, case, result = (line.split(" ", 2) + [""])[:3]
            results[case] = result
        elif line.startswith("@H "):
            _, case, rest = line.split(" ", 2)
            text = refusal(rest)
            if text and case not in first:
                first[case] = text
    for case, result in results.items():
        word = re.split(r"[ (]", result, maxsplit=1)[0]
        counts[group_of(case)][word] += 1
        counts["**all**"][word] += 1
    kinds = sorted({k for c in counts.values() for k in c} - {"Pass"})
    print("| Group | Cases | Pass | " + " | ".join(kinds) + " |")
    print("|---|---|---|" + "---|" * len(kinds))
    for group in sorted(counts, key=lambda g: (g == "**all**", g)):
        c = counts[group]
        row = [group, str(sum(c.values())), str(c["Pass"])] + [str(c[k]) for k in kinds]
        print("| " + " | ".join(row) + " |")
    print()
    failed = {case: r for case, r in results.items() if not r.startswith("Pass")}
    by = collections.Counter(first.get(case, "none") for case in failed)
    print("| First refusal or fault of the case that did not pass | Cases |")
    print("|---|---|")
    for text, n in by.most_common():
        print(f"| {text} | {n} |")
    print()
    print(f"| Case (under `{PREFIX}`) | dEQP | First refusal or fault |")
    print("|---|---|---|")
    for case, result in failed.items():
        print(f"| `{case[len(PREFIX):]}` | {result} | {first.get(case, 'none')} |")


if __name__ == "__main__":
    main(*sys.argv[1:])

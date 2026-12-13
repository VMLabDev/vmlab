#!/usr/bin/env python3
"""GZ33d (#2217): the tables of the sample, over the runs of every group.

    summary.py <run.txt or .txt.gz>...

Each file holds the `@R`, `@T`, `@S` and `@H` lines of one run of
`measure/gz28/run.sh` (one group). Prints, in Markdown:

1. a row per group: cases, Pass, Fail, NotSupported, the other results,
   the case time (the sum of `@T` and `@S`) and the mean per case;
2. every case that did not pass and was not NotSupported, grouped by the
   first line of vmlab-hv in it (as `measure/gz28/table.py` picks it: the
   first line that is not INFO, or a channel error), numbers masked, with
   the count of cases per group; a failure with no line of vmlab-hv is
   grouped by the message of deqp-vk instead, masked the same way.
"""

import collections
import gzip
import json
import re
import sys


def mask(text):
    text = re.sub(r"0x[0-9a-fA-F]+", "X", text)
    text = re.sub(r"\b[0-9]+(\.[0-9]+)?\b", "N", text)
    return text.replace("|", "/")


def read(path):
    opener = gzip.open if path.endswith(".gz") else open
    results, first, secs = {}, {}, 0.0
    with opener(path, "rt", errors="replace") as f:
        for line in f:
            line = line.rstrip("\n")
            parts = line.split(" ", 2)
            if len(parts) < 3:
                continue
            tag, name, rest = parts
            if tag == "@R":
                results[name] = rest
            elif tag in ("@T", "@S"):
                try:
                    secs += float(rest)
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
    return results, first, secs


def main():
    rows = []
    causes = collections.defaultdict(collections.Counter)
    examples = {}
    words = ["Pass", "Fail", "NotSupported"]
    for path in sys.argv[1:]:
        results, first, secs = read(path)
        if not results:
            continue
        group = next(iter(results)).split(".")[1]
        counts = collections.Counter(r.split(" ")[0] for r in results.values())
        rows.append((group, counts, secs))
        for name, result in results.items():
            word = result.split(" ")[0]
            if word in ("Pass", "NotSupported"):
                continue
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
        cells = " | ".join(str(counts.get(w, 0)) for w in cols)
        print(f"| {group} | {n} | {cells} | {secs / 60:.1f} min | {secs / n:.2f} s |")
    n = sum(total.values())
    cells = " | ".join(str(total.get(w, 0)) for w in cols)
    print(f"| **all** | {n} | {cells} | {tsecs / 60:.1f} min | {tsecs / max(n, 1):.2f} s |")
    print()
    print("| Source | Result | Cases | Groups | Text | First case |")
    print("|---|---|---|---|---|---|")
    for key, groups in sorted(causes.items(), key=lambda i: -sum(i[1].values())):
        source, word, text = key
        where = ", ".join(f"{g} {c}" for g, c in groups.most_common())
        print(
            f"| {source} | {word} | {sum(groups.values())} | {where} | {text} | "
            f"`{examples[key].removeprefix('dEQP-VK.')}` |"
        )


if __name__ == "__main__":
    main()

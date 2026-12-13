#!/usr/bin/env python3
"""GZ32n (#2174): the time of a rerun, from the lines of `measure/gz28/run.sh`.

    times.py <lines>...

Prints a row a file: the cases (`@R`), the case time (the sum of `@T`),
the time per case, the starts of `deqp-vk` and their time (`@S`), the
cases that a start ended and ran again (`@N`), the cases without a result
and the lines the kernel cut (`@C`), and the slowest case.
"""

import gzip
import sys


def main():
    print("| Lines | Cases | Case time | Time per case | Starts | Start time | `@N` | NoResult | `@C` | Slowest case |")
    print("|---|---|---|---|---|---|---|---|---|---|")
    for path in sys.argv[1:]:
        opener = gzip.open if path.endswith(".gz") else open
        cases = noresult = starts = cut = again = 0
        t = s = 0.0
        slow = ("", 0.0)
        with opener(path, "rt", errors="replace") as f:
            for line in f:
                parts = line.rstrip("\n").split(" ")
                if parts[0] == "@R":
                    cases += 1
                    noresult += parts[-1] == "NoResult"
                elif parts[0] == "@T" and len(parts) >= 3:
                    v = float(parts[2])
                    t += v
                    if v > slow[1]:
                        slow = (parts[1], v)
                elif parts[0] == "@S" and len(parts) >= 3:
                    starts += 1
                    s += float(parts[2])
                elif parts[0] == "@N":
                    again += 1
                elif parts[0] == "@C":
                    cut += 1
        per = t / cases if cases else 0
        print(
            f"| {path.split('/')[-1]} | {cases} | {t / 60:.1f} min | {per:.2f} s | {starts} | {s:.0f} s "
            f"| {again} | {noresult} | {cut} | `{slow[0].replace('dEQP-VK.', '')}` {slow[1]:.1f} s |"
        )


if __name__ == "__main__":
    main()

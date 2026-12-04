#!/usr/bin/env python3
"""The counts of the riscv64 JIT line (3c C1) over a window of a run
(phase 3c design, W1 and W2 as card C8 measured them).

The vCPU logs `vcpu N: JIT: ...` every 10^9 instructions and once at the
end of the run, each a JSON line of vmlab-hv's stderr with `unix_ns`. The
window of a vCPU runs from its last line at or before FROM (the launch: all
zero) to its first line at or after TO (or its last line), so it is at most
10^9 instructions wider than asked on each side. Every count of the two
lines before `CSR reads:` (and the runs per block of the line at the
end) is subtracted, number by number, and the line
printed again with the differences, with the seconds the window covers.

usage: jitwin.py <stderr.log> <from unix s, or 0> <to unix s, or end> [vcpu]
"""
import json
import re
import sys

NUMBER = re.compile(r"(?<![\w.-])\d+(?![\w.-])")


def lines(path, vcpu):
    out = []
    for text in open(path, errors="replace"):
        if '"message"' not in text or "JIT: " not in text:
            continue
        try:
            record = json.loads(text)
        except ValueError:
            continue
        message = record["message"]
        if not message.startswith(f"vcpu {vcpu}: JIT: "):
            continue
        body = message.split("JIT: ", 1)[1].split("; CSR reads:", 1)[0]
        body = body.split("; runs per block:", 1)[0]
        out.append((record["unix_ns"] / 1e9, body))
    return out


def main():
    path, start, end = sys.argv[1], sys.argv[2], sys.argv[3]
    vcpu = sys.argv[4] if len(sys.argv) > 4 else "0"
    found = lines(path, vcpu)
    if not found:
        sys.exit(f"no JIT line of vcpu {vcpu} in {path}")
    start = float(start)
    end = found[-1][0] if end == "end" else float(end)
    before = [line for line in found if line[0] <= start]
    after = [line for line in found if line[0] >= end] or [found[-1]]
    t1, last = after[0]
    if before:
        t0, first = before[-1]
        zero = [int(n) for n in NUMBER.findall(first)]
    else:
        t0, zero = None, None
    numbers = [int(n) for n in NUMBER.findall(last)]
    if zero is not None and len(zero) != len(numbers):
        sys.exit("the two lines do not have the same counts")
    diffs = iter(n - (zero[i] if zero else 0) for i, n in enumerate(numbers))
    print(f"window: {'launch' if t0 is None else f'{t0:.1f}'} to {t1:.1f}")
    print(NUMBER.sub(lambda _: str(next(diffs)), last))


if __name__ == "__main__":
    main()

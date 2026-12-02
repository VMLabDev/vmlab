#!/usr/bin/env python3
"""Sum the lines of `probe.patch` ("rv64 probe: hart=N unix_ms=T k=v ...",
one every 2 s of a running hart) over a window of unix seconds: the counts
at the last line inside the window less those at the last line before it,
added over the harts.

usage: probesum.py <stderr.log> [FROM TO]
"""
import sys


def lines(path):
    for line in open(path, errors="replace"):
        if not line.startswith("rv64 probe: "):
            continue
        fields = dict(f.split("=", 1) for f in line[len("rv64 probe: "):].split())
        yield {k: int(v) for k, v in fields.items()}


def main():
    path = sys.argv[1]
    lo, hi = (float(sys.argv[2]), float(sys.argv[3])) if len(sys.argv) > 3 else (0, 1e12)
    first, last = {}, {}
    for row in lines(path):
        hart, t = row["hart"], row["unix_ms"] / 1000
        if t < lo:
            first[hart] = row
        elif t <= hi:
            last[hart] = row
    total = {}
    for hart, row in last.items():
        base = first.get(hart, {})
        for k, v in row.items():
            if k in ("hart", "unix_ms", "blocks"):
                continue
            total[k] = total.get(k, 0) + v - base.get(k, 0)
    span = [(first.get(h, {}).get("unix_ms"), r["unix_ms"]) for h, r in last.items()]
    print(f"harts {sorted(last)} span_ms {span}")
    for k, v in total.items():
        print(f"{k:18s} {v:>16,d}")
    ex = total.get("executed", 0)
    if ex:
        print(f"translate_s {total['translate_ns'] / 1e9:.2f}  compile_s {total['compile_ns'] / 1e9:.2f}")
        print(f"alias share of translations {total['alias'] / max(total['translations'], 1):.3f}")
        print(f"fast TLB miss rate {total['misses'] / max(total['inline'] + total['misses'], 1):.4f}")
        print(f"instructions per compiled run {ex / max(total['runs'], 1):.1f}")


if __name__ == "__main__":
    main()

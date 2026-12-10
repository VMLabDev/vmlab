#!/usr/bin/env python3
"""GZ30: the dEQP GLES 2 results of both drivers side by side.

    table.py <gles2-gl.txt> <gles2-zink.txt> <groups.txt>

Each results file holds the runner's `@R <status> <case> <message>` and
`@C <file> <cases> <status>=<n> ...` lines (measure/gz30/run.sh gles2), and
beside it `<file>.hv.log` with vmlab-hv's GPU lines. <groups.txt> is the
case count of each group (the image's caselists/groups.txt). Prints, as
Markdown: the pass count of each group on both drivers, the cases whose
result differs with the side that fails, the share of draws that ran a
probe (GD18's rung 2) from the frame lines, and the distinct vmlab-hv
lines at warn level or above with their counts.
"""

import collections
import re
import sys

FRAME = re.compile(r"a frame of (\d+) draw\(s\):.*, (\d+) draw\(s\) with a probe")
LEVEL = re.compile(r'"level":"(WARN|ERROR)","message":"([^"]*)"')


def results(path):
    """The status and message of every case that did not pass, and the
    count of cases."""
    failed = {}
    cases = 0
    for line in open(path, errors="replace"):
        words = line.rstrip("\n").split(" ", 3)
        if words[0] == "@R":
            if words[2] in failed:
                sys.exit(f"{path}: {words[2]} has two results")
            failed[words[2]] = (words[1], words[3] if len(words) > 3 else "")
        elif words[0] == "@C":
            cases += int(words[2])
    return failed, cases


def hv(path):
    """Frames, draws, draws with a probe, and the warnings by text."""
    frames = draws = probed = 0
    warnings = collections.Counter()
    try:
        lines = open(path, errors="replace")
    except FileNotFoundError:
        return 0, 0, 0, warnings
    for line in lines:
        m = FRAME.search(line)
        if m:
            frames += 1
            draws += int(m.group(1))
            probed += int(m.group(2))
        m = LEVEL.search(line)
        if m:
            text = re.sub(r"0x[0-9a-f]+", "0x_", m.group(2))
            warnings[(m.group(1), text[:160])] += 1
    return frames, draws, probed, warnings


def show(result):
    return "Pass" if result is None else f"{result[0]} ({result[1]})"


def group(case):
    return case.split(".")[3]


def main(gl_path, zink_path, groups_path):
    groups = [(n, int(c)) for n, c in (line.split() for line in open(groups_path))]
    expected = sum(c for _, c in groups)
    gl, gl_cases = results(gl_path)
    zink, zink_cases = results(zink_path)
    for name, cases in (("gl", gl_cases), ("zink", zink_cases)):
        if cases != expected:
            print(f"note: the {name} results hold {cases} cases, the list {expected}\n")
    print("| Group | Cases | Pass, GL driver | Pass, zink |")
    print("|---|---|---|---|")
    for name, count in groups:
        g = sum(1 for c in gl if group(c) == name)
        z = sum(1 for c in zink if group(c) == name)
        print(f"| {name} | {count:,} | {count - g:,} | {count - z:,} |")
    print(f"| **all** | {expected:,} | {gl_cases - len(gl):,} | {zink_cases - len(zink):,} |")
    print()
    print("| Case | GL driver | zink |")
    print("|---|---|---|")
    for case in sorted(set(gl) | set(zink)):
        a, b = gl.get(case), zink.get(case)
        if a == b:
            continue
        print(f"| `{case}` | {show(a)} | {show(b)} |")
    print()
    for name, path in (("GL driver", gl_path), ("zink", zink_path)):
        frames, draws, probed, warnings = hv(path + ".hv.log")
        share = f"{100 * probed / draws:.2f} %" if draws else "none"
        print(f"{name}: {frames:,} frames, {draws:,} draws, {probed:,} with a probe ({share})")
        for (level, text), count in warnings.most_common(20):
            print(f"  {level} {count}: {text}")
    print()


if __name__ == "__main__":
    main(*sys.argv[1:])

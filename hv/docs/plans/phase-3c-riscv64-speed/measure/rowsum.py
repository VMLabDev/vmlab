#!/usr/bin/env python3
"""The rows M1 and M2 of the phase 3c design from the logs that `rows.sh`
writes (`out/m1-hv-<guest>-<n>.log`, `out/m2-qemu-<guest>.log`): for each
run, boot to agent ready, the two loops of the probe from the guest's
times, the pin and how it was chosen, and the host load at the start and
the end.

usage: rowsum.py <out dir>
"""
import glob
import os
import re
import sys


def one(path):
    text = open(path, errors="replace").read()
    ready = re.search(r"agent ready after ([\d.]+)s", text)
    if not ready:
        return None
    marks = re.search(r"probe exited 0 after [\d.]+s:\n(\d+)\n(\d+)\n(\d+)", text)
    pin = re.search(r"pin=(\S+) .*?chosen=(\w+)", text)
    load = re.search(r"'loadavg_start': \[([\d.]+).*?'loadavg_end': \[([\d.]+)", text)
    return {
        "boot": float(ready.group(1)),
        "true": int(marks.group(2)) - int(marks.group(1)) if marks else None,
        "ls": int(marks.group(3)) - int(marks.group(2)) if marks else None,
        "pin": f"{pin.group(1)} {pin.group(2)}" if pin else "?",
        "load": f"{load.group(1)} to {load.group(2)}" if load else "?",
    }


def main():
    out = sys.argv[1]
    print("| Run | Boot to agent ready (s) | `/bin/true` x400 (s) | `ls /` x200 (s) | Pin | Load |")
    print("|---|---|---|---|---|---|")
    for path in sorted(glob.glob(os.path.join(out, "m*.log"))):
        row = one(path)
        name = os.path.basename(path)[:-4]
        if row is None:
            print(f"| {name} | no agent | | | | |")
            continue
        print(f"| {name} | {row['boot']:.1f} | {row['true']} | {row['ls']} | {row['pin']} | {row['load']} |")


if __name__ == "__main__":
    main()

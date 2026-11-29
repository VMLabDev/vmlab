#!/usr/bin/env python3
"""AC5 launcher: give a vmlab-hv machine the version-2 window device of AC1
(`window_display`, 256 MiB, 32 slots) until vmlab has the setting (AC4).

Set `vmlab_hv` of the host config to this file. It execs the vmlab-hv of
VMLAB_HV_SPIKE_BINARY, and leaves a machine that already has the device alone.
"""

import json
import os
from pathlib import Path
import sys


def pci_slots(value):
    if isinstance(value, dict):
        if {"bus", "device", "function"} <= set(value):
            yield (value["bus"], value["device"], value["function"])
        for child in value.values():
            yield from pci_slots(child)
    elif isinstance(value, list):
        for child in value:
            yield from pci_slots(child)


def main():
    binary = Path(os.environ["VMLAB_HV_SPIKE_BINARY"]).resolve(strict=True)
    arguments = sys.argv[1:]
    if "--machine" in arguments:
        path = Path(arguments[arguments.index("--machine") + 1])
        description = json.loads(path.read_text())
        if not description.get("window_display"):
            used = set(pci_slots(description))
            slot = next(d for d in range(4, 31) if (0, d, 0) not in used)
            description["window_display"] = {
                "pci": {"bus": 0, "device": slot, "function": 0},
                "memory_bytes": 256 << 20,
                "slots": 32,
            }
            path.write_text(json.dumps(description))
    os.execv(binary, [str(binary), *arguments])


if __name__ == "__main__":
    main()

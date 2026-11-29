#!/usr/bin/env python3
"""Spike launcher (AC2): give a vmlab-hv machine the shared-memory device with a
256 MiB region, the stand-in for the version-2 window device of AC1.

Set `vmlab_hv` of the host config to this file. It execs the vmlab-hv of
VMLAB_HV_SPIKE_BINARY. It refuses a machine with host PCI passthrough, and it
leaves a machine that already declares a virtual display as it is.
"""

import json
import os
from pathlib import Path
import sys

REGION_BYTES = 256 << 20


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
        if description.get("vfio"):
            raise ValueError("the spike launcher refuses host PCI passthrough")
        if not description.get("virtual_display"):
            used = set(pci_slots(description))
            slot = next(d for d in range(4, 31) if (0, d, 0) not in used)
            description["virtual_display"] = {
                "pci": {"bus": 0, "device": slot, "function": 0},
                "memory_bytes": REGION_BYTES,
            }
            path.write_text(json.dumps(description))
    os.execv(binary, [str(binary), *arguments])


if __name__ == "__main__":
    main()

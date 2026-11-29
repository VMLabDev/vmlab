#!/usr/bin/env python3
"""Observe the two interrupt controllers of QEMU's `raspi3b` through qtest
(phase raspi RO1, card RC10).

The controllers are the ARM-local controller of the BCM2836 family at
0x4000_0000 (QEMU's `bcm2836-control`) and the legacy controller of the
BCM2835 at 0x3f00_b200 (QEMU's `bcm2835-ic`). QEMU runs with accel=qtest,
so no guest executes: every access and every input level below is the
script's own, from QEMU's power-on state. The inputs of a controller are
driven with `set_irq_in`, and its outputs are intercepted with
`irq_intercept_out`: the legacy controller's IRQ (line 0) and FIQ (line 1),
which QEMU's peripherals block passes out as its own,
and the IRQ or the FIQ of each of the four cores of the local controller
(two runs, as qtest intercepts one named output of a device). Each access,
each input and the levels of the intercepted outputs after it is a step
that the replay test of `vmlab-hv-devices` (`src/bcm2836/oracle.rs`) runs
on our models. QEMU is a black box here (RS6). The qtest plumbing is the
one of `virt-devices-oracle.py`, imported from beside this file.
"""

import argparse
import datetime
import importlib.util
import json
from pathlib import Path
import signal
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("virt_oracle", HERE / "virt-devices-oracle.py")
virt = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(virt)

LOCAL = 0x4000_0000
ARMCTRL = 0x3F00_B200
LOCAL_PATH = "/machine/soc/control"
ARMCTRL_PATH = "/machine/soc/peripherals/ic"
# The peripherals pass the IRQ and the FIQ of the legacy controller out as
# their own two outputs.
PERIPHERALS_PATH = "/machine/soc/peripherals"
# The shortcut interrupts of the basic pending register, bits 10 to 20.
SHORTCUTS = [7, 9, 10, 18, 19, 53, 54, 55, 56, 57, 62]


class Recorder(virt.Recorder):
    """The recorder of the virt oracle, with the inputs of a named device."""

    def __init__(self, stream, path):
        super().__init__(stream, None, None)
        self.path = path

    def input(self, name, number, high):
        self.raw(f"set_irq_in {self.path} {name} {number} {int(high)}")
        self.record({"op": "input", "name": name, "number": number, "high": high})

    def line(self, number, high):
        raise NotImplementedError("use input")


def observe_armctrl(q):
    reg = lambda offset: ARMCTRL + offset
    registers = range(0, 0x28, 4)
    q.note("reset values")
    for offset in registers:
        q.read(reg(offset))
    q.note("a GPU interrupt of bank 1, disabled then enabled")
    q.input("gpu-irq", 3, True)
    for offset in (0x00, 0x04, 0x08, 0x10):
        q.read(reg(offset))
    q.write(reg(0x10), 1 << 3)
    for offset in (0x00, 0x04, 0x10, 0x1C):
        q.read(reg(offset))
    q.write(reg(0x1C), 1 << 3)
    for offset in (0x00, 0x04, 0x10, 0x1C):
        q.read(reg(offset))
    q.write(reg(0x10), 1 << 3)
    q.input("gpu-irq", 3, False)
    q.read(reg(0x00))
    q.read(reg(0x04))
    q.write(reg(0x1C), 1 << 3)
    q.note("a GPU interrupt of bank 2")
    q.input("gpu-irq", 40, True)
    q.write(reg(0x14), 1 << 8)
    for offset in (0x00, 0x04, 0x08, 0x14, 0x20):
        q.read(reg(offset))
    q.write(reg(0x20), 1 << 8)
    q.read(reg(0x00))
    q.read(reg(0x08))
    q.input("gpu-irq", 40, False)
    q.note("the shortcuts of the basic pending register")
    for number in SHORTCUTS:
        bank = 0x10 if number < 32 else 0x14
        q.input("gpu-irq", number, True)
        q.write(reg(bank), 1 << (number % 32))
        q.read(reg(0x00))
        q.read(reg(0x04))
        q.read(reg(0x08))
        q.write(reg(bank + 0x0C), 1 << (number % 32))
        q.input("gpu-irq", number, False)
    q.note("a shortcut beside another interrupt of its bank")
    q.input("gpu-irq", 9, True)
    q.input("gpu-irq", 11, True)
    q.write(reg(0x10), (1 << 9) | (1 << 11))
    q.read(reg(0x00))
    q.read(reg(0x04))
    q.write(reg(0x1C), 1 << 11)
    q.read(reg(0x00))
    q.write(reg(0x1C), 1 << 9)
    q.input("gpu-irq", 9, False)
    q.input("gpu-irq", 11, False)
    q.note("the ARM interrupts of the basic bank")
    for number in range(8):
        q.input("arm-irq", number, True)
        q.read(reg(0x00))
        q.write(reg(0x18), 1 << number)
        q.read(reg(0x00))
        q.read(reg(0x18))
        q.read(reg(0x24))
        q.write(reg(0x24), 1 << number)
        q.input("arm-irq", number, False)
    q.note("enable and disable registers set and clear bits")
    q.write(reg(0x10), 0xF0F0_F0F0)
    q.write(reg(0x14), 0x0000_FFFF)
    q.write(reg(0x18), 0xFF)
    for offset in registers:
        q.read(reg(offset))
    q.write(reg(0x1C), 0x3030_3030)
    q.write(reg(0x20), 0x0000_00FF)
    q.write(reg(0x24), 0x0F)
    for offset in registers:
        q.read(reg(offset))
    q.write(reg(0x1C), 0xFFFF_FFFF)
    q.write(reg(0x20), 0xFFFF_FFFF)
    q.write(reg(0x24), 0xFFFF_FFFF)
    q.note("FIQ from a GPU interrupt")
    q.input("gpu-irq", 5, True)
    q.write(reg(0x0C), 5)
    q.read(reg(0x0C))
    q.write(reg(0x0C), 0x80 | 5)
    for offset in (0x00, 0x04, 0x0C):
        q.read(reg(offset))
    q.write(reg(0x10), 1 << 5)
    q.read(reg(0x00))
    q.read(reg(0x04))
    q.write(reg(0x1C), 1 << 5)
    q.input("gpu-irq", 5, False)
    q.input("gpu-irq", 5, True)
    q.write(reg(0x0C), 0x80 | 6)
    q.write(reg(0x0C), 0)
    q.input("gpu-irq", 5, False)
    q.note("FIQ from a bank 2 interrupt and from an ARM interrupt")
    q.input("gpu-irq", 50, True)
    q.write(reg(0x0C), 0x80 | 50)
    q.input("gpu-irq", 50, False)
    q.input("gpu-irq", 50, True)
    q.input("arm-irq", 1, True)
    q.write(reg(0x0C), 0x80 | 65)
    q.read(reg(0x0C))
    q.input("arm-irq", 1, False)
    q.input("arm-irq", 1, True)
    q.note("a FIQ source past the ARM interrupts")
    q.write(reg(0x0C), 0x80 | 72)
    q.read(reg(0x0C))
    q.write(reg(0x0C), 0xFF)
    q.read(reg(0x0C))
    q.write(reg(0x0C), 0)
    q.input("arm-irq", 1, False)
    q.input("gpu-irq", 50, False)
    q.note("bytes and halves")
    q.write(reg(0x10), 0xFF, width=1)
    q.read(reg(0x10))
    q.read(reg(0x10), width=1)
    q.read(reg(0x11), width=1)
    q.write(reg(0x1C), 0xFFFF_FFFF)


def observe_local(q):
    reg = lambda offset: LOCAL + offset
    q.note("reset values")
    for offset in range(0, 0x100, 4):
        q.read(reg(offset))
    q.note("control, prescaler and the core timer")
    q.write(reg(0x00), 0)
    q.write(reg(0x08), 0x8000_0000)
    for offset in (0x00, 0x08, 0x1C, 0x20):
        q.read(reg(offset))
    q.step(1_000_000)
    q.read(reg(0x1C))
    q.read(reg(0x20))
    timers = [("cntpsirq", 0), ("cntpnsirq", 1), ("cnthpirq", 2), ("cntvirq", 3)]
    for core in range(4):
        for name, bit in timers:
            q.note(f"core {core} timer {name}")
            q.input(name, core, True)
            q.read(reg(0x60 + 4 * core))
            q.write(reg(0x40 + 4 * core), 1 << bit)
            q.read(reg(0x40 + 4 * core))
            q.read(reg(0x60 + 4 * core))
            q.read(reg(0x70 + 4 * core))
            q.write(reg(0x40 + 4 * core), (1 << bit) | (1 << (bit + 4)))
            q.read(reg(0x60 + 4 * core))
            q.read(reg(0x70 + 4 * core))
            q.write(reg(0x40 + 4 * core), 1 << (bit + 4))
            q.read(reg(0x60 + 4 * core))
            q.read(reg(0x70 + 4 * core))
            q.input(name, core, False)
            q.read(reg(0x70 + 4 * core))
            q.write(reg(0x40 + 4 * core), 0)
    q.note("a timer input of another core is not this core's")
    q.input("cntvirq", 2, True)
    q.write(reg(0x40), 0xFF)
    q.write(reg(0x48), 0x08)
    for core in range(4):
        q.read(reg(0x60 + 4 * core))
    q.write(reg(0x40), 0)
    q.write(reg(0x48), 0)
    q.input("cntvirq", 2, False)
    for core in range(4):
        q.note(f"core {core} mailboxes")
        for box in range(4):
            q.write(reg(0x80 + 0x10 * core + 4 * box), 1 << (box + core))
        for box in range(4):
            q.read(reg(0xC0 + 0x10 * core + 4 * box))
            q.read(reg(0x80 + 0x10 * core + 4 * box))
        q.read(reg(0x60 + 4 * core))
        q.write(reg(0x50 + 4 * core), 0x1)
        q.read(reg(0x50 + 4 * core))
        q.read(reg(0x60 + 4 * core))
        q.write(reg(0x50 + 4 * core), 0x0E)
        q.read(reg(0x60 + 4 * core))
        q.write(reg(0x50 + 4 * core), 0xF0)
        q.read(reg(0x60 + 4 * core))
        q.read(reg(0x70 + 4 * core))
        q.write(reg(0x50 + 4 * core), 0x33)
        q.read(reg(0x60 + 4 * core))
        q.read(reg(0x70 + 4 * core))
        q.note(f"core {core} mailboxes are set by OR and cleared by bits")
        q.write(reg(0x80 + 0x10 * core), 0x8000_0000)
        q.read(reg(0xC0 + 0x10 * core))
        q.write(reg(0xC0 + 0x10 * core), 1 << core)
        q.read(reg(0xC0 + 0x10 * core))
        q.read(reg(0x60 + 4 * core))
        q.write(reg(0xC0 + 0x10 * core), 0xFFFF_FFFF)
        q.read(reg(0x60 + 4 * core))
        q.read(reg(0x70 + 4 * core))
        for box in range(1, 4):
            q.write(reg(0xC0 + 0x10 * core + 4 * box), 0xFFFF_FFFF)
        q.read(reg(0x60 + 4 * core))
        q.read(reg(0x70 + 4 * core))
        q.write(reg(0x50 + 4 * core), 0)
    q.note("the GPU interrupt goes to the core of its route")
    q.input("gpu-irq", 0, True)
    for core in range(4):
        q.read(reg(0x60 + 4 * core))
    for route in range(4):
        q.write(reg(0x0C), route)
        q.read(reg(0x0C))
        for core in range(4):
            q.read(reg(0x60 + 4 * core))
    q.input("gpu-irq", 0, False)
    q.note("the GPU FIQ goes to the core of its route")
    q.input("gpu-fiq", 0, True)
    for route in range(4):
        q.write(reg(0x0C), route << 2)
        q.read(reg(0x0C))
        for core in range(4):
            q.read(reg(0x60 + 4 * core))
            q.read(reg(0x70 + 4 * core))
    q.input("gpu-fiq", 0, False)
    q.write(reg(0x0C), 0xFF)
    q.read(reg(0x0C))
    q.write(reg(0x0C), 0)
    q.note("the PMU route is set and cleared")
    q.write(reg(0x10), 0x21)
    q.read(reg(0x10))
    q.read(reg(0x14))
    q.write(reg(0x14), 0x01)
    q.read(reg(0x10))
    q.write(reg(0x14), 0xFF)
    q.note("the local timer")
    q.write(reg(0x24), 0)
    q.write(reg(0x34), (1 << 28) | (1 << 29) | 38_400)
    q.read(reg(0x34))
    q.step(500_000)
    q.read(reg(0x34))
    q.read(reg(0x60))
    q.step(499_000)
    q.read(reg(0x34))
    q.step(2_000)
    q.read(reg(0x34))
    q.read(reg(0x60))
    q.write(reg(0x38), 1 << 31)
    q.read(reg(0x34))
    q.read(reg(0x60))
    q.step(1_000_000)
    q.read(reg(0x34))
    q.note("the local timer is routed to the FIQ of core 3")
    q.write(reg(0x24), 7)
    q.read(reg(0x24))
    q.read(reg(0x60))
    q.read(reg(0x7C))
    q.write(reg(0x38), 1 << 31)
    q.read(reg(0x7C))
    q.note("the local timer is reloaded and its interrupt disabled")
    q.write(reg(0x24), 2)
    q.write(reg(0x38), 1 << 30)
    q.step(999_000)
    q.read(reg(0x34))
    q.read(reg(0x68))
    q.step(2_000)
    q.read(reg(0x68))
    q.write(reg(0x34), (1 << 28) | 38_400)
    q.read(reg(0x34))
    q.read(reg(0x68))
    q.write(reg(0x38), 1 << 31)
    q.write(reg(0x34), 0)
    q.read(reg(0x34))
    q.step(2_000_000)
    q.read(reg(0x34))
    q.write(reg(0x24), 0)


RUNS = [
    ("armctrl", observe_armctrl, ARMCTRL_PATH, "sysbus-irq", PERIPHERALS_PATH),
    ("local-irq", observe_local, LOCAL_PATH, "irq", LOCAL_PATH),
    ("local-fiq", observe_local, LOCAL_PATH, "fiq", LOCAL_PATH),
]


def run(args, name, observe, path, output, outputs):
    with tempfile.TemporaryDirectory(prefix="raspi3b-oracle-") as directory:
        directory = Path(directory)
        argv = [
            args.qemu, "-machine", "raspi3b,accel=qtest", "-display", "none",
            "-nodefaults", "-no-shutdown",
            "-qtest", f"unix:{directory / 'qtest'},server=on,wait=off",
            "-qtest-log", "/dev/null",
        ]
        process = subprocess.Popen(argv, stderr=subprocess.PIPE)
        try:
            recorder = Recorder(virt.connect(directory / "qtest", process), path)
            recorder.raw(f"irq_intercept_out {outputs} {output}")
            result = {"configuration": name, "intercept": f"out {outputs} {output}",
                      "argv": [str(part).replace(str(directory), "$DIR") for part in argv[1:]],
                      "steps": recorder.steps}
            try:
                observe(recorder)
            except Exception as exception:
                result["error"] = f"{type(exception).__name__}: {exception}"
            return result
        finally:
            process.kill()
            stderr = process.communicate()[1].decode(errors="replace").strip()
            if stderr:
                print(f"{name}: QEMU said: {stderr}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--qemu", default="qemu-system-aarch64")
    parser.add_argument("only", nargs="*", help="the runs to make (default: all)")
    args = parser.parse_args()

    def interrupted(number, _frame):
        raise RuntimeError(f"oracle interrupted by signal {number}")

    signal.signal(signal.SIGTERM, interrupted)
    result = {"captured_utc": datetime.datetime.now(datetime.timezone.utc).isoformat()}
    error = None
    try:
        result["qemu_version"] = subprocess.check_output(
            [args.qemu, "--version"], text=True).strip()
        result["runs"] = [run(args, *entry) for entry in RUNS
                          if not args.only or entry[0] in args.only]
        failed = [run["configuration"] for run in result["runs"] if "error" in run]
        if failed:
            raise RuntimeError(f"the runs {failed} did not finish")
    except Exception as exception:
        error = exception
        result["error"] = f"{type(exception).__name__}: {exception}"
    finally:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(result, separators=(",", ":")) + "\n")
    print(json.dumps({"output": str(args.output), "error": result.get("error"),
                      "steps": [len(run.get("steps", [])) for run in result.get("runs", [])]}))
    if error is not None:
        raise SystemExit(1)


if __name__ == "__main__":
    main()

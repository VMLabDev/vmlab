#!/usr/bin/env python3
"""Observe the devices of QEMU's `raspi4b` through qtest (phase raspi RO1).

The devices are the ones that the Pi 4B machine of vmlab-hv models and
QEMU has (DESIGN.md RM2): the system timer, the VideoCore mailbox with its
property channel and its framebuffer tags, the power manager, the aux block with the mini UART, the
GPIO block and the clock manager. QEMU runs with accel=qtest, so no guest
executes: every access below is the script's own, from QEMU's power-on
state. Each access and its answer is a step that the replay test of
`vmlab-hv-devices` (`src/bcm2835/oracle.rs`) runs on our models. QEMU is a
black box here (RS6). The qtest plumbing is the one of
`virt-devices-oracle.py`, imported from beside this file.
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

SYSTIMER = 0xFE00_3000
MAILBOX = 0xFE00_B880
PM = 0xFE10_0000
CPRMAN = 0xFE10_1000
GPIO = 0xFE20_0000
AUX = 0xFE21_5000
GIC_PATH = "/machine/soc/gic"
PASSWORD = 0x5A00_0000
# Free RAM for the property buffers.
BUFFER = 0x0100_0000


def observe_systimer(q):
    q.note("reset values")
    for offset in range(0, 0x1C, 4):
        q.read(SYSTIMER + offset)
    q.note("the counter counts microseconds")
    q.step(1_000_000)
    q.read(SYSTIMER + 0x04)
    q.read(SYSTIMER + 0x08)
    q.step(2_500_000)
    q.read(SYSTIMER + 0x04)
    for index in range(4):
        q.note(f"compare {index} fires once at the counter and its bit clears")
        now = q.peek(SYSTIMER + 0x04)
        q.write(SYSTIMER + 0x0C + 4 * index, now + 100)
        q.read(SYSTIMER + 0x0C + 4 * index)
        q.step(99_000)
        q.read(SYSTIMER)
        q.step(1_000)
        q.read(SYSTIMER)
        q.step(500_000)
        q.read(SYSTIMER)
        q.write(SYSTIMER, 1 << index)
        q.read(SYSTIMER)
    q.note("two at once, cleared one by one")
    now = q.peek(SYSTIMER + 0x04)
    q.write(SYSTIMER + 0x0C, now + 10)
    q.write(SYSTIMER + 0x18, now + 20)
    q.step(30_000)
    q.read(SYSTIMER)
    q.write(SYSTIMER, 8)
    q.read(SYSTIMER)
    q.write(SYSTIMER, 1)
    q.read(SYSTIMER)
    q.note("a write of the counter does nothing")
    q.write(SYSTIMER + 0x04, 5)
    q.read(SYSTIMER + 0x08)


def property_request(q, tag, size, values):
    """Write a buffer of one tag at BUFFER, send it, read the answer."""
    words = [0, 0, tag, size, 4 * len(values)] + values + [0] * (size // 4 - len(values)) + [0]
    words[0] = 4 * len(words)
    for index, word in enumerate(words):
        q.raw(f"writel {BUFFER + 4 * index:#x} {word:#x}")
    q.record({"op": "ram", "address": BUFFER, "words": words})
    q.write(MAILBOX + 0x20, 0xC000_0000 | BUFFER | 8)
    q.read(MAILBOX + 0x18)
    q.read(MAILBOX + 0x1C)
    q.read(MAILBOX)
    for index in range(len(words)):
        q.read(BUFFER + 4 * index)


def observe_mailbox(q):
    q.note("reset values")
    for offset in range(0, 0x40, 4):
        q.read(MAILBOX + offset)
    q.note("the interrupt of an answer")
    q.write(MAILBOX + 0x1C, 1)
    q.read(MAILBOX + 0x1C)
    q.note("the property tags")
    for tag, size, values in [
        (0x0000_0001, 4, []),
        (0x0001_0001, 4, []),
        (0x0001_0002, 4, []),
        (0x0001_0005, 8, []),
        (0x0001_0006, 8, []),
        (0x0002_0001, 8, [0]),
        (0x0002_8001, 8, [0, 3]),
        (0x0002_0001, 8, [0]),
        (0x0003_0001, 8, [2]),
        (0x0003_0002, 8, [2]),
        (0x0003_0002, 8, [3]),
        (0x0003_0002, 8, [4]),
        (0x0003_0004, 8, [3]),
        (0x0003_0007, 8, [3]),
        (0x0003_0006, 8, [0]),
        (0x0003_000A, 8, [0]),
        (0x0003_0046, 4, [0]),
        (0x0006_0001, 4, []),
    ]:
        q.note(f"tag {tag:#010x}")
        property_request(q, tag, size, values)
    q.note("a channel that is not the property channel")
    q.write(MAILBOX + 0x1C, 0)
    q.read(MAILBOX + 0x18)
    q.read(MAILBOX)
    q.read(MAILBOX + 0x10)


def observe_framebuffer(q):
    """The framebuffer tags of the property channel (RD7, card RC4): the
    tags that QEMU knows. GET_DISPLAY_SETTINGS, SET_DISPLAY_NUM and
    SET_PITCH, which the firmware of 2019 and later has and QEMU does not,
    are left out; the unit tests of `framebuffer.rs` cover them."""
    q.note("the number of displays")
    property_request(q, 0x0004_0013, 4, [])
    for tag, size in [(0x0004_0003, 8), (0x0004_0004, 8), (0x0004_0005, 4),
                      (0x0004_0006, 4), (0x0004_0007, 4), (0x0004_0009, 8)]:
        q.note(f"the first mode, tag {tag:#010x}")
        property_request(q, tag, size, [])
    q.note("a mode is set")
    for tag, size, values in [
        (0x0004_8003, 8, [800, 600]),
        (0x0004_8004, 8, [800, 1200]),
        (0x0004_8005, 4, [32]),
        (0x0004_0008, 4, []),
        (0x0004_8009, 8, [0, 600]),
        (0x0004_0009, 8, []),
    ]:
        q.note(f"tag {tag:#010x} {values}")
        property_request(q, tag, size, values)
    q.note("an offset past the virtual size is clipped")
    property_request(q, 0x0004_8009, 8, [5, 700])
    q.note("the allocation")
    property_request(q, 0x0004_0001, 8, [16, 0])
    q.note("test tags answer and set nothing")
    property_request(q, 0x0004_4003, 8, [1280, 1024])
    property_request(q, 0x0004_4005, 4, [24])
    property_request(q, 0x0004_0003, 8, [])
    property_request(q, 0x0004_0005, 4, [])
    q.note("overscan")
    property_request(q, 0x0004_000A, 16, [])
    q.note("the palette")
    property_request(q, 0x0004_800B, 16, [0, 2, 0x00FF_0000, 0x0000_FF00])
    q.note("a palette past its end")
    property_request(q, 0x0004_800B, 12, [300, 1, 0])
    q.note("pixel order, alpha and blank")
    property_request(q, 0x0004_8006, 4, [0])
    property_request(q, 0x0004_8007, 4, [0])
    property_request(q, 0x0004_0002, 4, [1])
    q.note("a size of zero is the small size")
    property_request(q, 0x0004_8003, 8, [0, 0])
    q.note("several tags in one buffer, as bcm2708_fb sends its mode")
    words = [0, 0,
             0x0004_8003, 8, 8, 1024, 768,
             0x0004_8004, 8, 8, 1024, 768,
             0x0004_8005, 4, 4, 16,
             0x0004_8009, 8, 8, 0, 0,
             0x0004_0001, 8, 8, 0, 0,
             0x0004_0008, 4, 0, 0,
             0]
    words[0] = 4 * len(words)
    for index, word in enumerate(words):
        q.raw(f"writel {BUFFER + 4 * index:#x} {word:#x}")
    q.record({"op": "ram", "address": BUFFER, "words": words})
    q.write(MAILBOX + 0x20, 0xC000_0000 | BUFFER | 8)
    q.read(MAILBOX)
    for index in range(len(words)):
        q.read(BUFFER + 4 * index)
    q.note("the release")
    property_request(q, 0x0004_8001, 0, [])


def observe_pm(q):
    q.note("reset values")
    for offset in (0x1C, 0x20, 0x24):
        q.read(PM + offset)
    q.note("a write without the password does nothing")
    q.write(PM + 0x24, 0x1234)
    q.read(PM + 0x24)
    q.write(PM + 0x20, 0x555)
    q.read(PM + 0x20)
    q.note("with the password the value without it is kept")
    q.write(PM + 0x24, PASSWORD | 0x12345)
    q.read(PM + 0x24)
    q.write(PM + 0x20, PASSWORD | 0x555)
    q.read(PM + 0x20)
    q.write(PM + 0x20, PASSWORD)
    q.read(PM + 0x20)
    q.write(PM + 0x1C, PASSWORD | 0x102)
    q.read(PM + 0x1C)


def observe_aux(q):
    q.note("reset values")
    for offset in list(range(0, 8, 4)) + list(range(0x40, 0x6C, 4)):
        q.read(AUX + offset)
    q.note("a byte out")
    for byte in b"pi":
        q.write(AUX + 0x40, byte)
    q.read(AUX + 0x54)
    q.note("the transmit interrupt")
    q.write(AUX + 0x44, 2)
    q.read(AUX)
    q.read(AUX + 0x48)
    q.write(AUX + 0x44, 0)
    q.read(AUX)
    q.read(AUX + 0x48)
    q.note("bytes in, with the receive interrupt")
    q.write(AUX + 0x44, 1)
    q.receive(b"hey", lambda: q.peek(AUX + 0x54) & 1)
    for offset in (0x00, 0x44, 0x48, 0x54, 0x64):
        q.read(AUX + offset)
    for _ in range(3):
        q.read(AUX + 0x40)
        q.read(AUX + 0x48)
        q.read(AUX + 0x54)
    q.read(AUX)
    q.note("the receive FIFO is cleared")
    q.receive(b"ab", lambda: q.peek(AUX + 0x54) & 1)
    q.write(AUX + 0x48, 2)
    q.read(AUX + 0x54)
    q.read(AUX + 0x64)
    q.write(AUX + 0x44, 0)


def observe_gpio(q):
    q.note("reset values")
    for offset in list(range(0, 0xB4, 4)) + list(range(0xE4, 0xF4, 4)):
        q.read(GPIO + offset)
    q.note("function selects")
    q.write(GPIO + 0x10, 0x0004_0040)
    q.read(GPIO + 0x10)
    q.write(GPIO + 0x00, 0x0000_0009)
    q.read(GPIO + 0x00)
    q.note("pulls")
    q.write(GPIO + 0xE4, 0x5555_5555)
    q.read(GPIO + 0xE4)


def observe_cprman(q):
    q.note("reset values")
    for offset in range(0, 0x2000, 4):
        q.read(CPRMAN + offset)
    q.note("a divider wants the password")
    q.write(CPRMAN + 0xF4, 0x0001_2000)
    q.read(CPRMAN + 0xF4)
    q.write(CPRMAN + 0xF4, PASSWORD | 0x0001_2000)
    q.read(CPRMAN + 0xF4)


RUNS = [
    ("systimer", observe_systimer),
    ("mailbox", observe_mailbox),
    ("framebuffer", observe_framebuffer),
    ("pm", observe_pm),
    ("aux", observe_aux),
    ("gpio", observe_gpio),
    ("cprman", observe_cprman),
]


class Recorder(virt.Recorder):
    """The recorder of the virt oracle, on the GIC of `raspi4b`."""

    def line(self, number, high):
        raise NotImplementedError("the raspi runs drive no GIC input")


def run(args, name, observe):
    with tempfile.TemporaryDirectory(prefix="raspi-oracle-") as directory:
        directory = Path(directory)
        argv = [
            args.qemu, "-machine", "raspi4b,accel=qtest", "-display", "none",
            "-nodefaults", "-no-shutdown",
            "-qtest", f"unix:{directory / 'qtest'},server=on,wait=off",
            "-qtest-log", "/dev/null",
            "-qmp", f"unix:{directory / 'qmp'},server=on,wait=off",
            # The PL011 is the first serial line of raspi4b, the mini UART
            # the second.
            "-serial", "null",
            "-chardev", f"socket,id=serial,path={directory / 'serial'},server=on,wait=off",
            "-serial", "chardev:serial",
        ]
        process = subprocess.Popen(argv, stderr=subprocess.PIPE)
        try:
            qmp = virt.Qmp(virt.connect(directory / "qmp", process))
            serial = virt.connect(directory / "serial", process)
            recorder = Recorder(virt.connect(directory / "qtest", process), serial, qmp)
            recorder.raw(f"irq_intercept_in {GIC_PATH}")
            result = {"configuration": name, "intercept": "in",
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
        result["runs"] = [run(args, name, observe) for name, observe in RUNS
                          if not args.only or name in args.only]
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

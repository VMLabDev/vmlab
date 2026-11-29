#!/usr/bin/env python3
"""Observe the DWC2 USB host and the MPHI block of QEMU's `raspi3b` through
qtest (phase raspi RO1, card RC12).

The DWC2 is at 0x3f98_0000 (QEMU's `dwc2`) and the MPHI at 0x3f00_6000
(QEMU's `bcm2835-mphi`), whose interrupt the USB driver of Raspberry Pi
OS raises from its fast handler to wake its slow one. QEMU runs with
accel=qtest and a `usb-tablet` on the DWC2's one root port, so no guest
executes: every access, every byte the script puts into guest RAM and
every clock step below is the script's own. Each access, and the level of
the device's intercepted interrupt output after it, is a step that the
replay test of `vmlab-hv-devices` (`src/usb/dwc2/oracle.rs`) runs on our
models. The DWC2 run drives the registers and their reset values, the
root port, and control and interrupt transfers to the tablet through a
host channel in buffer DMA mode, and reads back what the channel wrote
into RAM. QEMU is a black box here (RS6): no QEMU source was read. The
qtest plumbing is the one of `virt-devices-oracle.py`.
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

DWC2 = 0x3F98_0000
MPHI = 0x3F00_6000
DWC2_PATH = "/machine/soc/peripherals/dwc2"
MPHI_PATH = "/machine/soc/peripherals/mphi"
# The bus alias of RAM that the DWC2's DMA takes (the `dma-ranges` of the
# Pi 3B's /soc): bus 0xc000_0000 is ARM 0.
BUS = 0xC000_0000

GLOBALS = list(range(0x000, 0x064, 4)) + [0x100, 0x104, 0x108]
HOST = [0x400, 0x404, 0x408, 0x40C, 0x410, 0x414, 0x418, 0x440]
CHANNEL = [0x00, 0x04, 0x08, 0x0C, 0x10, 0x14, 0x1C]
CHANNELS = 8


class Recorder(virt.Recorder):
    """The recorder of the virt oracle, which also reads and writes RAM."""

    def __init__(self, stream):
        super().__init__(stream, None, None)

    def poke(self, address, data):
        """Put bytes into guest RAM: a step that the replay repeats."""
        self.raw(f"write {address:#x} {len(data)} 0x{data.hex()}")
        self.record({"op": "poke", "address": address, "hex": data.hex()})

    def memory(self, address, length):
        """Read guest RAM: a step whose bytes the replay compares."""
        data = bytes.fromhex(self.raw(f"read {address:#x} {length}")[0][2:])
        self.record({"op": "memory", "address": address, "hex": data.hex()})
        return data


def channel(n, offset):
    return DWC2 + 0x500 + 0x20 * n + offset


def all_registers(q):
    for offset in GLOBALS + HOST:
        q.read(DWC2 + offset)
    for n in range(CHANNELS):
        for offset in CHANNEL:
            q.read(channel(n, offset))
    q.read(DWC2 + 0xE00)


def run_channel(q, n, hcchar, size, packets, pid, dma, note):
    """Program channel `n` as Linux does in buffer DMA mode and enable it;
    read what it did, then clear its interrupts."""
    q.note(note)
    q.write(channel(n, 0x0C), 0x7FF)
    q.write(channel(n, 0x10), (pid << 29) | (packets << 19) | size)
    q.write(channel(n, 0x14), BUS + dma)
    q.write(channel(n, 0x00), hcchar)
    q.write(channel(n, 0x00), hcchar | (1 << 31))
    # QEMU spreads the packets of one transfer over its frames: what the
    # channel did is read after ten milliseconds, not at once.
    q.step(10_000_000)
    for offset in (0x00, 0x08, 0x10, 0x14):
        q.read(channel(n, offset))
    q.write(channel(n, 0x08), 0x7FF)
    q.read(DWC2 + 0x414)
    q.read(DWC2 + 0x014)


def hcchar(mps, endpoint=0, into=False, kind=0, address=0):
    return mps | (endpoint << 11) | (int(into) << 15) | (kind << 18) | (address << 22)


SETUP, DATA0, DATA1 = 3, 0, 2


def control(q, address, setup, length, into, note):
    """One control transfer in three stages on channel 0."""
    q.poke(0x1000, setup)
    run_channel(q, 0, hcchar(8, address=address), 8, 1, SETUP, 0x1000, f"{note}: setup")
    if length:
        packets = (length + 7) // 8
        run_channel(q, 0, hcchar(8, into=into, address=address), length, packets, DATA1,
                    0x2000, f"{note}: data")
        if into:
            q.memory(0x2000, length)
    run_channel(q, 0, hcchar(8, into=not into or not length, address=address), 0, 1, DATA1,
                0x3000, f"{note}: status")


def observe_dwc2(q):
    q.note("reset values")
    all_registers(q)
    q.note("what each register keeps of a write of all ones, then of zero")
    for offset in [0x004, 0x008, 0x018, 0x024, 0x028, 0x030, 0x034, 0x038, 0x03C,
                   0x054, 0x05C, 0x060, 0x100, 0x104, 0x400, 0x404, 0x418, 0xE00]:
        reset = q.peek(DWC2 + offset)
        q.write(DWC2 + offset, 0xFFFF_FFFF)
        q.read(DWC2 + offset)
        q.write(DWC2 + offset, 0)
        q.read(DWC2 + offset)
        q.write(DWC2 + offset, reset)
        q.read(DWC2 + offset)
    for offset in (0x04, 0x0C, 0x10, 0x14, 0x1C):
        q.write(channel(3, offset), 0xFFFF_FFFF)
        q.read(channel(3, offset))
        q.write(channel(3, offset), 0)
        q.read(channel(3, offset))
    q.write(channel(3, 0x00), 0x3FFF_FFFF)
    q.read(channel(3, 0x00))
    q.write(channel(3, 0x00), 0)
    q.read(channel(3, 0x00))
    q.note("the interrupt status: which bits a write of ones clears")
    q.write(DWC2 + 0x014, 0xFFFF_FFFF)
    q.read(DWC2 + 0x014)
    q.write(channel(3, 0x08), 0xFFFF_FFFF)
    q.read(channel(3, 0x08))
    q.note("the reset control: core soft reset and the FIFO flushes")
    for value in (0x20 | (0x10 << 6), 0x10, 0x04, 0x02, 0x01):
        q.write(DWC2 + 0x010, value)
        q.read(DWC2 + 0x010)
        q.step(1_000)
        q.read(DWC2 + 0x010)
    q.note("the interrupt line: the global enable and the mask")
    q.write(DWC2 + 0x018, 1 << 28)
    q.read(DWC2 + 0x014)
    q.write(DWC2 + 0x008, 1)
    q.read(DWC2 + 0x014)
    q.write(DWC2 + 0x014, 1 << 28)
    q.read(DWC2 + 0x014)
    q.write(DWC2 + 0x018, (1 << 24) | (1 << 25))
    q.read(DWC2 + 0x014)
    q.note("the root port: connect, reset, enable, disable")
    q.read(DWC2 + 0x440)
    q.write(DWC2 + 0x440, (1 << 12) | (1 << 1))
    q.read(DWC2 + 0x440)
    q.read(DWC2 + 0x014)
    q.write(DWC2 + 0x440, (1 << 12) | (1 << 8))
    q.read(DWC2 + 0x440)
    q.step(60_000_000)
    q.read(DWC2 + 0x440)
    q.write(DWC2 + 0x440, 1 << 12)
    q.read(DWC2 + 0x440)
    q.step(1_000_000)
    q.read(DWC2 + 0x440)
    q.read(DWC2 + 0x014)
    q.write(DWC2 + 0x440, (1 << 12) | (1 << 3))
    q.read(DWC2 + 0x440)
    q.read(DWC2 + 0x014)
    q.note("a halt of an idle channel")
    q.write(channel(1, 0x0C), 0x7FF)
    q.write(channel(1, 0x00), (1 << 31) | (1 << 30))
    q.read(channel(1, 0x00))
    q.read(channel(1, 0x08))
    q.read(DWC2 + 0x414)
    q.write(DWC2 + 0x418, 0xFF)
    q.read(DWC2 + 0x014)
    q.write(channel(1, 0x08), 0x7FF)
    q.read(DWC2 + 0x014)
    q.note("buffer DMA mode")
    q.write(DWC2 + 0x008, 0x21)
    control(q, 0, bytes([0x80, 6, 0, 1, 0, 0, 18, 0]), 18, True, "GET_DESCRIPTOR device")
    control(q, 0, bytes([0x00, 5, 5, 0, 0, 0, 0, 0]), 0, False, "SET_ADDRESS 5")
    # The whole configuration of QEMU's hub (25 bytes) stays one byte short
    # on QEMU's DWC2, and so does a data stage longer than what the device
    # has: the first 9 bytes, as Linux asks for them first.
    control(q, 5, bytes([0x80, 6, 0, 2, 0, 0, 9, 0]), 9, True, "GET_DESCRIPTOR configuration")
    control(q, 5, bytes([0x00, 9, 1, 0, 0, 0, 0, 0]), 0, False, "SET_CONFIGURATION 1")
    run_channel(q, 1, hcchar(8, endpoint=1, into=True, kind=3, address=5), 8, 1, DATA0,
                0x4000, "the interrupt endpoint")
    q.memory(0x4000, 8)
    run_channel(q, 1, hcchar(8, endpoint=1, into=True, kind=3, address=5), 8, 1, DATA1,
                0x4000, "the interrupt endpoint again")
    control(q, 5, bytes([0x23, 1, 16, 0, 1, 0, 0, 0]), 0, False,
            "CLEAR_FEATURE C_PORT_CONNECTION of port 1")
    run_channel(q, 1, hcchar(8, endpoint=1, into=True, kind=3, address=5), 8, 1, DATA0,
                0x4000, "the interrupt endpoint with nothing to say")
    q.note("a stall: an endpoint that the hub does not have")
    run_channel(q, 2, hcchar(8, endpoint=2, into=True, kind=2, address=5), 8, 1, DATA0,
                0x5000, "bulk endpoint 2")
    q.note("the global enable off drops the line")
    q.write(DWC2 + 0x018, 1 << 24)
    q.write(DWC2 + 0x440, (1 << 12) | (1 << 8))
    q.step(60_000_000)
    q.write(DWC2 + 0x440, 1 << 12)
    q.read(DWC2 + 0x440)
    q.read(DWC2 + 0x014)
    q.write(DWC2 + 0x008, 0x20)
    q.read(DWC2 + 0x014)
    q.write(DWC2 + 0x008, 0x21)
    q.read(DWC2 + 0x014)
    q.write(DWC2 + 0x440, (1 << 12) | (1 << 3))
    q.read(DWC2 + 0x440)
    q.read(DWC2 + 0x014)
    q.note("the port disabled by the driver, then the root device's descriptor at address 5")
    q.write(DWC2 + 0x440, (1 << 12) | (1 << 2))
    q.read(DWC2 + 0x440)
    q.read(DWC2 + 0x014)


def observe_mphi(q):
    q.note("reset values")
    for offset in range(0, 0x60, 4):
        q.read(MPHI + offset)
    q.note("what the USB driver's fast handler writes, and its slow handler")
    q.write(MPHI + 0x28, 0x1234_5678)
    q.read(MPHI + 0x28)
    q.read(MPHI + 0x50)
    q.write(MPHI + 0x2C, 1 << 29)
    q.read(MPHI + 0x2C)
    q.read(MPHI + 0x50)
    q.write(MPHI + 0x50, 1 << 16)
    q.read(MPHI + 0x50)
    q.write(MPHI + 0x2C, 1 << 29)
    q.write(MPHI + 0x50, 0)
    q.read(MPHI + 0x50)
    q.write(MPHI + 0x50, 1 << 3)
    q.read(MPHI + 0x50)
    q.write(MPHI + 0x50, 1 << 16)
    q.write(MPHI + 0x28, 0)
    q.read(MPHI + 0x50)
    q.write(MPHI + 0x4C, 0)
    q.read(MPHI + 0x4C)
    q.write(MPHI + 0x2C, 1 << 29)
    q.read(MPHI + 0x50)
    q.write(MPHI + 0x4C, 1 << 31)
    q.read(MPHI + 0x4C)
    q.read(MPHI + 0x50)
    q.write(MPHI + 0x50, 0xFFFF_FFFF)
    q.read(MPHI + 0x50)
    q.write(MPHI + 0x4C, (1 << 31) | (1 << 17))
    q.read(MPHI + 0x4C)
    q.write(MPHI + 0x2C, 1 << 29)
    q.read(MPHI + 0x50)
    q.write(MPHI + 0x50, 1 << 16)
    q.read(MPHI + 0x50)


def run(args, name, observe, path, devices):
    with tempfile.TemporaryDirectory(prefix="raspi3b-usb-oracle-") as directory:
        directory = Path(directory)
        argv = [
            args.qemu, "-machine", "raspi3b,accel=qtest", "-display", "none",
            "-nodefaults", "-no-shutdown",
            "-qtest", f"unix:{directory / 'qtest'},server=on,wait=off",
            "-qtest-log", "/dev/null",
        ] + devices
        process = subprocess.Popen(argv, stderr=subprocess.PIPE)
        try:
            recorder = Recorder(virt.connect(directory / "qtest", process))
            recorder.raw(f"irq_intercept_out {path} sysbus-irq")
            result = {"configuration": name, "intercept": f"out {path} sysbus-irq",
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
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--qemu", default="qemu-system-aarch64")
    parser.add_argument("--output", required=True)
    args = parser.parse_args()

    def interrupted(number, _frame):
        raise KeyboardInterrupt(f"signal {number}")

    signal.signal(signal.SIGTERM, interrupted)
    version = subprocess.run([args.qemu, "--version"], capture_output=True, text=True,
                             check=True).stdout.splitlines()[0]
    runs = [
        run(args, "dwc2", observe_dwc2, DWC2_PATH, ["-device", "usb-tablet"]),
        run(args, "mphi", observe_mphi, MPHI_PATH, []),
    ]
    document = {
        "qemu": version,
        "recorded": datetime.date.today().isoformat(),
        "script": "hv/scripts/raspi3b-usb-oracle.py",
        "runs": runs,
    }
    errors = [f"{r['configuration']}: {r['error']}" for r in runs if "error" in r]
    if errors:
        document["error"] = "; ".join(errors)
    Path(args.output).write_text(json.dumps(document, indent=1) + "\n")
    for r in runs:
        print(f"{r['configuration']}: {len(r['steps'])} steps{' ERROR ' + r['error'] if 'error' in r else ''}")
    return 1 if errors else 0


if __name__ == "__main__":
    raise SystemExit(main())

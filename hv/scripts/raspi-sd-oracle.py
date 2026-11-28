#!/usr/bin/env python3
"""Observe the SD host controller and the SD card of QEMU's `raspi4b`
through qtest (phase raspi RO1 for RC2).

QEMU's `raspi4b` builds two `generic-sdhci` controllers with the same
capabilities: the EMMC2 at 0xfe34_0000, which has no card, and the one at
0xfe30_0000, on whose bus `-drive if=sd` puts the card. The runs drive
that one: it is the model that the EMMC2 of vmlab-hv's Pi 4B is compared
with. Each access and its answer is a step that the replay test of
`vmlab-hv-devices` (`src/sd/oracle.rs`) runs on our controller and card.
QEMU is a black box here (RS6).

The card's image is a raw file whose first MiB holds the byte
`(7 * i + 3) & 0xff` at offset `i`, the rest zeros, in two sizes: 64 MiB
(a standard-capacity card) and 4 GiB (a high-capacity card). QEMU picks a
random relative card address; a step `rca` records it, and the replay puts
its own address in its place.

All data moves by PIO: QEMU's capabilities on `raspi4b` have no SDMA and
no ADMA2, so its controller does no DMA.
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

SDHCI = 0xFE30_0000
GIC_PATH = "/machine/soc/gic"

# Command register flags: the response type and its checks, and data.
R48 = 2 | 1 << 3 | 1 << 4
R48_NO_CRC = 2
R48_BUSY = 3 | 1 << 3 | 1 << 4
R136 = 1 | 1 << 3
DATA = 1 << 5
ABORT = 3 << 6
TM_COUNT = 1 << 1
TM_ACMD12 = 1 << 2
TM_READ = 1 << 4
TM_MULTI = 1 << 5


def pattern(size):
    return bytes((7 * i + 3) & 0xFF for i in range(min(size, 1 << 20)))


class Host:
    """The registers of the controller, each access a recorded step."""

    def __init__(self, q):
        self.q = q
        self.rca = 0

    def read(self, offset, width=4):
        return self.q.read(SDHCI + offset, width)

    def write(self, offset, value, width=4):
        self.q.write(SDHCI + offset, value, width)

    def command(self, index, argument, flags, mode=0):
        """Argument, transfer mode and command as the generic driver
        writes them, then the status, the response and the present state."""
        self.write(0x08, argument)
        self.write(0x0C, mode, 2)
        self.write(0x0E, index << 8 | flags, 2)
        status = self.read(0x30)
        for offset in (0x10, 0x14, 0x18, 0x1C):
            self.read(offset)
        self.read(0x24)
        # Command complete and every error are cleared; the data statuses
        # stay for the data phase.
        self.write(0x30, (status & 1) | 0xFFFF_0000)
        return status

    def addressed(self):
        return self.rca << 16

    def pio_read(self, words):
        for _ in range(words):
            self.read(0x20)

    def pio_write(self, words, seed):
        for index in range(words):
            self.write(0x20, (seed + index * 0x01010101) & 0xFFFF_FFFF)

    def status(self):
        value = self.read(0x30)
        self.read(0x24)
        self.read(0x04)
        self.write(0x30, value)
        return value


def bring_up(host, high_capacity):
    q = host.q
    q.note("power and clock")
    host.write(0x29, 0x0F, 1)
    host.write(0x2C, 0x0005, 2)
    host.read(0x28)
    host.read(0x2C)
    q.note("the status enables, and the insertion of the card")
    host.write(0x34, 0xFFFF_FFFF)
    host.write(0x38, 0xFFFF_FFFF)
    host.read(0x34)
    host.read(0x38)
    host.status()
    q.note("CMD0 and CMD8")
    host.command(0, 0, 0)
    host.command(8, 0x1AA, R48)
    host.command(8, 0x2AA, R48)
    q.note("ACMD41, an inquiry, then with HCS")
    host.command(55, 0, R48)
    host.command(41, 0, R48_NO_CRC)
    host.command(55, 0, R48)
    host.command(41, 0x40FF_8000, R48_NO_CRC)
    q.note("CMD55 in ready is illegal")
    host.command(55, 0, R48)
    q.note("CMD2: the CID")
    host.command(2, 0, R136)
    q.note("CMD3: the relative address")
    host.command(3, 0, R48)
    host.rca = q.peek(SDHCI + 0x10) >> 16
    q.record({"op": "rca", "value": host.rca})
    q.note("CMD9: the CSD")
    host.command(9, host.addressed(), R136)
    q.note("CMD10: the CID again")
    host.command(10, host.addressed(), R136)
    q.note("CMD13 to another card")
    host.command(13, (host.rca ^ 0x1111) << 16, R48)
    q.note("CMD13 in stby, CMD7, CMD13 in tran")
    host.command(13, host.addressed(), R48)
    host.command(7, host.addressed(), R48_BUSY)
    host.command(13, host.addressed(), R48)
    q.note("an illegal command, reported by the next response")
    host.command(5, 0, R48_NO_CRC)
    host.command(13, host.addressed(), R48)


def observe_registers(host, high_capacity):
    q = host.q
    q.note("reset values")
    for offset in range(0, 0x100, 4):
        if offset != 0x20:
            host.read(offset)
    q.note("byte and half-word reads")
    for offset in (0x24, 0x26, 0x40, 0x42, 0xFE):
        host.read(offset, 2)
    host.read(0x41, 1)
    q.note("plain registers keep what is written")
    host.write(0x04, 0x7200)
    host.write(0x06, 3, 2)
    host.write(0x08, 0x1234_5678)
    host.write(0x28, 0x02, 1)
    host.write(0x2E, 0x0E, 1)
    host.write(0x3E, 0x0000, 2)
    host.write(0x58, 0x0012_3000)
    for offset in (0x04, 0x08, 0x28, 0x2C, 0x3C, 0x58):
        host.read(offset)
    q.note("the clock is stable when it runs")
    host.write(0x2C, 0x0001, 2)
    host.read(0x2C)
    host.write(0x2C, 0x0000, 2)
    host.read(0x2C)
    q.note("a reset of all")
    host.write(0x2F, 0x01, 1)
    for offset in (0x04, 0x08, 0x28, 0x2C, 0x30, 0x34, 0x38, 0x58):
        host.read(offset)


def observe_card(host, high_capacity):
    q = host.q
    bring_up(host, high_capacity)
    unit = 1 if high_capacity else 512
    q.note("CMD16")
    host.command(16, 512, R48)
    q.note("ACMD51: the SCR")
    host.write(0x04, 8 | 1 << 16)
    host.command(55, host.addressed(), R48)
    host.command(51, 0, R48 | DATA, TM_READ)
    host.read(0x24)
    host.pio_read(2)
    host.status()
    q.note("ACMD6: four data lines")
    host.command(55, host.addressed(), R48)
    host.command(6, 2, R48)
    q.note("CMD6: query high speed")
    host.write(0x04, 64 | 1 << 16)
    host.command(6, 0x00FF_FFF1, R48 | DATA, TM_READ)
    host.pio_read(16)
    host.status()
    q.note("CMD6: switch to high speed")
    host.write(0x04, 64 | 1 << 16)
    host.command(6, 0x80FF_FFF1, R48 | DATA, TM_READ)
    host.pio_read(16)
    host.status()
    q.note("a single block read")
    host.write(0x04, 512 | 1 << 16)
    host.command(17, 1 * unit, R48 | DATA, TM_READ)
    host.pio_read(64)
    host.read(0x24)
    host.pio_read(64)
    host.status()
    host.command(13, host.addressed(), R48)
    q.note("a read of three blocks with auto CMD12")
    host.write(0x04, 512 | 3 << 16)
    host.command(18, 4 * unit, R48 | DATA, TM_READ | TM_MULTI | TM_COUNT | TM_ACMD12)
    for _ in range(3):
        host.status()
        host.pio_read(128)
    host.status()
    host.read(0x1C)
    host.command(13, host.addressed(), R48)
    q.note("a single block write")
    host.write(0x04, 512 | 1 << 16)
    host.command(24, 8 * unit, R48 | DATA, 0)
    host.read(0x24)
    host.pio_write(128, 0x0102_0304)
    host.status()
    host.command(13, host.addressed(), R48)
    q.note("a write of two blocks with auto CMD12")
    host.write(0x04, 512 | 2 << 16)
    host.command(25, 9 * unit, R48 | DATA, TM_MULTI | TM_COUNT | TM_ACMD12)
    for block in range(2):
        host.status()
        host.pio_write(128, 0xA0B0_C0D0 + block)
    host.status()
    host.read(0x1C)
    host.command(13, host.addressed(), R48)
    q.note("the three written blocks read back")
    host.write(0x04, 512 | 3 << 16)
    host.command(18, 8 * unit, R48 | DATA, TM_READ | TM_MULTI | TM_COUNT | TM_ACMD12)
    for _ in range(3):
        host.status()
        host.pio_read(128)
    host.status()
    if not high_capacity:
        q.note("a misaligned address")
        host.write(0x04, 512 | 1 << 16)
        host.command(17, 100, R48 | DATA, TM_READ)
        host.pio_read(128)
        host.status()
        host.command(13, host.addressed(), R48)
    q.note("a command with busy while a transfer holds the data lines")
    host.write(0x04, 512 | 1 << 16)
    host.command(17, 0, R48 | DATA, TM_READ)
    host.command(7, host.addressed(), R48_BUSY)
    host.pio_read(128)
    host.status()
    q.note("deselect, and select again")
    host.command(7, 0, 0)
    host.command(13, host.addressed(), R48)
    host.command(7, host.addressed(), R48_BUSY)
    host.command(13, host.addressed(), R48)
    q.note("an open-ended read stopped by CMD12")
    host.write(0x04, 512 | 0 << 16)
    host.command(18, 0, R48 | DATA, TM_READ | TM_MULTI)
    host.pio_read(128)
    host.status()
    host.pio_read(16)
    # An abort without busy: QEMU drops a command that uses the data
    # lines (data, or a busy response) while a transfer holds them.
    host.command(12, 0, R48 | ABORT)
    host.write(0x2F, 0x06, 1)
    host.status()
    host.command(13, host.addressed(), R48)
    q.note("CMD0 goes back to idle")
    host.command(0, 0, 0)
    host.command(13, host.addressed(), R48)
    host.command(8, 0x1AA, R48)


RUNS = [
    ("registers", observe_registers, 64 << 20),
    ("sdsc", observe_card, 64 << 20),
    ("sdhc", observe_card, 4 << 30),
]


def run(args, name, observe, size):
    with tempfile.TemporaryDirectory(prefix="raspi-sd-oracle-") as directory:
        directory = Path(directory)
        image = directory / "sd.img"
        with open(image, "wb") as file:
            file.write(pattern(size))
            file.truncate(size)
        argv = [
            args.qemu, "-machine", "raspi4b,accel=qtest", "-display", "none",
            "-nodefaults", "-no-shutdown",
            "-qtest", f"unix:{directory / 'qtest'},server=on,wait=off",
            "-qtest-log", "/dev/null",
            "-qmp", f"unix:{directory / 'qmp'},server=on,wait=off",
            "-drive", f"if=sd,index=0,format=raw,file={image}",
        ]
        process = subprocess.Popen(argv, stderr=subprocess.PIPE)
        try:
            qmp = virt.Qmp(virt.connect(directory / "qmp", process))
            recorder = virt.Recorder(virt.connect(directory / "qtest", process), None, qmp)
            recorder.raw(f"irq_intercept_in {GIC_PATH}")
            result = {"configuration": name, "card_bytes": size, "intercept": "in",
                      "argv": [str(part).replace(str(directory), "$DIR") for part in argv[1:]],
                      "steps": recorder.steps}
            try:
                observe(Host(recorder), size > (2 << 30))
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
        result["runs"] = [run(args, name, observe, size) for name, observe, size in RUNS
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

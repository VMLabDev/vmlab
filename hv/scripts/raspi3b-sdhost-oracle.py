#!/usr/bin/env python3
"""Observe SDHOST, its SD card and the DMA engine of QEMU's `raspi3b`
through qtest (phase raspi RO1, card RC11).

QEMU's `raspi3b` puts the card of `-drive if=sd` on the bus that the
function selects of GPIO 48 to 53 choose: the Arasan SDHCI at reset, SDHOST
when the pins are set to ALT0, as Linux's pin control sets them for the
`sdhost` node. The script sets them first, outside the recording. Then each
access and its answer is a step that the replay test of `vmlab-hv-devices`
(`src/sd/sdhost_oracle.rs`) runs on our SDHOST, card and DMA engine:
registers of SDHOST at 0x3f20_2000, of the DMA engine at 0x3f00_7000, and
RAM, where the script writes control blocks and data and reads what the
engine wrote. Each step carries the intercepted interrupt outputs that are
high: in the two card runs SDHOST's one output (0), in the DMA run the
output of each channel (QEMU's `dma` has one per channel; its `raspi3b` ORs
11 to 14 into one GPU interrupt, as our wiring does). qtest intercepts the
outputs of one device a run, and no named input. QEMU is a black box here (RS6). The qtest plumbing is
the one of `virt-devices-oracle.py`, imported from beside this file.

Data moves by PIO through the data port and by DMA as Linux's
`sdhost-bcm2835` moves it: a read of more than one block through a channel
paced by DREQ 13 (`PERMAP` 13, `S_DREQ`), all but its last three words,
which the driver drains by PIO; a write through `D_DREQ`. QEMU's engine
does not wait on a DREQ: the driver starts the channel after the command,
when the data is there, so the two agree.

The card's image is a raw file whose first MiB holds the byte
`(7 * i + 3) & 0xff` at offset `i`, the rest zeros, in two sizes: 64 MiB
(a standard-capacity card) and 4 GiB (a high-capacity card). QEMU picks a
random relative card address; a step `rca` records it, and the replay puts
its own address in its place.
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

SDHOST = 0x3F20_2000
DMA = 0x3F00_7000
GPIO = 0x3F20_0000
SDHOST_PATH = "/machine/soc/peripherals/sdhost"
DMA_PATH = "/machine/soc/peripherals/dma"
BUS = 0xC000_0000
PORT = 0x7E20_2040

SDCMD, SDARG, SDTOUT, SDCDIV = 0x00, 0x04, 0x08, 0x0C
SDRSP0, SDHSTS, SDVDD, SDEDM, SDHCFG, SDHBCT, SDDATA, SDHBLC = (
    0x10, 0x20, 0x30, 0x34, 0x38, 0x3C, 0x40, 0x50)
NEW, FAIL, BUSYWAIT, NO_RESPONSE, LONG, WRITE, READ = (
    0x8000, 0x4000, 0x800, 0x400, 0x200, 0x80, 0x40)
BUSY_EN, BLOCK_EN, DATA_EN = 1 << 10, 1 << 8, 1 << 4
# Linux's `set_ios`: a wide internal bus and the slow card bit.
HCFG_BASE = 1 << 1 | 1 << 3

TI_INT_EN, TI_TDMODE, TI_WAIT_RESP, TI_D_INC, TI_D_DREQ = 1, 2, 8, 16, 64
TI_S_INC, TI_S_DREQ, TI_S_IGNORE = 1 << 8, 1 << 10, 1 << 11
PERMAP = 13 << 16
CS_ACTIVE, CS_END, CS_INT, CS_ABORT, CS_RESET = 1, 2, 4, 1 << 30, 1 << 31


def pattern(size):
    return bytes((7 * i + 3) & 0xFF for i in range(min(size, 1 << 20)))


class Rig:
    """SDHOST, the DMA engine and RAM, each access a recorded step."""

    def __init__(self, q):
        self.q = q
        self.rca = 0

    def r(self, offset):
        return self.q.read(SDHOST + offset)

    def w(self, offset, value):
        self.q.write(SDHOST + offset, value)

    def dr(self, offset):
        return self.q.read(DMA + offset)

    def dw(self, offset, value):
        self.q.write(DMA + offset, value)

    def ram_words(self, at, words):
        for index, word in enumerate(words):
            self.q.write(at + 4 * index, word & 0xFFFF_FFFF)

    def ram_read(self, at, count, every=1):
        for index in range(0, count, every):
            self.q.read(at + 4 * index)

    def command(self, index, argument, flags):
        """As `sdhost-bcm2835` sends a command and finishes it."""
        self.w(SDARG, argument)
        self.w(SDCMD, index | flags | NEW)
        sdcmd = self.r(SDCMD)
        status = self.r(SDHSTS)
        if sdcmd & FAIL:
            self.w(SDHSTS, 0xF8)
            self.r(SDEDM)
        elif not flags & NO_RESPONSE:
            for word in range(4 if flags & LONG else 1):
                self.r(SDRSP0 + 4 * word)
        if status & 0x400:
            self.w(SDHSTS, 0x400)
        return sdcmd

    def addressed(self):
        return self.rca << 16

    def block(self, at, words):
        self.ram_words(at, list(words) + [0, 0])

    def start(self, channel, at):
        base = channel * 0x100
        self.dw(base, CS_RESET)
        self.dw(base + 4, BUS | at)
        self.dw(base, CS_ACTIVE)

    def channel(self, channel):
        base = channel * 0x100
        for offset in (0x00, 0x04, 0x08, 0x0C, 0x10, 0x14, 0x18, 0x1C):
            self.dr(base + offset)
        self.dr(0xFE0)


def reset_as_linux(rig):
    q = rig.q
    q.note("reset values")
    for offset in (SDCMD, SDARG, SDTOUT, SDCDIV, SDRSP0, 0x14, 0x18, 0x1C, SDHSTS,
                   SDVDD, SDEDM, SDHCFG, SDHBCT, SDHBLC):
        rig.r(offset)
    q.note("the driver's reset")
    rig.w(SDVDD, 0)
    rig.w(SDCMD, 0)
    rig.w(SDARG, 0)
    rig.w(SDTOUT, 0xF0_0000)
    rig.w(SDCDIV, 0)
    rig.w(SDHSTS, 0x7F8)
    rig.w(SDHCFG, 0)
    rig.w(SDHBCT, 0)
    rig.w(SDHBLC, 0)
    edm = rig.r(SDEDM)
    edm &= ~(0x1F << 14 | 0x1F << 9)
    rig.w(SDEDM, edm | 4 << 14 | 4 << 9)
    rig.w(SDVDD, 1)
    rig.w(SDHCFG, BUSY_EN)
    rig.w(SDCDIV, 0x7FF)
    for offset in (SDEDM, SDHSTS, SDVDD, SDHCFG, SDCDIV, SDTOUT, SDARG):
        rig.r(offset)


def bring_up(rig):
    q = rig.q
    reset_as_linux(rig)
    rig.w(SDHCFG, BUSY_EN | HCFG_BASE)
    q.note("CMD0, CMD8, and CMD5, which an SD memory card does not answer")
    rig.command(0, 0, NO_RESPONSE)
    rig.command(8, 0x1AA, 0)
    rig.command(5, 0, 0)
    rig.command(5, 0, NO_RESPONSE)
    q.note("ACMD41, an inquiry, then with HCS")
    rig.command(55, 0, 0)
    rig.command(41, 0, 0)
    rig.command(55, 0, 0)
    rig.command(41, 0x40FF_8000, 0)
    q.note("CMD2: the CID")
    rig.command(2, 0, LONG)
    q.note("CMD3: the relative address")
    rig.command(3, 0, 0)
    rig.rca = q.peek(SDHOST + SDRSP0) >> 16
    q.record({"op": "rca", "value": rig.rca})
    q.note("CMD9: the CSD")
    rig.command(9, rig.addressed(), LONG)
    q.note("a long response of a short command fails")
    rig.command(13, rig.addressed(), LONG)
    q.note("CMD13, and CMD7 with busy")
    rig.command(13, rig.addressed(), 0)
    rig.w(SDARG, rig.addressed())
    rig.w(SDCMD, 7 | BUSYWAIT | NEW)
    rig.r(SDCMD)
    rig.r(SDHSTS)
    rig.r(SDRSP0)
    rig.w(SDHSTS, 0x400)
    rig.r(SDHSTS)
    rig.command(13, rig.addressed(), 0)


def pio_read(rig, words):
    for index in range(words):
        if index % 8 == 0:
            rig.r(SDEDM)
        rig.r(SDDATA)


def observe_card(rig, high_capacity):
    q = rig.q
    bring_up(rig)
    unit = 1 if high_capacity else 512
    q.note("ACMD51: the SCR by PIO")
    rig.w(SDHCFG, BUSY_EN | DATA_EN | HCFG_BASE)
    rig.w(SDHBCT, 8)
    rig.w(SDHBLC, 1)
    rig.command(55, rig.addressed(), 0)
    rig.command(51, 0, READ)
    rig.r(SDEDM)
    pio_read(rig, 2)
    rig.r(SDEDM)
    rig.w(SDHCFG, BUSY_EN | HCFG_BASE)
    q.note("ACMD6: four data lines")
    rig.command(55, rig.addressed(), 0)
    rig.command(6, 2, 0)
    rig.w(SDHCFG, BUSY_EN | HCFG_BASE | 1 << 2)
    q.note("CMD6: switch to high speed")
    rig.w(SDHCFG, BUSY_EN | DATA_EN | HCFG_BASE | 1 << 2)
    rig.w(SDHBCT, 64)
    rig.w(SDHBLC, 1)
    rig.command(6, 0x80FF_FFF1, READ)
    pio_read(rig, 16)
    rig.r(SDEDM)
    rig.w(SDHCFG, BUSY_EN | HCFG_BASE | 1 << 2)
    hcfg = BUSY_EN | HCFG_BASE | 1 << 2
    q.note("a single block read by PIO")
    rig.w(SDHCFG, hcfg | DATA_EN)
    rig.w(SDHBCT, 512)
    rig.w(SDHBLC, 1)
    rig.command(17, 1 * unit, READ)
    rig.r(SDEDM)
    pio_read(rig, 128)
    rig.r(SDEDM)
    rig.w(SDHCFG, hcfg)
    rig.r(SDHSTS)
    rig.w(SDHSTS, 0x501)
    rig.r(SDHSTS)
    rig.command(13, rig.addressed(), 0)
    q.note("a single block write by PIO")
    rig.w(SDHCFG, hcfg | DATA_EN)
    rig.w(SDHBCT, 512)
    rig.w(SDHBLC, 1)
    rig.command(24, 8 * unit, WRITE)
    rig.r(SDHSTS)
    rig.w(SDHSTS, 0x501)
    rig.w(SDHCFG, hcfg | BLOCK_EN)
    for index in range(128):
        if index % 8 == 0:
            rig.r(SDEDM)
        rig.w(SDDATA, (0x0102_0304 + index * 0x0101_0101) & 0xFFFF_FFFF)
    rig.r(SDHSTS)
    rig.w(SDHSTS, 0x701)
    rig.w(SDHCFG, hcfg)
    rig.r(SDEDM)
    rig.r(SDHSTS)
    rig.command(13, rig.addressed(), 0)
    q.note("a read of three blocks by DMA, drained, and CMD12")
    rig.w(SDHBCT, 512)
    rig.w(SDHBLC, 3)
    rig.command(18, 4 * unit, READ)
    length = 3 * 512 - 12
    rig.block(0x1000, [TI_INT_EN | TI_WAIT_RESP | TI_D_INC | TI_S_DREQ | PERMAP,
                       PORT, BUS | 0x10_0000, length, 0, 0])
    rig.start(4, 0x1000)
    rig.channel(4)
    rig.r(SDEDM)
    for _ in range(3):
        rig.r(SDEDM)
        rig.r(SDDATA)
    rig.r(SDEDM)
    rig.ram_read(0x10_0000, length // 4, 7)
    rig.dw(0x400, CS_INT | CS_END)
    rig.dr(0x400)
    rig.dr(0xFE0)
    rig.command(12, 0, BUSYWAIT)
    rig.r(SDHSTS)
    rig.command(13, rig.addressed(), 0)
    q.note("a write of two blocks by DMA, and CMD12")
    rig.ram_words(0x20_0000, [(0xA0B0_C0D0 + 0x0301_0101 * i) & 0xFFFF_FFFF
                              for i in range(256)])
    rig.w(SDHBCT, 512)
    rig.w(SDHBLC, 2)
    rig.command(25, 9 * unit, WRITE)
    rig.block(0x1040, [TI_INT_EN | TI_WAIT_RESP | TI_S_INC | TI_D_DREQ | PERMAP,
                       BUS | 0x20_0000, PORT, 1024, 0, 0])
    rig.start(4, 0x1040)
    rig.channel(4)
    rig.r(SDEDM)
    rig.dw(0x400, CS_INT | CS_END)
    rig.command(12, 0, BUSYWAIT)
    rig.r(SDHSTS)
    rig.command(13, rig.addressed(), 0)
    q.note("the three written blocks read back by DMA")
    rig.w(SDHBCT, 512)
    rig.w(SDHBLC, 3)
    rig.command(18, 8 * unit, READ)
    rig.block(0x1080, [TI_INT_EN | TI_WAIT_RESP | TI_D_INC | TI_S_DREQ | PERMAP,
                       PORT, BUS | 0x30_0000, length, 0, 0])
    rig.start(4, 0x1080)
    rig.channel(4)
    for _ in range(3):
        rig.r(SDEDM)
        rig.r(SDDATA)
    rig.ram_read(0x30_0000, length // 4)
    rig.dw(0x400, CS_INT | CS_END)
    rig.command(12, 0, BUSYWAIT)
    rig.command(13, rig.addressed(), 0)
    q.note("deselect, and CMD0 goes back to idle")
    rig.command(7, 0, NO_RESPONSE)
    rig.command(13, rig.addressed(), 0)
    rig.command(0, 0, NO_RESPONSE)
    rig.command(13, rig.addressed(), 0)
    rig.command(8, 0x1AA, 0)


def observe_dma(rig, _high_capacity):
    q = rig.q
    q.note("reset values")
    for channel in range(15):
        base = channel * 0x100
        for offset in (0x00, 0x04, 0x08, 0x0C, 0x10, 0x14, 0x18, 0x1C):
            rig.dr(base + offset)
    rig.dr(0xFE0)
    rig.dr(0xFF0)
    q.note("the enable register keeps what is written")
    rig.dw(0xFF0, 0x7F35)
    rig.dr(0xFF0)
    q.note("a copy on channel 0 that interrupts")
    rig.ram_words(0x8000, [0x1111_0000 + i for i in range(16)])
    rig.block(0x1000, [TI_INT_EN | TI_S_INC | TI_D_INC, BUS | 0x8000, BUS | 0x9000, 64, 0, 0])
    rig.start(0, 0x1000)
    rig.channel(0)
    rig.ram_read(0x9000, 16)
    q.note("INT and END clear when 1 is written")
    rig.dw(0x000, CS_INT)
    rig.dr(0x000)
    rig.dr(0xFE0)
    rig.dw(0x000, CS_END)
    rig.dr(0x000)
    q.note("a chain of two blocks on channel 5, interrupting at its end")
    rig.block(0x1020, [TI_S_INC | TI_D_INC, BUS | 0x8000, BUS | 0xA000, 16, 0,
                       BUS | 0x1040])
    rig.block(0x1040, [TI_INT_EN | TI_S_INC | TI_D_INC, BUS | 0x8020, BUS | 0xA010, 16, 0, 0])
    rig.start(5, 0x1020)
    rig.channel(5)
    rig.ram_read(0xA000, 8)
    rig.dw(0x500, CS_INT | CS_END)
    q.note("a 2D copy on channel 2: two rows of 8 bytes, strides of 8")
    rig.block(0x1060, [TI_TDMODE | TI_S_INC | TI_D_INC, BUS | 0x8000, BUS | 0xB000,
                       1 << 16 | 8, 8 << 16 | 8, 0])
    rig.start(2, 0x1060)
    rig.channel(2)
    rig.ram_read(0xB000, 8)
    q.note("a fill from an ignored source on channel 12, on the shared line")
    rig.ram_words(0xC000, [0xFFFF_FFFF] * 8)
    rig.block(0x1080, [TI_INT_EN | TI_S_IGNORE | TI_D_INC, 0, BUS | 0xC000, 32, 0, 0])
    rig.start(12, 0x1080)
    rig.channel(12)
    rig.ram_read(0xC000, 8)
    q.note("channel 14 interrupts on the shared line too")
    rig.block(0x10A0, [TI_INT_EN | TI_S_INC | TI_D_INC, BUS | 0x8000, BUS | 0xD000, 4, 0, 0])
    rig.start(14, 0x10A0)
    rig.dr(0xFE0)
    rig.dw(0xC00, CS_INT)
    rig.dr(0xFE0)
    rig.dw(0xE00, CS_INT)
    rig.dr(0xFE0)
    q.note("a reset clears a channel")
    rig.dw(0x000, CS_RESET)
    rig.dw(0x500, CS_RESET)
    rig.channel(0)
    rig.channel(5)
    q.note("an abort of an idle channel")
    rig.dw(0x300, CS_ABORT | CS_ACTIVE)
    rig.dr(0x300)
    rig.dr(0x304)


RUNS = [
    ("sdsc", observe_card, 64 << 20, SDHOST_PATH),
    ("sdhc", observe_card, 4 << 30, SDHOST_PATH),
    ("dma", observe_dma, 64 << 20, DMA_PATH),
]


def run(args, name, observe, size, outputs):
    with tempfile.TemporaryDirectory(prefix="raspi3b-sdhost-oracle-") as directory:
        directory = Path(directory)
        image = directory / "sd.img"
        with open(image, "wb") as file:
            file.write(pattern(size))
            file.truncate(size)
        argv = [
            args.qemu, "-machine", "raspi3b,accel=qtest", "-display", "none",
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
            # The card to SDHOST: GPIO 48 to 53 to ALT0, outside the record.
            recorder.raw(f"writel {GPIO + 0x10:#x} {(4 << 24) | (4 << 27):#x}")
            recorder.raw(f"writel {GPIO + 0x14:#x} {0x924:#x}")
            recorder.raw(f"irq_intercept_out {outputs} sysbus-irq")
            result = {"configuration": name, "card_bytes": size,
                      "intercept": f"out {outputs} sysbus-irq",
                      "argv": [str(part).replace(str(directory), "$DIR") for part in argv[1:]],
                      "steps": recorder.steps}
            try:
                observe(Rig(recorder), size > (2 << 30))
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
        result["runs"] = [run(args, name, observe, size, outputs)
                          for name, observe, size, outputs in RUNS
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

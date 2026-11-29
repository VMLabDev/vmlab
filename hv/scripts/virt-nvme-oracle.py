#!/usr/bin/env python3
"""Observe QEMU's `nvme` PCI function on the aarch64 `virt` machine through qtest.

QEMU runs with accel=qtest, so no firmware and no guest executes: every
configuration access, register access and queue entry below is the script's
own, starting from QEMU's power-on state. Each access and its result is
recorded as a step, so the NVMe model of vmlab-hv (card Z10 of the asahi
design) can replay the same sequence and compare every register read, every
completion entry, every byte the controller wrote into guest memory, and the
level of the function's INTx line. This is black-box observation only (W8 of
the asahi design: the NVM Express base specification 1.4 and the PCI local
bus specification): no QEMU source is read.

An MSI-X message is pointed at guest RAM, so QEMU stores its data word there
and a memory read observes it. The machine has 64 MiB and runs for a few
seconds. The disk is a 4 MiB raw image whose every 512-byte block starts
with its LBA (`block_byte`).
"""

import argparse
import datetime
import json
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time

RAM = 0x4000_0000
# `highmem=off`: the ECAM of the PCI host is the low one, buses 0 to 15.
ECAM = 0x3F00_0000
SLOT = 1
FUNCTION = ECAM + (SLOT << 15)
# The 32-bit memory window of the host, where the script places the BARs.
MMIO = 0x1000_0000
# The GIC input of INTA of slot 1: the four INTx lines of the host are the
# SPIs 3 to 6, swizzled by the slot.
INTX = 3 + (SLOT + 0) % 4

# Guest RAM, as the script lays it out.
ASQ = RAM + 0x10_0000
ACQ = RAM + 0x11_0000
IOSQ1 = RAM + 0x12_0000
IOCQ1 = RAM + 0x13_0000
IOSQ2 = RAM + 0x14_0000
IOCQ2 = RAM + 0x15_0000
DATA = RAM + 0x20_0000
PRPS = RAM + 0x30_0000
MSI = RAM + 0x31_0000
DISK_BYTES = 4 << 20
QUEUE = 16


def block_byte(offset):
    """The test image: each block starts with its LBA, then a pattern."""
    lba, index = divmod(offset, 512)
    if index < 4:
        return (lba >> (8 * index)) & 0xFF
    return (index * 7 + lba * 13) & 0xFF


def connect(path, process, timeout=10):
    deadline = time.monotonic() + timeout
    while True:
        stream = socket.socket(socket.AF_UNIX)
        try:
            stream.connect(str(path))
            return stream
        except (FileNotFoundError, ConnectionRefusedError):
            stream.close()
        if process.poll() is not None:
            raise RuntimeError(f"QEMU exited before binding {path}")
        if time.monotonic() >= deadline:
            raise TimeoutError(f"waiting for {path}")
        time.sleep(0.01)


class Qmp:
    def __init__(self, stream):
        self.stream = stream
        self.reader = stream.makefile("rb")
        json.loads(self.reader.readline())
        self.command("qmp_capabilities")

    def command(self, name, **arguments):
        message = {"execute": name}
        if arguments:
            message["arguments"] = arguments
        self.stream.sendall(json.dumps(message).encode() + b"\n")
        while True:
            reply = json.loads(self.reader.readline())
            if "event" in reply:
                continue
            if "error" in reply:
                raise RuntimeError(f"QMP {name}: {reply['error']}")
            return reply["return"]


def gic_path(qmp):
    """The QOM path of the interrupt controller, whose inputs carry INTx."""
    for index in range(64):
        path = f"/machine/unattached/device[{index}]"
        try:
            kind = qmp.command("qom-get", path=path, property="type")
        except RuntimeError:
            continue
        if kind.startswith("arm-gic"):
            return path
    raise RuntimeError("no interrupt controller among the unattached devices")


class Recorder:
    """A qtest connection that records every access as a replayable step."""

    def __init__(self, stream):
        self.stream = stream
        self.stream.settimeout(10)
        self.reader = stream.makefile("rb")
        self.irq = {}
        self.steps = []
        self.bar0 = None
        self.tails = {}
        self.heads = {}
        self.phases = {}
        self.queues = {}
        self.command_id = 0x100

    # ---- qtest ---------------------------------------------------------

    def raw(self, command):
        self.stream.sendall(command.encode("ascii") + b"\n")
        while True:
            line = self.reader.readline()
            if not line:
                raise RuntimeError("qtest connection closed")
            response = line.decode("ascii").strip().split()
            if response and response[0] == "IRQ":
                self.irq[int(response[2])] = response[1] == "raise"
                continue
            if not response or response[0] != "OK":
                raise RuntimeError(f"qtest {command!r}: {line!r}")
            return response[1:]

    def load(self, address, width):
        suffix = {1: "b", 2: "w", 4: "l", 8: "q"}[width]
        return int(self.raw(f"read{suffix} {address:#x}")[0], 0)

    def store(self, address, value, width):
        suffix = {1: "b", 2: "w", 4: "l", 8: "q"}[width]
        self.raw(f"write{suffix} {address:#x} {value:#x}")

    def memory(self, address, length):
        return bytes.fromhex(self.raw(f"read {address:#x} {length:#x}")[0][2:])

    def record(self, step):
        # Every GIC input that is high: INTx is `INTX`, and nothing else may be.
        step["irq"] = sorted(line for line, high in self.irq.items() if high)
        self.steps.append(step)
        return step

    def note(self, text):
        self.steps.append({"op": "note", "text": text})

    # ---- recorded steps ------------------------------------------------

    def cfg_read(self, offset, width=4):
        value = self.load(FUNCTION + offset, width)
        self.record({"op": "cfg_read", "offset": offset, "width": width, "value": value})
        return value

    def cfg_write(self, offset, value, width=4):
        self.store(FUNCTION + offset, value, width)
        self.record({"op": "cfg_write", "offset": offset, "width": width, "value": value})

    def bar_read(self, offset, width=4):
        value = self.load(self.bar0 + offset, width)
        self.record({"op": "bar_read", "offset": offset, "width": width, "value": value})
        return value

    def bar_write(self, offset, value, width=4):
        self.store(self.bar0 + offset, value, width)
        self.record({"op": "bar_write", "offset": offset, "width": width, "value": value})

    def put(self, address, data):
        """Guest RAM the script fills; the replay writes the same bytes."""
        for start in range(0, len(data), 4096):
            chunk = data[start:start + 4096]
            self.raw(f"write {address + start:#x} {len(chunk):#x} 0x{chunk.hex()}")
        self.steps.append({"op": "put", "address": address, "hex": data.hex()})

    def get(self, address, length):
        data = self.memory(address, length)
        self.record({"op": "get", "address": address, "hex": data.hex()})
        return data

    # ---- the queues ----------------------------------------------------

    def queue(self, qid, sq, cq):
        self.queues[qid] = (sq, cq)
        self.tails[qid] = 0
        self.heads[qid] = 0
        self.phases[qid] = 1

    def submit(self, qid, opcode, nsid=0, cdw=(), prp1=0, prp2=0, wait=True):
        """Put one command on submission queue `qid`, ring its doorbell, and
        (with `wait`) wait for its completion, record it and acknowledge it."""
        sq, _ = self.queues[qid]
        self.command_id += 1
        entry = bytearray(64)
        entry[0] = opcode
        entry[2:4] = self.command_id.to_bytes(2, "little")
        entry[4:8] = nsid.to_bytes(4, "little")
        entry[24:32] = prp1.to_bytes(8, "little")
        entry[32:40] = prp2.to_bytes(8, "little")
        for index, value in enumerate(cdw):
            entry[40 + 4 * index:44 + 4 * index] = value.to_bytes(4, "little")
        self.put(sq + self.tails[qid] * 64, bytes(entry))
        self.tails[qid] = (self.tails[qid] + 1) % QUEUE
        self.bar_write(0x1000 + 8 * qid, self.tails[qid])
        if wait:
            return self.complete(qid)
        return None

    def settle(self, qid):
        """Wait, unrecorded, until the next completion entry of `qid` has
        its phase tag."""
        _, cq = self.queues[qid]
        address = cq + self.heads[qid] * 16 + 12
        deadline = time.monotonic() + 5
        while (self.load(address, 4) >> 16) & 1 != self.phases[qid]:
            if time.monotonic() >= deadline:
                raise TimeoutError(f"no completion on queue {qid}")
            self.raw("clock_step 100000")
        # A level the completion raises arrives with the next answer.
        self.load(address, 4)

    def complete(self, qid, acknowledge=True):
        self.settle(qid)
        _, cq = self.queues[qid]
        entry = self.get(cq + self.heads[qid] * 16, 16)
        self.heads[qid] += 1
        if self.heads[qid] == QUEUE:
            self.heads[qid] = 0
            self.phases[qid] ^= 1
        if acknowledge:
            self.bar_write(0x1004 + 8 * qid, self.heads[qid])
        return int.from_bytes(entry[14:16], "little") >> 1

    def ready(self, expected):
        """Wait, unrecorded, until CSTS.RDY is `expected`, then record it."""
        deadline = time.monotonic() + 5
        while self.load(self.bar0 + 0x1C, 4) & 1 != expected:
            if time.monotonic() >= deadline:
                raise TimeoutError("CSTS.RDY")
            self.raw("clock_step 100000")
        self.bar_read(0x1C)


# ---- the observation -------------------------------------------------------


def capabilities(q):
    """Walk the capability list; return {id: offset}."""
    found = {}
    pointer = q.cfg_read(0x34, 1) & 0xFC
    while pointer:
        header = q.cfg_read(pointer, 2)
        found[header & 0xFF] = pointer
        pointer = (header >> 8) & 0xFC
    return found


def observe(q):
    q.note("configuration space at power-on")
    for offset in range(0, 0x100, 4):
        q.cfg_read(offset)
    for offset in range(0x100, 0x140, 4):
        q.cfg_read(offset)
    caps = capabilities(q)

    q.note("BAR sizing")
    for offset in (0x10, 0x14, 0x18, 0x1C, 0x20, 0x24, 0x30):
        q.cfg_write(offset, 0xFFFFFFFF)
        q.cfg_read(offset)
        q.cfg_write(offset, 0)
        q.cfg_read(offset)

    q.note("write masks of the header and the capabilities")
    for offset, width in ((0x04, 2), (0x06, 2), (0x0C, 1), (0x0D, 1), (0x3C, 1), (0x3D, 1)):
        q.cfg_write(offset, (1 << (8 * width)) - 1, width)
        q.cfg_read(offset, width)
    q.cfg_write(0x04, 0, 2)
    q.cfg_write(0x3C, 0, 1)
    for cap, offset in sorted(caps.items()):
        for delta in range(0, 0x10 if cap != 0x10 else 0x3C, 4):
            q.cfg_read(offset + delta)
    if 0x11 in caps:
        q.cfg_write(caps[0x11] + 2, 0xFFFF, 2)
        q.cfg_read(caps[0x11] + 2, 2)
        q.cfg_write(caps[0x11] + 2, 0, 2)
        q.cfg_read(caps[0x11] + 2, 2)
    if 0x01 in caps:
        q.cfg_write(caps[0x01] + 4, 0xFFFF, 2)
        q.cfg_read(caps[0x01] + 4, 2)
        q.cfg_write(caps[0x01] + 4, 0, 2)
        q.cfg_read(caps[0x01] + 4, 2)
    if 0x10 in caps:
        for delta in (0x08, 0x10, 0x28, 0x30):
            q.cfg_write(caps[0x10] + delta, 0xFFFF, 2)
            q.cfg_read(caps[0x10] + delta, 2)
            q.cfg_write(caps[0x10] + delta, 0, 2)
            q.cfg_read(caps[0x10] + delta, 2)

    q.note("the BARs placed, memory decode and bus mastering on")
    q.cfg_write(0x10, MMIO)
    q.cfg_write(0x14, 0)
    q.bar0 = MMIO
    msix = caps.get(0x11)
    table_bar = None
    if msix is not None:
        table_bar = q.cfg_read(msix + 4) & 7
        if table_bar not in (0, 1):
            q.cfg_write(0x10 + 4 * table_bar, MMIO + 0x10_0000)
            q.cfg_write(0x14 + 4 * table_bar, 0)
    q.cfg_write(0x04, 0x0006, 2)
    for offset in (0x04, 0x10, 0x14, 0x18, 0x1C, 0x20, 0x24):
        q.cfg_read(offset)

    q.note("controller registers at power-on")
    for offset in range(0, 0x60, 4):
        q.bar_read(offset)
    for offset in range(0xE00, 0xE20, 4):
        q.bar_read(offset)
    for offset in (0x1000, 0x1004, 0x1008):
        q.bar_read(offset)
    q.bar_read(0x00, 8)
    q.bar_read(0x28, 8)
    q.bar_read(0x00, 2)
    q.bar_read(0x02, 2)

    q.note("write masks with the controller disabled")
    for offset in (0x24, 0x28, 0x2C, 0x30, 0x34, 0x14):
        q.bar_write(offset, 0xFFFFFFFE)
        q.bar_read(offset)
        q.bar_write(offset, 0)
        q.bar_read(offset)
    q.bar_write(0x0C, 0xFFFFFFFF)
    q.bar_read(0x0C)
    q.bar_read(0x10)
    q.bar_write(0x10, 0xFFFFFFFF)
    q.bar_read(0x0C)
    q.bar_read(0x10)
    q.bar_write(0x28, 0x1234_5678_9ABC_D000, 8)
    q.bar_read(0x28)
    q.bar_read(0x2C)
    q.bar_read(0x28, 8)
    q.bar_write(0x28, 0, 8)

    q.note("enable with a 16-entry admin queue pair")
    q.queue(0, ASQ, ACQ)
    q.bar_write(0x24, (QUEUE - 1) << 16 | (QUEUE - 1))
    q.bar_write(0x28, ASQ)
    q.bar_write(0x2C, 0)
    q.bar_write(0x30, ACQ)
    q.bar_write(0x34, 0)
    q.bar_write(0x14, 0x0046_0001)
    q.ready(1)
    q.bar_read(0x14)
    q.bar_read(0x24)
    q.bar_read(0x28, 8)

    q.note("identify the controller")
    q.put(DATA, bytes(4096))
    q.submit(0, 0x06, cdw=(1,), prp1=DATA)
    q.get(DATA, 4096)
    q.note("identify namespace 1")
    q.submit(0, 0x06, nsid=1, cdw=(0,), prp1=DATA)
    q.get(DATA, 4096)
    q.note("the active namespace list")
    q.submit(0, 0x06, cdw=(2,), prp1=DATA)
    q.get(DATA, 4096)
    q.note("the namespace identification descriptors of namespace 1")
    q.put(DATA, bytes(4096))
    q.submit(0, 0x06, nsid=1, cdw=(3,), prp1=DATA)
    q.get(DATA, 4096)
    q.note("identify an inactive and an invalid namespace")
    q.submit(0, 0x06, nsid=2, cdw=(0,), prp1=DATA)
    q.submit(0, 0x06, nsid=0xFFFF_FFFE, cdw=(0,), prp1=DATA)
    q.submit(0, 0x06, nsid=0, cdw=(0,), prp1=DATA)

    q.note("get features")
    for fid in (0x01, 0x02, 0x04, 0x05, 0x06, 0x07, 0x08, 0x0A, 0x0B):
        q.submit(0, 0x0A, cdw=(fid,))
    q.submit(0, 0x0A, cdw=(0x09, 0))
    q.submit(0, 0x0A, cdw=(0x0C,))
    q.note("set features: the number of queues, then the write cache")
    q.submit(0, 0x09, cdw=(0x07, 3 << 16 | 3))
    q.submit(0, 0x0A, cdw=(0x07,))
    q.submit(0, 0x09, cdw=(0x06, 0))
    q.submit(0, 0x0A, cdw=(0x06,))
    q.submit(0, 0x09, cdw=(0x06, 1))
    q.submit(0, 0x0A, cdw=(0x06,))
    q.submit(0, 0x09, cdw=(0x0B, 0x100))
    q.submit(0, 0x0A, cdw=(0x0B,))
    q.submit(0, 0x09, cdw=(0x7F, 0))

    q.note("get log page: the error log, the firmware slots, the effects")
    q.put(DATA, bytes(4096))
    q.submit(0, 0x02, nsid=0xFFFF_FFFF, cdw=(0x01 | (64 // 4 - 1) << 16,), prp1=DATA)
    q.get(DATA, 64)
    q.submit(0, 0x02, nsid=0xFFFF_FFFF, cdw=(0x03 | (512 // 4 - 1) << 16,), prp1=DATA)
    q.get(DATA, 512)
    q.submit(0, 0x02, nsid=0xFFFF_FFFF, cdw=(0x05 | (4096 // 4 - 1) << 16,), prp1=DATA)
    q.get(DATA, 4096)
    q.submit(0, 0x02, nsid=0xFFFF_FFFF, cdw=(0x7E | (64 // 4 - 1) << 16,), prp1=DATA)

    q.note("an unknown admin opcode")
    q.submit(0, 0xFF)
    q.submit(0, 0xC0)

    q.note("INTx masked by INTMS and unmasked by INTMC")
    q.bar_write(0x0C, 1)
    q.bar_read(0x0C)
    q.submit(0, 0x0A, cdw=(0x07,), wait=False)
    q.settle(0)
    q.bar_read(0x1C)
    q.bar_write(0x10, 1)
    q.bar_read(0x0C)
    q.complete(0, acknowledge=False)
    q.bar_write(0x1004, q.heads[0])
    q.bar_read(0x1C)

    q.note("INTx held back by the interrupt disable bit of the command register")
    q.cfg_write(0x04, 0x0406, 2)
    q.submit(0, 0x0A, cdw=(0x07,), wait=False)
    q.settle(0)
    q.cfg_read(0x04)
    q.cfg_write(0x04, 0x0006, 2)
    q.cfg_read(0x04)
    q.complete(0)
    q.cfg_read(0x04)

    q.note("create I/O queue pair 1 on vector 0")
    q.queue(1, IOSQ1, IOCQ1)
    q.submit(0, 0x05, cdw=(1 | (QUEUE - 1) << 16, 0b11), prp1=IOCQ1)
    q.submit(0, 0x01, cdw=(1 | (QUEUE - 1) << 16, 1 << 16 | 1), prp1=IOSQ1)
    q.note("queue creation errors")
    q.submit(0, 0x01, cdw=(2 | (QUEUE - 1) << 16, 5 << 16 | 1), prp1=IOSQ2)
    q.submit(0, 0x05, cdw=(0 | (QUEUE - 1) << 16, 0b11), prp1=IOCQ2)
    q.submit(0, 0x05, cdw=(65 | (QUEUE - 1) << 16, 0b11), prp1=IOCQ2)
    q.submit(0, 0x05, cdw=(1 | (QUEUE - 1) << 16, 0b11), prp1=IOCQ2)
    q.submit(0, 0x05, cdw=(2 | 0xFFFF << 16, 0b11), prp1=IOCQ2)
    q.submit(0, 0x05, cdw=(2 | (QUEUE - 1) << 16, 0b10), prp1=IOCQ2)
    q.submit(0, 0x01, cdw=(2 | (QUEUE - 1) << 16, 1 << 16 | 0), prp1=IOSQ2)
    q.submit(0, 0x01, cdw=(2 | (QUEUE - 1) << 16, 1 << 16 | 1), prp1=IOSQ2)
    q.submit(0, 0x00, cdw=(2,))
    q.submit(0, 0x04, cdw=(1,))

    q.note("read and write")
    q.put(DATA, bytes(4 * 4096))
    q.submit(1, 0x02, nsid=1, cdw=(2, 0, 7), prp1=DATA)
    q.get(DATA, 4096)
    pattern = bytes((i * 31 + 5) & 0xFF for i in range(4 * 4096))
    q.put(DATA, pattern[:4096])
    q.submit(1, 0x01, nsid=1, cdw=(16, 0, 7), prp1=DATA)
    q.put(DATA, bytes(4096))
    q.submit(1, 0x02, nsid=1, cdw=(14, 0, 11), prp1=DATA, prp2=DATA + 0x1000)
    q.get(DATA, 2 * 4096)
    q.note("a transfer at an offset in its first page, over a PRP list")
    q.put(DATA, pattern)
    q.put(PRPS, b"".join((DATA + 0x1000 * page).to_bytes(8, "little") for page in (1, 2, 3)))
    q.submit(1, 0x01, nsid=1, cdw=(100, 0, 22), prp1=DATA + 0x400, prp2=PRPS)
    q.put(DATA, bytes(4 * 4096))
    q.submit(1, 0x02, nsid=1, cdw=(99, 0, 24), prp1=DATA + 0x200, prp2=PRPS)
    q.get(DATA, 4 * 4096)
    q.note("flush, write zeroes, and the errors of an NVM command")
    q.submit(1, 0x00, nsid=1)
    q.submit(1, 0x00, nsid=0xFFFF_FFFF)
    q.submit(1, 0x08, nsid=1, cdw=(16, 0, 1))
    q.submit(1, 0x02, nsid=1, cdw=(15, 0, 3), prp1=DATA)
    q.get(DATA, 2048)
    last = DISK_BYTES // 512
    q.submit(1, 0x02, nsid=1, cdw=(last - 1, 0, 1), prp1=DATA)
    q.submit(1, 0x02, nsid=1, cdw=(last, 0, 0), prp1=DATA)
    q.submit(1, 0x02, nsid=2, cdw=(0, 0, 0), prp1=DATA)
    q.submit(1, 0x02, nsid=0, cdw=(0, 0, 0), prp1=DATA)
    q.submit(1, 0x7F, nsid=1)
    q.note("a transfer one block longer than MDTS allows")
    q.submit(1, 0x02, nsid=1, cdw=(0, 0, 1024), prp1=DATA, prp2=PRPS)

    q.note("the completion queue wraps")
    for _ in range(QUEUE + 4):
        q.submit(1, 0x00, nsid=1)

    q.note("two commands in one doorbell write")
    sq, _ = q.queues[1]
    for nlb in (0, 1):
        q.command_id += 1
        entry = bytearray(64)
        entry[0] = 0x02
        entry[2:4] = q.command_id.to_bytes(2, "little")
        entry[4:8] = (1).to_bytes(4, "little")
        entry[24:32] = (DATA + nlb * 0x1000).to_bytes(8, "little")
        entry[40:44] = (200 + nlb).to_bytes(4, "little")
        entry[48:52] = nlb.to_bytes(4, "little")
        q.put(sq + q.tails[1] * 64, bytes(entry))
        q.tails[1] = (q.tails[1] + 1) % QUEUE
    q.bar_write(0x1008, q.tails[1])
    q.complete(1, acknowledge=False)
    q.complete(1)
    q.get(DATA, 512)
    q.get(DATA + 0x1000, 1024)

    if msix is not None:
        q.note("MSI-X: the table, a queue pair on vector 1, a masked vector")
        table = q.cfg_read(msix + 4)
        pba = q.cfg_read(msix + 8)
        table_base = (MMIO if table & 7 in (0, 1) else MMIO + 0x10_0000) + (table & ~7)
        pba_base = (MMIO if pba & 7 in (0, 1) else MMIO + 0x10_0000) + (pba & ~7)
        q.steps.append({"op": "msix", "table": table_base - MMIO, "pba": pba_base - MMIO})
        q.cfg_write(msix + 2, 0x8000, 2)
        q.cfg_read(msix + 2, 2)
        for vector in (0, 1):
            entry = table_base + 16 * vector - MMIO
            q.bar_write(entry, MSI + 16 * vector)
            q.bar_write(entry + 4, 0)
            q.bar_write(entry + 8, 0x40 + vector)
            q.bar_write(entry + 12, 0)
        for offset in range(table_base - MMIO, table_base - MMIO + 0x30, 4):
            q.bar_read(offset)
        q.bar_read(pba_base - MMIO)
        q.put(MSI, bytes(64))
        q.submit(0, 0x0A, cdw=(0x07,))
        q.get(MSI, 64)
        q.queue(2, IOSQ2, IOCQ2)
        q.submit(0, 0x05, cdw=(2 | (QUEUE - 1) << 16, 1 << 16 | 0b11), prp1=IOCQ2)
        q.submit(0, 0x01, cdw=(2 | (QUEUE - 1) << 16, 2 << 16 | 1), prp1=IOSQ2)
        q.submit(2, 0x02, nsid=1, cdw=(7, 0, 0), prp1=DATA)
        q.get(MSI, 64)
        q.get(DATA, 512)
        q.put(MSI, bytes(64))
        entry = table_base + 16 - MMIO
        q.bar_write(entry + 12, 1)
        q.submit(2, 0x00, nsid=1)
        q.get(MSI, 64)
        q.bar_read(pba_base - MMIO)
        q.bar_write(entry + 12, 0)
        q.bar_read(pba_base - MMIO)
        q.get(MSI, 64)
        q.note("MSI-X function mask")
        q.put(MSI, bytes(64))
        q.cfg_write(msix + 2, 0xC000, 2)
        q.submit(2, 0x00, nsid=1)
        q.get(MSI, 64)
        q.bar_read(pba_base - MMIO)
        q.cfg_write(msix + 2, 0x8000, 2)
        q.bar_read(pba_base - MMIO)
        q.get(MSI, 64)
        q.note("delete queue pair 2")
        q.submit(0, 0x00, cdw=(2,))
        q.submit(0, 0x04, cdw=(2,))
        q.cfg_write(msix + 2, 0, 2)

    q.note("delete queue pair 1: the completion queue first is an error")
    q.submit(0, 0x04, cdw=(1,))
    q.submit(0, 0x00, cdw=(1,))
    q.submit(0, 0x00, cdw=(1,))
    q.submit(0, 0x04, cdw=(1,))
    q.submit(0, 0x04, cdw=(0,))

    q.note("a normal shutdown, then a disable")
    q.bar_write(0x14, 0x0046_4001)
    deadline = time.monotonic() + 5
    while q.load(q.bar0 + 0x1C, 4) & 0xC != 0x8:
        if time.monotonic() >= deadline:
            raise TimeoutError("CSTS.SHST")
        q.raw("clock_step 100000")
    q.bar_read(0x1C)
    q.bar_read(0x14)
    q.bar_write(0x14, 0x0046_0000)
    q.ready(0)
    for offset in (0x0C, 0x14, 0x1C, 0x24, 0x28, 0x2C, 0x30, 0x34):
        q.bar_read(offset)

    q.note("enable again: the admin queues start from entry 0")
    q.queue(0, ASQ, ACQ)
    q.put(ACQ, bytes(QUEUE * 16))
    q.bar_write(0x24, (QUEUE - 1) << 16 | (QUEUE - 1))
    q.bar_write(0x28, ASQ)
    q.bar_write(0x30, ACQ)
    q.bar_write(0x14, 0x0046_0001)
    q.ready(1)
    q.submit(0, 0x0A, cdw=(0x07,))
    q.submit(0, 0x0A, cdw=(0x06,))

    q.note("enable with an invalid entry size fails the controller")
    q.bar_write(0x14, 0x0046_0000)
    q.ready(0)
    q.bar_write(0x14, 0x0000_0001)
    time.sleep(0.05)
    q.raw("clock_step 1000000")
    q.bar_read(0x1C)
    q.bar_read(0x14)
    q.bar_write(0x14, 0)
    q.bar_read(0x1C)


def run(args):
    with tempfile.TemporaryDirectory(prefix="nvme-oracle-") as directory:
        directory = Path(directory)
        disk = directory / "disk.raw"
        disk.write_bytes(bytes(block_byte(offset) for offset in range(DISK_BYTES)))
        argv = [
            args.qemu, "-machine", "virt,accel=qtest,highmem=off",
            "-cpu", "cortex-a53", "-m", "64", "-display", "none", "-nodefaults",
            "-drive", f"if=none,id=disk,format=raw,file={disk}",
            "-device", f"nvme,drive=disk,serial=vmlab-nvme-0,bus=pcie.0,addr={SLOT}.0",
            "-qtest", f"unix:{directory / 'qtest'},server=on,wait=off",
            "-qtest-log", "/dev/null",
            "-qmp", f"unix:{directory / 'qmp'},server=on,wait=off",
        ]
        process = subprocess.Popen(argv, stderr=subprocess.PIPE)
        try:
            qmp = Qmp(connect(directory / "qmp", process))
            recorder = Recorder(connect(directory / "qtest", process))
            path = gic_path(qmp)
            recorder.raw(f"irq_intercept_in {path}")
            result = {"configuration": "nvme", "gic": path, "intx_input": INTX,
                      "disk_bytes": DISK_BYTES,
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
                print(f"QEMU said: {stderr}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--qemu", default="qemu-system-aarch64")
    args = parser.parse_args()

    def interrupted(number, _frame):
        raise RuntimeError(f"oracle interrupted by signal {number}")

    signal.signal(signal.SIGTERM, interrupted)
    result = {"captured_utc": datetime.datetime.now(datetime.timezone.utc).isoformat()}
    error = None
    try:
        result["qemu_version"] = subprocess.check_output(
            [args.qemu, "--version"], text=True).strip().splitlines()[0]
        result["runs"] = [run(args)]
        if "error" in result["runs"][0]:
            raise RuntimeError(result["runs"][0]["error"])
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

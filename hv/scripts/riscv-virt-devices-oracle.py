#!/usr/bin/env python3
"""Observe the devices of QEMU's riscv64 `virt` machine through qtest.

The devices are the SiFive PLIC, the CLINT (the ACLINT's software
interrupts and machine timer), the goldfish RTC, the SiFive test device,
the 16550 over MMIO and the eight empty virtio-mmio slots (phase 3b,
DESIGN.md V2 and O4, card C6). No firmware and no guest instruction runs:
every register access below is the script's own, from QEMU's power-on
state. Each access and its result is a step, so a device model replays the
same sequence and compares every read, every interrupt level and every byte
of serial output. This is black-box observation (L10): no QEMU source is
read.

Two kinds of run:

- `accel=qtest`, where `clock_step` moves the virtual clock: the UART, the
  RTC, the test device and the virtio-mmio slots. The PLIC is there, but
  with an M-mode context only, and the CLINT is not.
- `accel=tcg` with the vCPUs stopped (`-S`, `-bios none`): the PLIC with
  the contexts of a real boot (`MS,MS` for two harts) and the CLINT. The
  virtual clock stands still while the machine is stopped, so `mtime` moves
  only when it is written.

qtest intercepts the interrupt lines of one device per run.
"""

import argparse
import datetime
import json
from pathlib import Path
import select
import signal
import socket
import subprocess
import tempfile
import time

PLIC = 0x0C00_0000
CLINT = 0x0200_0000
MTIMER = CLINT + 0x4000
MTIME = CLINT + 0xBFF8
RTC = 0x0010_1000
TEST = 0x0010_0000
UART = 0x1000_0000
VIRTIO = 0x1000_1000

UART_SOURCE = 10
RTC_SOURCE = 11

SECOND = 1_000_000_000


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
        self.events = []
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
                self.events.append(reply["event"])
                continue
            if "error" in reply:
                raise RuntimeError(f"QMP {name}: {reply['error']}")
            return reply["return"]

    def take_events(self, wait=0.3):
        """The events that arrive within `wait` seconds, with those kept."""
        deadline = time.monotonic() + wait
        while True:
            left = deadline - time.monotonic()
            if left <= 0:
                break
            ready, _, _ = select.select([self.stream], [], [], left)
            if not ready:
                break
            reply = json.loads(self.reader.readline())
            if "event" in reply:
                self.events.append(reply["event"])
        events, self.events = self.events, []
        return events


class Recorder:
    """A qtest connection that records every access as a replayable step."""

    def __init__(self, stream, serial, qmp):
        self.stream = stream
        self.stream.settimeout(10)
        self.reader = stream.makefile("rb")
        self.serial = serial
        self.qmp = qmp
        self.irq = {}
        self.edges = []
        self.steps = []

    def raw(self, command):
        self.stream.sendall(command.encode("ascii") + b"\n")
        while True:
            line = self.reader.readline()
            if not line:
                raise RuntimeError("qtest connection closed")
            response = line.decode("ascii").strip().split()
            if response and response[0] == "IRQ":
                high = response[1] == "raise"
                self.irq[int(response[2])] = high
                self.edges.append([int(response[2]), high])
                continue
            if not response or response[0] != "OK":
                raise RuntimeError(f"qtest {command!r}: {line!r}")
            return response[1:]

    def record(self, step):
        step["irq"] = sorted(line for line, high in self.irq.items() if high)
        if self.edges:
            step["edges"] = self.edges
            self.edges = []
        self.steps.append(step)
        return step

    def note(self, text):
        self.steps.append({"op": "note", "text": text})

    def write(self, address, value, width=4):
        suffix = {1: "b", 2: "w", 4: "l", 8: "q"}[width]
        self.raw(f"write{suffix} {address:#x} {value:#x}")
        step = {"op": "write", "address": address, "width": width, "value": value}
        tx = self.take_serial()
        if tx:
            step["tx"] = tx.hex()
        self.record(step)

    def read(self, address, width=4):
        suffix = {1: "b", 2: "w", 4: "l", 8: "q"}[width]
        value = int(self.raw(f"read{suffix} {address:#x}")[0], 0)
        self.record({"op": "read", "address": address, "width": width, "value": value})
        return value

    def peek(self, address, width=1):
        """A read that is not a step: the script waits on it."""
        suffix = {1: "b", 2: "w", 4: "l", 8: "q"}[width]
        return int(self.raw(f"read{suffix} {address:#x}")[0], 0)

    def line(self, path, number, high):
        """Drive input `number` of the device at `path`."""
        self.raw(f"set_irq_in {path} unnamed-gpio-in {number} {int(high)}")
        self.record({"op": "line", "input": number, "high": high})

    def step(self, ns):
        self.raw(f"clock_step {ns}")
        self.record({"op": "step", "ns": ns})

    def take_serial(self, wait=0.05):
        if self.serial is None:
            return b""
        data = b""
        while True:
            ready, _, _ = select.select([self.serial], [], [], wait)
            if not ready:
                return data
            data += self.serial.recv(4096)

    def receive(self, data, settled):
        """Send `data` to the UART and wait until `settled()` holds."""
        self.serial.sendall(data)
        deadline = time.monotonic() + 5
        while not settled():
            if time.monotonic() >= deadline:
                raise TimeoutError("the UART did not take the bytes")
            time.sleep(0.01)
        time.sleep(0.1)
        # The UART raised its line from QEMU's main loop: a read without a
        # side effect (the scratch register) takes the report of the line
        # before the step is recorded.
        self.peek(UART + 7)
        self.record({"op": "rx", "hex": data.hex()})

    def events(self):
        self.record({"op": "events", "names": self.qmp.take_events()})


# ---- the 16550 over MMIO ---------------------------------------------------

def observe_uart(q):
    reg = lambda offset: UART + offset
    q.note("reset values, every register and every width")
    for offset in range(8):
        q.read(reg(offset), 1)
    for width in (2, 4, 8):
        for offset in range(0, 8, width):
            q.read(reg(offset), width)
    q.read(reg(1), 2)
    q.read(reg(3), 4)
    q.read(reg(5), 1)
    q.note("past the eight bytes of the window")
    for offset in (8, 0xC, 0x10, 0xFF, 0x100):
        q.read(reg(offset), 1)

    q.note("write masks")
    for offset, value in ((1, 0xFF), (3, 0xFF), (4, 0xFF), (7, 0xA5), (1, 0), (4, 0),
                          (3, 0x03)):
        q.write(reg(offset), value, 1)
        for read in range(8):
            q.read(reg(read), 1)

    q.note("the divisor latch")
    q.write(reg(3), 0x83, 1)
    q.read(reg(0), 1)
    q.read(reg(1), 1)
    q.write(reg(0), 0x01, 1)
    q.write(reg(1), 0x02, 1)
    q.read(reg(0), 1)
    q.read(reg(1), 1)
    q.read(reg(0), 2)
    q.read(reg(0), 4)
    q.write(reg(3), 0x03, 1)
    q.read(reg(0), 1)

    q.note("wide writes reach one register")
    q.write(reg(7), 0x4433_2211, 4)
    q.read(reg(7), 1)
    q.write(reg(4), 0x0807_0605, 4)
    q.read(reg(4), 1)
    q.read(reg(5), 1)
    q.write(reg(4), 0, 1)
    q.write(reg(7), 0x8877_6655_4433_2211, 8)
    q.read(reg(7), 1)
    q.write(reg(6), 0x1122, 2)
    q.read(reg(6), 1)
    q.read(reg(7), 1)

    q.note("transmit, and the transmit interrupt")
    q.write(reg(0), 0x41, 1)
    q.read(reg(5), 1)
    q.read(reg(2), 1)
    q.write(reg(1), 0x02, 1)
    q.read(reg(2), 1)
    q.read(reg(2), 1)
    q.write(reg(0), 0x42, 1)
    q.read(reg(2), 1)
    q.write(reg(0), 0x4443, 2)
    q.write(reg(0), 0x4847_4645, 4)
    q.read(reg(2), 1)
    q.write(reg(1), 0, 1)

    q.note("receive without the FIFO")
    q.write(reg(1), 0x01, 1)
    ready = lambda: q.peek(reg(5)) & 1 != 0
    q.receive(b"a", ready)
    q.read(reg(5), 1)
    q.read(reg(2), 1)
    q.read(reg(0), 1)
    q.read(reg(5), 1)
    q.read(reg(2), 1)
    # One byte at a time: with two, when QEMU's main loop hands the UART
    # the second one after the first is read varies from run to run.
    q.receive(b"b", ready)
    q.read(reg(5), 1)
    q.read(reg(0), 4)
    q.read(reg(5), 1)
    q.receive(b"c", ready)
    q.read(reg(5), 1)
    q.read(reg(0), 1)
    q.read(reg(5), 1)

    q.note("receive with the FIFO, the trigger and the timeout")
    q.write(reg(2), 0x47, 1)
    q.read(reg(2), 1)
    q.receive(b"xyz", lambda: True)
    time.sleep(0.2)
    q.read(reg(5), 1)
    q.read(reg(2), 1)
    q.step(SECOND // 100)
    q.read(reg(2), 1)
    q.read(reg(0), 1)
    q.read(reg(2), 1)
    q.read(reg(0), 1)
    q.read(reg(0), 1)
    q.read(reg(5), 1)
    q.read(reg(2), 1)
    q.receive(b"0123", lambda: True)
    time.sleep(0.2)
    q.read(reg(2), 1)
    for _ in range(4):
        q.read(reg(0), 1)
    q.read(reg(2), 1)
    q.write(reg(2), 0x07, 1)
    q.write(reg(2), 0x00, 1)
    q.write(reg(1), 0, 1)

    q.note("loopback through MCR")
    q.write(reg(4), 0x1F, 1)
    q.read(reg(6), 1)
    q.read(reg(6), 1)
    q.write(reg(0), 0x5A, 1)
    q.read(reg(5), 1)
    q.read(reg(0), 1)
    q.write(reg(4), 0x00, 1)
    q.read(reg(6), 1)
    q.read(reg(6), 1)


# ---- the goldfish RTC ------------------------------------------------------

def observe_rtc(q):
    reg = lambda offset: RTC + offset
    q.note("reset values: the clock starts at 2020-01-01T00:00:00")
    for offset in range(0, 0x24, 4):
        q.read(reg(offset))
    q.read(reg(0x04))
    q.note("the high half is latched by a read of the low half")
    q.step(SECOND + SECOND // 2)
    q.read(reg(0x04))
    q.read(reg(0x00))
    q.read(reg(0x04))
    q.step(5 * SECOND)
    q.read(reg(0x04))
    q.read(reg(0x00))
    q.read(reg(0x04))
    q.note("other widths")
    for offset, width in ((0x00, 1), (0x00, 2), (0x01, 1), (0x00, 8), (0x10, 1), (0x18, 2)):
        q.read(reg(offset), width)
    q.note("set the time")
    q.write(reg(0x04), 0x1234)
    q.read(reg(0x00))
    q.read(reg(0x04))
    q.write(reg(0x00), 0x5678_9ABC)
    q.read(reg(0x00))
    q.read(reg(0x04))
    q.step(SECOND)
    q.read(reg(0x00))
    q.read(reg(0x04))
    q.write(reg(0x00), 0x10, 1)
    q.read(reg(0x00))
    q.read(reg(0x04))
    q.write(reg(0x04), 0)
    q.write(reg(0x00), 0)
    q.read(reg(0x00))
    q.read(reg(0x04))
    q.note("write masks")
    for offset, value in ((0x10, 0xFFFFFFFF), (0x10, 2), (0x10, 0), (0x0C, 0xFFFFFFFF),
                          (0x18, 0xFFFFFFFF), (0x20, 0xFFFFFFFF)):
        q.write(reg(offset), value)
        for read in range(0x08, 0x24, 4):
            q.read(reg(read))
    q.write(reg(0x0C), 0)
    q.note("an alarm ahead, with the interrupt off, then on")
    low = q.read(reg(0x00))
    high = q.read(reg(0x04))
    ahead = ((high << 32) | low) + 2 * SECOND
    q.write(reg(0x0C), ahead >> 32)
    q.read(reg(0x18))
    q.write(reg(0x08), ahead & 0xFFFFFFFF)
    q.read(reg(0x18))
    q.read(reg(0x08))
    q.read(reg(0x0C))
    q.step(SECOND)
    q.read(reg(0x18))
    q.step(SECOND)
    q.read(reg(0x18))
    q.write(reg(0x10), 1)
    q.read(reg(0x18))
    q.write(reg(0x1C), 1)
    q.read(reg(0x18))
    q.write(reg(0x10), 0)
    q.note("an alarm ahead with the interrupt on")
    q.write(reg(0x10), 1)
    low = q.read(reg(0x00))
    high = q.read(reg(0x04))
    ahead = ((high << 32) | low) + SECOND
    q.write(reg(0x0C), ahead >> 32)
    q.write(reg(0x08), ahead & 0xFFFFFFFF)
    q.step(SECOND // 2)
    q.read(reg(0x18))
    q.step(SECOND // 2)
    q.read(reg(0x18))
    q.step(SECOND)
    q.write(reg(0x1C), 0)
    q.write(reg(0x1C), 0xFFFFFFFF)
    q.read(reg(0x18))
    q.note("an alarm in the past, and one cleared before it fires")
    q.write(reg(0x0C), 0)
    q.write(reg(0x08), 5)
    q.read(reg(0x18))
    q.write(reg(0x1C), 1)
    low = q.read(reg(0x00))
    high = q.read(reg(0x04))
    ahead = ((high << 32) | low) + SECOND
    q.write(reg(0x0C), ahead >> 32)
    q.write(reg(0x08), ahead & 0xFFFFFFFF)
    q.read(reg(0x18))
    q.write(reg(0x14), 1)
    q.read(reg(0x18))
    q.step(2 * SECOND)
    q.read(reg(0x18))
    q.write(reg(0x08), ahead & 0xFFFFFFFF)
    q.read(reg(0x18))
    q.write(reg(0x14), 0)
    q.read(reg(0x18))
    q.write(reg(0x1C), 1)
    q.note("the interrupt off while it is raised")
    q.write(reg(0x0C), 0)
    q.write(reg(0x08), 1)
    q.write(reg(0x10), 0)
    q.write(reg(0x10), 1)
    q.write(reg(0x1C), 1)
    q.write(reg(0x10), 0)


# ---- the SiFive test device ------------------------------------------------

def observe_test(q):
    q.note("reads")
    for offset, width in ((0, 4), (0, 1), (0, 2), (4, 4), (0xFFC, 4)):
        q.read(TEST + offset, width)
    q.note("writes that do nothing")
    for offset, value, width in ((0, 0, 4), (0, 0x1234, 4), (0, 0x5554, 4), (4, 0x5555, 4),
                                 (0, 0x55, 1), (0, 0x1_0000, 4)):
        q.write(TEST + offset, value, width)
        q.events()
    q.note("pass: a power-off")
    q.write(TEST, 0x5555)
    q.events()
    q.note("reset")
    q.write(TEST, 0x7777)
    q.events()
    q.note("reset by a write of two bytes")
    q.write(TEST, 0x7777, 2)
    q.events()
    q.note("fail with a code")
    q.write(TEST, 0x0042_3333)
    q.events()


# ---- the empty virtio-mmio slots -------------------------------------------

def observe_virtio(q):
    q.note("the registers of the first slot")
    for offset in range(0, 0x200, 4):
        q.read(VIRTIO + offset)
    q.note("the identity of every slot")
    for slot in range(8):
        for offset in (0x000, 0x004, 0x008, 0x00C, 0x010, 0x034, 0x070, 0x0FC, 0x100):
            q.read(VIRTIO + slot * 0x1000 + offset)
    q.note("writes, and what reads back")
    for offset, value in ((0x070, 0xF), (0x014, 1), (0x024, 1), (0x030, 0), (0x038, 8),
                          (0x044, 1), (0x050, 0), (0x064, 1), (0x100, 0xAA)):
        q.write(VIRTIO + offset, value)
        q.read(VIRTIO + offset)
        q.read(VIRTIO + 0x070)
    q.note("other widths")
    for offset, width in ((0x000, 1), (0x000, 2), (0x001, 1), (0x000, 8), (0x100, 1)):
        q.read(VIRTIO + offset, width)


# ---- the CLINT -------------------------------------------------------------

def observe_clint_swi(q):
    q.note("reset values")
    for hart in range(3):
        q.read(CLINT + 4 * hart)
    q.read(CLINT + 0x3FFC)
    q.note("the software interrupt of each hart")
    for hart, value in ((0, 1), (0, 0), (1, 1), (0, 0xFFFFFFFF), (1, 2), (1, 0),
                        (0, 0), (2, 1)):
        q.write(CLINT + 4 * hart, value)
        q.read(CLINT + 4 * hart)
        q.read(CLINT + 4 * (1 - min(hart, 1)))
    q.note("other widths")
    q.write(CLINT, 1, 1)
    q.read(CLINT, 4)
    q.read(CLINT, 1)
    q.read(CLINT, 2)
    q.read(CLINT, 8)
    q.write(CLINT, 0, 4)
    q.write(CLINT + 1, 1, 1)
    q.read(CLINT, 4)
    q.write(CLINT, 1, 8)
    q.read(CLINT, 4)
    q.read(CLINT + 4, 4)
    q.write(CLINT, 0, 4)
    q.write(CLINT + 4, 1, 2)
    q.read(CLINT + 4, 4)
    q.write(CLINT + 4, 0, 4)


def observe_clint_mtimer(q):
    q.note("reset values")
    q.read(MTIME, 8)
    q.read(MTIME, 4)
    q.read(MTIME + 4, 4)
    for hart in range(3):
        q.read(MTIMER + 8 * hart, 8)
        q.read(MTIMER + 8 * hart, 4)
        q.read(MTIMER + 8 * hart + 4, 4)
    q.read(MTIMER + 0x7FF0, 8)
    q.read(CLINT + 0xC000, 4)
    q.read(CLINT + 0xFFFC, 4)
    q.note("mtimecmp at mtime and ahead of it")
    q.write(MTIMER, 0, 8)
    q.read(MTIMER, 8)
    q.write(MTIMER, 1, 8)
    q.write(MTIMER + 8, 0, 8)
    q.write(MTIMER + 8, 0x1000, 8)
    q.note("mtime written past the compare values, and back")
    q.write(MTIME, 0x0FFF, 8)
    q.read(MTIME, 8)
    q.write(MTIME, 0x1000, 8)
    q.write(MTIME, 0, 8)
    q.write(MTIME, 0x2000, 8)
    q.read(MTIME, 8)
    q.write(MTIMER, 0x3000, 8)
    q.write(MTIMER + 8, 0x3000, 8)
    q.note("the halves")
    q.write(MTIMER, 0xFFFF_FFFF, 4)
    q.read(MTIMER, 8)
    q.write(MTIMER + 4, 0, 4)
    q.read(MTIMER, 8)
    q.write(MTIMER, 0x1000, 4)
    q.read(MTIMER, 8)
    q.write(MTIMER + 4, 1, 4)
    q.read(MTIMER, 8)
    q.write(MTIME, 0x5000, 4)
    q.read(MTIME, 8)
    q.write(MTIME + 4, 2, 4)
    q.read(MTIME, 8)
    q.read(MTIMER, 4)
    q.write(MTIME + 4, 0, 4)
    q.write(MTIME, 0, 4)
    q.read(MTIME, 8)
    q.note("all ones, and a hart that is not there")
    q.write(MTIMER, 0xFFFF_FFFF_FFFF_FFFF, 8)
    q.read(MTIMER, 8)
    q.write(MTIMER + 16, 0, 8)
    q.read(MTIMER + 16, 8)
    q.note("other widths")
    q.read(MTIME, 1)
    q.read(MTIME, 2)
    q.read(MTIMER + 1, 1)
    q.write(MTIMER, 0, 1)
    q.read(MTIMER, 8)
    q.write(MTIMER, 0, 2)
    q.read(MTIMER, 8)
    q.write(MTIMER, 0x10, 8)
    q.write(MTIMER + 8, 0x10, 8)
    q.write(MTIME, 0x20, 8)
    q.write(MTIMER, 0x30, 8)
    q.write(MTIMER + 8, 0x30, 8)


# ---- the PLIC --------------------------------------------------------------

PRIORITY = PLIC
PENDING = PLIC + 0x1000
ENABLE = PLIC + 0x2000
CONTEXT = PLIC + 0x20_0000


def enable(context):
    return ENABLE + 0x80 * context


def threshold(context):
    return CONTEXT + 0x1000 * context


def claim(context):
    return threshold(context) + 4


def plic_state(q, contexts=(0, 1, 2, 3)):
    for word in range(3):
        q.read(PENDING + 4 * word)
    for context in contexts:
        q.read(claim(context))


def observe_plic(q, path):
    line = lambda source, high: q.line(path, source, high)
    q.note("reset values")
    for source in (0, 1, 10, 11, 32, 35, 94, 95, 96, 127):
        q.read(PRIORITY + 4 * source)
    for word in range(5):
        q.read(PENDING + 4 * word)
    for context in range(5):
        for word in range(4):
            q.read(enable(context) + 4 * word)
        q.read(threshold(context))
        q.read(threshold(context) + 8)
    q.read(PLIC + 0x1F_FFFC)
    q.read(PLIC + 0x5F_FFFC)

    q.note("write masks")
    for source, value in ((0, 0xFFFFFFFF), (1, 0xFFFFFFFF), (1, 8), (1, 9), (95, 7),
                          (96, 7), (1, 0), (95, 0)):
        q.write(PRIORITY + 4 * source, value)
        q.read(PRIORITY + 4 * source)
    for context in range(5):
        for word in range(4):
            q.write(enable(context) + 4 * word, 0xFFFFFFFF)
            q.read(enable(context) + 4 * word)
            q.write(enable(context) + 4 * word, 0)
    for value in (0xFFFFFFFF, 8, 9, 7, 0):
        q.write(threshold(0), value)
        q.read(threshold(0))
    q.write(PENDING, 0xFFFFFFFF)
    q.read(PENDING)
    q.write(PENDING + 4, 0xFFFFFFFF)
    q.read(PENDING + 4)

    q.note("a source without a priority, then with one")
    line(10, True)
    plic_state(q)
    q.write(enable(0), 1 << 10)
    plic_state(q)
    q.write(PRIORITY + 4 * 10, 1)
    plic_state(q, (1, 2, 3))
    q.note("the threshold")
    q.write(threshold(0), 1)
    q.read(PENDING)
    q.write(threshold(0), 0)
    q.read(PENDING)
    q.note("claim, with the line high, and complete")
    q.read(claim(0))
    q.read(PENDING)
    q.read(claim(0))
    q.write(claim(0), 11)
    q.read(PENDING)
    q.write(claim(0), 10)
    q.read(PENDING)
    q.read(claim(0))
    q.note("the line falls while the source is claimed, and before a claim")
    line(10, False)
    q.read(PENDING)
    q.write(claim(0), 10)
    q.read(PENDING)
    line(10, True)
    q.read(PENDING)
    line(10, False)
    q.read(PENDING)
    q.read(claim(0))
    q.write(claim(0), 10)
    q.read(PENDING)

    q.note("a pulse while claimed")
    line(10, True)
    q.read(claim(0))
    line(10, False)
    line(10, True)
    line(10, False)
    q.read(PENDING)
    q.read(claim(0))
    q.write(claim(0), 10)
    q.read(PENDING)
    q.read(claim(0))
    q.write(claim(0), 10)

    q.note("priorities and ties")
    for source, priority in ((3, 2), (5, 2), (33, 3), (64, 1)):
        q.write(PRIORITY + 4 * source, priority)
    q.write(enable(0), (1 << 3) | (1 << 5))
    q.write(enable(0) + 4, 1 << 1)
    q.write(enable(0) + 8, 1)
    for source in (64, 5, 3, 33):
        line(source, True)
    q.read(PENDING)
    q.read(PENDING + 4)
    q.read(PENDING + 8)
    q.write(threshold(0), 2)
    q.read(claim(0))
    q.read(claim(0))
    q.write(threshold(0), 1)
    q.read(claim(0))
    q.write(threshold(0), 0)
    q.read(claim(0))
    q.read(claim(0))
    for source in (33, 3, 5, 64):
        q.write(claim(0), source)
        line(source, False)
        q.read(PENDING)
        q.read(PENDING + 4)
        q.read(PENDING + 8)
    q.write(enable(0), 0)
    q.write(enable(0) + 4, 0)
    q.write(enable(0) + 8, 0)

    q.note("the S context of hart 0, and the contexts of hart 1")
    q.write(PRIORITY + 4 * 7, 4)
    line(7, True)
    for context in (1, 2, 3):
        q.write(enable(context), 1 << 7)
        plic_state(q, (context,))
        q.write(threshold(context), 4)
        q.read(PENDING)
        q.write(threshold(context), 3)
        q.read(PENDING)
        q.write(enable(context), 0)
        q.read(PENDING)
    q.note("two contexts on one source: one claims it")
    q.write(enable(1), 1 << 7)
    q.write(enable(3), 1 << 7)
    q.read(claim(3))
    q.read(claim(1))
    q.read(PENDING)
    q.write(claim(1), 7)
    q.read(PENDING)
    q.write(claim(3), 7)
    q.read(PENDING)
    q.read(claim(1))
    line(7, False)
    q.write(claim(1), 7)
    q.write(enable(1), 0)
    q.write(enable(3), 0)
    q.read(PENDING)

    q.note("a source whose enable goes while it is pending, and source 0")
    q.write(enable(0), (1 << 9) | 1)
    q.read(enable(0))
    q.write(PRIORITY + 4 * 9, 1)
    line(9, True)
    q.write(enable(0), 0)
    q.read(claim(0))
    q.write(enable(0), 1 << 9)
    q.read(claim(0))
    q.write(claim(0), 0)
    q.write(claim(0), 96)
    q.write(claim(0), 9)
    line(9, False)
    q.write(claim(0), 9)
    q.read(PENDING)
    q.write(enable(0), 0)

    q.note("other widths")
    q.write(PRIORITY + 4 * 9, 3)
    q.read(PRIORITY + 4 * 9, 1)
    q.read(PRIORITY + 4 * 9, 2)
    q.read(PRIORITY + 4 * 9, 8)
    q.write(PRIORITY + 4 * 9, 1, 1)
    q.read(PRIORITY + 4 * 9)
    q.write(PRIORITY + 4 * 9, 2, 8)
    q.read(PRIORITY + 4 * 9)
    q.read(PRIORITY + 4 * 10)
    q.write(PRIORITY + 4 * 9, 0)


def observe_plic_contexts(q, path):
    line = lambda source, high: q.line(path, source, high)
    q.note("each context alone, on one source")
    q.write(PRIORITY + 4 * 7, 4)
    line(7, True)
    for context in (0, 1, 2, 3):
        q.write(enable(context), 1 << 7)
        q.read(PENDING)
        q.write(enable(context), 0)
    for context in (3, 2, 1, 0):
        q.write(enable(context), 1 << 7)
    q.note("the claims of each context")
    for context in (3, 2, 1, 0):
        q.read(claim(context))
        q.write(claim(context), 7)
    line(7, False)
    for context in (0, 1, 2, 3):
        q.write(enable(context), 0)
    q.note("an input asserted again while it is high")
    q.write(enable(0), 1 << 7)
    line(7, True)
    q.read(claim(0))
    q.write(claim(0), 7)
    q.read(PENDING)
    line(7, True)
    q.read(PENDING)
    q.read(claim(0))
    line(7, True)
    q.write(claim(0), 7)
    q.read(PENDING)
    q.read(claim(0))
    q.write(claim(0), 7)
    line(7, False)
    q.read(PENDING)
    q.write(enable(0), 0)
    q.write(PRIORITY + 4 * 7, 0)


RUNS = (
    ("uart", observe_uart, "qtest", "plic", "in"),
    ("rtc", observe_rtc, "qtest", "plic", "in"),
    ("test", observe_test, "qtest", None, None),
    ("virtio-mmio", observe_virtio, "qtest", None, None),
    ("clint-swi", observe_clint_swi, "tcg", "riscv.aclint.swi", "out"),
    ("clint-mtimer", observe_clint_mtimer, "tcg", "riscv.aclint.mtimer", "out"),
    ("plic", observe_plic, "tcg", "riscv.sifive.plic", "out"),
    ("plic-contexts", observe_plic_contexts, "tcg", "riscv.sifive.plic", "out"),
)


def device_path(qmp, kind):
    for index in range(64):
        path = f"/machine/unattached/device[{index}]"
        try:
            found = qmp.command("qom-get", path=path, property="type")
        except RuntimeError:
            continue
        if found == kind:
            return path
    raise RuntimeError(f"no {kind} among the unattached devices")


def run(args, name, observe, accel, device, intercept):
    with tempfile.TemporaryDirectory(prefix="riscv-virt-oracle-") as directory:
        directory = Path(directory)
        if accel == "qtest":
            machine = ["-machine", "virt,acpi=off,accel=qtest", "-smp", "1"]
        else:
            machine = ["-machine", "virt,acpi=off,accel=tcg", "-smp", "2", "-S",
                       "-bios", "none"]
        argv = [
            args.qemu, *machine, "-m", "64", "-display", "none", "-nodefaults",
            "-no-shutdown",
            "-rtc", "base=2020-01-01T00:00:00,clock=vm",
            "-qtest", f"unix:{directory / 'qtest'},server=on,wait=off",
            "-qtest-log", "/dev/null",
            "-qmp", f"unix:{directory / 'qmp'},server=on,wait=off",
            "-chardev", f"socket,id=serial,path={directory / 'serial'},server=on,wait=off",
            "-serial", "chardev:serial",
        ]
        process = subprocess.Popen(argv, stderr=subprocess.PIPE)
        try:
            qmp = Qmp(connect(directory / "qmp", process))
            serial = connect(directory / "serial", process)
            recorder = Recorder(connect(directory / "qtest", process), serial, qmp)
            path = None
            if device == "plic":
                path = device_path(qmp, "riscv.sifive.plic")
            elif device is not None:
                path = device_path(qmp, device)
            if intercept == "in":
                recorder.raw(f"irq_intercept_in {path}")
            elif intercept == "out":
                recorder.raw(f"irq_intercept_out {path}")
            tree = qmp.command("human-monitor-command", **{"command-line": "info mtree -f"})
            regions = [line.strip() for line in tree.splitlines()
                       if any(key in line for key in ("plic", "aclint", "goldfish", "serial",
                                                      "sifive.test", "virtio-mmio"))]
            result = {"configuration": name, "accel": accel, "intercept": intercept,
                      "regions": regions,
                      "argv": [str(part).replace(str(directory), "$DIR") for part in argv[1:]],
                      "steps": recorder.steps}
            try:
                if name.startswith("plic"):
                    observe(recorder, path)
                else:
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
    parser.add_argument("--qemu", default="qemu-system-riscv64")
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
        result["runs"] = [run(args, *row) for row in RUNS
                          if not args.only or row[0] in args.only]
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

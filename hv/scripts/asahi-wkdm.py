"""What `wkdmc` and `wkdmd` of an M1 do, measured with our own pages (card #3485).

It drives the proxy of m1n1 with m1n1's own client (proxyclient/, MIT, fetched with the m1n1 source and never committed) and
runs the two instructions as functions of one instruction at EL2, under m1n1's guard for exceptions. It writes to memory that
m1n1 gives out and to no disk. The pages are made up here.

Usage: python3 -I asahi-wkdm.py <proxyclient directory> <device or serial socket> <out.json> [reboot]

`reboot` restarts the machine at the end, also after a failure, so that a Mac comes back to its startup disk. The file has for
each case the result in the source register, whether the call took an exception, the bytes that changed in the destination and
the compressed data, all of our own pages.
"""

import base64
import json
from pathlib import Path
import random
import stat
import struct
import sys
import zlib

PAGE = 0x4000
AREA = 4 * PAGE
FILL = 0xE5
COMPRESS, EXPAND = 0x00200820, 0x00200C20  # From x0, to x1.
NOP = 0xD503201F


def words(function):
    return struct.pack("<4096I", *(function(i) & 0xFFFFFFFF for i in range(4096)))


def pages():
    """The made-up pages, by name."""
    noise = random.Random(3485)
    text = b"the quick brown fox jumps over the lazy dog, "
    mixed = [0, 0x12345400, 0xCAFE0000, 7, 0]
    return {
        "zero": bytes(PAGE),
        "value": words(lambda i: 0xDEADBEEF),
        "small-value": words(lambda i: 5),
        "one-word": words(lambda i: 0x00000C01 if i == 0 else 0),
        "last-word": words(lambda i: 0x00000C01 if i == 4095 else 0),
        "tags": words(lambda i: {0: 0xC01, 1: 0xC01, 2: 0xC02, 20: 0xC03}.get(i, 0)),
        "low-bits": words(lambda i: 0x40000000 + i % 1024),
        "sparse": words(lambda i: 0 if i % 64 else 0x10000000 + i * 0x101),
        "places": words(lambda i: (i + 1) << 10 if i < 256 else 0),
        "mixed": words(lambda i: mixed[i % 5] + (i % 512 if i % 5 == 1 else 0)),
        "text": (text * (PAGE // len(text) + 1))[:PAGE],
        "random": noise.randbytes(PAGE),
        "half-random": noise.randbytes(PAGE // 2) + bytes(PAGE // 2),
        **{f"new-{n}": words(lambda i, n=n: (i + 1) << 18 if i < n else 0) for n in (3500, 3800, 3836, 3837, 3839, 3840, 3841, 3848, 3852, 3853, 3854, 3856, 3900)},
        **{f"keys-{n}": keys(n) for n in range(3)},
        **{f"runs-{n}": runs(n) for n in range(4)},
    }


def keys(n):
    """Pairs of words that differ in the lowest bit: the second is a partial match, and names the place of the first."""
    some = random.Random(100 + n)
    first = [[1 << b for b in range(23)] + [1 << a | 1 << b for a in range(23) for b in range(a)], list(range(1, 1800)), []][n]
    all_keys = first + [some.randrange(1, 1 << 23) for _ in range(2048 - len(first))]
    return struct.pack("<4096I", *(key << 9 | low for key in all_keys for low in (2, 3)))


def runs(lead):
    """Runs of 1 to 40 of a zero, of a new word and of a partial match, that start at each entry of a group."""
    out = [0x11111111 * (i + 1) for i in range(lead)]
    for count in range(1, 41):
        new = 0x20000000 + count * 0x10400
        out += [0] * count + [new] * count + [new + 1] * count
    return struct.pack("<4096I", *(out + [0x7] * 4096)[:4096])


def stream(*entries):
    """Compressed data by hand, in groups of four tags of two bits and then their values. An entry is a tag, or a tuple of a
    tag, a value and the bits of the value."""
    bits, at = 0, 0

    def put(value, count):
        nonlocal bits, at
        bits, at = bits | value << at, at + count

    entries = [e if isinstance(e, tuple) else (e, 0, 0) for e in entries]
    for i in range(0, len(entries), 4):
        group = entries[i : i + 4]
        put(sum(e[0] << 2 * n for n, e in enumerate(group)), 8)
        for _, value, count in group:
            put(value, count)
    return bits.to_bytes(max(2 * PAGE, at // 8 + 1), "little")


def new(word):
    return 1, word, 32


def place(n):
    return 2, n, 4


def near(low, n):
    return 3, low << 1 | n << 10, 14


def run(count, kind=1):
    """The bits 0 and 1 are the kind: 1 is the run that the CPU writes, 3 is unknown."""
    return 3, kind | count << 2, 14


def streams():
    """Compressed data by hand, by name."""
    word = 0xDEADBEEF
    return {
        "run first": stream(run(4095), 0),
        "run after new": stream(new(word), run(4095)),
        "run after near": stream(new(0xC01), near(5, 3), run(4094)),
        "run after run": stream(0, run(5), run(4090)),
        "run of kind 3": stream(0, run(4095, 3)),
        "run of kind 3 after new": stream(new(word), run(4095, 3)),
        "run of none": stream(0, run(0), run(4095)),
        "run too long by 1": stream(0, 0, run(4095)),
        "run too long": stream(0, 0, 0, 0, 0, run(4095)),
        "empty place": stream(place(4), 0, 0, 0),
        "empty place near": stream(near(7, 4), 0, 0, 0),
        "place after near": stream(new(0xC01), near(5, 3), place(3), 0),
        "tags after the end": stream(0, run(4095), new(word), new(word)),
        "all new": stream(*(new(0x9E3779B1 * (i + 1) & 0xFFFFFFFF) for i in range(4096))),
        **{f"place {n} of zero": stream(new(0), place(n), 0, 0) for n in (0, 1)},
        **{f"place {n} of 5": stream(new(5), place(n), 0, 0) for n in (0, 1)},
    }


class Machine:
    def __init__(self, client, path):
        sys.path.insert(0, client)
        if stat.S_ISSOCK(Path(path).stat().st_mode):
            import importlib.util

            spec = importlib.util.spec_from_file_location("p4", Path(__file__).resolve().parent / "asahi-proxy-p4.py")
            p4 = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(p4)
            device = p4.SocketDevice(path)
            device.begin_request("page compression")
        else:
            import serial

            device = serial.Serial(path, 115200, timeout=10)
        from m1n1.proxy import GUARD, M1N1Proxy, UartInterface
        from m1n1.proxyutils import ProxyUtils

        self.iface = UartInterface(device)
        self.device = device
        self.proxy = M1N1Proxy(self.iface)
        self.iface.nop()
        self.utils = ProxyUtils(self.proxy)
        self.guard = GUARD.SILENT | GUARD.SKIP
        self.off = GUARD.OFF
        # A free range far above m1n1 and its heap in the 8 GiB of memory.
        self.base = 0x9_0000_0000
        self.there = None

    def begin(self):
        if hasattr(self.device, "begin_request"):
            self.device.begin_request("page compression")

    def source(self, data):
        """Put `data` at the base, unless it is there: a serial line is slow, and no case writes there."""
        if data != self.there:
            self.begin()
            self.iface.writemem(self.base, data)
            self.there = data

    def fill(self, at):
        self.begin()
        self.proxy.memset8(at, FILL, AREA)

    def read(self, at, size):
        self.begin()
        return self.iface.readmem(at, size)

    def run(self, word, source, target, level="el2"):
        """The value of x0 after `word`, and the count of exceptions of the call."""
        self.begin()
        call, region = self.utils.exec_modes[level]
        at = self.utils.code_buffer
        self.iface.writemem(at, struct.pack("<II", word, 0xD65F03C0))  # The word and `ret`.
        self.proxy.dc_cvau(at, 8)
        self.proxy.ic_ivau(at, 8)
        # Setting the guard clears the count, so it is read before the guard goes off.
        self.proxy.set_exc_guard(self.guard)
        result = call(at | region, source, target)
        exceptions = self.proxy.get_exc_count()
        self.proxy.set_exc_guard(self.off)
        return result, exceptions


def changed(before, after):
    """The first and the end of the bytes that changed."""
    at = [i for i, (a, b) in enumerate(zip(before, after)) if a != b]
    return [at[0], at[-1] + 1] if at else None


def measure(machine, save):
    base, target = machine.base, machine.base + AREA
    fill = bytes([FILL]) * AREA

    def call(name, word, source, x0=base, x1=target, **more):
        machine.source(source)
        machine.fill(target)
        result, exceptions = machine.run(word, x0, x1, **more)
        after = machine.read(target, AREA)
        save(name, result=result, exceptions=exceptions, changed=changed(fill, after))
        return result, after

    packed = {}
    for name, page in pages().items():
        _, after = call(f"compress {name}", COMPRESS, page)
        span = changed(fill, after)
        packed[name] = data = after[: span[1]] if span else b""
        save(f"compress {name}", data=data.hex())
        if data:
            result, after = call(f"expand {name}", EXPAND, data + bytes([FILL]) * (PAGE - len(data) % PAGE))
            save(f"expand {name}", same=after[:PAGE] == page)
    for name, data in streams().items():
        _, after = call(f"stream {name}", EXPAND, data)
        save(f"stream {name}", page=base64.b64encode(zlib.compress(after[:PAGE], 9)).decode())
    page, data = pages()["mixed"], packed["mixed"]
    # The low bits of the addresses.
    for bits in (1, 4, 0x3F, 0x40, 0xFFF, 0x1000, 0x3FFF):
        call(f"compress source+{bits:#x}", COMPRESS, page * 2, x0=base + bits)
        call(f"compress target+{bits:#x}", COMPRESS, page, x1=target + bits)
        call(f"expand source+{bits:#x}", EXPAND, data + bytes(PAGE), x0=base + bits)
        call(f"expand target+{bits:#x}", EXPAND, data + bytes(PAGE), x1=target + bits)
    # Compressed data that is wrong: the header, the tags, and each part.
    for at in (0, 4, 8, 12, 0x40C, len(data) - 4 if data else 16):
        for word in (0, 1, 0xFFFF, 0xFFFFFFFF):
            wrong = bytearray(data + bytes(PAGE))
            wrong[at : at + 4] = struct.pack("<I", word)
            call(f"expand wrong {at:#x} {word:#x}", EXPAND, bytes(wrong))
    call("expand zeros", EXPAND, bytes(2 * PAGE))
    call("expand ones", EXPAND, b"\xff" * (2 * PAGE))
    # Addresses that m1n1 does not map.
    hole = 0x40_0000_0000
    call("compress source unmapped", COMPRESS, page, x0=hole)
    call("compress target unmapped", COMPRESS, page, x1=hole)
    call("expand source unmapped", EXPAND, data, x0=hole)
    call("expand target unmapped", EXPAND, data, x1=hole)
    # The other levels.
    for level in ("el1", "el0"):
        call(f"compress {level}", COMPRESS, page, level=level)
        call(f"expand {level}", EXPAND, data + bytes(PAGE), level=level)
        call(f"nop {level}", NOP, page, level=level)


def main():
    client, path, out = sys.argv[1:4]
    machine, cases = Machine(client, path), {}

    def save(name, **facts):
        cases.setdefault(name, {}).update(facts)
        Path(out).write_text(json.dumps(cases, indent=1))

    try:
        measure(machine, save)
        print(f"{len(cases)} cases measured", flush=True)
    finally:
        if sys.argv[4:] == ["reboot"]:
            machine.begin()
            machine.proxy.reboot()


if __name__ == "__main__":
    main()

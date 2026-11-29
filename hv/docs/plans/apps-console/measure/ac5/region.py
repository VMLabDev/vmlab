#!/usr/bin/env python3
"""region.py --pid PID --out DIR: the host's view of the window device of a
running vmlab-hv (AC5). Maps the version-2 region through /proc/PID/fd, prints
the header's guest fields and every live slot as JSON, and writes the front
buffer of each live slot as DIR/slot-N.png. Read only."""

import argparse
import json
import mmap
import os
import struct
import time
import zlib

TABLE = 0x41000


def png(path, width, height, stride, data):
    rows = b"".join(
        b"\x00" + bytes(c for px in range(width) for c in (
            data[y * stride + px * 4 + 2], data[y * stride + px * 4 + 1], data[y * stride + px * 4]))
        for y in range(height))
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))


def region(pid):
    for fd in os.listdir(f"/proc/{pid}/fd"):
        path = f"/proc/{pid}/fd/{fd}"
        if "vmlab-vdisplay" not in os.readlink(path):
            continue
        f = open(path, "rb")
        size = os.fstat(f.fileno()).st_size
        m = mmap.mmap(f.fileno(), size, prot=mmap.PROT_READ)
        if m[0:8] == b"VMLABDSP" and struct.unpack_from("<I", m, 8)[0] == 2:
            return m
    raise SystemExit(f"no version-2 window region in vmlab-hv {pid}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--no-png", action="store_true", help="only the fields, for a rate sample")
    args = parser.parse_args()
    os.makedirs(args.out, exist_ok=True)
    m = region(args.pid)
    u32 = lambda o: struct.unpack_from("<I", m, o)[0]
    i32 = lambda o: struct.unpack_from("<i", m, o)[0]
    u64 = lambda o: struct.unpack_from("<Q", m, o)[0]
    report = {
        "time": time.monotonic(),
        "slots": u32(0x44), "host_epoch": u32(0x60), "helper_active": u32(0x300),
        "heartbeat": u64(0x308), "table_seq": u32(0x310), "helper_epoch": u32(0x314), "live": [],
    }
    for i in range(u32(0x44)):
        b = TABLE + 128 * i
        if u32(b) != 1:
            continue
        front = u32(b + 0x10)
        offset = u64(b + 0x50 + 16 * front)
        w, h, stride = u32(b + 0x14), u32(b + 0x18), u32(b + 0x1C)
        slot = {
            "slot": i, "window": hex(u64(b + 8)), "seq": u32(b + 4), "width": w, "height": h,
            "stride": stride, "flags": u32(b + 0x34), "x": i32(b + 0x38), "y": i32(b + 0x3C),
            "parent": hex(u64(b + 0x40)), "dpi": u32(b + 0x48), "geometry_seq": u32(b + 0x70),
            "damage": [u32(b + 0x24 + 4 * k) for k in range(4)],
        }
        if not args.no_png and u32(b + 4) and 0 < w <= 3840 and 0 < h <= 2160:
            name = os.path.join(args.out, f"slot-{i}.png")
            png(name, w, h, stride, m[offset:offset + stride * h])
            slot["png"] = name
        report["live"].append(slot)
    print(json.dumps(report, indent=1))


if __name__ == "__main__":
    main()

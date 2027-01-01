"""Writes sound, or any other bytes, with the time at which each piece was there.

    python3 listen.py tap <display.sock> <file>
    python3 listen.py pipe <bytes of a piece> <file> <command>...

`tap` takes what vmlab-hv gives away at the display socket of a machine, with the
time at which the sound card of the guest plays it. `pipe` takes the output of a
command, with the time at which a piece of it was whole. A piece in the file is its
time in nanoseconds of the monotonic clock, its length in bytes, and its bytes.
"""

import socket
import struct
import subprocess
import sys
import time

PIECE = struct.Struct("<QI")


def whole(read, size: int) -> bytes:
    data = b""
    while len(data) < size:
        part = read(size - len(data))
        if not part:
            raise SystemExit
        data += part
    return data


def tap(path: str):
    stream = socket.socket(socket.AF_UNIX)
    stream.connect(path)
    # Hello of version 1 with the capability `audio` (PROTOCOL.md of vmlab-hv-display).
    stream.sendall(struct.pack("<IIII", 16, 1, 1, 512))
    _, _, _, granted = struct.unpack("<IIII", whole(stream.recv, 16))
    if granted != 512:
        raise SystemExit("this machine has no sound")
    while True:
        size, kind = struct.unpack("<II", whole(stream.recv, 8))
        body = whole(stream.recv, size - 8)
        if kind == 19:
            time_ns, _, rate, channels, encoding = struct.unpack_from("<QIIII", body)
            if (rate, channels, encoding) != (48_000, 2, 0):
                raise SystemExit(f"{rate} Hz, {channels} channels, encoding {encoding}")
            yield time_ns, body[24:]


def pipe(size: int, command: list[str]):
    source = subprocess.Popen(command, stdout=subprocess.PIPE, bufsize=0)
    try:
        while True:
            data = whole(source.stdout.read, size)
            yield time.monotonic_ns(), data
    finally:
        source.terminate()


if __name__ == "__main__":
    if sys.argv[1] == "tap":
        pieces, name = tap(sys.argv[2]), sys.argv[3]
    else:
        pieces, name = pipe(int(sys.argv[2]), sys.argv[4:]), sys.argv[3]
    with open(name, "wb", buffering=0) as out:
        for when, data in pieces:
            out.write(PIECE.pack(when, len(data)) + data)

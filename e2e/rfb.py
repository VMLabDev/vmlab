"""A VNC client for the tests: the handshake with a password or without one, one
picture, and keys. It needs nothing but Python, so it also runs in a guest:

    python3 rfb.py <port or socket> [<password>] [<file.ppm>]
"""

import socket
import struct
import sys

# DES (FIPS 46-3), for the password. The tables count bits from 1 at the most
# significant one.
_IP = [b - k for b in (58, 60, 62, 64, 57, 59, 61, 63) for k in range(0, 64, 8)]
_FP = [_IP.index(n) + 1 for n in range(1, 65)]
_E = [(4 * half + n - 1) % 32 + 1 for half in range(8) for n in range(6)]
_P = [16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10,
      2, 8, 24, 14, 32, 27, 3, 9, 19, 13, 30, 6, 22, 11, 4, 25]
_PC1 = [57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60, 52, 44, 36,
        63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29, 21, 13, 5, 28, 20, 12, 4]
_PC2 = [14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2,
        41, 52, 31, 37, 47, 55, 30, 40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32]
_SHIFTS = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1]
# Each box as 64 hexadecimal digits, row after row.
_S = ["e4d12fb83a6c59070f74e2d1a6cb953841e8d62bfc973a50fc8249175b3ea06d",
      "f18e6b34972dc05a3d47f28ec01a69b50e7ba4d158c6932fd8a13f42b67c05e9",
      "a09e63f51dc7b428d709346a285ecbf1d6498f30b12c5ae71ad069874fe3b52c",
      "7de3069a1285bc4fd8b56f03472c1ae9a690cb7df13e52843f06a1d8945bc72e",
      "2c417ab6853fd0e9eb2c47d150fa3986421bad78f9c5630eb8c71e2d6f09a453",
      "c1af92680d34e75baf427c9561de0b389ef528c3704a1db6432c95fabe17608d",
      "4b2ef08d3c975a61d0b7491ae35c2f8614bdc37eaf6805926bd814a7950fe23c",
      "d2846fb1a93e50c71fd8a374c56b0e927b419ce206adf35821e74a8dfc90356b"]


def _pick(value: int, table: list[int], width: int) -> int:
    out = 0
    for bit in table:
        out = out << 1 | value >> (width - bit) & 1
    return out


def des(key: bytes, block: bytes) -> bytes:
    halves = _pick(int.from_bytes(key, "big"), _PC1, 64)
    c, d = halves >> 28, halves & 0xFFFFFFF
    value = _pick(int.from_bytes(block, "big"), _IP, 64)
    left, right = value >> 32, value & 0xFFFFFFFF
    for shift in _SHIFTS:
        c, d = ((half << shift | half >> (28 - shift)) & 0xFFFFFFF for half in (c, d))
        mixed = _pick(right, _E, 32) ^ _pick(c << 28 | d, _PC2, 56)
        out = 0
        for n, box in enumerate(_S):
            six = mixed >> (42 - 6 * n) & 63
            out = out << 4 | int(box[(six >> 4 & 2 | six & 1) * 16 + (six >> 1 & 15)], 16)
        left, right = right, left ^ _pick(out, _P, 32)
    return _pick(right << 32 | left, _FP, 64).to_bytes(8, "big")


class Refused(Exception):
    pass


class Session:
    """`target` is a port of this machine or the path of a socket."""

    def __init__(self, target, password: str | None = None, timeout: float = 30):
        if isinstance(target, int):
            self.socket = socket.create_connection(("127.0.0.1", target), timeout)
        else:
            self.socket = socket.socket(socket.AF_UNIX)
            self.socket.settimeout(timeout)
            self.socket.connect(target)
        self.take(12)
        self.socket.sendall(b"RFB 003.008\n")
        kinds = self.take(self.take(1)[0])
        self.asks = 2 in kinds
        self.socket.sendall(b"\2" if self.asks else b"\1")
        if self.asks:
            # VNC turns each byte of the password round.
            key = bytes(int(f"{byte:08b}"[::-1], 2) for byte in (password or "").encode()[:8].ljust(8, b"\0"))
            challenge = self.take(16)
            self.socket.sendall(des(key, challenge[:8]) + des(key, challenge[8:]))
        if self.take(4) != bytes(4):
            raise Refused(self.take(struct.unpack(">I", self.take(4))[0]).decode())
        self.socket.sendall(b"\1")
        self.width, self.height = struct.unpack(">HH", self.take(4))
        self.take(16)
        self.name = self.take(struct.unpack(">I", self.take(4))[0]).decode()
        # 32 bits for a pixel, blue first, and only plain pixels.
        self.socket.sendall(struct.pack(">Bxxx4B3H3Bxxx", 0, 32, 24, 0, 1, 255, 255, 255, 16, 8, 0))
        self.socket.sendall(struct.pack(">BxHi", 2, 1, 0))

    def take(self, count: int) -> bytes:
        out = bytearray()
        while len(out) < count:
            piece = self.socket.recv(min(count - len(out), 1 << 20))
            if not piece:
                raise EOFError("the console has ended")
            out += piece
        return bytes(out)

    def picture(self) -> bytes:
        """The whole screen, 4 bytes for a pixel."""
        self.socket.sendall(struct.pack(">BBHHHH", 3, 0, 0, 0, self.width, self.height))
        screen = bytearray(self.width * self.height * 4)
        while True:
            kind = self.take(1)[0]
            if kind == 2:  # bell
                continue
            if kind == 3:  # clipboard
                self.take(struct.unpack(">xxxI", self.take(7))[0])
                continue
            if kind != 0:
                raise ValueError(f"message {kind} of the console")
            for _ in range(struct.unpack(">xH", self.take(3))[0]):
                x, y, width, height, coding = struct.unpack(">4Hi", self.take(12))
                if coding != 0:
                    raise ValueError(f"encoding {coding} was not asked for")
                rows = self.take(width * height * 4)
                for row in range(height):
                    start = ((y + row) * self.width + x) * 4
                    screen[start:start + width * 4] = rows[row * width * 4:(row + 1) * width * 4]
            return bytes(screen)

    def type(self, text: str) -> None:
        for char in text:
            key = 0xFF0D if char == "\n" else ord(char)
            for down in (1, 0):
                self.socket.sendall(struct.pack(">BBxxI", 4, down, key))

    def close(self) -> None:
        self.socket.close()


def ppm(session: Session, screen: bytes) -> bytes:
    colours = bytearray(len(screen) // 4 * 3)
    for to, start in enumerate((2, 1, 0)):
        colours[to::3] = screen[start::4]
    return b"P6 %d %d 255\n" % (session.width, session.height) + colours


if __name__ == "__main__":
    where = sys.argv[1]
    console = Session(int(where) if where.isdigit() else where, *sys.argv[2:3])
    shown = console.picture()
    print(f"{console.name}: {console.width}x{console.height}, {len(set(zip(*[iter(shown)] * 4)))} colours")
    if len(sys.argv) > 3:
        with open(sys.argv[3], "wb") as file:
            file.write(ppm(console, shown))

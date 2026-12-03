#!/usr/bin/env python3
"""card 1441: type text on a Wayland compositor as a keyboard with the
standard evdev keymap (pc+us), through zwp_virtual_keyboard_v1, in raw
Wayland wire protocol. wtype uploads a keymap of its own (keycode 1 for the
first character, 2 for the second, ...), and a viewer that forwards physical
keycodes to a guest then types the wrong keys.

  vkbd.py <text>      lowercase letters, digits and space; "esc" alone is Escape
"""

import array
import os
import socket
import struct
import sys
import tempfile
import time

KEYMAP = b"""xkb_keymap {
  xkb_keycodes { include "evdev+aliases(qwerty)" };
  xkb_types { include "complete" };
  xkb_compat { include "complete" };
  xkb_symbols { include "pc+us+inet(evdev)" };
};
\0"""
CODES = {**{c: k for c, k in zip("qwertyuiop", range(16, 26))},
         **{c: k for c, k in zip("asdfghjkl", range(30, 39))},
         **{c: k for c, k in zip("zxcvbnm", range(44, 51))},
         **{c: k for c, k in zip("1234567890", range(2, 12))}, " ": 57}


class Conn:
    def __init__(self):
        path = os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ.get("WAYLAND_DISPLAY", "wayland-0"))
        self.s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.s.connect(path)
        self.next_id = 2
        self.buf = b""

    def new_id(self):
        i = self.next_id
        self.next_id += 1
        return i

    def send(self, obj, opcode, payload=b"", fds=()):
        msg = struct.pack("<IHH", obj, opcode, 8 + len(payload)) + payload
        if fds:
            self.s.sendmsg([msg], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", fds))])
        else:
            self.s.sendall(msg)

    def read(self):
        while len(self.buf) < 8:
            self.buf += self.s.recv(65536)
        obj, op, size = struct.unpack("<IHH", self.buf[:8])
        while len(self.buf) < size:
            self.buf += self.s.recv(65536)
        body, self.buf = self.buf[8:size], self.buf[size:]
        return obj, op, body


def wl_string(s):
    b = s.encode() + b"\0"
    return struct.pack("<I", len(b)) + b + b"\0" * ((4 - len(b) % 4) % 4)


def parse_string(body, off):
    n = struct.unpack_from("<I", body, off)[0]
    s = body[off + 4:off + 4 + n - 1].decode()
    return s, off + 4 + ((n + 3) & ~3)


def main():
    text = sys.argv[1]
    delay = float(os.environ.get("VKBD_DELAY", "0.15"))
    c = Conn()
    registry = c.new_id()
    c.send(1, 1, struct.pack("<I", registry))  # wl_display.get_registry
    callback = c.new_id()
    c.send(1, 0, struct.pack("<I", callback))  # wl_display.sync
    globals_ = {}
    while True:
        obj, op, body = c.read()
        if obj == registry and op == 0:
            name = struct.unpack_from("<I", body, 0)[0]
            iface, off = parse_string(body, 4)
            version = struct.unpack_from("<I", body, off)[0]
            globals_[iface] = (name, version)
        elif obj == callback:
            break
        elif obj == 1 and op == 0:
            raise SystemExit(f"wayland error: {body!r}")

    def bind(iface, version):
        name, _ = globals_[iface]
        oid = c.new_id()
        c.send(registry, 0, struct.pack("<I", name) + wl_string(iface) + struct.pack("<II", version, oid))
        return oid
    seat = bind("wl_seat", 1)
    manager = bind("zwp_virtual_keyboard_manager_v1", 1)
    kbd = c.new_id()
    c.send(manager, 0, struct.pack("<II", seat, kbd))  # create_virtual_keyboard
    keymap = KEYMAP
    if os.environ.get("VKBD_KEYMAP"):
        keymap = open(os.environ["VKBD_KEYMAP"], "rb").read().rstrip(b"\0") + b"\0"
    with tempfile.TemporaryFile() as f:
        f.write(keymap)
        f.flush()
        c.send(kbd, 0, struct.pack("<II", 1, len(keymap)), fds=[f.fileno()])  # keymap(xkb_v1, fd, size)
        t0 = time.monotonic()

        def ms():
            return int((time.monotonic() - t0) * 1000) & 0xFFFFFFFF
        time.sleep(0.2)

        def type_text(text):
            # "esc" alone is the Escape key (code 1), not three letters.
            for ch in ["esc"] if text == "esc" else text:
                code = 1 if ch == "esc" else CODES[ch]
                c.send(kbd, 1, struct.pack("<III", ms(), code, 1))  # key pressed
                time.sleep(0.03)
                c.send(kbd, 1, struct.pack("<III", ms(), code, 0))  # key released
                time.sleep(delay)
            sync = c.new_id()
            c.send(1, 0, struct.pack("<I", sync))
            while True:
                obj, op, body = c.read()
                if obj == sync:
                    break
                if obj == 1 and op == 0:
                    raise SystemExit(f"wayland error: {body!r}")
        pointer = None
        # VKBD_NO_POINTER=1: a seat with this keyboard and no pointer (F6).
        if "zwlr_virtual_pointer_manager_v1" in globals_ and not os.environ.get("VKBD_NO_POINTER"):
            pmanager = bind("zwlr_virtual_pointer_manager_v1", 1)
            pointer = c.new_id()
            c.send(pmanager, 0, struct.pack("<II", seat, pointer))  # create_virtual_pointer

        def move(x, y):
            # motion_absolute on the 1920x1080 output
            c.send(pointer, 1, struct.pack("<IIIII", ms(), x, y, 1920, 1080))
            c.send(pointer, 4)

        def click(x, y, button=0x110):
            move(x, y)
            time.sleep(0.15)
            c.send(pointer, 2, struct.pack("<III", ms(), button, 1))
            c.send(pointer, 4)
            time.sleep(0.08)
            c.send(pointer, 2, struct.pack("<III", ms(), button, 0))
            c.send(pointer, 4)

        def handle(line):
            parts = line.split()
            if parts and parts[0] in ("move", "click", "rclick"):
                action, x, y = parts
                if action == "move":
                    move(int(x), int(y))
                else:
                    click(int(x), int(y), 0x110 if action == "click" else 0x111)
                sync = c.new_id()
                c.send(1, 0, struct.pack("<I", sync))
                while True:
                    obj, op, body = c.read()
                    if obj == sync:
                        break
                    if obj == 1 and op == 0:
                        raise SystemExit(f"wayland error: {body!r}")
            else:
                type_text(line)
        if text == "--serve":
            # A keyboard that stays in the seat, as a desktop's does: the
            # lines of the FIFO are typed on it.
            fifo = sys.argv[2]
            print("serving", fifo, flush=True)
            while True:
                with open(fifo) as f:
                    for line in f:
                        handle(line.strip())
                        print(f"did {line.strip()!r}", flush=True)
        type_text(text)
        time.sleep(float(os.environ.get("VKBD_HOLD", "0")))
    print(f"typed {text!r} with the evdev keymap")


if __name__ == "__main__":
    main()

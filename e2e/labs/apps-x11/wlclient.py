"""A minimal Wayland client with no libraries: it maps one xdg_toplevel titled
after its first argument, from a wl_shm buffer, and keeps it mapped until
killed, or exits at once with the code in its second argument. The image
carries Python and no Wayland client, so this is the guest program
`vmlab app run` shares over waypipe."""

import os
import socket
import struct
import sys

WIDTH, HEIGHT = 200, 100


class Conn:
    def __init__(self, path: str):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(path)
        self.next_id = 2
        self.buf = b""
        self.names = {1: "wl_display"}

    def new(self, interface: str) -> int:
        oid = self.next_id
        self.next_id += 1
        self.names[oid] = interface
        return oid

    def send(self, oid: int, opcode: int, args: bytes = b"", fds: list[int] = ()) -> None:
        msg = struct.pack("<IHH", oid, opcode, 8 + len(args)) + args
        if fds:
            socket.send_fds(self.sock, [msg], list(fds))
        else:
            self.sock.sendall(msg)

    def event(self) -> tuple[int, int, bytes]:
        while True:
            if len(self.buf) >= 8:
                oid, opcode, size = struct.unpack_from("<IHH", self.buf)
                if len(self.buf) >= size:
                    body = self.buf[8:size]
                    self.buf = self.buf[size:]
                    return oid, opcode, body
            chunk = self.sock.recv(65536)
            if not chunk:
                raise SystemExit("the compositor closed the connection")
            self.buf += chunk


def string(s: str) -> bytes:
    b = s.encode() + b"\0"
    return struct.pack("<I", len(b)) + b + b"\0" * (-len(b) % 4)


def read_string(body: bytes, off: int) -> tuple[str, int]:
    (n,) = struct.unpack_from("<I", body, off)
    s = body[off + 4 : off + 4 + n - 1].decode()
    return s, off + 4 + n + (-n % 4)


def main() -> None:
    title = sys.argv[1]
    if len(sys.argv) > 2:
        raise SystemExit(int(sys.argv[2]))
    display = os.environ.get("WAYLAND_DISPLAY", "wayland-0")
    if not display.startswith("/"):
        display = os.path.join(os.environ["XDG_RUNTIME_DIR"], display)
    c = Conn(display)

    registry = c.new("wl_registry")
    c.send(1, 1, struct.pack("<I", registry))  # wl_display.get_registry
    done = c.new("wl_callback")
    c.send(1, 0, struct.pack("<I", done))  # wl_display.sync
    globals_ = {}
    while True:
        oid, opcode, body = c.event()
        if oid == 1 and opcode == 0:  # wl_display.error
            message, _ = read_string(body, 8)
            raise SystemExit(f"the compositor reported an error: {message}")
        if oid == registry and opcode == 0:  # wl_registry.global
            (name,) = struct.unpack_from("<I", body)
            interface, off = read_string(body, 4)
            (version,) = struct.unpack_from("<I", body, off)
            globals_[interface] = (name, version)
        if oid == done:
            break
    for need in ("wl_compositor", "wl_shm", "xdg_wm_base"):
        if need not in globals_:
            raise SystemExit(f"the compositor offers no {need}")

    def bind(interface: str, version: int) -> int:
        oid = c.new(interface)
        name, _ = globals_[interface]
        c.send(registry, 0, struct.pack("<I", name) + string(interface) + struct.pack("<II", version, oid))
        return oid

    compositor = bind("wl_compositor", 1)
    shm = bind("wl_shm", 1)
    wm_base = bind("xdg_wm_base", 1)

    surface = c.new("wl_surface")
    c.send(compositor, 0, struct.pack("<I", surface))  # create_surface
    xdg_surface = c.new("xdg_surface")
    c.send(wm_base, 2, struct.pack("<II", xdg_surface, surface))  # get_xdg_surface
    toplevel = c.new("xdg_toplevel")
    c.send(xdg_surface, 1, struct.pack("<I", toplevel))  # get_toplevel
    c.send(toplevel, 2, string(title))  # set_title
    c.send(toplevel, 3, string(title))  # set_app_id
    c.send(surface, 6)  # commit, for the first configure

    stride = WIDTH * 4
    size = stride * HEIGHT
    fd = os.memfd_create("wlclient")
    os.write(fd, b"\xff" * size)
    pool = c.new("wl_shm_pool")
    c.send(shm, 0, struct.pack("<Ii", pool, size), [fd])  # create_pool
    os.close(fd)
    buffer = c.new("wl_buffer")
    c.send(pool, 0, struct.pack("<IiiiiI", buffer, 0, WIDTH, HEIGHT, stride, 1))  # xrgb8888

    mapped = False
    while True:
        oid, opcode, body = c.event()
        if oid == 1 and opcode == 0:  # wl_display.error
            message, _ = read_string(body, 8)
            raise SystemExit(f"the compositor reported an error: {message}")
        if oid == wm_base and opcode == 0:  # ping
            c.send(wm_base, 3, body[:4])  # pong
        elif oid == xdg_surface and opcode == 0:  # configure
            c.send(xdg_surface, 4, body[:4])  # ack_configure
            if not mapped:
                c.send(surface, 1, struct.pack("<Iii", buffer, 0, 0))  # attach
                c.send(surface, 2, struct.pack("<iiii", 0, 0, WIDTH, HEIGHT))  # damage
                mapped = True
            c.send(surface, 6)  # commit
        elif oid == toplevel and opcode == 1:  # close
            return


main()

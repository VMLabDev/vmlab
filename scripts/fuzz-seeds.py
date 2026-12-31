"""Generate small binary seeds for the fuzz targets."""

import gzip
import json
from pathlib import Path
import struct
import sys
import tarfile


root = Path(sys.argv[1])
archives = root / "archive" / "corpus"
archives.mkdir(parents=True, exist_ok=True)


def member(path, kind=tarfile.REGTYPE, link=""):
    entry = tarfile.TarInfo(path)
    entry.type = kind
    entry.linkname = link
    return entry.tobuf()


end = bytes(1024)
layer = (member("etc/a") + member("alias", tarfile.LNKTYPE, "etc/a")
         + member("etc/.wh.a") + member("etc/.wh..wh..opq") + end)
(archives / "layer").write_bytes(layer)
(archives / "layer-gzip").write_bytes(gzip.compress(layer, mtime=0))
disk = member("disk.qcow2")
(archives / "template").write_bytes(disk + member("variants/test/disk.qcow2") + end)
(archives / "duplicate").write_bytes(disk + disk + end)
(archives / "parent").write_bytes(member("../outside") + end)
(archives / "absolute").write_bytes(member("/disk.qcow2") + end)
(archives / "symlink").write_bytes(member("disk.qcow2", tarfile.SYMTYPE, "../outside") + end)

image = bytearray(4 * 512)
# v2, no backing, 512-byte clusters, 1 MiB virtual size, no encryption,
# 32 L1 entries at cluster 1, refcount table at cluster 2, no snapshots.
struct.pack_into(
    ">IIQIIQIIQQIIQ", image, 0,
    0x514649FB, 2, 0, 0, 9, 1 << 20, 0, 32, 512, 1024, 1, 0, 0,
)
struct.pack_into(">Q", image, 1024, 1536)
for cluster in range(4):
    struct.pack_into(">H", image, 1536 + cluster * 2, 1)
qcow = root / "qcow2" / "corpus"
qcow.mkdir(parents=True, exist_ok=True)
(qcow / "empty-v2").write_bytes(image)
# Exercise parsing beyond the empty snapshot fast path as well.
struct.pack_into(">I", image, 60, 1)
struct.pack_into(">Q", image, 64, 2048)
image.extend(bytearray(1024))
struct.pack_into(">QIHHIIQII", image, 2048, 2560, 32, 1, 4, 0, 0, 0, 0, 0)
image[2088:2093] = b"1seed"
for cluster in [4, 5]:
    struct.pack_into(">H", image, 1536 + cluster * 2, 1)
(qcow / "snapshot-v2").write_bytes(image)

agent = root / "agent_proto" / "corpus"
agent.mkdir(parents=True, exist_ok=True)
payload = json.dumps({"type": "hello", "proto_version": 1, "token": "seed"}).encode()
(agent / "hello").write_bytes(b"VMLB" + struct.pack("<IBI", len(payload), 0, 0) + payload)
(agent / "data").write_bytes(b"VMLB" + struct.pack("<IBI", 3, 1, 7) + b"abc")

channels = root / "agent_records" / "corpus"
channels.mkdir(parents=True, exist_ok=True)
reply = b'{"id":1,"reply":"data"}'
(channels / "fileops").write_bytes(struct.pack("<II", len(reply), 3) + reply + b"abc")
for name, record in [
    ("watch", b'{"record":"batch","entries":[{"path":"file"}]}'),
    ("app", b'{"record":"window_closed","id":1}'),
]:
    (channels / name).write_bytes((struct.pack("<I", len(record)) + record) * 2)


def checksum(data):
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack(f">{len(data) // 2}H", data))
    while total > 0xFFFF:
        total = (total & 0xFFFF) + (total >> 16)
    return ~total & 0xFFFF


def ipv4(src, dst, proto, payload):
    head = struct.pack(">BBHHHBBH4s4s", 0x45, 0, 20 + len(payload), 1, 0, 64, proto, 0, src, dst)
    return head[:10] + struct.pack(">H", checksum(head)) + head[12:] + payload


def udp(src, dst, sport, dport, payload):
    head = struct.pack(">HHHH", sport, dport, 8 + len(payload), 0)
    pseudo = src + dst + struct.pack(">BBH", 0, 17, 8 + len(payload))
    return head[:6] + struct.pack(">H", checksum(pseudo + head + payload) or 0xFFFF) + payload


def ethernet(dst, src, payload):
    return dst + src + b"\x08\x00" + payload


def records(*frames):
    """The net_frame input: each frame behind a 2-byte big-endian length."""
    return b"".join(struct.pack(">H", len(frame)) + frame for frame in frames)


GATEWAY = bytes([10, 213, 1, 1])
GATEWAY_MAC = bytes([0x52, 0x56, 0, 0, 0, 1])
CLIENT = bytes([10, 213, 1, 2])
CLIENT_MAC = bytes([0x02, 0, 0, 0, 0, 9])
ANY, EVERYONE = bytes(4), b"\xff" * 4


def dhcp(kind, options=b""):
    bootp = bytearray(240)
    bootp[0:4] = bytes([1, 1, 6, 0])
    bootp[4:8] = b"seed"
    bootp[28:34] = CLIENT_MAC
    bootp[236:240] = bytes([99, 130, 83, 99])
    bootp += bytes([53, 1, kind]) + options + b"\xff"
    return ethernet(b"\xff" * 6, CLIENT_MAC, ipv4(ANY, EVERYONE, 17, udp(ANY, EVERYONE, 68, 67, bytes(bootp))))


def dns(name, qtype=1):
    labels = b"".join(bytes([len(part)]) + part.encode() for part in name.split("."))
    query = struct.pack(">HHHHHH", 7, 0x0100, 1, 0, 0, 0) + labels + b"\0" + struct.pack(">HH", qtype, 1)
    return ethernet(GATEWAY_MAC, CLIENT_MAC, ipv4(CLIENT, GATEWAY, 17, udp(CLIENT, GATEWAY, 40000, 53, query)))


net = root / "net_frame" / "corpus"
net.mkdir(parents=True, exist_ok=True)
requested = bytes([50, 4]) + CLIENT + bytes([54, 4]) + GATEWAY
(net / "dhcp-lease").write_bytes(
    records(dhcp(1), dhcp(3, requested), dhcp(4, requested), dhcp(1), dhcp(7))
)
(net / "dns-queries").write_bytes(
    records(
        dns("web.vmlab.internal"),
        dns("a.apps.vmlab.internal"),
        dns("x.blocked.test"),
        dns("example.org", 28),
    )
)
arp = struct.pack(">HHBBH", 1, 0x0800, 6, 4, 1) + CLIENT_MAC + CLIENT + bytes(6) + GATEWAY
echo = bytearray(struct.pack(">BBHHH", 8, 0, 0, 1, 1) + b"ping")
struct.pack_into(">H", echo, 2, checksum(bytes(echo)))
tcp = struct.pack(">HHIIBBHHH", 40000, 80, 1, 0, 0x60, 2, 65535, 0, 0) + bytes([2, 4, 5, 180])
(net / "arp-icmp-tcp").write_bytes(
    records(
        b"\xff" * 6 + CLIENT_MAC + b"\x08\x06" + arp,
        ethernet(GATEWAY_MAC, CLIENT_MAC, ipv4(CLIENT, GATEWAY, 1, bytes(echo))),
        ethernet(GATEWAY_MAC, CLIENT_MAC, ipv4(CLIENT, GATEWAY, 6, tcp)),
    )
)


def vnet(mtu, flags, gso_type, gso_size, csum_start, csum_offset, frame, queue=0):
    """The vnet_offload input: the port MTU, then one vnet stream record body."""
    header = struct.pack("<BBHHHH", flags, gso_type, 0, gso_size, csum_start, csum_offset) + bytes(2)
    return struct.pack(">HHH", mtu, 1, queue) + header + frame


offload = root / "vnet_offload" / "corpus"
offload.mkdir(parents=True, exist_ok=True)
segment = struct.pack(">HHIIBBHHH", 40000, 80, 1, 1, 0x50, 0x18, 65535, 0, 0) + b"x" * 4000
big_tcp4 = ethernet(GATEWAY_MAC, CLIENT_MAC, ipv4(CLIENT, GATEWAY, 6, segment))
(offload / "tso4").write_bytes(vnet(1500, 1, 1, 1460, 34, 16, big_tcp4))
tagged = big_tcp4[:12] + b"\x81\x00\x00\x05" + big_tcp4[12:]
(offload / "tso4-vlan").write_bytes(vnet(1500, 1, 1, 1460, 38, 16, tagged))
datagram = struct.pack(">HHHH", 40000, 53, 8 + 3000, 0) + b"y" * 3000
big_udp4 = ethernet(GATEWAY_MAC, CLIENT_MAC, ipv4(CLIENT, GATEWAY, 17, datagram))
(offload / "uso4").write_bytes(vnet(1500, 1, 5, 1000, 34, 6, big_udp4))
ipv6 = struct.pack(">IHBB", 6 << 28, len(segment), 6, 64) + bytes(15) + b"\1" + bytes(15) + b"\2"
big_tcp6 = GATEWAY_MAC + CLIENT_MAC + b"\x86\xdd" + ipv6 + segment
(offload / "tso6").write_bytes(vnet(1500, 1, 4, 1440, 54, 16, big_tcp6))
small = ethernet(GATEWAY_MAC, CLIENT_MAC, ipv4(CLIENT, GATEWAY, 17, datagram[:8] + b"abc"))
(offload / "partial-checksum").write_bytes(vnet(1500, 1, 0, 0, 34, 6, small))
(offload / "plain").write_bytes(vnet(1500, 0, 0, 0, 0, 0, small))

# The readers of the macOS boot set (card #1699): the first byte is the mode of
# `vmlab-hv-firmware/src/apple/fuzzing.rs` (0 container, 1 LZFSE stream). The
# streams are the decoder's fixtures, made from made-up bytes; the container is
# built here, in the build directory only: no file with an Image4 header is
# in the checkout (C2).
fixtures = Path(__file__).resolve().parent.parent / "hv/crates/vmlab-hv-firmware/src/apple/lzfse/fixtures"


def der(tag, contents):
    length = len(contents)
    if length < 0x80:
        head = bytes([length])
    else:
        digits = length.to_bytes((length.bit_length() + 7) // 8, "big")
        head = bytes([0x80 | len(digits)]) + digits
    return bytes([tag]) + head + contents


boot_set = root / "apple_boot_set" / "corpus"
boot_set.mkdir(parents=True, exist_ok=True)
for name in ["lzvn", "fse", "raw", "run"]:
    stream = (fixtures / f"{name}.lzfse").read_bytes()
    (boot_set / f"stream-{name}").write_bytes(b"\1" + stream)
run = (fixtures / "run.lzfse").read_bytes()
size = der(0x02, (100000).to_bytes(3, "big"))
container = der(0x30, b"".join([
    der(0x16, b"IM4P"), der(0x16, b"krnl"), der(0x16, b"seed"), der(0x04, run),
    der(0x30, der(0x02, b"\1") + size),
]))
(boot_set / "container-run").write_bytes(b"\0" + container)

# apple_agx: patches of eight bytes over a job of `agx/fuzzing.rs`, and one
# byte that picks the scene (none is the render of 13.5, 1 to 3 are the jobs of
# 27.3.1); no patch is the job as the driver lays it out, and the patch of a
# work queue's write pointer reaches the ring's bounds.
agx = root / "apple_agx" / "corpus"
agx.mkdir(parents=True, exist_ok=True)
(agx / "scene").write_bytes(b"")
for pick in range(1, 4):
    (agx / f"scene-27-{pick}").write_bytes(bytes([pick]))
(agx / "ring-bound").write_bytes((0x2_0000 + 0xd_0600 + 0x50).to_bytes(4, "little") + (0xffff).to_bytes(4, "little"))

# fuse: a session of FUSE requests in the form of `virtio/fs/fuzzing.rs`
# (flags, then `split: u8`, `reply: u16`, `len: u16` and the request); the
# harness sends INIT first. Node ids count up from 2 in lookup order.
fuse = root / "fuse" / "corpus"
fuse.mkdir(parents=True, exist_ok=True)


def fuse_request(opcode, unique, nodeid, body=b""):
    header = struct.pack("<IIQQIIII", 40 + len(body), opcode, unique, nodeid, 0, 0, 0, 0)
    return header + body


def fuse_frame(request, reply=8192, split=16):
    return struct.pack("<BHH", split, reply, len(request)) + request


def fuse_session(*requests, flags=0):
    return bytes([flags]) + b"".join(fuse_frame(r) for r in requests)


LOOKUP, GETATTR, SETATTR, READLINK, SYMLINK, MKNOD, MKDIR = 1, 3, 4, 5, 6, 8, 9
UNLINK, RENAME, LINK, OPEN, READ, WRITE, OPENDIR = 10, 12, 13, 14, 15, 16, 27
CREATE, READDIRPLUS, RENAME2, LSEEK = 35, 44, 45, 46
io = struct.pack("<QQII", 1, 0, 4096, 0) + bytes(16)
(fuse / "read-hello").write_bytes(fuse_session(
    fuse_request(LOOKUP, 1, 1, b"hello\0"), fuse_request(OPEN, 2, 2, bytes(8)),
    fuse_request(READ, 3, 2, io), fuse_request(LSEEK, 4, 2, struct.pack("<QQII", 1, 0, 3, 0))))
(fuse / "escape").write_bytes(fuse_session(
    fuse_request(LOOKUP, 1, 1, b"escape\0"), fuse_request(READLINK, 2, 2),
    fuse_request(LOOKUP, 3, 2, b"marker\0"), fuse_request(LOOKUP, 4, 1, b"..\0"),
    fuse_request(LOOKUP, 5, 1, b"absolute\0"), fuse_request(OPEN, 6, 3, bytes(8))))
(fuse / "listing").write_bytes(fuse_session(
    fuse_request(OPENDIR, 1, 1, bytes(8)),
    fuse_request(READDIRPLUS, 2, 1, struct.pack("<QQII", 1, 0, 8192, 0) + bytes(16)),
    fuse_request(LOOKUP, 3, 1, b"sub\0"), fuse_request(GETATTR, 4, 2, bytes(16))))
(fuse / "mutate").write_bytes(fuse_session(
    fuse_request(CREATE, 1, 1, struct.pack("<IIII", 0o102, 0o100644, 0, 0) + b"new\0"),
    fuse_request(WRITE, 2, 2, struct.pack("<QQII", 1, 0, 5, 0) + bytes(16) + b"guest"),
    fuse_request(MKDIR, 3, 1, struct.pack("<II", 0o755, 0) + b"dir\0"),
    fuse_request(RENAME, 4, 1, struct.pack("<Q", 1) + b"new\0renamed\0"),
    fuse_request(RENAME2, 5, 1, struct.pack("<QII", 3, 0, 0) + b"renamed\0moved\0"),
    fuse_request(SYMLINK, 6, 1, b"made\0../outside/marker\0"),
    fuse_request(LINK, 7, 1, struct.pack("<Q", 2) + b"hard\0"),
    fuse_request(MKNOD, 8, 1, struct.pack("<IIII", 0o10644, 0, 0, 0) + b"fifo\0"),
    fuse_request(SETATTR, 9, 2, struct.pack("<IIQQ", 1 | 8, 0, 0, 0) + bytes(44) + struct.pack("<I", 0o777) + bytes(16)),
    fuse_request(UNLINK, 10, 1, b"hard\0")))
(fuse / "read-only").write_bytes(fuse_session(
    fuse_request(CREATE, 1, 1, struct.pack("<IIII", 0o102, 0o100644, 0, 0) + b"new\0"), flags=1))

# rfb_client: a mode byte (even streams, odd captures), then a server's
# bytes: the version, security None, a 4x2 ServerInit named "test".
rfb = root / "rfb_client" / "corpus"
rfb.mkdir(parents=True, exist_ok=True)


def rfb_rect(x, y, w, h, encoding, payload=b""):
    return struct.pack(">HHHHi", x, y, w, h, encoding) + payload


def rfb_update(*rects):
    return struct.pack(">BBH", 0, 0, len(rects)) + b"".join(rects)


rfb_hello = (b"RFB 003.008\n" + bytes([1, 1]) + struct.pack(">I", 0)
             + struct.pack(">HH", 4, 2) + bytes([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0])
             + struct.pack(">I", 4) + b"test")
screen = rfb_rect(0, 0, 4, 2, 0, bytes(range(32)))
(rfb / "capture").write_bytes(b"\x01" + rfb_hello + bytes([2]) + rfb_update(screen))
(rfb / "capture-resize").write_bytes(
    b"\x01" + rfb_hello + rfb_update(rfb_rect(0, 0, 2, 2, -223))
    + rfb_update(rfb_rect(0, 0, 2, 2, 0, bytes(16))))
(rfb / "stream").write_bytes(
    b"\x00" + rfb_hello
    + rfb_update(screen, rfb_rect(1, 1, 2, 2, -314, struct.pack(">i", 0) + bytes([9, 8, 7, 255] * 4)),
                 rfb_rect(0, 0, 2, 2, -239, bytes(16) + bytes([0x80, 0x40])),
                 rfb_rect(0, 0, 0, 0, -261, b"\x01"), rfb_rect(0, 0, 0, 0, -224))
    + bytes([2]) + struct.pack(">BBBBI", 3, 0, 0, 0, 3) + b"cut"
    + struct.pack(">BBHH", 1, 0, 0, 1) + bytes(6)
    + rfb_update(rfb_rect(0, 0, 8, 4, -223)) + rfb_update(rfb_rect(0, 0, 8, 4, 0, bytes(128))))
(rfb / "refused").write_bytes(b"\x00RFB 003.008\n\x00" + struct.pack(">I", 6) + b"denied")

# record_core: fps, idle compression, wait-for-frame, then events, each a
# 2-byte clock step and an opcode.
core = root / "record_core" / "corpus"
core.mkdir(parents=True, exist_ok=True)


def core_event(step, op, body=b""):
    return struct.pack(">HB", step, op) + body


(core / "session").write_bytes(
    bytes([29, 2]) + struct.pack(">H", 200) + bytes([0])
    + core_event(0, 0, struct.pack(">HH", 8, 4))
    + core_event(100, 3, struct.pack(">HHHHH", 0, 0, 8, 4, 128) + bytes(range(128)))
    + core_event(100, 4, struct.pack(">HHHHB", 1, 1, 2, 2, 1) + bytes([200, 100, 50, 255] * 4))
    + core_event(100, 6, struct.pack(">iiB", 4, 2, 1))
    + core_event(100, 7, bytes([3, 1]) + struct.pack(">i", 3) + bytes([1]) + struct.pack(">i", 1))
    + core_event(2000, 8)
    + core_event(100, 2, struct.pack(">HH", 16, 9))
    + core_event(100, 5, struct.pack(">HHHHB", 0, 0, 0, 3, 1))
    + core_event(100, 1) + core_event(30000, 8) + core_event(0, 9))

# The storage models (`ahci`, `ide`, `virtio_blk`): setup bytes, then a
# script of operations, the same seeds as the `seed()` of each body's tests
# in `hv/crates/vmlab-hv-devices/src` (`ahci/fuzzing.rs`, `ide/fuzzing.rs`,
# `virtio/block_fuzzing.rs`).


def storage_fill(op, at, data):
    return bytes([op]) + struct.pack("<IH", at, len(data)) + data


ahci = root / "ahci" / "corpus"
ahci.mkdir(parents=True, exist_ok=True)
header = bytearray(32)
header[0], header[2] = 5, 1
struct.pack_into("<I", header, 8, 0x8000)
table = bytearray(0x90)
table[0:4] = bytes([0x27, 0x80, 0x25, 0])
table[7], table[12] = 0x40, 8
struct.pack_into("<QxxxxI", table, 0x80, 0x3FF00, 4095 | 1 << 31)
(ahci / "read-dma").write_bytes(
    bytes([0, 1, 0]) + storage_fill(6, 0x1000, bytes(header))
    + storage_fill(6, 0x8000, bytes(table))
    + bytes([0]) + struct.pack("<HBQ", 0x138, 2, 1) + bytes([9, 8]))

ide = root / "ide" / "corpus"
ide.mkdir(parents=True, exist_ok=True)
script = bytes([0, 1, 0])
for offset, value in [(2, 1), (3, 0), (4, 0), (5, 0), (6, 0xE0), (7, 0x20)]:
    script += bytes([0, offset, value])
script += bytes([3, 0]) + struct.pack("<H", 256)
script += storage_fill(10, 0x9000, struct.pack("<IHxB", 0x3F800, 4096, 0x80))
script += bytes([6, 4, 2]) + struct.pack("<I", 0x9000)
for offset, value in [(2, 8), (6, 0xE0), (7, 0xC8)]:
    script += bytes([0, offset, value])
script += bytes([6, 0, 0]) + struct.pack("<I", 9) + bytes([12])
(ide / "pio-and-dma").write_bytes(script)


def virtq_desc(addr, length, flags, next_):
    return struct.pack("<QIHH", addr, length, flags, next_)


def blk_header(kind, sector):
    return struct.pack("<IIQ", kind, 0, sector)


blk = root / "virtio_blk" / "corpus"
blk.mkdir(parents=True, exist_ok=True)
script = (bytes([0, 1]) + storage_fill(7, 0x5000, blk_header(0, 1))
          + storage_fill(7, 0x5010, blk_header(1, 2))
          + storage_fill(7, 0x5020, blk_header(4, 0)))
script += storage_fill(7, 0x1000, virtq_desc(0x5000, 16, 1, 1)
                       + virtq_desc(0x3F000, 0x1000, 3, 2)
                       + virtq_desc(0x40000, 0x3000, 3, 3)
                       + virtq_desc(0x5100, 1, 2, 0)
                       + virtq_desc(0x6000, 48, 4, 0)
                       + virtq_desc(0x5020, 16, 1, 6)
                       + virtq_desc(0x5102, 1, 2, 0))
script += storage_fill(7, 0x6000, virtq_desc(0x5010, 16, 1, 1)
                       + virtq_desc(0x7000, 512, 1, 2)
                       + virtq_desc(0x5101, 1, 2, 0))
script += storage_fill(7, 0x2000, bytes([0, 0, 3, 0, 0, 0, 4, 0, 5, 0]))
script += bytes([5, 0, 9, 8])
(blk / "requests").write_bytes(script)
(blk / "requests-woken").write_bytes(bytes([8]) + script[1:])

# The vmstate stream (`snapshot_format`, `snapshot/format/fuzzing.rs` in
# `vmlab-hv-vmm`): byte 0 picks the mode, byte 1 a read failure (none). Mode
# 1 with no patches is the body's made-up stream as it is.
vmstate = root / "snapshot_format" / "corpus"
vmstate.mkdir(parents=True, exist_ok=True)
(vmstate / "made-up").write_bytes(bytes([1, 0]))
(vmstate / "made-up-read-fails").write_bytes(bytes([1, 9]))

# The device models' restore (`device_state`, `state_fuzzing.rs` in
# `vmlab-hv-devices`): one input a model, its own state restored with no
# patch, then a round trip (op 5) and a register read (op 1).
states = root / "device_state" / "corpus"
states.mkdir(parents=True, exist_ok=True)
for pick in range(14):
    (states / f"model-{pick}").write_bytes(
        bytes([pick, 0, 0, 0, 5, 1, 0, 0, 0, 0]) + bytes(8))

# The X11 setup of a shared app (`x11_setup`, `appshare/x11.rs`): byte 0
# picks the cookies (0: the client's own, so a right name is accepted), then
# a client's setup in each byte order with a request behind it.
x11 = root / "x11_setup" / "corpus"
x11.mkdir(parents=True, exist_ok=True)
for order, pack in ((b"l", "<"), (b"B", ">")):
    name, cookie = b"MIT-MAGIC-COOKIE-1", bytes(range(16))
    setup = (order + b"\0" + struct.pack(pack + "HHHH", 11, 0, len(name), len(cookie))
             + b"\0\0" + name + b"\0\0" + cookie)
    tag = order.decode()
    (x11 / f"setup-{tag}").write_bytes(bytes([0]) + setup + b"\x62\0\x01\0")
    (x11 / f"setup-{tag}-refused").write_bytes(bytes([1]) + setup)

# The NAT engine's TCP flows (`nat_tcp`, `net/nat/fuzzing.rs`): an MTU, then
# ops of a slot (high nibble) and a kind (low nibble). A SYN with a pipe and
# an MSS, the ACK of the SYN-ACK with 300 bytes, a host read and write, a
# second, a host shutdown, then past the idle reset.
nat = root / "nat_tcp" / "corpus"
nat.mkdir(parents=True, exist_ok=True)


def nat_segment(slot, flags, seq_off, length):
    return bytes([slot << 4 | 1, 0, flags]) + struct.pack(">hhHH", seq_off, 0, 0xFFFF, length)


flow = (bytes([0x05, 0x96])
        + bytes([0x10]) + struct.pack(">I", 0xFFFFFFF0) + bytes([0, 0x0F, 0xFF, 1, 0x05, 0xB4, 0xFF, 0xFF])
        + nat_segment(1, 0x10, 0, 300)
        + bytes([0x16, 0x10, 0, 0x15, 0x01, 0x00, 0x19, 20, 0x17, 0x19, 255]))
(nat / "flow").write_bytes(flow)
# The engine opens a connection to slot 4's port; the guest answers SYN-ACK.
active = (bytes([0, 0, 0x4A, 0x19, 1])
          + bytes([0x41, 0, 0x12]) + struct.pack(">hhHH", 0, 0, 0xFFFF, 0)
          + bytes([0x45, 0x01, 0x00, 0x41, 0, 0x10]) + struct.pack(">hhHH", 0, 0, 0xFFFF, 100)
          + bytes([0x46, 0x10, 0]))
(nat / "active").write_bytes(active)

# The device targets of #2638 (`xhci`, `uhci`, `e1000`, `virtio_gpu`): a
# setup byte, then a script of operations, the same seeds as the `seed()`
# functions of the bodies' tests in `hv/crates/vmlab-hv-devices/src`
# (`usb/fuzzing.rs`, `nic/e1000/fuzzing.rs`, `virtio/gpu/fuzzing.rs`).


def device_fill(op, at, data):
    return bytes([op]) + struct.pack("<IH", at, len(data)) + data


def xhci_trb(parameter, status, control):
    return struct.pack("<QII", parameter, status, control | 1)


xhci = root / "xhci" / "corpus"
xhci.mkdir(parents=True, exist_ok=True)
script = bytes([0]) + bytes([0]) + struct.pack("<HBQ", 0x480, 2, 0x210)
script += device_fill(4, 0x1000, xhci_trb(0, 0, 9 << 10) + xhci_trb(0x6000, 0, 11 << 10 | 1 << 24))
script += device_fill(4, 0x4008, struct.pack("<Q", 0x5000))
context = bytearray(0x60)
struct.pack_into("<I", context, 4, 3)
struct.pack_into("<II", context, 0x20, 3 << 20 | 1 << 27, 5 << 16)
struct.pack_into("<IQ", context, 0x44, 4 << 3 | 64 << 16, 0x7001)
script += device_fill(4, 0x6000, bytes(context))
setup = struct.unpack("<Q", bytes([0x80, 6, 0, 1, 0, 0, 18, 0]))[0]
script += device_fill(4, 0x7000, xhci_trb(setup, 8, 2 << 10 | 64 | 3 << 16)
                      + xhci_trb(0x9000, 18, 3 << 10 | 4 | 1 << 16)
                      + xhci_trb(0, 0, 4 << 10 | 32))
script += bytes([5, 0, 0, 5, 1, 1, 6, 7, 0x10, 0, 0x20, 0, 1, 0, 8, 1, 10, 9])
(xhci / "enumerate").write_bytes(script)
(xhci / "enumerate-hub").write_bytes(bytes([2]) + script[1:])

uhci = root / "uhci" / "corpus"
uhci.mkdir(parents=True, exist_ok=True)


def uhci_td(link, pid, length, buffer):
    token = pid | ((length - 1) & 0x7FF) << 21
    return struct.pack("<IIII", link, 1 << 23 | 3 << 27, token, buffer)


script = bytes([0]) + device_fill(4, 0x1000, struct.pack("<I", 0x2002) * 16)
script += device_fill(4, 0x2000, struct.pack("<II", 1, 0x2020) + bytes(24)
                      + uhci_td(0x2034, 0x2D, 8, 0x3000)
                      + uhci_td(0x2044, 0x69, 18, 0x3100)
                      + uhci_td(1, 0xE1, 0, 0))
script += device_fill(4, 0x3000, bytes([0x80, 6, 0, 1, 0, 0, 18, 0]))
script += bytes([5]) + struct.pack("<I", 3_000_000) + bytes([6, 0x10, 0, 0x20, 0, 1, 0, 8, 7])
(uhci / "get-descriptor").write_bytes(script)
(uhci / "get-descriptor-hub").write_bytes(bytes([2]) + script[1:])

e1000 = root / "e1000" / "corpus"
e1000.mkdir(parents=True, exist_ok=True)


def tcp_frame(payload):
    frame = bytearray(54 + payload)
    frame[0:6] = bytes([0x52, 0x54, 0x00, 0x26, 0x38, 0x01])
    frame[6:12] = bytes([0x52, 0x54, 0, 0, 0, 2])
    frame[12:14] = bytes([8, 0])
    frame[14] = 0x45
    frame[16:18] = struct.pack(">H", 40 + payload)
    frame[22], frame[23] = 64, 6
    frame[26:34] = bytes([10, 0, 0, 2, 10, 0, 0, 1])
    frame[34:38] = bytes([0x30, 0x39, 0, 80])
    frame[46], frame[47] = 0x50, 0x18
    for i in range(payload):
        frame[54 + i] = i & 0xFF
    return bytes(frame)


legacy = struct.pack("<QHBBBBH", 0x8000, 60, 0, 0x0B, 0, 0, 0)
tso_context = bytes([14, 24, 33, 0, 34, 50, 0, 0, 0, 0, 0, 0x2F, 0, 54]) + struct.pack("<H", 1000)
tso_data = bytearray(struct.pack("<QI", 0x8000, 3054 | 1 << 20) + bytes([0, 3, 0, 0]))
tso_data[11] = 0x2D
script = bytes([0]) + device_fill(4, 0x8000, tcp_frame(3000))
script += device_fill(4, 0x1000, legacy + tso_context + bytes(tso_data))
script += bytes([11, 0]) + struct.pack("<H", 3)
broadcast = (bytes([0xFF] * 6) + bytes([0x52, 0x54, 0, 0, 0, 2, 8, 6])).ljust(60, b"\0")
for frame in [tcp_frame(100), broadcast]:
    script += bytes([5]) + struct.pack("<H", len(frame)) + frame
script += bytes([6, 0xFF, 0xFF, 7, 10, 1]) + struct.pack("<I", 0xC0) + bytes([2]) + bytes(8)
(e1000 / "segment-and-receive").write_bytes(script)

gpu = root / "virtio_gpu" / "corpus"
gpu.mkdir(parents=True, exist_ok=True)


def gpu_command(head, kind, words):
    request = struct.pack("<I", kind) + bytes(20) + b"".join(struct.pack("<I", w) for w in words)
    return bytes([11, head]) + struct.pack("<HH", len(request), 0x800) + request


pixels = b"".join(struct.pack("<I", i | 0xFF000000) for i in range(64 * 64))
script = bytes([0])
for at in range(0, len(pixels), 4000):
    script += device_fill(7, 0x3E000 + at, pixels[at:at + 4000])
script += gpu_command(0, 0x100, [])
script += gpu_command(1, 0x101, [1, 1, 64, 64])
script += gpu_command(2, 0x106, [1, 2, 0x3E000, 0, 0x2000, 0, 0x40000, 0, 0x2000, 0])
script += gpu_command(3, 0x103, [0, 0, 64, 64, 0, 1])
script += gpu_command(4, 0x105, [0, 0, 64, 64, 0, 0, 1, 0])
script += gpu_command(5, 0x104, [0, 0, 64, 64, 1, 0])
script += gpu_command(6, 0x10A, [0, 0])
cursor = struct.pack("<I", 0x300) + bytes(20) + struct.pack("<8I", 0, 10, 20, 0, 1, 2, 3, 0)
script += device_fill(7, 0x7000, cursor)
script += device_fill(7, 0x4000, struct.pack("<QIHH", 0x7000, len(cursor), 0, 0))
script += device_fill(7, 0x5000, bytes([0, 0, 1, 0, 0, 0]))
script += bytes([5, 1, 9, 8]) + gpu_command(7, 0x102, [1, 0]) + bytes([9, 6])
(gpu / "draw-and-cursor").write_bytes(script)
(gpu / "draw-and-cursor-sink").write_bytes(bytes([2]) + script[1:])

# link: a mode byte, then a script. Mode 0 is a hostile client against a
# server: OPEN (channel 1), the server's accept, frames going out, DATA, END.
# Mode 1 is a hostile server: the client's open, frames going out, ACCEPT,
# DATA. Mode 2 is a correct pair that opens, writes, sends and reads. Mode 3
# is the content of a hello (`server/link/src/fuzzing.rs`).
link = root / "link" / "corpus"
link.mkdir(parents=True, exist_ok=True)
(link / "server").write_bytes(bytes([
    0, 0, 1, 3, 9, 0x1D, 3, 1, 100, 3, 1, 230, 10, 0, 50, 5, 1, 0, 11, 0, 90, 0x1D, 7, 0x1D]))
(link / "client").write_bytes(bytes([
    1, 0x29, 0x1D, 1, 1, 255, 10, 0, 1, 3, 1, 100, 10, 0, 50, 11, 0, 90, 0x1D, 4, 1, 9, 12, 0]))
(link / "pair").write_bytes(bytes([
    2, 0, 2, 13, 255, 0x80, 1, 0x8D, 255, 5, 0, 1, 1, 0, 230, 0x81, 0, 100, 13, 255, 13, 255,
    0x85, 0, 250, 0x8D, 255, 5, 0, 200, 9, 0, 0x89, 0, 13, 255, 0x8D, 255]))
(link / "hello").write_bytes(
    bytes([3]) + struct.pack("<HHB", 1, 1, 6) + b"0.61.0" + bytes(range(16)))

# client_files: a mode byte, then a message or a script. Mode 0 is a request
# (the number, the kind 6 "open", a path, how and the rights), mode 1 an answer
# (a link), and mode 2 requests against a file server: each a kind, a handle, an
# offset, and a path as a byte (its two highest bits count the names) and the
# names (`src/client_files/fuzzing.rs`).
files = root / "client_files" / "corpus"
files.mkdir(parents=True, exist_ok=True)
(files / "open").write_bytes(
    bytes([0]) + struct.pack("<QBH", 7, 6, 6) + b"/lab/a" + bytes([0b1011]) + struct.pack("<H", 0o644))
(files / "link").write_bytes(bytes([1]) + struct.pack("<QBH", 7, 5, 3) + b"src")
(files / "script").write_bytes(bytes([
    2, 4, 0, 0b1011, 0x84, 0, 9, 8, 1, 0, 7, 1, 0, 18, 0, 0, 0x44, 1, 0x44, 9,
    15, 0, 0, 0x84, 1, 11, 0x44, 9, 2, 0, 0, 0x04, 12, 0, 0, 0x84, 2, 8]))

# remote_console: a mode byte, then messages. Mode 0 has the messages of a picture,
# each after its length: the size 100x70, two blocks (their place, the length, and a
# zstd frame that says its size and has one run of one byte) and the end. Mode 1 is
# one message, mode 2 paints areas for two correct ends
# (`src/remote_console/fuzzing.rs`).
def console_block(column, row, size):
    run = struct.pack("<I", 1 | 1 << 1 | size << 3)[:3] + b"\x07"
    frame = bytes.fromhex("28b52ffd60") + struct.pack("<H", size - 256) + run
    return struct.pack("<HHI", column, row, len(frame)) + frame


console = root / "remote_console" / "corpus"
console.mkdir(parents=True, exist_ok=True)
messages = [
    b"\x02" + struct.pack("<II", 100, 70),
    b"\x03" + console_block(0, 0, 64 * 64 * 4) + console_block(1, 1, 36 * 6 * 4),
    b"\x05\x01\x00",
]
(console / "picture").write_bytes(
    b"\x00" + b"".join(struct.pack("<H", len(message)) + message for message in messages))
(console / "shown").write_bytes(b"\x01\x02" + struct.pack("<Q", 7))
key = struct.pack("<IHHII", 19, 8, 0, 1, 3) + b"ret"
(console / "key").write_bytes(b"\x01\x01" + key)
(console / "paint").write_bytes(bytes([
    2, 60, 90, 7, 0, 0, 0, 0, 0, 0, 0, 60, 90, 9, 3, 1, 0, 30, 50, 5, 5, 40, 0, 0, 0,
    59, 89, 1, 1, 200, 7, 1, 0]))

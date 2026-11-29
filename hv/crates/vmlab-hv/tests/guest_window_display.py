"""A fake capture helper: one step of the window device's guest side per run.

argv[1] is a JSON request. `op` is `header`, `publish` or `free`. Each run
prints the header of the version-two region and the state of every slot.
Offsets are those of hv/docs/plans/apps-console/CONTRACT.md.
"""

import ctypes
import json
import mmap
from pathlib import Path
import struct
import sys

XRGB8888 = 0x34325258
SLOT = 128
FIELDS = {
    'window': (0x08, '<Q'), 'front': (0x10, '<I'), 'width': (0x14, '<I'),
    'height': (0x18, '<I'), 'stride': (0x1c, '<I'), 'format': (0x20, '<I'),
    'damage_x': (0x24, '<I'), 'damage_y': (0x28, '<I'),
    'damage_w': (0x2c, '<I'), 'damage_h': (0x30, '<I'),
    'buffer0': (0x50, '<Q'), 'length0': (0x58, '<Q'),
    'buffer1': (0x60, '<Q'), 'length1': (0x68, '<Q'),
}

request = json.loads(sys.argv[1])


def find(version):
    """The IVSHMEM function whose region has this VMLABDSP version: a machine
    can have the monitor (1) and the window device (2) side by side."""
    for path in sorted(Path('/sys/bus/pci/devices').iterdir()):
        if (path / 'vendor').read_text().strip() != '0x1af4' \
                or (path / 'device').read_text().strip() != '0x1110':
            continue
        with (path / 'config').open('r+b', buffering=0) as config:
            config.seek(4)
            command = struct.unpack('<H', config.read(2))[0]
            config.seek(4)
            config.write(struct.pack('<H', command | 2))
        with (path / 'resource2').open('r+b', buffering=0) as resource:
            page = mmap.mmap(resource.fileno(), 4096)
            found = page[:8] == b'VMLABDSP' and struct.unpack_from('<I', page, 8)[0] == version
            page.close()
        if found:
            return path
    raise SystemExit('no VMLABDSP device of version %d' % version)


device = find(2)  # the window device
line = (device / 'resource').read_text().splitlines()[2].split()
size = int(line[1], 16) - int(line[0], 16) + 1
with (device / 'resource2').open('r+b', buffering=0) as resource, \
        (device / 'resource0').open('r+b', buffering=0) as registers:
    shared = mmap.mmap(resource.fileno(), size)
    doorbell = mmap.mmap(registers.fileno(), 256)
    atomic = ctypes.CDLL('libatomic.so.1')
    release = getattr(atomic, '__atomic_store_4')
    release.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.c_int]
    address = ctypes.addressof(ctypes.c_char.from_buffer(shared))
    doorbell_address = ctypes.addressof(ctypes.c_char.from_buffer(doorbell))

    def u32(offset):
        return struct.unpack_from('<I', shared, offset)[0]

    def u64(offset):
        return struct.unpack_from('<Q', shared, offset)[0]

    def store(offset, value):
        release(address + offset, value, 3)

    assert shared[:8] == b'VMLABDSP'
    slots, table, heap = u32(0x44), u64(0x48), u64(0x50)
    op = request['op']
    if op in ('publish', 'free'):
        base = table + SLOT * request['slot']
        struct.pack_into('<I', shared, 0x300, 1)
        struct.pack_into('<Q', shared, 0x308, u64(0x308) + 1)
    if op == 'publish':
        extents = request.get('extents')
        if extents:
            for i, (offset, length) in enumerate(extents):
                struct.pack_into('<QQ', shared, base + 0x50 + 16 * i, heap + offset, length)
        struct.pack_into('<Q', shared, base + 0x08, request['window'])
        if u32(base) != 1:
            store(base, 1)
            store(0x310, u32(0x310) + 1)
        seq = u32(base + 0x04)
        front = (seq + 1) % 2
        offset = u64(base + 0x50 + 16 * front)
        width, height = request['width'], request['height']
        stride = width * 4
        shared[offset:offset + stride * height] = bytes([request['fill']]) * (stride * height)
        struct.pack_into('<IIII', shared, base + 0x14, width, height, stride, XRGB8888)
        struct.pack_into('<IIII', shared, base + 0x24, *request.get('damage', [0, 0, 0, 0]))
        struct.pack_into('<I', shared, base + 0x10, front)
        for field, value in request.get('mutate', {}).items():
            if field == 'front_length':
                field = 'length%d' % u32(base + 0x10)
            at, form = FIELDS[field]
            struct.pack_into(form, shared, base + at, value)
        store(base + 0x04, seq + 1)
        # MMIO requires a scalar register store, not libc's vectorized memcpy.
        release(doorbell_address + 12, 0, 3)
    elif op == 'free':
        store(base, 0)
        store(0x310, u32(0x310) + 1)
        release(doorbell_address + 12, 0, 3)
    print(json.dumps({
        'pci': device.name, 'size': size, 'version': u32(0x08), 'features': u32(0x40),
        'slots': slots, 'table': table, 'heap': heap, 'heap_size': u64(0x58),
        'host_epoch': u32(0x60), 'monitor_buffers': u32(0x20),
        'max': [u32(0x18), u32(0x1c)],
        'states': [u32(table + SLOT * i) for i in range(slots)],
    }))
    doorbell.close()
    shared.close()

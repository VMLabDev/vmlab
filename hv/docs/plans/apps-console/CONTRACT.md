---
slug: apps-console
kind: contract
created: 2026-11-29
card: 1309
---

# The VMLABDSP window device, version 2

This is the binding contract of the shared-memory window device of the apps
console (`DESIGN.md`, L1 to L7). The host side is
`hv/crates/vmlab-hv-devices/src/vdisplay.rs` (the region) and
`vdisplay_windows.rs` (the reader). The guest side is the capture helper of
AC2 and AC5. Version 1, the monitor of `guest/vdisplay-windows`, is not
described here and does not change (F11 of the design).

## The device

The window device is its own PCI function, beside the monitor device or
without it (L1, Q8). It has the identity of the monitor: vendor `1af4`,
device `1110`, class `0500`, subsystem `1af4:1100`. BAR0 is 256 bytes of
registers, of which the doorbell at offset 12 is the one this contract uses:
a 32-bit write to it signals the host. BAR2 is the region, 64-bit and
prefetchable. A guest tells the two devices apart only by the version in the
header, so the version-1 driver, which refuses any version but 1, leaves the
window device alone (F5).

In the machine description of vmlab-hv the device is the member
`window_display`:

```json
"window_display": {"pci": {"bus": 0, "device": 5, "function": 0},
                   "memory_bytes": 268435456, "slots": 1}
```

`memory_bytes` defaults to 256 MiB, and `slots` to 1 until P1 raises it
(U1). The size is a power of two that holds the header, the cursor page, the
slot table and the two buffers of one 3840x2160 window. `slots` is 1 to 32.
The machine is q35 and has a display. KVM maps BAR2 in memory slot 130, so it
coexists with the monitor (slot 129) and GPU blob mappings (from 131).
vmlab-hv takes it beside any display, a virgl or Venus one included, which
the monitor device does not.

vmlab puts the device on a machine with `window_device = true` on the vm
block (AC4). It asks vmlab-hv for 32 slots, and for `window_device_memory`
bytes (default 256 MiB), in the PCI slot after every other device.

**The guest needs Secure Boot off** (D9 of the design). Its driver is the Red
Hat IVSHMEM driver of `guest/vdisplay-windows`, which does not load under
Secure Boot, and no signed driver is made. vmlab refuses the device where
`secure_boot` resolves to `true` and, at a start, where the machine's UEFI
variable store was booted with Secure Boot on; it never replaces the store.

All integers are little-endian. "Release" and "acquire" are those of the C11
memory model. A field that this contract does not name is 0 and reserved.

## The header, offsets 0x000 to 0xfff

| Offset | Type | Writer | Meaning |
|---|---|---|---|
| `0x00` | 8 bytes | host | `VMLABDSP` |
| `0x08` | u32 | host | version, 2 |
| `0x0c` | u32 | host | header size, 4096 |
| `0x10` | u64 | host | region size |
| `0x18` | u32, u32 | host | largest window width and height: 3840, 2160 |
| `0x20` | u32 | host | monitor buffer count: 0 |
| `0x40` | u32 | host | features: bit 1 (`0x2`) is windows |
| `0x44` | u32 | host | slot count |
| `0x48` | u64 | host | offset of the slot table: `0x41000` |
| `0x50` | u64 | host | offset of the buffer heap, page aligned |
| `0x58` | u64 | host | size of the buffer heap: to the end of the region |
| `0x60` | u32 | host | host epoch |
| `0x64` | u32 | host | focus sequence: reserved, 0 (B6) |
| `0x68` | u64 | host | window id to focus: reserved, 0 (B6) |
| `0x200` to `0x223` | | guest | the cursor fields of version 1 |
| `0x300` | u32 | guest | helper active, 1 while it runs |
| `0x308` | u64 | guest | heartbeat, any value that changes |
| `0x310` | u32 | guest | table sequence: plus one on every claim or free |
| `0x314` | u32 | guest | helper epoch: plus one on every helper start |
| `0x318` | u32 | guest | desktop sequence: odd while the helper writes the desktop, 0 before the first (AC10) |
| `0x320` | i32, i32, u32, u32 | guest | the guest desktop: x, y, width and height of the bounding rectangle of every monitor, in the coordinates of the slots' positions (AC10) |

The host writes its fields when the device is created, on every machine
reset, and the host epoch again on every restore. A guest validates the
magic, the version, the header size, the features bit, and that the table
and the heap lie inside the region before it writes anything. The host
never reads its own fields back from the region: the guest can write the
whole BAR, so the host checks every extent against its own layout, not
against `0x50` and `0x58`.

The guest desktop (U10, from AC10) is how the host reaches a window on any
guest monitor. The guest's absolute pointer spans the bounding rectangle of
every monitor, which the slots' positions are relative to (the origin is the
primary monitor's top left corner, so a monitor left of or above it has
negative coordinates). The helper writes the sequence plus one (odd), the
four fields, the sequence plus one again (even), with a full fence between,
and writes the desktop again after the host epoch moved. The host takes a
read only when the sequence is even, not 0, and the same before and after
the fields, and keeps its last whole read while the sequence is odd. A width
or height of 0 or over 61440 is no desktop. With a desktop, the host gives a
window pointer as the window's position plus the pointer, minus the
desktop's corner, clamped to the desktop and scaled to its size; with none,
as before, clamped to the console's frame. A reset empties the header and so
the desktop.

The cursor page is `0x1000` to `0x40fff`: 256x256 premultiplied ARGB8888
pixels, bytes B G R A, written by the helper with the version-1 cursor
fields at `0x200` (sequence), `0x20c` (visible) and `0x214` to `0x220`
(width, height, hot spot). The position fields at `0x204` and `0x208` are not
used: the pointer position is the host's (W5). The host serves the cursor
from AC3 on.

## The slot table

Slot `i` is the 128 bytes at the table offset plus `128 * i`. The guest
writes every field. The table ends before the heap.

| Offset | Type | Meaning |
|---|---|---|
| `0x00` | u32 | state: 0 free, 1 live |
| `0x04` | u32 | frame sequence, 0 before the first frame |
| `0x08` | u64 | window id: helper epoch in the high half, a counter in the low half. Never 0, never used twice. |
| `0x10` | u32 | front buffer, 0 or 1 |
| `0x14` | u32, u32 | width and height of the frame |
| `0x1c` | u32 | stride in bytes |
| `0x20` | u32 | format: `0x34325258` (XRGB8888, `XR24`) |
| `0x24` | 4 x u32 | damage x, y, width, height. All zero is the whole frame. |
| `0x34` | u32 | flags: 1 visible, 2 focused, 4 minimized, 8 popup, 16 suspended |
| `0x38` | i32, i32 | position of the frame's top left pixel on the guest desktop |
| `0x40` | u64 | window id of the parent, 0 for none |
| `0x48` | u32 | DPI of the window |
| `0x50` | u64, u64 | offset from the start of the region and length of buffer 0 |
| `0x60` | u64, u64 | offset and length of buffer 1 |
| `0x70` | u32 | geometry sequence: plus one when position or flags change without a frame |
| `0x74` | u32 | publishing sequence: the frame sequence the helper writes next (F5, #1423). 0 from a helper that does not write it |

## Writing a window

The helper owns the heap and keeps its allocator in its own memory. It gives
each slot two page-aligned extents inside the heap.

1. **Claim.** Store the frame sequence plus one (1 after 0xffffffff) in
   the publishing sequence and issue a full fence. Write the window id and
   both extents, then store state 1 with release, and add one to the table
   sequence. The frame sequence stays as it was: 0 for a slot never used,
   or its last value. The fields of the slot's last window are still in
   it, so the publishing sequence tells the host that the slot has no
   frame of the new window yet.
2. **Publish.** Copy the pixels into the buffer that is not the front.
   Store the frame sequence plus one in the publishing sequence and issue a
   full fence (after a claim it already holds that value). Write width,
   height, stride, format and damage, then the front buffer index. Issue a
   full fence. Store the frame sequence plus one with release. Write the
   doorbell. The copy comes before the publishing sequence so that the
   window in which the host waits is a few stores long.
3. **Grow.** A window that does not fit its extents gets new ones: copy the
   pixels into the new back extent, store the publishing sequence as in
   Publish, write the extents, then the rest of Publish. The old extents go
   back to the allocator after the next publication.
4. **Free.** Store state 0 with release and add one to the table sequence.
   A slot that names another window id without a free in between ends the
   old window too.

A frame with no change is not published. The host reads a publication once,
so a frame sequence that does not move shows nothing new.

## What the host checks

For each live slot whose frame sequence moved, before it reads a pixel, the
host checks, in this order, and refuses the publication at the first check
that fails:

1. the window id is not 0;
2. the front buffer is 0 or 1;
3. width and height are 1 to the header's largest width and height;
4. the stride is at least four times the width and a multiple of four;
5. both extents are page aligned and lie inside the heap;
6. stride times height fits the front buffer's extent;
7. the format is XRGB8888;
8. the damage rectangle lies inside the frame.

A refused publication is not served. vmlab-hv counts it by reason and logs
a warning that names the slot, the frame and the reason, at most once in
five seconds for each reason. The same frame sequence is not read again, so
the next publication of the slot is the next chance. Extents of two slots
that overlap are not checked: the guest can only spoil its own pictures.

The host reads the frame sequence, the fields, the sequence again, the
pixels, and the sequence a third time. When the sequence moved it reads
again, up to three times in one poll, and counts each retry. A frame still
torn after three reads waits for the next poll.

The frame sequence alone does not say that the fields are whole: the helper
writes the fields of the next publication before it moves the sequence, and
a claim leaves the last window's fields in the slot. So after the second
read of the sequence the host reads the publishing sequence. When it is not
0 and not equal to the frame sequence, a publication is being written or a
claimed slot has no frame yet: the host takes nothing from the slot, counts
and logs nothing, and reads it again at the next poll. Before this field,
a read during a resize or of a reused slot was refused as a frame larger
than its buffer (checklist F5), or served with the wrong size. A helper that
writes 0 there is read as before.

## Reset, restore and helper restart

The table and the pixels are not guest RAM and are not in a snapshot. A
snapshot keeps the header page only (L6).

- **Reset.** The host writes the header again with an empty table and the
  next host epoch.
- **Restore.** The host writes the saved header page, empties the table, and
  writes the next host epoch: one more than the larger of its own count and
  the epoch of the saved header.
- **Host epochs only grow**: 1 when the device is created, then plus one at
  each reset and restore. A restore in a new vmlab-hv process (a stopped
  machine restored from an online snapshot) still writes a value above the
  saved one. A guest never sees a value again that it saw before a
  restore.
- **The helper** reads the host epoch on every tick. When it moved, the
  helper clears its allocator, adds one to the table sequence, and claims and
  publishes every window again, in full. A new helper adds one to the helper
  epoch, which makes new window ids, clears the table, and starts from the
  window list.

On a reset and a restore every window of the region ends on the host side
(`WindowGone`), whatever the guest does next.

## The display protocol

vmlab-hv serves each live window as a surface of its own to native display
clients that negotiate the `windows` capability (bit 128) and subscribe to
the window's id (`WindowSubscribe`, `WindowUnsubscribe`). A window's surface
is announced with `WindowConfigure` and ended with `WindowGone`. The layouts
are in `hv/crates/vmlab-hv-display/PROTOCOL.md`. The pixels are copied out of
the region into the display server's own shared memory (W6). RFB clients,
screenshots and the recorder see the console only.

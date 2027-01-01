# Display protocol version 1

This reference covers all 19 `Message` variants in `src/protocol.rs`, the
native client, and the server integration API. The phase-2 specification's
2b section defines the fields and semantics. This crate assigns their widths,
kind numbers, and byte offsets. `tests/wire.rs` pins every variant against
literal wire bytes.

## Envelope

For q35 machines, `display.socket` and `display.vnc_socket` in the machine
description select the native and RFB Unix socket paths. Both are optional.
When absent, they default to `display.sock` and `vnc.sock` beside the control
socket. The paths must differ and must not already exist. The binary binds
both before resuming a guest, including when launched with `--paused`.
A connected native client receives the initial surface while paused and
subsequent firmware frames after resume.

The transport is an AF_UNIX stream. Each message starts with this header:

| Byte offset | Type | Meaning |
|---|---|---|
| 0 | u32 | Total length, including the 8-byte header |
| 4 | u16 | Kind from the table below |
| 6 | u16 | Frame flags for FrameReady when negotiated, otherwise zero |

All native integers are little-endian, without alignment or padding.
Signed integers use two's complement. Booleans are u32, either zero or one.
Offsets below are relative to the payload, after the header.
The maximum total message size is 16 MiB. Unknown kinds, flags on other messages,
invalid lengths, invalid booleans, and trailing bytes are errors.

Descriptors accompany the first header byte as `SOL_SOCKET/SCM_RIGHTS`.
`send` handles partial writes. `receive` handles fragmented headers, limits
descriptor counts, rejects truncated ancillary data, and returns close-on-exec
`OwnedFd`s. The caller serializes concurrent raw transport reads and writes.
`Client` serializes its own reads and writes with separate locks.

## Message layouts

### Hello, kind 1

Payload: `version: u32 @0`, `capabilities: u32 @4`. Total length 16. No fds.
The client sends this first. Version must be 1. The server replies with the
intersection of the requested capabilities and those it implements.
Unknown capability bits are ignored. A version mismatch closes the connection.

Capability bits are frames=1, cursor=2, input=4, dmabuf_ok=8, cpu_copy=16,
frame_flags=32, stable_buffers=64, windows=128, pointer_pixels=256, audio=512,
microphone=1024.
Frames gates surface and frame delivery. Cursor gates shape and state.
Input gates input acceptance and LED delivery. Dma-buf delivery requires
frames and dmabuf_ok. CpuCopy requires cpu_copy and a configured surface.

### Stable buffers extension, version 1

`stable_buffers` is an additive v1 capability. It changes no message layout.
With frames and dmabuf_ok, it lets the server reuse a dma-buf configure across
frames. Cache imports by `(surface_id, buffer)`, not by sequence number.
The configure announces the buffers in a fallback pool or the compatible
direct allocations encountered on this connection. A new allocation extends
the announced set and replaces the configure. Known allocations keep their
announced indices even when the source changes their order or selects a subset.
Geometry, format, modifier and transport changes also replace the configure.
A guest resource flip or source generation change alone does not.
The set holds at most 16 allocations. Adding beyond that limit replaces it
with the current source's buffer set.

Every FrameReady must be released, including frames without damage. Wait for
the acquire fence, finish all GPU sampling, then send Release. Release is the
completion token; no release fence fd is sent. The producer prevents writes to
a held allocation until every client releases it or disconnects. Clients must
not sample a buffer after Release, even if its configure is still cached.
Holding a direct guest buffer can stall guest rendering. Keep it only for the
GPU work needed to sample it, not until a later frame arrives.
The stall has a limit. When the producer has waited one second for a held
allocation, the server closes every connection that still holds a frame on it.
That frees all frames of those connections. A closed client can connect again.

Without stable_buffers the server keeps the original per-frame dma-buf
configure behaviour. Shared-memory clients need no new capability.

### Windows extension, version 1

`windows` is an additive v1 capability for the window device of the apps
console (`hv/docs/plans/apps-console/CONTRACT.md`). A client without it sees
none of the messages below and no change to any other message. With it, the
client subscribes to guest windows by id and gets each subscribed window on a
surface of its own, beside the console's surface. Frames of a window need
frames as well. The ids come to the client from elsewhere (the app channel of
`vmlab app run`), never from this protocol.

Surface IDs stay unique within a connection, across the console's surfaces and
every window's, so FrameReady and Release keep their layouts and meaning. A
window surface is shared memory, with three memfds and modifier zero, and in
XRGB8888. Each window keeps at most three frames held per connection, apart
from the console's three. A window configure supersedes the previous configure
of the same window only. A size change of a window sends a new configure.
Skipped publications of a window cause full damage, as on the console.

With cursor as well, a connection that holds at least one window
subscription gets the cursor of the window device in its CursorShape and
CursorState, in place of the console's cursor: the shape and the visibility
that the guest's capture helper wrote. Its position is always 0, 0, because
the pointer over an app window is the client's own; a client shows the shape
as its host cursor. The connection gets the current cursor again whenever it
changes between the two, at its first subscription and after its last
unsubscription.

### WindowSubscribe, kind 14

Payload: `window: u64 @0`. Total length 16. No fds. Client to server.
Requires windows. The server sends the window's latest frame, then each
new one. A subscription to an id that is not live waits for it. A connection
holds at most 64 subscriptions; one more closes it.

### WindowUnsubscribe, kind 15

Payload: `window: u64 @0`. Total length 16. No fds. Client to server.
Requires windows. No more messages of that window follow, not even its
WindowGone. Frames already held stay valid until Release.

### WindowConfigure, kind 16

Payload: `window: u64 @0`, then the payload of SurfaceConfigure at @8:
`surface_id: u64 @8`, `width: u32 @16`, `height: u32 @20`,
`drm_fourcc: u32 @24`, `stride: u32 @28`, `modifier: u64 @32`,
`kind: u32 @40`, `buffers: u32 @44`. Total length 56. Server to client,
with `buffers` fds, as SurfaceConfigure.

### WindowGone, kind 17

Payload: `window: u64 @0`. Total length 16. No fds. Server to client.
The window has no slot any more, or the machine was reset or restored. Its
surfaces get no more frames, and the subscription ends: window ids are not
used twice. Held frames stay valid until Release.

### SurfaceConfigure, kind 2

Payload: `surface_id: u64 @0`, `width: u32 @8`, `height: u32 @12`,
`drm_fourcc: u32 @16`, `stride: u32 @20`, `modifier: u64 @24`,
`kind: u32 @32`, `buffers: u32 @36`. Total length 48.

Kind is shm=0 or dmabuf=1. Exactly `buffers` fds follow in index order,
between 1 and 16. The server uses three memfds for shm. Shm is linear,
with modifier zero. Every buffer has `stride * height` bytes. Size seals
prevent truncation and growth. Fds support read-only client mmap.

A configure supersedes the previous configure. Surface IDs increase within
one connection and restart on reconnect. Old held frames remain valid until
Release. Stable configures can retain allocations from previous configures.
The producer cannot modify an allocation while any held frame leases it.
Shared memory uses XRGB8888 or ARGB8888. Stable dma-bufs also support
XBGR8888 (`XB24`) and ABGR8888 (`AB24`), with one plane at offset zero.
Multi-plane formats and nonzero plane offsets are not represented in v1.

### FrameReady, kind 3

Payload: `surface_id: u64 @0`, `buffer: u32 @8`, `seq: u64 @12`,
`timestamp_ns: u64 @20`, `damage_count: u32 @28`, then rectangles at @32.
Each rectangle is `x: u32`, `y: u32`, `width: u32`, `height: u32`, 16 bytes.
Total length is `40 + 16 * damage_count`.

When frame_flags is negotiated, header flag bit 0 marks a host placeholder.
It contains "Display output is not active." on a dark background. It is
available before the first resume and replaces guest output when no active
scanout exists, including after reset. A configured black guest scanout is
not a placeholder. RFB clients receive the same image without flag metadata.

Clients that distinguish guest paint from host output request frame_flags
and exclude placeholder frames. Unknown FrameReady flag bits are ignored.
The server sends zero header flags to clients without frame_flags. This
preserves compatibility with older v1 decoders that require zero flags.
The payload and protocol version are unchanged. A flag change publishes a
frame with full damage even if geometry and pixel colour are unchanged.

Buffer is a zero-based index in the current configure. Seq increases on each
publication. Timestamp is the source's monotonic time in nanoseconds.
Damage lies within the configured dimensions. A first frame, a reconfigure,
or skipped publications cause full damage. Shm pixels are complete even when
damage is partial. Empty damage leaves the displayed pixels unchanged.

Zero fds normally accompany a frame. A dma-buf frame may carry one acquire
sync_file fd. The client waits on that fence before accessing the dma-buf.
The client releases the frame only after its CPU or GPU work has finished.
Release carries no fence. Shm frames never carry an acquire fd.

### Release, kind 4

Payload: `surface_id: u64 @0`, `buffer: u32 @8`, `seq: u64 @12`.
Total length 28. No fds. Client to server.
The tuple must match a held frame, including frames from older configures.
A duplicate or unknown Release closes the connection.

### CursorShape, kind 5

Payload: `width: u32 @0`, `height: u32 @4`, `hot_x: u32 @8`,
`hot_y: u32 @12`, then `width * height * 4` pixel bytes at @16.
Total length is `24 + width * height * 4`. No fds. Server to client.

Pixels are premultiplied ARGB8888 words, bytes B G R A. Dimensions are at most
1024 each. Both dimensions must be zero for an empty shape. Nonempty shapes
require a hotspot within the shape. CursorState controls visibility.

### CursorState, kind 6

Payload: `x: i32 @0`, `y: i32 @4`, `visible: bool @8`.
Total length 20. No fds. Server to client. Coordinates locate the hotspot in
framebuffer pixels and may be negative. A position or visibility change alone
sends only CursorState. Clients keep the last CursorShape until it changes
or the connection switches between console and window cursors.

### CpuCopy, kind 7

Payload: `surface_id: u64 @0`. Total length 16. No fds. Client to server.
The ID must name the latest configure. Surface IDs start at 1, so before the
first configure, and on a connection without frames, every CpuCopy closes the
connection and captures nothing. For a leased frame the server uses its cached
CPU pixels or synchronized readback. This advances the delivery sequence and
leaves an in-flight source capture valid. Otherwise the server captures the
current source and uses `FrameSource::readback` for dma-buf.
The server sends a shm configure when needed and publishes
a full frame. The connection then remains in CPU mode. Other clients retain
their independently negotiated transport. A readback failure closes only
the affected connection. Clients without dmabuf_ok receive CPU frames directly.

### Key, kind 8

Payload: `down: bool @0`, `qcode_length: u32 @4`, then qcode bytes at @8.
Total length is `16 + qcode_length`. No fds. Client to server.
The qcode is 1 to 64 ASCII letters, digits, or underscores, without a terminator.
Names follow vmlab's QEMU qcodes, such as `ret`, `ctrl_r`, or `bracket_left`.
The InputSink supplies guest keyboard translation and routing.

### PointerAbs, kind 9

Payload: `x: u32 @0`, `y: u32 @4`, `width: u32 @8`, `height: u32 @12`.
Total length 24. No fds. Client to server.
Coordinates are pixels relative to the supplied dimensions. InputSink owns
validation, scaling, and routing to the tablet.

### Buttons, kind 10

Payload: `mask: u32 @0`. Total length 12. No fds. Client to server.
Bits 0, 1, and 2 are left, middle, and right. The value is the complete held
button state. Remaining bits are available to the InputSink.

### Scroll, kind 11

Payload: `dx: i32 @0`, `dy: i32 @4`. Total length 16. No fds.
Client to server. Values are wheel steps, positive right and down.

### LedState, kind 12

Payload: `mask: u32 @0`. Total length 12. No fds. Server to client.
Bits 0, 1, and 2 are Scroll Lock, Num Lock, and Caps Lock. The core masks
other bits. Current LED state is sent to every newly connected input client.

### RequestSize, kind 13

Payload: `width: u32 @0`, `height: u32 @4`. Total length 16. No fds.
Requires the input capability. Dimensions must be in 1..16384; invalid sizes
close the connection. The InputSink forwards this preferred size to virtio-gpu.
The guest driver and modesetting client choose when to apply it. Standard VGA
retains its guest-programmed mode.

### WindowPointer, kind 18

Payload: `window: u64 @0`, `x: u32 @8`, `y: u32 @12`. Total length 24. No
fds. Client to server. Requires windows and input. The position is in pixels
of the window's surface. The server clamps it to the window's latest frame,
adds the window's position on the guest desktop, clamps the sum to the
console's frame, and hands the InputSink a PointerAbs with the console's
dimensions. A window that is not live, for example one that ended before the
message arrived, makes no input and does not close the connection. Buttons,
Scroll and Key go to whatever the guest has under the pointer and in focus.

### Sound, kind 19

Payload: `time_ns: u64 @0`, `stream: u32 @8`, `rate: u32 @12`,
`channels: u32 @16`, `encoding: u32 @20`, then the PCM. No fds. Server to
client. Requires audio.

`audio` is an additive v1 capability for what the guest plays. The server
grants it only when the Hello has no other capability, except microphone, and the
machine has a sound source, so sound has a connection of its own that no frame
delays. In every other case the bit is absent from the reply, and a client must
check it. With microphone beside it the connection is for the sound only, and the
bit for microphone in the reply says whether the machine has one.

`time_ns` is the CLOCK_MONOTONIC time at which the first frame of the piece is
played. `stream` is another number for each playback stream that the guest
opens. Encoding is S16LE=0 or F32LE=1, interleaved. The PCM is a whole number
of frames. Nothing is sent while nothing plays. The microphone is not in it.
On a connection for the microphone the client sends this message, see Capture.

The server never holds up the sound device for a client. A client that reads
too slowly loses the oldest pieces, and the server logs a warning at most once
per five seconds.

### Capture, kind 20

Payload: `stream: u32 @0`, `rate: u32 @4`, `channels: u32 @8`,
`encoding: u32 @12`. Total length 24. No fds. Server to client. Requires
microphone.

`microphone` is an additive v1 capability to be the microphone of the guest.
The server grants it on a connection with no other capability, when the machine
has a microphone and no other connection has that place. From then on the guest
records what this client sends, and not the microphone of the host, until the
connection ends. A guest that records while no client is there gets the
microphone of the host, as without this capability.

The server sends Capture when the guest begins to record, when it stops, and at
the start of the connection if it records already. All numbers are 0 when it
does not record. The client then sends Sound messages with the same `stream`,
`rate`, `channels` and `encoding`. Any other piece is dropped. `time_ns` is on a
clock of the client, and only the differences count. vmlab-hv holds the pieces
back for some milliseconds and follows the clock of the client.

## Server and client API

`DisplayServer::new(source: Arc<dyn FrameSource>, sink: Arc<dyn InputSink>)`
returns `io::Result<DisplayServer>` after capturing and validating the first
frame. DisplayServer is cloneable. It has no KVM or device-crate dependency.

`FrameSource::frame(&self) -> io::Result<Frame>` returns an immutable snapshot.
`Frame` carries flags, generation, dimensions, stride, format, modifier, timestamp,
damage, and `Pixels::Shm(Arc<Vec<u8>>)`, immutable `Pixels::Dmabuf` descriptors,
or `Pixels::Leased` reusable descriptors.
Generation changes on reset or same-sized scanout replacement. Geometry
changes also force configure. The source increments generation before publishing
a reset frame, even when the reset does not change dimensions.
Stable dma-buf clients identify surfaces by layout and allocation Arcs instead
of generation. A fallback pool can serve several guest scanout resources.
Its buffers retain their identities across those resource flips. A reset that
publishes a placeholder or replaces the allocation set still reconfigures.

`FrameSource::readback(&self, frame: &Frame) -> io::Result<Vec<u8>>` supplies
linear pixels for dma-buf consumers. The backend waits on acquire and performs
GPU sampling/readback when direct mapping is unavailable, including NVIDIA
external-only allocations. The core checks the returned byte count.
Hardware-specific import and GPU execution belong to the FrameSource backend.

For immutable pixels, the producer retains each allocation without rewriting it
while any Arc to the published Frame exists. For dma-buf this includes consumer
completion. `Pixels::Leased` instead carries a buffer list, an index, an acquire
fence, a `BufferLease`, optional cached CPU pixels, and a lazy readback callback.
The server acquires a lease before lending an allocation and retains it through
Release or disconnect. The producer retires every publication of an allocation
before writing it again. Retirement rejects new readers and waits for held
leases. Cached CPU pixels and copied shm buffers do not retain producer leases.
`DisplayServer::publish()` captures the source and replaces the latest frame.
It acquires no client lock and performs no socket I/O. Publication errors leave
the previous frame intact. Source capture and publication are serialized so
concurrent requests cannot replace a newer capture with an older one.
`DisplayServer::publish_frame(Frame)` accepts an already captured device flush.
It does not call the source and may run while the device is locked. A source
capture that races with a newer publication cannot replace that publication.
`needs_cpu()` reports native shm clients, CpuCopy clients and established RFB
connections. An RFB client counts from ClientInit until disconnect.
Native input-only and dma-buf-only connections do not request readback.

The q35 adapter publishes native virtio-gpu frames on RESOURCE_FLUSH and
SET_SCANOUT, even without clients. Timestamps mark host receipt of the guest
command, before capture and GPU synchronization. Without a renderer (2D), a
RESOURCE_FLUSH only records its damage: a frame thread composes and publishes
at most one frame per 16 ms, which holds every flush before it and carries the
timestamp of the newest. A lone flush is published at once. Damage is clipped from the
resource rectangle to the scanout. Only VGA compatibility paths poll at 16 ms,
using VGA dirty state and KVM's framebuffer dirty log to avoid unchanged pixels.
Native workers wait for publications and releases, without a delivery timer.

Each client retains at most three frames. Held buffers cannot be reused.
When no buffer is available, the worker waits while publications continue.
After Release, the worker sends the latest frame with full damage if it skipped
updates. Without stable_buffers, each dma-buf publication uses a new configure
and retains the old allocation until Release. A client that holds frames across
resize must still
release those frames before receiving more than three outstanding frames.

`DisplayServer::publish_window(window, Frame)` publishes a frame of one guest
window to its subscribers. The window id is not zero, the pixels are
`Pixels::Shm`, and the server holds at most `MAX_WINDOWS` (64) live windows.
`DisplayServer::window_gone(window)` ends a window. `windows()` lists the live
ones. `place_window(window, x, y)` sets where a live window's top left pixel is
on the guest desktop, for WindowPointer, and returns false for a window that is
not live. `set_window_cursor(Cursor)` validates and publishes the window
device's cursor; its position is dropped. The q35 adapter polls the window device with the console, every 16 ms
and on its doorbell, and copies each new frame out of the region. It places
each window at the position of its slot with every frame, and again when the
slot's geometry sequence moves without a frame. It reads the cursor page when
its sequence moves.

`DisplayServer::set_cursor(Cursor)` validates and publishes cursor state.
`DisplayServer::set_leds(u32)` publishes guest LED changes.
`InputSink::input(&self, Message)` receives the negotiated input messages.
The machine adapter routes keys to PS/2 and pointer input to the xHCI tablet.
Device input runs on a separate worker, preserving per-connection order.
The shared queue holds at most 256 pending input messages. Consecutive pending
PointerAbs messages coalesce to the latest position. Buttons, Scroll, Key, and
RequestSize messages end a coalescing interval and retain their order.
A full queue applies backpressure until space exists, without closing the
client or dropping a transition. Full-queue warnings occur at most once per
five seconds. Shutdown cancels producers waiting for space.
A blocked input handler does not delay Release while queue capacity remains.
Once transitions fill the queue, transport backpressure can delay subsequent
messages on that connection, including Release.
When a connection ends, native or RFB, the server releases what it held
down: a Key up for each key that no other connection holds, and a Buttons
message with the buttons that the other connections hold. A connection that
holds more than 256 keys down is closed.

The built-in tablet also coalesces consecutive motion-only reports, retaining
the position at each button or wheel transition. Its queue holds at most
1024 reports. A full transition queue returns DeviceError::Io(WouldBlock)
without consuming the event. The machine adapter offers each pointer event
once and never waits for the guest, so a guest that does not read the tablet
cannot hold back keys or the readers of other clients. The adapter keeps the
latest position and buttons, and offers them again with the next input
message of any kind. The wheel steps and button transitions refused in
between are dropped. Tablet warnings occur at most once per five seconds.

`serve_native(UnixStream)` and `serve_rfb(UnixStream)` run one connection until
disconnect or error. Each uses a separate input reader. The caller controls
binding, permissions, and worker lifetime. Shutting down the
stream terminates both connection workers. A socket error cannot block publish.
Both capture the current source during connection setup before sending pixels.
Native connections without the frames capability do not capture the source.

`set_sound(Arc<dyn SoundSource>)` gives the server its sound source, once.
`SoundSource::listen` makes one `SoundTaker` for each connection that asks for
audio. `SoundTaker::next` gives the next Sound message or None and never
waits. The server asks it each 5 ms. `SoundTaker::lost` is the number of
pieces lost since the last call.

`set_microphone(Arc<dyn MicrophoneInput>)` gives the server the microphone of the
guest, once. `MicrophoneInput::plug` makes the one `MicrophoneFeed`, or None while
another connection has it. `MicrophoneFeed::wanted` is what the guest records, and
`MicrophoneFeed::give` takes a Sound message and never waits.

The server limits its connections itself. It holds at most `MAX_SESSIONS` (64)
at once and refuses one more. At most `MAX_HANDSHAKES` (16) of them may be
unfinished handshakes: a native connection before its Hello, an RFB connection
before its ClientInit. One more closes the oldest unfinished one, so silent
connections cannot keep a client out. Each read of a handshake waits at most
`HANDSHAKE_TIMEOUT` (10 seconds), or the stream's own read timeout if that is
shorter. After the handshake the stream has the read timeout the caller gave
it. `sessions()` is the number of open connections.

`serve(UnixListener, rfb: bool)` accepts connections and starts one worker per
connection until the server is shut down or the listener fails for good. It
does not remove socket paths. `serve_while(&listener, rfb, name, admit,
running)` is the same loop with a check of each accepted stream and a
condition to stop on, and returns its workers. An `accept` error that can pass
(`EMFILE`, `ENFILE`, `ENOBUFS`, `ENOMEM`, `ECONNABORTED`) does not end either
loop: it warns at most once per five seconds and tries again. A connection
that gets no worker thread is closed.

`Client::connect(path, Capabilities)` and `Client::from_stream(stream, caps)`
complete the handshake. `receive()` returns a `Packet` containing Message and
owned fds. `send(&Message)`, `release(surface_id, buffer, seq)`, and
`cpu_copy(surface_id)` send client messages. `stream()` permits timeout and
shutdown control. Direct reads or writes through stream must not race Client.
Client performs no automatic Release or fence wait.

Frames must have nonzero dimensions at most 16384 each, a stride of at least
four bytes per pixel, at most 256 MiB of storage, and at most 65535 damage
rectangles. Shm storage must match stride times height and have modifier zero.
An invalid frame or cursor returns InvalidData. Transport I/O errors propagate.
Unexpected message direction or missing capability closes that connection.

## RFB compatibility

RFB is big-endian and follows RFC 6143's version 3.8 handshake with security
type None. It serves Raw=0, DesktopSize=-223, RichCursor=-239,
AlphaCursor=-314, and LED-state=-261. Extensions are sent only when requested.
Raw is the baseline encoding. True-color 8-, 16-, and 32-bit pixel formats
support either byte order. Indexed color and older protocol versions are errors.

The initial format is 32-bit little-endian B G R x, depth 24. Raw converts
source pixels into the requested format, with unused bits zero. Requests are
clipped to the framebuffer. Incremental requests wait for a frame, cursor shape,
cursor visibility, or LED change. Pointer movement alone leaves a request pending.
Each response contains current full pixels for the requested region.
A resize sends DesktopSize. A client without DesktopSize disconnects on resize.
Clients request the new framebuffer after DesktopSize.

AlphaCursor takes precedence over RichCursor. Its payload is a big-endian Raw
sub-encoding followed by little-endian premultiplied ARGB words, matching
vmlab's `src/vnc.rs` consumer. RichCursor carries pixels in the negotiated
format, then MSB-first transparency bits with each row rounded up to a byte.
A hidden cursor has zero dimensions. LED-state carries one byte.

KeyEvent maps X11 keysyms to US physical qcodes, including modifiers,
navigation, F1-F12, and keypad keys. The server ignores unsupported keysyms
and logs one warning per affected connection without including the key value.
Subsequent supported keys still reach the guest.
PointerEvent clamps coordinates to the framebuffer, forwards held buttons,
and translates wheel-bit rising edges into Scroll. Clipboard input is consumed
and ignored, with a 1 MiB limit. SetEncodings is limited to 256 encodings.

Sources: https://www.rfc-editor.org/rfc/rfc6143 and
https://github.com/rfbproto/rfbproto/blob/master/rfbproto.rst . The AlphaCursor
byte order follows the compatibility target `/home/wil/dev/vmlab/src/vnc.rs`.

## Verification boundary

The P3 tests exercise literal layouts, real Unix streams and memfds, damage,
resize, reconnect, held-buffer immutability, independent slow clients,
descriptor passing, CPU-copy selection, cursor, LEDs, input, and RFB. The RFB
tests include a separate Python client on a named socket.

Dma-buf tests use synthetic descriptors and a synthetic readback backend.
They prove transport and lifetime handling, not GPU import, sync_file waiting,
or NVIDIA rendering. Real guest frames, guest input round-trip, and vmlab
vision/record e2e require the machine and renderer integration packages.

`crates/vmlab-hv/tests/gpu.rs` exercises real virgl scanouts through S1, stable
imports, guest flushes, concurrent CPU frames, release backpressure and latency.
`VMLAB_HV_TEST_RENDER_NODE` selects a render node. `VMLAB_HV_TEST_SCANOUT=implicit`
selects a resource that requires the pooled fallback. The default probe uses
an explicit-layout scanout. Results and hardware limitations are in
`docs/display-export.md`.
The same S1 test alternates two scanout resources. A pooled flip chain keeps
one configure. A direct flip chain adds its second allocation once, then
keeps the combined configure. `VMLAB_HV_TEST_FLIP_SECONDS=30` extends this
measurement to at least 30 seconds. `VMLAB_HV_TEST_HV_BINARY` selects a
baseline executable for comparison.

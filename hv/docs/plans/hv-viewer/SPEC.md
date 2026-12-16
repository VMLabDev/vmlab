# A native, high-performance viewer for vmlab-hv machines

## Problem

The only way to watch or drive a vmlab-hv machine's screen is an external VNC
client against `vnc.sock`. A GPU guest's frame is read back from the GPU,
re-encoded as RFB and decoded again, so virgl and Venus desktops are not smooth
to use by hand. vmlab-hv already has a native display protocol with
shared-memory and dma-buf frames, input and resize, but nothing consumes it
interactively. The hypervisor's export is also not zero-copy today:
- It blits every 3D frame into a fresh buffer.
- It reads every frame back to the CPU.
- It sends a new surface and file descriptor per frame, with full damage.
- It publishes on a fixed 16 ms poll.

## Solution

A `vmlab-hv-viewer` binary in the vmlab-hypervisor workspace, which vmlab
launches for vmlab-hv machines. It is made of:
- **Windowing:** winit (D1).
- **Rendering:** Vulkan through `ash`, importing guest dma-bufs with their DRM
  modifiers (D1).
- **Input:** keyboard and absolute pointer over the existing display protocol,
  with a configurable grab release chord (D3).
- **Resize:** follows the window through RequestSize (D4).
- **Clipboard:** through the lab daemon (D5).
- **WSL2:** a shared-memory CPU-upload path (D6).

The hypervisor's frame export is reworked for zero-copy (D2). vmlab learns each
machine's hypervisor and picks the viewer accordingly (D7). Guest audio is not
the viewer's job: vmlab-hv's PipeWire and PulseAudio backends become default
(D9).

## User stories

1. As a vmlab user, `vmlab console <vm>` on a vmlab-hv machine opens a native
   window showing the guest's desktop.
2. As a vmlab user, a virgl or Venus guest's desktop in that window keeps up
   with the guest's frame rate, up to the host display's refresh rate, with no
   more than one frame of added latency.
3. As a vmlab user, clicking the window grabs keyboard and pointer, and the
   release chord (left Ctrl+Alt by default) gives them back.
4. As a vmlab user, resizing the window resizes the guest's desktop. On a
   std-VGA guest the picture is scaled instead.
5. As a vmlab user, copying text on the host and pasting it in the guest works,
   and the other way round.
6. As a vmlab user on WSL2, the viewer works through the CPU-copy path.
7. As a vmlab user, guest audio plays on the host without building vmlab-hv
   with extra features.
8. As a vmlab user, QEMU machines keep opening their external VNC viewer.
9. As a vmlab user, `vmlab app run` of a program on a Windows guest with the
   window device opens one host window for each window of that program, and
   no window of the guest's desktop around it (D10).
10. As a vmlab user, a click and a typed key in such a window reach that
    guest window, and the host keeps its own shortcuts (D10).

## Implementation decisions

### Hypervisor: frame export rework (D2), `vmlab-hv-display` and `vmlab-hv-vmm`

- **Stable surfaces.** A guest scanout keeps one surface id across frames. A
  new buffer is announced only when the guest's scanout resource changes.
  Clients cache imported buffers by surface and buffer id.
- **Direct dma-buf.** Clients that negotiated dma-buf receive the guest scanout
  resource's dma-buf with its DRM format and modifier, without a blit.
  - **When it still blits:** only when the scanout is NVIDIA external-only or
    otherwise unexportable. That stays the existing EGL import-and-blit, into a
    small pool of reused buffers rather than a fresh one per frame.
- **No CPU readback unless asked.** A client that negotiated shared-memory
  frames gets them, and so do vmlab's recorder and screenshot consumers and the
  RFB server. No client needing CPU pixels means no readback.
- **Flush-driven publishing.** A frame is published on the guest's
  `RESOURCE_FLUSH` or `SET_SCANOUT`, carrying the flush's damage rectangles.
  The fixed 16 ms poll stays only for the 2D VGA paths that have no flush
  signal.
- **Fences.** A frame carries a fence or release token, so the guest does not
  reuse a buffer the viewer is still sampling. The protocol gains whatever
  explicit release the client needs, as an additive, versioned change.
- **Placeholder flags.** Placeholder-frame semantics from the recording work are
  preserved.

### Viewer binary: `vmlab-hv-viewer` (new crate)

- **Core (headless) and shell (window), split for testing (D8).**
  - **The core** owns the display-protocol client, the surface and buffer cache,
    damage tracking, input translation and resize debounce.
  - **The shell** owns winit, the Vulkan swapchain and presentation.
- **Command line.**
  - The display socket path.
  - The lab daemon socket and the machine identity, for clipboard.
  - The release chord.
  - `--shm`, which forces the shared-memory path.
- **Rendering (D1).**
  - **dma-buf frames:** imported as `VkImage`s with
    `VK_EXT_external_memory_dma_buf` and `VK_EXT_image_drm_format_modifier`,
    cached per buffer, and sampled into the swapchain image.
  - **Shared-memory frames:** only damaged rectangles are uploaded to a staging
    image.
  - **Pacing:** presentation uses FIFO, or MAILBOX where available, so latency
    stays within one frame.
  - **Cursor:** drawn from the protocol's cursor messages.
- **Input (D3).**
  - **Keys:** winit events with evdev scancodes, mapped to the protocol's QEMU
    key names.
  - **Pointer:** absolute positions scaled to the guest's resolution, with
    buttons and vertical scroll.
  - **LEDs:** LED state is mirrored.
  - **Grab:** click grabs, and the release chord (default left Ctrl+Alt,
    configurable) releases. The title shows the chord and the grab state.
- **Resize (D4).** RequestSize is sent after 200 ms with no further size change.
  A std-VGA guest, which ignores RequestSize, is scaled with letterboxing.
- **Clipboard (D5).**
  - **Consent:** off unless `--clipboard` is supplied. It enables both
    directions unless limited to `=host-to-guest` or `=guest-to-host`.
  - **Transport:** the lab daemon's `machine.clipboard_get` and
    `machine.clipboard_set`. Text only.
  - **Host to guest:** on focus gain and on the host's selection change while
    focused.
  - **Guest to host:** polled once a second while the window has focus, and set
    on the host clipboard when it changes. A host write ends the pass.
    The first guest read after focus or a write establishes a baseline.
- **WSL2 (D6).** WSLg is detected by `/mnt/wslg`, or a `WAYLAND_DISPLAY` there,
  and the viewer then negotiates shared-memory frames only.

### App mode (D10): several surfaces, from the apps console

`hv/docs/plans/apps-console/DESIGN.md` (W1 to W11) gives the display protocol
the `windows` capability, and the viewer an app mode. This section is that
design's change to this spec (its decision D4). The protocol's own text is in
`crates/vmlab-hv-display/PROTOCOL.md`, "Windows extension".

- **Command line.** `--app-control PATH` selects app mode. PATH is the control
  socket of an app session of the mode `console`, which the CLI got from the
  lab daemon and hands to the viewer with the display socket and the lab daemon
  socket. `--clipboard`, only with the lab daemon socket,
  turns the text clipboard on, which is the rule of `app run --clipboard`.
- **The app channel.** The viewer reads the session's records from the control
  socket, in the framing of the agent's app vocabulary (`len u32 LE | JSON`,
  tagged by `record`): `window_opened`, `window_changed` (with `suspended`),
  `window_closed`, `window_refused`, `focused`, `log`, `diagnostic`, `exited`
  and `failed`. It writes `focus`, `raise`, `close` and `resize` on the same
  socket. A record it does not know is skipped.
- **Core.** `app.rs` holds a table of window surfaces keyed by window id where
  the console core holds one surface. A `window_opened` subscribes to the
  window on the display socket, a `window_closed` unsubscribes, and a
  `WindowGone` ends the window. A window keeps its displayed surface until a
  replacement has pixels, as the console does. Surface ids are checked to
  increase across the console's and every window's. The console's frames,
  which the server sends to any frames client, are released unread. A frame
  of a window that has already closed is released and dropped. After a
  reconnect every known window is subscribed again.
- **Shell.** `app_shell.rs` opens one winit window per window of the table,
  titled with the guest window's title and the machine, and closes it with
  the guest window. Each host window has its own renderer. The close button
  sends `close`, which posts `WM_CLOSE` in the guest; the host window closes
  when the guest window does. The viewer exits with the program's code when
  `exited` arrives, and with an error on `failed` or when the control socket
  closes.
- **Pointer.** A position in a host window is sent as `WindowPointer` with the
  window's id, in pixels of its surface. vmlab-hv adds the window's position
  on the guest desktop. Buttons and Scroll stay as they are.
- **Cursor.** A subscribed connection gets the window device's cursor, and the
  viewer sets it as the host cursor of every app window: no cursor is drawn
  into the picture, so the pointer moves with no stream latency. With no shape
  from the guest yet, the host's default cursor shows; a hidden guest cursor
  hides it.
- **No grab (W8).** An app window sends keys while it has the host's focus and
  never grabs the keyboard, so the host keeps its own shortcuts. The release
  chord is for the console window only. When a window loses the host's
  focus, the keys and buttons the host holds down in it are let go.
- **Focus (B6).** When the pointer enters a host window the viewer sends
  `raise`. When a host window gets the host's focus the viewer sends
  `focus { id, seq }` and holds that window's input, in order, until
  `focused` with the same id and sequence arrives or 100 ms pass. Pointer
  moves in a row coalesce in the hold. An answer to an older request does
  not end the hold.
- **Size (W9).** A host window opens at the size of its guest window, and a
  size change that the guest makes is followed. The host window of a guest
  window that can be resized can be resized on the host: the viewer sends
  `resize { id, width, height }`, at most one per 50 ms for a window (the
  last size of a burst goes when that has passed), and keeps the host's size
  while the guest's frames have another, for 500 ms after the last size it
  asked. Then it takes the guest window's size: the guest's desktop does not
  grow, and the agent clamps the size to the work area of the window's
  monitor (U7). No RequestSize is sent in app mode.
- **Popups (P2).** A `window_opened` with `popup` and a `parent` is a menu, a
  drop-down list or a tooltip. Its root is the first window up its parents
  that is not a popup, and every window record carries the window's position
  on the guest desktop, so the popup's place against its root is known. On
  X11 its host window has no frame, is override-redirect with the window type
  of a popup menu, and lies at the root's host window plus that place; it
  moves with the root. On Wayland, where a client cannot place a top-level
  window (U8), the popup gets no host window: it is drawn into its root's
  host window at its place, cut at the root's edges, and the root's pointer
  positions reach it in the guest, where it is on top. A popup is never
  raised, focused or resized from the host. A popup whose parents are gone is
  a window of its own.
- **Suspended (W11).** A window whose `suspended` is set is drawn dimmed to half
  brightness, and its title says to use `vmlab console`.

### vmlab (D7)

- Machine status gains the machine's hypervisor.
- `vmlab console` and `gui = true` launch `vmlab-hv-viewer` for vmlab-hv
  machines, passing the display socket and the machine identity. Only
  `console --clipboard` adds the lab daemon socket for clipboard sharing.
  QEMU machines keep the existing VNC viewers.
- `vmlab-hv-viewer` is found on PATH or through a host-config key, following the
  `vmlab_hv` binary pattern.
- vmlab's own native-frame consumers (the recorder and screenshots) keep
  requesting shared memory and keep working.

### Audio (D9)

- vmlab-hv's PipeWire and PulseAudio backend features are on in default and
  release builds. The README lists the build dependencies, libpipewire and
  libpulse.

## Testing decisions

- **Viewer core against a fake display server (D8):**
  - Surfaces and the buffer cache across frames.
  - Damage-limited shared-memory uploads.
  - Key mapping for the full keyboard.
  - Pointer scaling, and resize debounce.
  - Grab and release-chord state.
  - Clipboard polling against a fake lab daemon.
- **App mode against the display server with a fake frame source (D10),
  `crates/vmlab-hv-viewer/tests/app.rs`:** two windows open and each frame
  reaches its own surface, one window changes size, one closes, the window
  cursor arrives, a slot that ends closes its window, pointer positions carry
  the window id to the right place on the desktop, focus holds the click
  until the answer or the time of the hold, a key goes to the focused window
  only, and a client that did not subscribe gets no window.
- **Hypervisor export (S1):**
  - **A virgl guest:** the export sends the scanout dma-buf without a blit and
    with stable surface ids, frames follow guest flushes with their damage, and
    no CPU readback happens while only a dma-buf client is connected.
  - **The recorder:** a shared-memory client receives correct frames
    concurrently.
  - **NVIDIA external-only scanouts** still work through the pooled blit.
- **End to end (S1):** a viewer core, without a window, driving a real guest
  sends keys and pointer input that the guest receives (checked through the
  agent), and gets a resize the guest applies.
- **Latency:** time from a guest flush to the frame being available to the
  client, measured on both the dma-buf and shared-memory paths and recorded.
  Display-side latency is checked manually.
- **Manual checklist:**
  - A GPU Linux desktop, a Windows desktop and a std-VGA guest.
  - Grab and release, resizing and clipboard.
  - X11 and Wayland, on NVIDIA and on the AMD iGPU.
  - WSL2, if available.
- **Merge bar:** `just ci::check`, with GPU and window tests skipping cleanly
  where there is no GPU or display.

## Out of scope

- Viewing QEMU machines.
- Multiple monitors.
- USB redirection through the viewer.
- Viewing over the network.
- Microphone input.
- Audio inside the viewer.
- A direct Wayland compositor path (`linux-dmabuf` subsurface).
- An agent clipboard change notification.
- Shipping the viewer in a release (vmlab-hypervisor has no release job yet).

## Open questions

- Whether every guest scanout resource rutabaga produces is exportable with a
  modifier the host's Vulkan can import, on both NVIDIA and the AMD iGPU. The
  pooled blit is the fallback, and the build measures how often it triggers.
- How Venus scanouts differ from virgl's in exportability, and whether flushes
  arrive the same way.

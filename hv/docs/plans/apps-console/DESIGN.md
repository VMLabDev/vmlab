---
slug: apps-console
kind: design
created: 2026-11-29
card: 1307
---

# Shared apps through the console: guest app windows without RemoteApp

This document is the design of the console path of shared apps (PRD §20) for
Windows guests. It replaces RDP RemoteApp in four phases. It has no feature
code. The codes of this document (`D`, `F`, `G`, `L`, `W`, `H`, `B`, `P`,
`R`, `U`, `AC`, `Q`) are stable. `hv-viewer:Dn` is a row of
`../hv-viewer/MAP.md`.

**Where this document is.** The hv-viewer plan names no place for a follow-up
plan. Its own files are `hv/docs/plans/hv-viewer/`, and the design documents
of #1032 and #1145 are `hv/docs/plans/<slug>/DESIGN.md`. So this one is
`hv/docs/plans/apps-console/DESIGN.md`. The main work is in the hv workspace
(the device, the display protocol and the viewer), which is the reason it is
under `hv/docs` and not under `docs/plans`.

**What was read.** The card #1307 with the decisions D1 to D8, and the tree
at `883f63fc`. Thread 4 (posts 185, 188, 190) was not readable from the
worker's sandbox (`threads get 4`: no thread). The operator's answers to Q1
to Q8 (thread 4, posts 198 and 199) come from the lead's hand-off document of
the card, of 2026-11-29. They are recorded in section 11 and worked into the
sections that they settle.

No number in this document is measured. The measurements are the job of the
P0 spike (AC1 and AC2). The bar that the numbers must reach is the operator's
(Q5). A claim about Windows or about the IVSHMEM driver that
the tree does not prove is marked *unproven*, with the card that proves it.

## The decisions of the operator (thread 4, as the card gives them)

- **D1.** Option O1: per-window capture in the guest, one stream per window.
  No seamless cut-outs of the desktop picture.
- **D2.** Linux guests keep waypipe and X11. O1 is for Windows guests now.
- **D3.** Apps run in the console session, through autologon of the default
  login. The agent starts the app with the user token, as the clipboard
  helper does (`guest/agent/src/windows/clipboard.rs`). No RDP, no password,
  no session takeover, no Pro edition.
- **D4.** The display protocol and the viewer may open several host windows
  per machine. This changes `../hv-viewer/SPEC.md`.
- **D5.** A Windows guest joins the e2e suite.
- **D6.** Transport T3, shared memory. The thread found (its own finding 5,
  which is not F5 of this document) that vmlab-hv already has the ivshmem-compatible device
  `hv/crates/vmlab-hv-devices/src/vdisplay.rs` (commit `3f63f5ee`), with
  `guest/vdisplay-windows`.
- **D7.** macOS guests come later on the same path (ScreenCaptureKit). They
  are designed then, not now.
- **D8.** Control goes through the labd broker (`machine.app_open` with a new
  mode), so ADR-0013 stands. Pixels never go through labd or the agent
  channel.
- **D9.** Option O4 of the AC1 report (thread 4, after R1 happened): Secure
  Boot off is a requirement of the window device. The guest uses the Red Hat
  IVSHMEM driver with Secure Boot off, and no signed driver is made. AC1
  proved the guest facts under it (`AC1-REPORT.md`). The P0 spike met R1
  as K1 of `P0-REPORT.md`.
- **D10** (after the P0 spike): the bar of a win3d guest is 30 frames per
  second in P1, not 60, and the pipelined readback (O3a of `P0-REPORT.md`)
  goes into AC5.

## Summary

`vmlab app run lab/win11 -- notepad.exe` asks the lab daemon for an app
session of the new mode `console`. The agent starts the program in the
console session with the token of the user who is logged on there, inside a
job. A helper of the agent in that session captures each top-level window of
the job with Windows.Graphics.Capture and copies its pixels into a slot of a
shared-memory PCI device. vmlab-hv reads the slots and serves each one as its
own surface on the display protocol. `vmlab-hv-viewer` opens one host window
per surface. Pointer input goes back as a position inside a window, which
vmlab-hv turns into a position on the guest desktop for the tablet. Keys go
to the guest keyboard. Titles, lifecycle, focus, resize and launch travel as
records on the app channel through the broker.

The guest needs one kernel driver, the Red Hat-signed IVSHMEM driver that
`guest/vdisplay-windows` already ships. vmlab adds no kernel driver and no
IddCx driver on this path, so the guest needs no Test Mode. That driver does
not load under Secure Boot, so the window device needs Secure Boot off (D9).

## 1. What the tree has today (findings)

- **F1. The display protocol has one surface at a time.**
  `hv/crates/vmlab-hv-display/PROTOCOL.md` says "A configure supersedes the
  previous configure", and a surface id is the number of a configure, not the
  name of a picture. `DisplayServer` holds one `FrameSource` and one cursor
  (`core.rs:159`, `core.rs:179`). So D4 is a protocol change, not a viewer
  change only (W1 to W6).
- **F2. The shared-memory device is a monitor, version 1.** The region has a
  4096-byte header with the magic `VMLABDSP` and version 1, a cursor page at
  `0x1000`, and three rotating buffers of 3840x2160 XRGB8888
  (`vdisplay.rs`, `guest/vdisplay-windows/protocol.h`). The default size is
  128 MiB, which is the three buffers. The guest writes; the host reads under
  a sequence check and copies the pixels out (`Reader::frame_with_hook`). The
  doorbell is the IVSHMEM ring ioctl, which reaches an eventfd of the host.
- **F3. The device is allowed with passthrough only.**
  `src/config/validate.rs:2022` refuses `virtual_display` without
  `mode = "passthrough"`, and `describe.rs:710` does the same. The limit is a
  rule of vmlab, not of the device: the S1 test
  `hv/crates/vmlab-hv/tests/vdisplay.rs` runs it with no host GPU, with a
  Linux guest as the writer (`tests/guest_vdisplay.py`).
- **F4. Test Mode comes from the IddCx driver, not from IVSHMEM.**
  `install.ps1:17` refuses without `testsigning`, because
  `vmlab-display.dll` is test-signed per build. The IVSHMEM driver is the
  binary of virtio-win 0.1-161 (version 100.76.104.16100), and the installer
  checks its Red Hat catalog signer. `TESTING.md` records runs with Test Mode
  on and Secure Boot off only. That IVSHMEM loads with Secure Boot on and
  Test Mode off is *unproven* in the tree (R1, AC1).
- **F5. The guest driver takes the first device whose header it accepts.**
  `driver.cpp:111` walks every IVSHMEM interface, maps it, and keeps the
  first one that `vdisplay::validate` accepts. `validate` refuses a version
  that is not 1. So a second device with version 2 does not disturb the
  monitor driver. The driver closes the handle to release a mapping, which
  fits the upstream rule that one device has one mapping at a time
  (*unproven* for this binary, AC1).
- **F6. The broker and the vocabulary exist.** `machine.app_open`
  (`src/labd/app_share.rs`) opens the agent's `open_app` channel and gives the
  CLI a control socket and a connection socket. The modes are `waypipe`,
  `x11` and `rdp` (`guest/agent-proto/src/app.rs`). Every record of today
  goes from the agent to the host.
- **F7. The agent already runs a helper in the console session.**
  `clipboard.rs` takes `WTSGetActiveConsoleSessionId` and
  `WTSQueryUserToken`, starts the agent's own executable with
  `CreateProcessAsUserW` on `winsta0\default`, and talks to it over two
  one-way named pipes. With nobody logged on it answers `NO_DESKTOP_LOGON`.
- **F8. The tree has no autologon.** No file of `src`, `guest/agent` or
  `e2e` sets `AutoAdminLogon`. D3 needs it built (H7).
- **F9. The e2e suite has no Windows guest for apps.**
  `e2e/scenarios/apps.py:40` skips `app.rdp` with "no Windows guest in the
  e2e suite". The legacy scenarios boot Windows 98, 7 and Server 2016.
- **F10. The viewer has one window and a grab.** `vmlab-hv-viewer` is a core
  (`connection.rs`, `input.rs`, `grab.rs`, `clipboard.rs`) and a shell
  (`shell.rs`, `render.rs`). It gets the display socket and the lab daemon
  socket. Its clipboard is text through `machine.clipboard_get` and
  `machine.clipboard_set` (hv-viewer:D5).
- **F11. The version-1 contract is not in the tree.**
  `guest/vdisplay-windows/README.md` names
  `.scratch/plans/vfio-display/CONTRACT.md` as the binding contract. That
  file is not tracked. The code is the only statement of version 1. Version 2
  gets a tracked contract (AC1).

## 2. Design rules

- **G1.** A window is a picture stream plus a position. vmlab writes no
  window protocol with drawing commands. This keeps the sense of ADR-0016,
  and P3 amends its text (AC12).
- **G2.** Pixels go guest helper → BAR → vmlab-hv → display socket → viewer.
  They never go through the agent channel or labd (D8).
- **G3.** The region carries only what the pixel and input path needs per
  frame: size, sequence, damage and position. Titles, process ids, launch and
  every request go over the app channel.
- **G4.** The guest is not trusted by the host side. vmlab-hv checks every
  field of a slot before it reads pixels, as `Reader` does today. A wrong
  slot shows no picture and breaks nothing else.
- **G5.** Every request comes from the host on a channel that the host
  opened. The guest answers and reports on that channel. ADR-0013 needs no
  amendment.
- **G6.** The console path as designed adds no vmlab kernel driver and no
  IddCx driver. Its one guest driver, the Red Hat IVSHMEM driver, loads with
  Secure Boot off only, so the window device needs Secure Boot off (D9).
  vmlab refuses the device on a machine that boots with `secure_boot = true`
  and on one whose variable store still has Secure Boot on, names the
  conflict and the fix, and never replaces a variable store. If a phase finds
  that it needs a driver of its own, the phase stops and
  brings the options back to the operator. A vmlab-signed driver with an
  attestation signature is one of those options: it is not ruled out for
  good (Q7, answered).
- **G7.** The machine's own console keeps working. `vmlab console` shows the
  whole desktop, with the app windows on it, while app windows are open.

## 3. The shared-memory device, version 2

### L1. One more device, not one more part of the monitor

The window region is a second instance of the same device model, with header
version 2. A machine can have the monitor device (version 1, passthrough,
written by the IddCx driver), the window device (version 2, written by the
helper), or both. The reasons:

- One IVSHMEM device has one mapping (F5). The monitor's mapping belongs to
  the IddCx driver host process. The helper needs its own.
- The version-1 guest driver stays as it is, with no rebuild and no new
  signature.
- The window device has no relation to a GPU, so it has no reason to follow
  the passthrough rule (F3).

The card calls this "the v2 window region of the shared-memory device". It is
version 2 of the layout on a device of its own. The operator decided two
devices, so that the monitor path and the window path stay independent (Q8,
answered).

In the machine description it is a new optional member beside
`virtual_display`, with a PCI address, a size and a slot count. vmlab allows
it for every `gpu` mode and for no `gpu {}` at all: 2D, virgl, Venus and
win3d guests. It stays vmlab-hv only and Windows only for now (D2, D7), and
it needs Secure Boot off (D9, G6). The machine setting is `window_device`
(AC4).

### L2. The header

Offsets `0x00` to `0x3f` keep their version-1 meaning where they have one.
The host writes the header once, as `Region::initialize` does. All integers
are little-endian.

| Offset | Type | Writer | Meaning |
|---|---|---|---|
| `0x00` | 8 bytes | host | `VMLABDSP` |
| `0x08` | u32 | host | version, 2 |
| `0x0c` | u32 | host | header size, 4096 |
| `0x10` | u64 | host | region size |
| `0x18` | u32, u32 | host | largest window width and height |
| `0x20` | u32 | host | monitor buffer count, 0 on a window device |
| `0x40` | u32 | host | features: bit 1 is windows |
| `0x44` | u32 | host | slot count |
| `0x48` | u64 | host | offset of the slot table |
| `0x50` | u64 | host | offset of the buffer heap, page aligned |
| `0x58` | u64 | host | size of the buffer heap |
| `0x60` | u32 | host | host epoch (L6) |
| `0x64` | u32 | host | focus sequence. Reserved, 0, until the fallback of B6 is built. |
| `0x68` | u64 | host | window id to focus. Reserved, 0, until then. |
| `0x300` | u32 | guest | helper active, 1 while it runs |
| `0x308` | u64 | guest | heartbeat, as `0x108` of version 1 |
| `0x310` | u32 | guest | table sequence: plus one on every slot claim or free |
| `0x314` | u32 | guest | helper epoch: plus one on every helper start |

The cursor page at `0x1000` keeps its version-1 fields. The helper writes the
shape and the visibility of the guest cursor there. The position fields are
not used: the pointer position is the host's own (W5).

### L3. The slot table

One slot is 128 bytes. Slot `i` is at the table offset plus `128 * i`. The
guest writes every field.

| Offset | Type | Meaning |
|---|---|---|
| `0x00` | u32 | state: 0 free, 1 live |
| `0x04` | u32 | frame sequence, 0 before the first frame |
| `0x08` | u64 | window id: helper epoch in the high half, a counter in the low half. Never used twice. |
| `0x10` | u32 | front buffer, 0 or 1 |
| `0x14` | u32, u32 | width and height of the frame |
| `0x1c` | u32 | stride in bytes |
| `0x20` | u32 | format, XRGB8888 |
| `0x24` | 4 x u32 | damage rectangle x, y, width, height. All zero is the whole frame. |
| `0x34` | u32 | flags: visible, focused, minimized, popup, suspended |
| `0x38` | i32, i32 | position of the frame's top left pixel on the guest desktop |
| `0x40` | u64 | window id of the parent, 0 for none |
| `0x48` | u32 | DPI of the window |
| `0x50` | u64, u64 | offset and length of buffer 0 in the region |
| `0x60` | u64, u64 | offset and length of buffer 1 in the region |
| `0x70` | u32 | geometry sequence: plus one when position or flags change without a frame |

### L4. Publication and reading

The writer follows version 1 (`protocol.h`, `publish`): copy the pixels into
the back buffer, write size, stride, format and damage, write the front
buffer index, a full fence, the sequence plus one, then the doorbell. The
reader follows `Reader::frame_with_hook`: read the sequence, read the fields,
check them, copy the pixels, read the sequence again, and try again up to
three times when it moved.

A slot has two buffers, not three. The sequence check keeps a torn frame out
with any count. Three buffers give the reader one more frame time before a
retry, and cost half as much memory again. P0 counts the retries (U2).

The helper owns the heap. It gives each slot two page-aligned extents and
keeps its allocator state in its own memory. A window that grows gets new
extents and the old ones go back after the next publication.

### L5. What the host checks (G4)

Per slot, before any pixel is read: state is 1, the front buffer is 0 or 1,
width and height are between 1 and the maximum of the header, the stride is
at least four times the width and a multiple of four, both extents lie inside
the heap and are page aligned, stride times height fits the extent, the
format is known, the damage lies inside the frame. A slot that fails is not
served, and vmlab-hv counts it in its diagnostics. Extents of two slots that
overlap are not checked: the guest can only spoil its own pictures.

### L6. Reset, snapshot and helper restart

The pixels are not guest RAM. A machine reset and an online restore lose
them, as with version 1, which saves only the header page.

- **Host side.** On reset and on restore the host writes the header again and
  adds one to the host epoch. It drops every window surface.
- **Guest side.** The helper reads the host epoch on every tick. When it
  moved, the helper clears the table, adds one to the table sequence and
  publishes every live window again in full.
- **Helper restart.** A new helper adds one to the helper epoch, clears the
  table and starts from the window list. New ids come from the new epoch, so
  a stale id can never name a new window.

A snapshot keeps the header page and nothing else of this device.

### L7. Size

A 1920x1080 window costs 16.6 MiB for its two buffers, a 3840x2160 window
66.4 MiB. The memfd pages cost host memory only when the guest writes them.
The proposal is 256 MiB and 32 slots (U1): 15 windows at 1080p. A window that
does not fit gets no slot, and the helper reports it as a record (B4), so the
user sees a reason and not a missing window.

## 4. The display protocol and the viewer (the change of D4)

This section is the change to `../hv-viewer/SPEC.md`. The spec file changes
when the lead accepts this design (AC3 carries the edit), so that the spec
does not describe a protocol that no code speaks.

- **W1. A capability.** `windows` is capability bit 128 of `Hello`, additive
  like `stable_buffers`. A client without it sees the protocol of today,
  byte for byte. The recorder, screenshots and RFB do not ask for it.
- **W2. Subscription.** `WindowSubscribe { window: u64 }` and
  `WindowUnsubscribe { window: u64 }`, client to server. The client learns
  the ids from the app channel (B3). A client gets frames of the windows that
  it asked for, and of no others. Without this, each `app run` would receive
  every window of the machine.
- **W3. One surface per slot.** `WindowConfigure` is the payload of
  `SurfaceConfigure` with `window: u64` in front, with the same descriptors.
  "A configure supersedes the previous configure" becomes "of the same
  window". Surface ids stay unique in a connection, so `FrameReady` and
  `Release` do not change. `WindowGone { window: u64 }` says that the slot is
  free. A subscription to an id that is not live yet waits for it.
- **W4. Pointer.** `WindowPointer { window: u64, x: u32, y: u32 }` gives a
  position in pixels of that window's surface. vmlab-hv adds the slot's
  position (L3 `0x38`) and sends the result to the tablet as an absolute
  position on the desktop. `Buttons`, `Scroll` and `Key` do not change: they
  go to whatever the guest has under the pointer and in focus (B5).
- **W5. Cursor.** With `windows` and `cursor`, the server sends the shape
  that the helper wrote to the cursor page. The viewer sets it as the shape
  of the host's own cursor over an app window. So the pointer moves with no
  stream latency. Capture runs with the cursor left out
  (`IsCursorCaptureEnabled = false`). A Windows build that cannot leave it
  out is refused by the helper with its version (U6).
- **W6. Transport of frames.** P0 uses the path of today: vmlab-hv copies a
  frame out of the region into the display server's shared-memory buffers.
  P0 measures that copy. Handing the client the region's own descriptor is
  kept as a later step, because the client would then read memory that the
  guest still writes.

The viewer:

- **W7. One process per `app run`, one host window per subscribed window.**
  The core gets a table of surfaces keyed by window id where it has one
  surface today. The shell opens and closes a winit window per entry, with
  the title from the app channel.
- **W8. No grab.** An app window takes keys while it has the host's focus and
  gives the host's own shortcuts back to the host. The release chord of
  hv-viewer:D3 is for the console window only.
- **W9. Size.** Until P2 the host window has the size of the guest window and
  cannot be resized from the host. A size change that the guest makes is
  followed.
- **W10. Clipboard.** Text, with the code of hv-viewer:D5, only with
  `app run --clipboard`, which is the rule of §20.3 today.
- **W11. Suspended.** When the flag `suspended` is set (H6), the viewer dims
  the window and says in its title to use `vmlab console`.

## 5. The guest side

- **H1. The helper is the agent's own executable**, started in the console
  session with the user token, as the clipboard helper is (F7): one helper
  per console session, started with the first app session, serving every app
  session of the machine. The same executable keeps `repair-agent` and
  `agent_update` as the one delivery path. Capture needs WinRT, which
  `windows-sys` does not have. P0 picks between the `windows` crate and
  hand-written COM interfaces and reports the size of the agent binary (U5).
  The helper says each step of its start in a `step` line before it begins
  it, so a helper that never says `ready` names the step it hangs in. The
  agent writes those lines, every helper start and end, and what a helper
  says that is no window's to `appwin.log` beside its executable (#1556).
- **H2. Capture is Windows.Graphics.Capture per window**
  (`CreateForWindow`), one frame pool per window, on a D3D11 device: the
  guest's GPU driver where it has one (virgl, Venus, win3d), WARP on a 2D
  guest (*unproven*, AC2). A frame is copied to a staging texture, mapped,
  and copied by row into the back buffer of the slot. P0 measures this copy
  on each kind of guest.
- **H3. Damage.** Windows before 11 24H2 gives no dirty region for a capture.
  The helper compares rows while it copies and publishes the bounding
  rectangle of the rows that changed. Where the system gives a dirty region,
  the helper uses it. A frame with no change is not published.
- **H4. Mapping the BAR.** The helper finds the window device as
  `driver.cpp:111` finds the monitor: it walks the IVSHMEM interfaces and
  keeps the one whose header has version 2 and the windows feature. If a
  standard user may not open the interface (*unproven*, AC1), the SYSTEM
  agent opens it and the helper inherits the handle: the map ioctl maps into
  the process that calls it.
- **H5. Which windows.** The agent starts each program of an app session in a
  job object. The helper serves the visible top-level windows whose process
  is in a job of an app session, found with `EnumWindows` at start and
  WinEvent hooks after it. Menus, tooltips and drop-down lists are windows of
  their own, and they come in P2 as popups with a parent. A program that
  hands its work to a process outside the job (a single-instance program, a
  packaged app behind `ApplicationFrameHost`) shows no window. That is a
  known limit, reported by a record after a timeout with no window (B4, R5).
- **H6. Desktop state.** Capture and input need the input desktop to be
  `Default`. On the lock screen, on the secure desktop of a UAC prompt and
  with nobody logged on, the helper sets `suspended` on every slot and stops
  publishing. A UAC prompt is answered in `vmlab console`.
- **H7. Autologon** (D3, F8). The agent gets a host request that stores the
  default login's password as the LSA secret `DefaultPassword` and sets the
  Winlogon values, never a plain registry value. Windows reads them at boot
  and after a logoff, so a machine that is already at the logon screen needs
  one guest restart. Autologon is a setting on the default `login {}`,
  applied by the agent at `up` (Q2, answered). `app run` on a machine with no
  console logon refuses with a message that names the setting. `app run
  --user` for a user other than the one at the console refuses and names
  that user (Q3, answered).
- **H8. The driver.** The IVSHMEM package of `guest/vdisplay-windows` is
  installed alone, through the SYSTEM agent, with the Red Hat signer check of
  `install.ps1` and without its `testsigning` check. The IddCx parts are not
  installed. Windows templates get it at build; an existing machine gets it
  on the first `app run` (U4).

## 6. Control: the app channel through the broker

- **B1. A new mode.** `machine.app_open` takes `mode = "console"`, and
  `AppMode` gains `Console`. The agent advertises the feature `app_console`.
  `--via console` selects it; `select_mode` picks it for a Windows guest on
  vmlab-hv when the device is present. The device is a machine setting that
  is off until P3, and on by default for Windows profiles from P3 (Q1,
  answered).
- **B2. Session shape.** The lab daemon gives the CLI the control socket. A
  console session has no connection socket use: no transport connection
  exists. The CLI starts `vmlab-hv-viewer` in app mode with the control
  socket, the display socket and the lab daemon socket, and waits for it.
- **B3. Records from the agent.** `Ready`, then `window_opened { id, pid,
  title, width, height, parent, resizable }`, `window_changed { id, title,
  minimized, focused }`, `window_closed { id }`, and the `Log` and
  `Diagnostic` records of today. When the job of the session has no process
  left, the control channel reports the exit and `app run` exits with the
  program's code, as waypipe and X11 do.
- **B4. Refusals as records.** `window_refused { reason }` for a window that
  got no slot (table full, heap full, larger than the maximum) and for a
  session whose program showed no window in time (H5).
- **B5. Records from the host.** They are messages on a channel that the host
  opened, so ADR-0013 stands (D8, G5). `focus { id, seq }` is answered by
  `focused { id, seq, ok }`; `raise { id }` puts a window on top without
  focus; `close { id }` posts `WM_CLOSE`; `resize { id, width, height }` and
  `minimize`/`restore` come in P2. The agent passes them to the helper over
  its pipes.
- **B6. Focus and clicks.** A click must reach the right window, and a window
  under another guest window gets no click. So: when the pointer enters a
  host window the viewer sends `raise`; when a host window gets the host's
  focus the viewer sends `focus`; and the viewer holds button and key events
  for that window until `focused` arrives or 100 ms pass (1 s since card
  1552: a refused request answers after every way of the helper, F6). The round trip goes
  viewer → labd → agent → helper and back. P1 measures it (AC7). If the
  median is over 30 ms, focus moves to a host-written field of the region,
  which the helper reads on its tick: the operator allowed this fallback
  (Q4, answered). The fields are reserved in the header for it (L2: a
  sequence at `0x64` and a window id at `0x68`). The region is not an agent channel,
  so ADR-0013 still stands. Without that measurement, focus stays on the
  broker.
  Windows limits which process may take the foreground; the way that works
  from the helper is *unproven* (U3, AC5).
- **B7. Interrupt.** Interrupting `app run` closes the session and the agent
  ends the job, as waypipe and X11 do. This differs from RDP, which
  disconnects and leaves the program running (§20.3). `--detach` keeps its
  meaning.

## 7. Phases and their proof

Every card ends with `just ci::check` at exit 0. "Seam" is a test at the
control socket of `vmlab-hv` (S1 of the hv specification).

### P0. Spike: one slot, and the numbers

- **Build.** The version-2 region with one slot in the device, the reader,
  the capability `windows` with `WindowSubscribe`, `WindowConfigure` and
  `WindowGone` in the display server. A capture program for Windows that
  takes a window handle on its command line, started by hand through
  `vmlab exec` in the console session. No agent work, no viewer work.
- **Proof 1, the layout.** A seam test beside `tests/vdisplay.rs` with a fake
  guest writer (a Linux guest, as `tests/guest_vdisplay.py`): a slot claimed,
  frames with damage, a size change with new extents, a free, a host epoch
  after reset and after restore, and each wrong field of L5 refused. A unit
  test of the reader with a writer in the same process for the retry path.
- **Proof 2, the guest facts.** On Windows 11 with Secure Boot off (D9) and
  Test Mode off: the IVSHMEM driver loads, a process of a standard user maps the
  BAR (or the inherited handle of H4 does), a second map of the same device
  is refused, and Windows.Graphics.Capture delivers frames of a window to a
  process started from the SYSTEM agent with the user token.
- **Proof 3, the measurements**, written into this directory as
  `P0-REPORT.md` with the tools under `measure/`: frames per second, latency
  from the guest's present to the frame at a display client, and guest CPU,
  for a 1920x1080 window with moving content, on a 2D guest and on a virgl or
  win3d guest. For each: the cost of the GPU texture to BAR copy alone, the
  cost of the row compare of H3, the cost of the host copy of W6, and the
  retry count of L4.
- **Gate.** The bar is the operator's (Q5, answered). A 1920x1080 window
  with moving content on a 2D guest: at least 30 frames per second, at most
  50 ms from the guest's present to the display client, and at most one
  guest core for the helper. On a win3d guest: at least 60 frames per second.
  P1 starts when `P0-REPORT.md` shows these numbers. A number under the bar
  goes back to the operator with the report, and P1 waits.
- **Result (AC2, 2026-11-29).** `P0-REPORT.md`. The first round did not
  pass: R1 happened (the pinned IVSHMEM driver does not load with Secure
  Boot on), and the win3d guest reached 28.6 frames per second. On D9 and D10
  the second round passes: the 2D path over the BAR with Secure Boot off at
  31.0 frames per second, 14.3 ms (p95 22.1 ms) from present to the host
  copy, 0.10 core; the win3d guest at 38.8 and 45.3 frames per second with a
  WARP capture device, guest side only, because vmlab-hv refuses the device
  beside Venus. O3a does not raise the win3d rate, and the report recommends
  the WARP capture device for AC5 in its place.

### P1. Windows MVP

- **Build.** Many slots and the heap. The helper inside the agent (H1 to H6)
  and the driver install (H8). Autologon (H7). The mode `console` in the
  agent vocabulary, the broker and the CLI (B1 to B7). `WindowPointer` and
  the cursor shape (W4, W5). The viewer's app mode (W7 to W11). The Windows
  guest in the e2e suite (D5).
- **Proof.** Viewer core tests against the fake display server with several
  surfaces: two windows open, frames reach the right one, one closes, a
  window changes size, pointer positions carry the window id, focus holds
  the click until the answer, and a client that did not subscribe gets
  nothing. Broker tests for the new mode and its refusals. Agent conformance
  for the record vocabulary. An e2e feature `app.console` on the Windows
  guest: `app run` of a program shows a window with the expected title and
  picture, text typed on the host arrives in the program (read back through
  the agent), a click lands on a control, a second window gets its own
  surface, text clipboard goes both ways with `--clipboard`, and the exit
  code comes back. A manual checklist in this directory: two programs at
  once, overlapping guest windows, the lock screen, a UAC prompt, a machine
  reset and an online restore under open windows, Wayland and X11 hosts, and
  2D, Venus and win3d guests.

- **Result (AC4, 2026-11-29).** The window device is the vm setting
  `window_device` (with `window_device_memory`), off by default (Q1), in the
  machine description of `describe.rs` with 32 slots after every other
  device, allowed with every `gpu {}` mode and with none, and beside the
  monitor device. vmlab refuses it on QEMU, on a profile that is not
  Windows, on the pc machine, with `secure_boot = true` from any layer, and
  at `up` on a variable store booted with Secure Boot on. Proof: validation
  and describe tests (`the_window_device_*`), the store refusal in
  `vars_boot.rs`, the hv builder test that takes the device beside virgl and
  Venus and puts it in the snapshot digest, and the seam test
  `monitor_and_window_devices_serve_both` (`vmlab-hv/tests/window_display.rs`):
  one machine with the monitor at `00:04.0` and the window device at
  `00:05.0`, 160 monitor frames on the console surface, and the window's
  surface kept through them and the fallback after them. Run on helios with
  the debian-13 template: `window_display` 2 passed, `vdisplay` 1 passed.
- **Result (AC3, 2026-11-29).** The viewer half of the proof holds. W4, W5
  and W7 to W11 are built; `../hv-viewer/SPEC.md` has the change as its D10.
  `crates/vmlab-hv-viewer/tests/app.rs` runs the viewer core against the
  display server with a fake frame source: two windows open and frames reach
  the right one, one window changes size, one closes, a client that did not
  subscribe gets nothing, pointer positions carry the window id, and focus
  holds the click until the answer. `crates/vmlab-hv-display/tests/windows.rs`
  pins `WindowPointer` and the window cursor at the server. What AC3 settled
  for the cards beside it:
  - `WindowPointer` is kind 18. A pointer past the window's edge is clamped
    to the window, and the sum to the console's frame. A window that is not
    live takes no input and closes nothing.
  - The window cursor (W5) needs no message of its own: a connection that
    holds a window subscription gets the window device's cursor in
    CursorShape and CursorState, at position 0, in place of the console's.
  - A move of a window with no new frame (the geometry sequence of L3) is a
    `Moved` event of the reader, and vmlab-hv places the window again.
  - The viewer speaks the app channel in the framing of the agent's app
    vocabulary with the record names of B3 and B5, and takes `--app-control`
    and `--clipboard` (B2). It expects `suspended` on `window_changed` for W11:
    AC7 carries that field in the vocabulary. It exits with the program's
    code.
  - The app viewer gets the console's frames as well, because frames is the
    capability that carries window frames, and releases them unread. A
    capability for window frames without the console is a later step.

- **Result (AC5, 2026-11-30).** H1 to H6 are built in the agent. The
  portable half is `guest/agent/src/appwin/`: the slot writer and the heap of
  the version-2 region with the row compare of H3 (`region.rs`, dependency
  free), the lines of the two pipes between the agent and the helper
  (`lines.rs`), and which windows the helper serves (`tracker.rs`). The
  Windows half is `guest/agent/src/windows/appwin/`: the device (`device.rs`),
  the capture on a WARP device on every guest (`capture.rs`, K11 of
  `P0-REPORT.md`), the helper started as `vmlab-agent --app-helper` in the
  console session (`helper.rs`), the agent's side with the job handle
  duplicated into the helper and the lines routed by session (`manager.rs`),
  and a live-test entry `--app-console-probe` (`probe.rs`) until AC7 carries
  the mode. The proof: `guest-windows-check` passes; 14 unit tests of the
  writer, the heap, the compare, the lines and the tracker
  (`appwin::tests`); `hv/crates/vmlab-hv-devices/tests/window_writer.rs`
  drives vmlab-hv's own reader with the agent's writer (frames, damage, a
  size change, a move, a free, a reset); and the run of `measure/ac5/` on
  Windows 11 26100 with Secure Boot off, a 2D guest and a win3d guest,
  `measure/ac5/results/`. What AC5 settled:
  - **K1. The agent loads on Windows 7 still.** The agent is one executable
    from Windows 7 on (`guest/build-agent.sh`), and a missing import stops it
    from loading. The `windows` crate of U5 imports WinRT (combase),
    `CreateDirect3D11DeviceFromDXGIDevice` and, through its event handlers,
    `CoIncrementMTAUsage` and `CoCreateFreeThreadedMarshaler`. The helper binds
    these and the per-monitor DPI calls through `GetProcAddress`
    (`late.rs`), polls the frame pools instead of taking `FrameArrived`, and
    uses the crate for interface types only. Every import that the card adds
    to the executable exists on Windows 7 (the import tables of `next` and the
    card compared). The executable grows from 758 784 to 901 632 bytes.
  - **K2. The windows served.** Character Map, winver and the packaged
    Notepad each got a slot and an id of the helper epoch, with the right
    picture in the front buffer, no cursor and no border; two windows of one
    session got two slots; `close` ended them and the slots were freed.
    Owned popups without a caption (Notepad's `PopupHost`) are left for P2.
    A shown window of a session that is not served is named once with the
    reason in a `log` line.
  - **K3. U3: focus.** The helper tries a plain `SetForegroundWindow`, the
    same with the foreground thread's input attached, then
    `SwitchToThisWindow`, each checked with `GetForegroundWindow`. With real
    input a moment before (the host clicked the guest desktop every second),
    31 of 31 requests of the last run on the two guests got the foreground
    (or found it there), by the first or the second way, in 0.1 to 71 ms
    from the probe to the answer. While the Start menu held
    the foreground no way worked, and attaching was refused (access denied).
    A key injected with `SendInput` (an unassigned key, Alt held) did not help,
    and the Start menu was open after those runs, so the helper injects no
    input. The round trip through the broker is AC7's.
  - **K4. H6 as the run met it.** Right after the logon, the input desktop
    could not be opened for some seconds, and the helper suspended every
    window and said so; the first probe of a run started then showed nothing
    until the desktop was `Default`.
  - **M10. The rate over the BAR**, the spike's 1080p mover as the program
    of an app session, read by the host 30 s apart (`rate.sh`): on the 2D
    guest 31.7 frames per second at 0.10 core, which is the compositor's rate
    of M2; on the win3d guest, with the window device beside Venus, 57.4
    frames per second at 0.17 to 0.18 core. The 2D guest reached that only
    with a 1 ms poll at a 1 ms timer resolution (`timeBeginPeriod`): a 4 ms
    poll at the default resolution gave 26.1, and 4 ms at 1 ms 29.1 to 30.0.
  - **O3a is not built.** D10 placed it here, but K10 shows that the win3d
    readback finishes inside `CopyResource`, and the WARP capture device of
    K11 removes that readback. M10 measures win3d over the real BAR at 57.4
    frames per second, above the D10 bar of 30.
- **Result (AC6, 2026-11-29).** The proof holds. H7: `autologon = true` on
  the default `login {}` (Windows only, the default login only, never a
  template's). At `up`, once the machine's provisions and playbooks are done,
  the agent's `set_autologon` stores the LSA secret `DefaultPassword` and the
  Winlogon values, writing only what differs, and `console_session` says who
  holds the console (`src/labd/autologon.rs`, `guest/agent/src/autologon.rs`).
  `up` restarts the guest when the values changed, or when nobody logged on
  within two minutes, at most twice, and mounts the shares again after a
  restart. H8: `vmlab machine install-window-driver` (the verb name of U4)
  installs the Red Hat IVSHMEM driver alone as SYSTEM with
  `guest/vdisplay-windows/install-ivshmem.ps1`: the signer pin, no Test Mode
  check, and refusals of a build before 20348 (Q6, also checked on the host),
  Secure Boot on, and no device, each before any change. The run on helios
  (`x86_64/windows-11#standard`, build 26100, `secure_boot = false`, the
  window device added by a test launcher, vmlab and vmlab-hv from the branch):
  the first `up` created the account in a provision and printed `win:
  autologon: b1314u is logged on at the console (after 1 guest restart)`;
  `query user` showed it on console session 1, with no plain
  `DefaultPassword` value. A second `up`, and a fresh boot, needed no
  restart. The first driver install published `oem13.inf` ("IVSHMEM Device",
  status OK, service `IVSHMEM` running); the second said it was already
  installed and changed nothing. Found on the way: `machine.push_file`
  wrote as the machine's default login, which may not write under
  `ProgramData`; it now takes `user`, and both installers push as SYSTEM.
  Left to AC7: the refusal of `app run --user` for another account (Q3) and
  the install on the first `app run` (U4) belong to the mode `console`,
  which does not exist yet; `console_session` is what they ask. Left open:
  the install at template build.
- **Result (H8 at template build, card #1471).** The bootstrap ISO of an
  x86_64 template build carries the driver under `windows/ivshmem/` with
  `install-ivshmem.ps1`, when the guest bundle holds it
  (`src/template/bootstrap.rs`), and `install.cmd` runs the script with
  `-Stage` before the agent starts: the same signer pin and publisher trust,
  then `pnputil /add-driver` with no device, Secure Boot or build refusal (a
  build older than 20348 is left alone). The base is sealed with the driver
  in its store, and a clone's window device binds to it at the first boot. A
  failed stage does not fail the build; the first `app run` stays the
  fallback for older images.

- **Result (AC7, 2026-11-30).** B1 to B7 are built. The vocabulary
  (`guest/agent-proto/src/app.rs`) has `AppMode::Console`, the agent records
  `window_opened`, `window_changed` (with `suspended`, for W11),
  `window_closed`, `window_refused` and `focused`, the host records `focus`,
  `raise` and `close`, and the feature `app_console`, which the Windows agent
  advertises. The agent (`guest/agent/src/app.rs`, `open_console`, over
  `Platform::app_console`; the Windows half is
  `guest/agent/src/windows/appwin/console.rs`) makes the job, has the helper
  watch it, starts the program in the console session in it (with `--cwd`),
  relays the helper's lines as records, passes the host's requests to the
  helper and ends the session on any other host record, reports the started
  program's code once the job is empty (B3), and closes the job on a host
  close (B7). The broker (`src/labd/app_share.rs`) takes `mode = "console"`,
  binds no conns socket, relays the client's `focus`, `raise` and `close` to
  the agent and nothing else, and answers with the control socket, the
  machine's `display.sock` and `console_user`. It refuses by name, before it
  opens anything: a machine on QEMU, one without `window_device`, no
  program, nobody logged on at the console (naming `autologon = true`), and
  `--user` for an account other than the console's (Q3, which AC6 left
  here). The CLI (`src/appshare/mod.rs`) takes `--via console`; `select_mode`
  picks it for a Windows VM with `window_device = true` when the host has
  `vmlab-hv-viewer`, else RDP as before. It starts the viewer with
  `--display`, `--app-control`, `--machine`, `--lab-socket` and
  `--clipboard` when asked, waits for it and exits with its code; Ctrl-C
  ends the viewer, whose hang-up closes the session. U4: the words are
  `--via console`; the first console `app run` of a machine whose helper
  finds no IVSHMEM device installs the driver as `vmlab machine
  install-window-driver` does (when the driver files are among the guest
  assets) and opens again. The proof: broker tests
  (`a_console_open_relays_windows_out_and_requests_in`,
  `an_agent_that_writes_a_request_is_refused`,
  `console_opens_are_refused_by_name`), agent tests over a fake console
  (`app_test::console_*`) and the translation of the helper's lines
  (`appwin::tests::the_helper_lines_become_app_records`), the conformance
  case `app_console` (an open with a logon or with no program is refused),
  the CLI tests of the selection and the viewer's arguments, and
  `docs/protocol.md`, `docs/agent-protocol.md` and the manual page of
  `app run`. The live run is `measure/ac7/` on helios: Windows 11 26100,
  Secure Boot off, a 2D guest, the window device, the agent, vmlab and
  vmlab-hv of the card (`results/`). `vmlab up` updated the template's agent
  to the card's, logged `ac7` on at the console after one guest restart, and
  `install-window-driver` published the IVSHMEM driver. Before the logon,
  the open was refused by name ("nobody is logged on at the console of
  `win`"). With it, one `machine.app_open` of mode `console` started
  `charmap.exe` and `winver.exe` through PowerShell in one job; the session
  answered with `console_user` `...\ac7`, the control socket and
  `display.sock`, and the agent sent `window_opened` for "About Windows" and
  "Character Map" (two slots, two ids), `window_changed` as the focus moved,
  and `window_closed` for both after `close`.
  - **K1. The focus round trip through the broker** (B6, Q4), from writing
    `focus` on the control socket to reading `focused`, over viewer → labd →
    agent → helper and back (`focus.py`), 30 requests alternating between
    the two windows while the host clicked the guest desktop once a second:
    **median 24.4 ms**, mean 26.5 ms, min 11.1 ms, max 77.1 ms, 30 of 30
    `ok`. The median is under 30 ms, so focus stays on the broker and the
    region field of B6 (L2 `0x64`, `0x68`) stays reserved and unused. The host
    was loaded (load average 24 to 36 on 32 cores) during the run.

- **Result (AC8, 2026-11-30).** D5 is built: the e2e scenario
  `apps_windows` (`e2e/scenarios/apps_windows.py`, lab
  `e2e/labs/apps-windows`) on `x86_64/windows-11@26100.1742.11#standard`
  copied from `VMLAB_E2E_LEGACY_STORE`, with `secure_boot = false`,
  `window_device = true` and an autologon default login that its provision
  creates. The template needed no rebuild: `secure_boot = false` on the lab
  boots the existing image with Secure Boot off. The e2e image now carries the
  Windows agent, the pinned IVSHMEM driver, `vmlab-hv-viewer` (lavapipe on
  Xvfb), xdotool, xclip, FreeRDP and openbox. The feature `app.console`
  installs the driver, runs a WinForms program through `vmlab app run --via
  console --clipboard`, and checks the host window's title and colour, text
  typed with xdotool and read back through the agent, a click on a button, the
  second window it opens as its own host window, the clipboard both ways, and
  exit code 7. `app.rdp` runs the same program over RemoteApp on the same
  guest. On helios, `just e2e::run --only apps_windows` at `10481a6f`: pass 2
  of 2 (`app.console`, `app.rdp`), exit 0. The manual checklist is
  `CHECKLIST.md`: C1 to C7 and C9 run (two of them findings F1 and F2). The
  Wayland host and the Venus and win3d guests were not run by AC8; card 1441
  ran them later as C8, C10 and C11, and all three pass. What the runs
  settled:
  - **K1.** The first sign-in animation of a new account covers the
    autologon desktop and takes the keys; the lab turns it off with the
    policy `EnableFirstLogonAnimation = 0` (F3 of the checklist), which the
    agent's autologon now sets itself (#1422).
  - **K2.** RemoteApp needs a window manager and no Composite ARGB visual on
    the X server, and no session of the same account active at the console:
    the scenario gives it a second Xvfb with openbox and disconnects the
    console session first (F4).

### P2. The rest of a desktop

Host resize (`resize`, W9). Popups and menus as surfaces with a parent.
DPI. File drop: the host file goes into the guest through fileops and the
helper hands it to the window. Multiple monitors in the guest. Each item is a
card with a core test and a line of the manual checklist. The open points of
each are U7 to U10.

- **Result (AC9, 2026-11-30).** Host resize (W9) and popups with a parent
  are built. The vocabulary has the host record `resize { id, width, height
  }`, `popup`, `x` and `y` on `window_opened`, and `x` and `y` on
  `window_changed`; the Windows agent advertises `app_console_resize`, and
  the broker drops a `resize` on its way to an agent without it. The helper
  serves a popup window or tool window with no caption of a session as a
  popup, opened after the windows of the same list that are not popups, with
  the slot flag `popup` and a parent: its owner, else the focused window of
  its process, else of its session (`tracker::parent_of`). A host resize is
  `SetWindowPos` on the window rectangle, keeping the invisible borders, with
  the visible size clamped to the work area and the region
  (`tracker::outer_size`). The viewer makes a resizable guest window's host
  window resizable, sends at most one `resize` per 50 ms, keeps the host's
  size for 500 ms while the guest's frames differ, then takes the guest's
  (U7); a popup is a borderless override-redirect window at its place on X11
  and is drawn into its root's host window on Wayland (U8). Proof: the viewer
  core tests `a_host_resize_is_asked_of_the_guest_and_its_answer_followed`
  and `popups_are_placed_against_their_root_and_drawn_into_it`, the agent
  tests `a_popup_opens_after_its_parent_and_finds_it` and
  `a_host_resize_is_clamped_to_the_work_area_and_the_region`, the broker test
  `a_resize_to_an_agent_without_it_is_dropped` with `resize` in the console
  relay test, and the e2e feature `app.console.p2`. On helios, run 7 of `just
  e2e::run --only apps_windows` (the image of `3ac260e1`, the scenario of
  `5ede1472`): pass 3 of 3, exit 0. Checklist lines C15 to C18. What the
  runs settled:
  - **K1. Windows.Graphics.Capture refuses popups.** `CreateForWindow` on a
    WinForms context menu failed with `E_INVALIDARG` (0x80070057). A popup is
    on top of every window by its nature, so the helper copies the screen at
    its bounds with GDI (`BitBlt` with `CAPTUREBLT`, every 16 ms,
    `Capture::screen`), which has no cursor in it. A click-through popup
    (`WS_EX_TRANSPARENT`, the drop shadow of a menu) is not served.
  - **K2.** The menu opened by a right click at 20,204 of the form's host
    window got a host window of 72x52 at 20,204, override-redirect, showing
    the yellow item, and a click on it reached the item. A host resize of
    the form to 742x552 gave the program a client area of 740x520 from
    640x480; one to 3000x2000 was clamped by the guest to 1024x720 (client
    1022x688, the guest's work area) and the host window took that back.
- **Result (AC10, 2026-11-30).** DPI, file drop and several monitors are
  built; U9 and U10 are settled. The proof is in core tests; the checklist
  lines C12 to C14 of `CHECKLIST.md` were not run on a guest (the reason is
  there).
  - **DPI.** `window_opened` and `window_changed` carry the window's `dpi`
    (`GetDpiForWindow`), and a change of it is a change of the tracker, so a
    window that moves to a monitor of another scale is told again. The viewer
    sizes each host window by `host_size`: the guest's pixels times the
    host's scale over the guest's scale (`dpi / 96`), so a guest window shows
    at the size of the host's own windows, and one to one where the two
    scales agree. It follows a change of either (`ScaleFactorChanged`). The
    pointer mapping already scaled the window to its surface. An agent
    before AC10 sends no `dpi`, which the viewer takes as 96. Proof:
    `the_host_window_follows_the_guest_dpi_and_the_host_scale` and
    `the_host_size_follows_the_guest_dpi_and_the_host_scale` (viewer),
    the tracker test, and the record and line tests.
  - **U9, file drop.** The helper makes a new empty folder of the console
    user's per app session, `Downloads\vmlab-drops\<session>-<time>`, and
    names it in a `drop_folder` record; it removes it at the session's end
    when it is still empty. A file dropped on a host window (`DroppedFile`,
    X11 only: winit has no drag and drop on Wayland) is planned by the core
    (`plan_drop`: a name Windows takes, a number for a second file of the
    same name, folders refused by name), copied there by a viewer thread
    through the lab daemon's `machine.push_file` (fileops), and then the
    viewer sends `drop { id, x, y, paths }`, which the broker relays like the
    other requests. The helper checks that every path is a file directly in
    the session's folder, brings the window to the front, and drops the files
    at the window's position plus `x`, `y` with an OLE drag (`DoDragDrop`) of
    a shell data object of the files (`SHCreateDataObject` over absolute item
    ids). Its own `IDropSource` drops once the cursor has rested on the point
    for 150 ms and gives up after 5 s; a thread nudges the cursor by one pixel
    every 20 ms so that OLE's loop keeps asking. OLE gives such a drop to an
    `IDropTarget` window and, through its own target for `DragAcceptFiles`
    windows, as `WM_DROPFILES`, which answers U9: a program that takes drops
    only through OLE gets them, and so does one that takes only
    `WM_DROPFILES`. A posted `WM_DROPFILES` would reach only the second kind,
    and with an `HDROP` the target cannot read. The answer is `dropped { id,
    ok, detail }`, which the viewer prints. Every OLE and shell call is bound
    late (`late.rs`), so the agent's imports do not change (K1 of AC5). The
    drop lands at the centre of the host window, because winit gives no drop
    position. The copy runs as the machine's default login, which is the
    console user under `autologon`. Proof: `plan_drop` in
    `a_drop_is_planned_into_the_drop_folder_and_lands_under_the_point`,
    `dropped_names_are_names_windows_takes`, the copy requests in
    `dropfiles::tests`, the broker relay in
    `a_console_open_relays_windows_out_and_requests_in`, the agent's relay to
    the helper in `app_test`, and the lines in `appwin::tests`. The OLE drag
    itself is compiled by `guest-windows-check` and is *unproven* on a guest
    (C13).
  - **U10, several monitors.** The guest's absolute pointer spans the
    bounding rectangle of every monitor, while vmlab-hv used to clamp and
    scale a window pointer to the console's frame, which shows one monitor:
    a window on a second monitor got the pointer at the edge of the first.
    The helper now writes the guest desktop (`SM_XVIRTUALSCREEN` to
    `SM_CYVIRTUALSCREEN`, physical pixels) into the header at `0x318` and
    `0x320` under a sequence that is odd while it writes (CONTRACT.md), and
    writes it again after a host reset. vmlab-hv reads it with each poll of
    the window device and gives a window pointer relative to the desktop's
    corner and scaled to its size; with no desktop it keeps the console's
    frame. That the guest's tablet spans the whole virtual desktop is what
    Windows does with an absolute HID pointer; it is *unproven* on a guest
    with two monitors (C14). Proof:
    `a_window_pointer_spans_the_guest_desktop_of_several_monitors`
    (display server), `the_guest_desktop_is_read_between_writes_and_a_reset_empties_it`
    (device), `the_host_reads_the_guest_desktop_that_the_agent_writes`
    (agent writer against vmlab-hv's reader), and the agent's writer test.

### P3. The default, then the removal

`select_mode` picks `console` for a Windows guest by default. One release
keeps `--via rdp` as the fallback and says so when it picks it. The release
after that removes the RDP mode, `windows/rdp.rs`, `appshare/rdp.rs`, the
FreeRDP host dependency and the `freerdp` host config key, and amends
ADR-0016 and PRD §20: vmlab then writes one window transport of its own, for
the guest family that has no usable one.

- **Result (AC11, 2026-12-01).** The console path is the default and RDP
  the fallback. `window_device` on the vm block is now optional: unsaid, a
  `windows-11` or `windows-server` VM on an x86_64 q35 machine with OVMF and
  Secure Boot off has the device (`qemu::resolve::window_device_by_default`,
  Q1), so the default never turns it on where validation would refuse it,
  and `window_device = false` turns it off. Every machine runs on vmlab-hv
  (§22.8), so this is the whole of "Windows profiles on vmlab-hv". A
  template's build VM gets `window_device = false`. At `up`, a device that
  was only a default does not refuse a variable store that still enforces
  Secure Boot: the VM starts without it, the lab daemon logs why, and the
  broker then refuses `console`. `select_mode` picks `console` for a Windows
  guest with the device when the host has the viewer; with no `--via` it
  otherwise picks RDP with a notice on stderr that names the reason and ends
  "falling back to RDP RemoteApp (`--via rdp`), which a later release
  removes". `app run` also falls back to RDP, with the same words after the
  refusal, when it picked `console` itself and the lab daemon refuses the
  open (not the missing IVSHMEM driver, which it installs as before), or when
  that driver install fails. `--via console` and `--via rdp` never fall
  back. The manual page of `app run` and the vm block reference say so. Proof:
  the selection tests `a_windows_guest_with_the_window_device_picks_console`,
  `a_refused_console_open_falls_back_to_rdp_unless_forced` and
  `a_windows_guest_needs_freerdp_on_the_host`, the resolver test
  `the_window_device_is_on_by_default_for_windows_11_and_server`, and the
  validation test of AC4 with the default memory cases. The e2e lab
  `apps-windows` no longer declares `window_device`, and `app.console` runs
  `vmlab app run --clipboard` with no `--via` and checks that the viewer, not
  FreeRDP, shows the window. On helios, `just e2e::run --only apps_windows`
  at `ca4b91c5`: pass 3 of 3 (`app.console` with no `--via`,
  `app.console.p2`, `app.rdp`), exit 0, on the second run; the first stopped
  at `vmlab up` before any feature, when the agent stopped answering after the
  first-boot reboot of the fresh guest. A Windows 11 or Server machine with Secure Boot
  off that had no device gains it at its next start, which moves nothing
  else (U11) but means its online snapshots of before no longer restore.

- **The release wait is dropped (2026-12-01).** The operator dropped the
  wait of one release between AC11 and AC12 (thread 4, post 245, read in
  post 246): vmlab has no users outside the factory who need the RDP
  fallback for a release. AC12 followed AC11 directly.
- **Result (AC12, 2026-12-01).** RDP RemoteApp and FreeRDP are gone. The
  agent lost the mode `rdp` of `AppMode`, the feature `app_rdp`, the
  constant `RDP_PORT`, `Platform::app_rdp_prepare`, `rdp.rs` and
  `windows/rdp.rs` (its two registry calls, which the RTC flag still needs,
  moved to `windows/registry.rs`), and the dial of a connection channel; the
  connection pumps are Linux only now. The lab daemon's broker lost the mode
  `rdp`, its account refusals and the `rdp` credentials of the reply, and
  `identity::resolve_app` with the fallback to the first inherited template
  login, which only RDP used. The CLI lost `Mode::Rdp`, `appshare/rdp.rs`,
  the FreeRDP lookup, the fallback notice and `console_fallback`:
  `select_mode` gives a Windows guest `console` or a refusal by name (no
  window device, no viewer), and a driver install that fails is reported as
  it is. The host config lost `freerdp`. The e2e suite lost `app.rdp` and
  the image FreeRDP and openbox. ADR-0016 has an amendment (vmlab writes one
  window transport of its own, for the family that has no usable one), PRD
  §20 describes the console path, and the manual, `CONTEXT.md`,
  `CLAUDE.md`, `docs/protocol.md` and `docs/agent-protocol.md` follow.
  Proof: `just ci::check` on helios at the card's last commit; an
  `open_app` naming `rdp` does not parse (`guest/agent-proto/src/lib.rs`,
  the `open_app` test) and the broker refuses it as an unknown mode
  (`refusals_name_their_reason`); `rg -i rdp guest/agent-proto/src` finds
  only that test. The e2e feature list has no `app.rdp`; the apps_windows
  scenario was not run for this card.

## 8. Risks

- **R1.** The IVSHMEM binary of 2018 does not load with Secure Boot on. Then
  G6 fails at its first step. AC1 finds it in the first day, and the work
  stops at AC1. The options that AC1 brings back to the operator are a newer
  signed build of the same driver, a vmlab-signed driver with an attestation
  signature, and another transport (Q7, answered). It happened in AC1, and
  the operator took D9: Secure Boot off.
- **R2.** Capture on a 2D guest through WARP is too slow or does not work.
  AC2 measures it. The way out is a GDI capture (`PrintWindow`) for 2D guests
  only.
- **R3.** Foreground rules make focus unreliable (U3). The click itself
  focuses a window that is on top, which covers the pointer. Keyboard focus
  without a click (the host's window switcher) is the case at risk.
- **R4.** An autologon desktop is an unlocked desktop on the machine's
  console. This is consistent with §1.2 (vmlab is not a security boundary),
  and the manual says it.
- **R5.** Programs that leave the job (H5) show nothing. The count of such
  programs among the ones users run is not known before P1's checklist.
- **R6.** A full-size copy per frame and per window costs guest CPU that RDP
  spent on encoding. P0's numbers decide whether P1 needs a frame rate limit
  per window.

## 9. Spec details still open

- **U1.** Settled by AC4: 32 slots, and 256 MiB by default. The size is a
  setting, `window_device_memory`, a power of two of at least 64 MiB (the
  table and two buffers of one 3840x2160 window fit in 64 MiB).
- **U2.** Two or three buffers per slot (L4). AC2.
- **U3.** How the helper raises and focuses a window of another process
  (B6). AC5.
- **U4.** The names only. What the settings are is decided: a machine
  setting for the device, off until P3 (Q1), and an autologon setting on the
  default `login {}` (Q2). The device's words are settled by AC4:
  `window_device = true` and `window_device_memory` on the vm block. Open are
  the words for the autologon setting, for `--via console`, and for the verb
  that installs the driver on an existing machine. AC6 and AC7.
- **U5.** `windows` crate or hand-written COM in the agent, and the size of
  the binary (H1). AC2.
- **U6.** Settled for P1: Windows 11 and Windows Server 2022 (Q6, answered).
  The helper refuses an older build with its version. Windows 10 2004 and
  later could capture, with a yellow border around every window, and it
  stays out until someone asks for it.
- **U7.** Settled by AC9: the guest desktop does not grow. The helper clamps
  the visible size of a host resize to the work area of the window's monitor
  and to the region's largest window, and the host window takes the guest
  window's size back 500 ms after the last size it asked.
- **U8.** Settled by AC9: on Wayland a popup gets no host window. It is
  drawn into its root's host window at its place, cut at the root's edges,
  and the root's pointer positions reach it in the guest, where it is on top.
  On X11 it is a borderless override-redirect window at its place.
- **U9.** Settled by AC10: the helper drops the files with an OLE drag of a
  shell data object, which reaches `IDropTarget` and `WM_DROPFILES`
  windows alike.
- **U10.** Settled by AC10: the helper writes the guest desktop into the
  header, and vmlab-hv scales a window pointer to it.
- **U11.** Settled by AC4: the window device is part of the machine
  description, and so of the digest that an online snapshot is restored
  against. An online snapshot taken without the device does not restore on
  the machine with it, and the reverse, as with `usb`. Offline snapshots
  restore across the change. The device is appended after every other PCI
  device, so adding it moves nothing else.
- **U12.** Whether ARGB8888 is needed for windows with per-pixel alpha. Not
  before P2.

## 10. Cards

"After" names the cards that must be merged first. "With" names cards that
can run at the same time.

| Card | Title | What to do | Proof | After | With |
|---|---|---|---|---|---|
| AC1 | apps console P0: the version-2 window region and one surface per slot | L1 to L6 with one slot, W1 to W3 in the display server, a tracked `CONTRACT.md` for version 2 (F11). The guest facts of proof 2. If IVSHMEM does not load with Secure Boot on, the card stops and reports the options of R1 (Q7). | P0 proofs 1 and 2. | none | AC2 |
| AC2 | apps console P0: the capture spike and its numbers | The capture program of P0 and the tools under `measure/`. U2, U5. | P0 proof 3, as `P0-REPORT.md`, against the bar of Q5. | AC1 for the device; the program can start at once | AC1 |
| AC3 | viewer: several surfaces and app mode | W7 to W11 in the core and the shell, `WindowPointer` and the cursor shape in the display server (W4, W5), the edit of `../hv-viewer/SPEC.md`. | The viewer core tests of P1. | AC1, the gate of P0 | AC4 to AC7 |
| AC4 | vmlab: the window device on a Windows machine | The member of the machine description, the machine setting that is off by default (Q1), validation without the passthrough rule, `describe.rs`, the manual page. U1, U11. | Validation and describe tests. A seam test that a machine with a monitor device and a window device serves both. | AC1 | AC3, AC5 to AC7 |
| AC5 | agent: the capture helper in the console session | H1 to H6 with many slots, the pipes to the agent, raise and focus (U3). | `guest-windows-check`. Unit tests of the slot writer and the heap on the host. A run on the Windows guest recorded on the card. | AC2 | AC3, AC4, AC6, AC7 |
| AC6 | agent and vmlab: autologon of the default login, and the IVSHMEM driver alone | H7 as a setting on the default `login {}` that the agent applies at `up` (Q2), with the refusal of `--user` for another account (Q3). H8, with the refusal of a Windows older than 11 or Server 2022 (Q6). | A Windows guest reaches a console session of the login after `up` with Secure Boot off (D9). The driver install is idempotent. | AC1 for H8; H7 can start at once | AC3 to AC5, AC7 |
| AC7 | apps: the mode `console` in the vocabulary, the broker and the CLI | B1 to B7, `docs/protocol.md`, the manual page of `app run`. The median of the focus round trip, measured and written on the card: over 30 ms, the card moves focus to the region field of B6 (Q4). | Broker tests, agent conformance, the refusals by name. | AC5 for the agent half | AC3, AC4, AC6 |
| AC8 | e2e: a Windows guest and the feature `app.console` | D5: the template, the lab, the scenario of P1, and `app.rdp` on the same guest while RDP exists. The manual checklist of P1. | The e2e feature green on helios. The checklist filled in. | AC3 to AC7 | none |
| AC9 | apps console P2: host resize and popups | `resize`, W9, popups with a parent. U7, U8. | Core tests, an e2e step, checklist lines. | AC8 | AC10 |
| AC10 | apps console P2: DPI, file drop and several monitors | U9, U10. | Core tests, checklist lines. | AC8 | AC9 |
| AC11 | apps: the console path by default, RDP as the fallback | `select_mode`, the device on by default for Windows profiles on vmlab-hv (Q1), the message when it falls back, the manual. | Selection tests. `app.console` green with no `--via`. | AC9, AC10 | none |
| AC12 | apps: remove RDP and FreeRDP, amend ADR-0016 and PRD §20 | P3's removal, after AC11 (the release wait dropped, P3). | `just ci::check`, the e2e suite without `app.rdp`, no `rdp` in the vocabulary. | AC11 | none |

AC1 and the capture program of AC2 start at once. After the gate of P0, AC3
to AC7 run at the same time, on up to five agents. The lead files the cards.
This document creates none.

## 11. Questions for the operator, as answered on 2026-11-29

The operator answered all eight (thread 4, posts 198 and 199, through the
lead's hand-off of the card). No question is open. Each answer names the
places of this document that it settles.

- **Q1. Is the window device opt-in or always present?** Answer: (a). A
  machine setting, off until P3, then on by default for Windows profiles.
  Settles L1, B1 and U4. Shapes AC4 and AC11.
- **Q2. Where is autologon set?** Answer: (a). A setting on the default
  `login {}`, applied by the agent at `up`. Settles H7 and U4. Shapes AC6.
- **Q3. `app run --user` for another account on the console path.** Answer:
  refused by name. Settles H7. Shapes AC6 and AC7.
- **Q4. Focus through the broker.** Answer: focus may fall back to a field in
  the shared region if the broker median is over 30 ms. Settles B6. Shapes
  AC7, which measures the median.
- **Q5. The bar of the P0 gate.** Answer: a 1080p window at 30 frames per
  second, with at most 50 ms latency and at most one guest core, on a 2D
  guest, and 60 frames per second on win3d. Settles the gate of P0. Shapes
  AC2.
- **Q6. The oldest Windows.** Answer: Windows 11 and Windows Server 2022 for
  P1. Settles U6. Shapes AC5, AC6 and AC8.
- **Q7. If the IVSHMEM driver does not load with Secure Boot on.** Answer: a
  vmlab-signed driver is not ruled out for good. The work stops at AC1, and
  a vmlab-signed driver with an attestation signature is one of the options
  brought back to the operator. Settles G6 and R1. Shapes AC1. AC1 stopped
  there, and the operator's answer is D9.
- **Q8. One device or two.** Answer: two. A separate window device of the
  same model (L1), so that the monitor and the window path stay independent.
  Settles L1.

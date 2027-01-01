# vmlab-hv-viewer

A Linux native viewer for the hypervisor's local display socket. The headless
`Core` handles the protocol, damage, input, and resize. The shell uses winit and
Vulkan through ash. The sound of a machine on this computer is played
by vmlab-hv. `--sound PATH` is for a machine on a server: the window plays what comes
from this display socket, and its menu has the microphone, which is off at first.

## Run the viewer

Build with `cargo build -p vmlab-hv-viewer`. The host needs a Vulkan loader and
graphics ICD (not in WSL, see "Two ways to draw"), libwayland-client, libxkbcommon, and the X11 libraries. Hardware
import tests also link libgbm, already used by the device crate.

```sh
vmlab-hv-viewer --display /path/to/display.sock \
  --lab-socket /path/to/lab.sock --machine desktop --clipboard
```

`--display` is required. Clipboard sharing is off unless you supply
`--clipboard` (both ways), `--clipboard=host-to-guest` or
`--clipboard=guest-to-host` with `--lab-socket` and `--machine`.
The socket must belong to the machine's lab
daemon. The machine name is local to that daemon, without a lab prefix.

Left-click to grab the keyboard. Press left Ctrl+Alt to release it. The title
shows the grab state, release chord, menu, and the guest's Num, Caps, and Scroll
Lock indicators. It says "keyboard grabbed" only while the desktop gives its
shortcuts to the window. A Wayland compositor confirms that itself. In WSL Windows
always keeps Alt+Tab and the Windows key, so the viewer asks for no grab there and
the title says "host shortcuts enabled". These indicators mirror protocol LED state. The compositor still
owns physical host keyboard LEDs. Losing focus or leaving the window releases
held guest keys and buttons. X11 keyboard grabs use winit's Xlib connection.
Wayland keyboard capture requires keyboard-shortcuts-inhibit support.

Hold the release chord and right-click for a menu that sends the keys which the
desktop keeps: Ctrl+Alt+Delete, Alt+Tab, Alt+F4, the Windows key and Windows+Tab.
Ctrl+Alt+Delete needs it on each desktop, because its first two keys are the
release chord. While the menu is open, the guest gets nothing of the mouse. Esc or
a click beside the menu closes it.

The pointer is never locked or confined. Absolute motion, buttons, and wheel
work without keyboard capture, so you can move in and out freely. The host
cursor is hidden inside the window while a frame exists, including when the
guest draws a software cursor in its framebuffer. Hardware cursor messages
are composited separately. Host placeholder frames use a local fallback arrow
when no guest shape exists. The host cursor returns on leave or when no frame
exists. Active guest frames never get an extra fallback arrow.

Chord detection tracks physical keys before and during capture. Pressing the
chord without capture does not grab anything. Clicking while the full chord is
held cannot start capture. The completing chord key stays local; only keys
forwarded to the guest receive matching releases.

Host auto-repeat key-down events are forwarded while the keyboard is captured.
The compositor supplies the repeat delay and rate; the viewer has no repeat
timer. Each held key still receives one matching release. The PS/2 keyboard
emits every make code, while USB HID keeps duplicate held-key reports suppressed.

Use `--release-chord ctrl_r+alt_r` to choose another chord. Chord components are
QEMU key names, joined by `+`. Both modifiers in the default chord are left-side
keys. Keyboard mapping follows physical evdev positions, including the main
keyboard, keypad, international keys, F1-F24, and media/navigation keys that the
QEMU vocabulary represents. Keys without a QEMU name are ignored. Host shortcuts
reserved by the compositor may remain unavailable.

Use `--shm` to disable dma-buf negotiation. WSLg detection also selects this
mode when `/mnt/wslg` exists or `WAYLAND_DISPLAY` is under that directory.

## Two ways to draw

The viewer draws with Vulkan, or over X11 with shared memory and without Vulkan.
Outside of WSL it is always Vulkan. In WSL the viewer looks at the Vulkan device
before it opens the window:

| Vulkan in WSL | Way |
|---|---|
| Its device is a graphics card | Vulkan, in an X11 window |
| Its device is only the processor, or it does not start | X11 with shared memory |
| It fails later | X11 with shared memory from then on, in the same window |

Without an X server (`DISPLAY`) WSL gets Vulkan in a Wayland window, and nothing takes
over when Vulkan fails.

`--draw auto|vulkan|x11`, or `VMLAB_VIEWER_DRAW` for a viewer that vmlab starts, chooses
by hand. `vulkan` leaves the kind of window to the desktop, also in WSL. `x11` works on
each Linux desktop with an X server. The first line that the viewer prints names the
way and the reason. App mode prints it only in WSL or after a choice by hand.
`VMLAB_VIEWER_LOG` names a file that gets what the viewer prints. vmlab sets it.

The way over X11 (`src/x11.rs`) compares squares of 64x64 pixels with the last
picture and copies only the ones that changed. The X server takes them out of a memfd
(MIT-SHM 1.2). A server that cannot do that gets the pixels through its connection.
A guest that has not the size of the window is scaled with the same filter as in
Vulkan. A dma-buf cannot be shown this way.

Resize requests follow the window after 200 ms without another size change.
Guests decide whether to apply them. Guests with fixed VGA modes are letterboxed.
Pointer coordinates use the same viewport as rendering and clamp at its edges.

The window opens without waiting for the first display connection. If the
socket is missing or refuses connections during startup, the viewer shows
`waiting for display` on black and retries quietly for up to 120 seconds.
Before the first handshake there is no peer PID to establish that the machine
has exited, so an unavailable socket gets the full startup timeout. Closing
the window cancels the wait. Invalid paths and protocol errors still fail.

If the display connection closes, the window clears to black and its title
shows `waiting for display`. The viewer releases host keyboard capture and
restores the host cursor. It reconnects with delays from 100 ms to 2 s while
the hypervisor process lives. A Linux pidfd detects process exit. The viewer
allows a five-second restart grace period for a replacement process to bind
the same configured socket. If none appears, the viewer exits. The configured
socket path identifies the machine across process replacement.
Reconnect clears cached surfaces and cursor images, renegotiates the protocol,
and sends releases for previously held guest keys and buttons. Closing the
window cancels retries. Surface reconfiguration also clears the previous image
before a new frame arrives, so expose events cannot redraw a stale desktop.

With both directions enabled, synchronization runs only while focused.
Host text is sent without a paste on focus
gain and when a 100 ms selection check detects a change. Guest text is polled
once per second. Host changes win when both selections changed between polls.
Sending ends the pass. The first guest read after focus or a send sets a
baseline so a delayed or reformatted reply cannot replace the host selection.
Only later guest changes are copied back.
Clipboard failures back off from 1 s to 30 s without interrupting display or
input. An outage produces one error notice and one recovery notice, even if
the lab alternates its error messages. Temporary busy, EAGAIN, and timeout
errors retry quietly. Failed reads and writes do not consume pending changes.
Changing focus does not bypass an active backoff.

## App mode

`--app-control PATH` runs the viewer in app mode for the console path of
shared apps (`../../docs/plans/apps-console/DESIGN.md`, W7 to W11). PATH is
the control socket of an app session of the mode `console`. The viewer opens
one host window for each guest window that the session reports, subscribes to
it on the display socket, and closes the host window with the guest window.
It exits with the program's exit code. `--clipboard` turns the text clipboard
on, and needs `--lab-socket` and `--machine`.

An app window does not grab the keyboard: it sends keys while it has the
host's focus, and the host keeps its shortcuts. The release chord is for the
console window only. A pointer position goes out as `WindowPointer` with the
window's id. The guest's cursor shape is the host cursor over an app window.
When a window takes the host's focus, its clicks and keys wait up to 100 ms
for the guest to focus the guest window, so that they reach it. The host window
has the guest window's size and is not resizable from the host. A window that
the guest suspends (lock screen, UAC prompt) is dimmed, and its title says to
use `vmlab console`. The core is `src/app.rs`, tested in `tests/app.rs`
against the display server with a fake frame source.

## Frame ownership and rendering

The viewer requests frames, cursor, input, frame flags, stable buffers, and CPU-copy support.
Dma-buf is requested unless shared memory was selected. Imports are cached by
surface and buffer index, with the DRM modifier and plane pitch from configure.
Unimportable formats or modifiers trigger CpuCopy on this connection.

Acquire fences are waited before reading a frame. Vulkan acquires foreign queue
ownership, samples the import into the swapchain, and returns ownership before
the frame's Release. A GPU fence completes before Release is sent. An owned
GPU repaint image allows exposes and fixed-mode resizes after releasing the
guest allocation. This adds a device-local image copy, without CPU readback.
Shared-memory uploads pack only damaged rectangles into staging buffers. The
first frame after configure initializes the whole image. Cursor pixels are
premultiplied ARGB and are composited at the protocol position and hotspot.

A guest surface wider or taller than the GPU's `maxImageDimension2D` is not
shown: the window stays black and open, and the viewer prints the size and the
limit once, until the guest sets a mode that fits.

At most 32 packets from the display socket wait for the event loop at once.
At that count the reader stops reading until the event loop handles one, so a
guest that changes its cursor faster than the viewer draws holds the server's
writer, and its next message carries the latest state, instead of a queue
that grows.

The swapchain uses MAILBOX when available, otherwise FIFO with two images where
the surface permits it. `VMLAB_VIEWER_PRESENT_MODE=fifo` forces FIFO for testing.
Only one GPU submission is in flight. Physical display latency still needs the manual check
below. No timing claim is inferred from a passing unit test.

## Run automated checks

Run `cargo test -p vmlab-hv-viewer -- --nocapture` for fake-server tests, an
offscreen Vulkan damage test, a private-Xvfb executable test, and the S1 guest
test. The window test runs with Vulkan and over X11 without it, and never uses the owner's
display or clipboard. Missing
Vulkan, Xvfb, KVM, firmware, or guest assets produce named skips where relevant.
S1 uses the Ubuntu template discovered by the existing template convention, or
`VMLAB_HV_UBUNTU_26_04`. `VMLAB_HV_BINARY` selects an already-built hypervisor.
It checks input through the agent, including ISO, F13, and volume keys, and
applies an 800x600 DRM mode, and verifies an in-place reboot with the original
control and display connections. VMs use the
host-wide VM permit and a systemd scope with 24 GiB RAM and no swap.
The permit defaults to four VMs; `VMLAB_HV_TEST_VM_LIMIT` overrides it.
Disposable overlays and sockets are removed at test exit.

The Linux S1 fixture also captures translated input from `/dev/tty1` with a
PS/2 keyboard. One held key with two host repeat makes must produce `aaa`
and one release. The fixture uses a one-second initial hold, then 50 ms between
repeat makes, so Linux's early-duplicate debounce does not hide the repeats.
Private Xvfb tests hold a native key until host auto-repeat produces multiple
protocol key-downs, followed by one key-up.

The Windows S1 test discovers the Windows 11 standard template, or uses
`VMLAB_HV_VIEWER_WINDOWS` as its disk path. `VMLAB_HV_FIRMWARE_DIR` selects the
directory containing secure OVMF code and Microsoft-enrolled variable defaults.
It checks tablet enumeration and Windows' parsing of the mouse usage and input
report size through SetupAPI and HidP_GetCaps. It sends pointer, button, and key
input and checks that the first Ctrl+Alt press releases the viewer. A burst
of 20,000 moves with 80 button transitions and
40 wheel events must preserve the display connection and continued non-black
frames, without tablet overflow. It does not
observe desktop movement or buttons in Windows' interactive session; those
remain manual checks. No logged-in user, scheduled task, or restart is required.
The investigation and physical-desktop retest steps are in
`../../docs/viewer-windows.md`.

For a real dma-buf import test, select a render node and its matching Vulkan ICD:

```sh
VMLAB_VIEWER_DRM_NODE=/dev/dri/renderD128 \
  cargo test -p vmlab-hv-viewer --lib gpu_dmabuf -- --nocapture
```

Set `VK_DRIVER_FILES` when selecting a different vendor's ICD. This test uses
only render-node allocations, without modesetting or driver changes. Without
`VMLAB_VIEWER_DRM_NODE`, it prints a skip. The test allocates a GBM buffer using
a one-plane modifier advertised by Vulkan, imports it once, and checks bytes
through three GPU write/read and release/reacquire cycles.

`tests/speed.rs` measures pictures per second and the time from a click to the changed
picture in a window of 1920x1080 on the desktop of `DISPLAY`. For a desktop in a VM,
`on_the_screen` counts on the screen of the VM at the same time. Both run only when asked
for (`docs/plans/server-mode/s4-wsl.md`).

The workspace gate is `just ci::check`. To regenerate the committed shaders,
run `glslangValidator -V` on `src/quad.vert` and `src/quad.frag`, with `-o` set
to each source path followed by `.spv`.

## Manual acceptance checklist

Run this checklist on X11 and Wayland, with the NVIDIA GPU and AMD iGPU. Record
the guest, host GPU, compositor, selected frame path, and any CpuCopy diagnostic.

- [ ] A GPU Linux desktop presents virgl and Venus animation without corruption.
- [ ] A Windows desktop presents and accepts typing, pointer, buttons, and wheel.
- [ ] A std-VGA guest remains letterboxed after resize, with aligned pointer input.
- [ ] Clicking grabs. The default and a configured chord both release.
- [ ] The menu sends Ctrl+Alt+Delete, Alt+Tab and the Windows key, also under WSLg.
- [ ] Focus loss and close release held guest keys and buttons.
- [ ] Disconnect keeps the window, releases host capture, and restores the host cursor.
- [ ] Reconnect resumes frames and releases previously held guest keys and buttons.
- [ ] Num, Caps, and Scroll Lock indicators follow guest state.
- [ ] Guest cursor shape, position, visibility, alpha, and hotspot are correct.
- [ ] Rapid resize produces one final request after 200 ms and the guest applies it.
- [ ] Unicode clipboard text moves both ways while focused, without echo loops.
- [ ] Clipboard polling stops when unfocused and resumes on focus gain.
- [ ] Expose, minimize, restore, and guest mode changes preserve a correct image.
- [ ] Frame pacing stays within one refresh interval during sustained animation.
- [ ] `--shm` uploads partial damage correctly, including alongside a recorder.
- [ ] WSL2 with WSLg negotiates shared memory and passes input/clipboard checks.
- [ ] App mode: two app windows open as two host windows with their titles, and close with their guest windows.
- [ ] App mode: a click lands on the control under the pointer, typing reaches the focused app window, and host shortcuts stay with the host.
- [ ] App mode: the guest cursor shape shows over an app window, and a lock screen dims every app window.

## vmlab integration contract

Install `vmlab-hv-viewer` on PATH beside `vmlab-hv`. For vmlab-hv machines
the console passes `--display` and `--machine`, adding `--lab-socket` only
with `--clipboard`. QEMU machines keep their existing viewer. A host-config override
can select the binary and optional release chord. No vmlab application crate is
linked, and this change does not launch or modify the lab daemon.

Keyboard names follow the QEMU QMP QKeyCode reference:
https://www.qemu.org/docs/master/interop/qemu-qmp-ref.html#enum-QKeyCode
Vulkan ownership and import rules follow the Khronos specification:
https://registry.khronos.org/vulkan/specs/latest/html/vkspec.html

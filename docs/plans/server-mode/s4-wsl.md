# Server mode S4: how the viewer draws in WSL

Rule V7 of [t2-console.md](t2-console.md) says that the viewer in WSL uses X11 and shared
memory when Vulkan has only a processor as its device, and that it does not end when
Vulkan fails. This document says what was built and what it reached. The rule in the
design is I14 in [DESIGN.md](DESIGN.md).

## What was built

- **The choice.** In WSL the viewer asks Vulkan for its device before it opens the window.
  A graphics card gives Vulkan. Only a processor, or a Vulkan that does not start, gives
  X11 with shared memory. Outside of WSL it is Vulkan, as before.
- **A failure later.** When Vulkan fails while the window is open, the viewer draws the
  same window over X11 from then on. A window of Wayland cannot be changed to X11. So the
  window in WSL is one of X11 also with a graphics card. Before it was one of Wayland.
- **Only what changed.** The viewer compares squares of 64x64 pixels with the last picture
  and copies only the changed ones to the window. The X server takes them out of a memory
  file (MIT-SHM 1.2). If it cannot, they go through its connection.
- **Input first.** The loop of the console is the same for both ways: it draws at most the
  newest picture, and then handles input (V3).
- **By hand.** `--draw auto|vulkan|x11` of the viewer, or `VMLAB_VIEWER_DRAW`.
- **The log.** `viewer.log` in the state directory says for each console window which way is
  used and why.

Without an X server in WSL (`DISPLAY` is not set) the viewer uses Vulkan on Wayland, as
before, and nothing takes over.

## What it reached

The computer was a VM with Windows 11, 8 processors, no graphics card and a screen of
2560x1440, with WSL 3.0.5, WSLg 1.0.79 and Ubuntu 24.04. Vulkan there is llvmpipe. A test
program in WSL gave the viewer 60 pictures a second of 1920x1080.

The pictures were counted on the screen of Windows, from outside of the VM. The clicks
were made there too, with the mouse of the VM. So the times have everything in them: the
way of the click through Windows and WSLg, the viewer, and the way of the picture back.

| | Pictures a second, before | after | Click to picture, before | after | Processor of the viewer, before | after |
|---|---|---|---|---|---|---|
| Text that is typed | 18 | 38 | 220 ms | 94 ms | 161 % | 18 % |
| Text that scrolls | 15 | 35 | 266 ms | 120 ms | 160 % | 47 % |
| A video in a part of the screen | 15 | 35 | 261 ms | 125 ms | 151 % | 49 % |

The times are the median of 17 to 20 clicks. 100 % is one processor. Each scene ran for
8 seconds, and both viewers ran one after the other. The last click of a scene can fall
into the change to the next one and is not in the median.

- The physical computer below the VM had other work, and its load changed. In other runs
  the viewer from before had 12 to 26 pictures a second and the new one 38 to 41.
- With six programs in WSL that each take a whole processor, the old viewer had 16 to 20
  pictures a second and 188 to 220 ms. The new one had 31 to 34, and 113 to 163 ms.
- The simple test of T2 had at least 27 pictures a second. The viewer now has more.
- The X server took 59 to 60 pictures a second from the new viewer. The rest gets lost
  between WSLg and the screen of Windows, where the viewer has no part.

Tried and left out: to wait for the desktop before each picture, with the extension
Present of X11. WSLg answers it 60 times a second also when it shows fewer pictures, and
the numbers stayed the same.

On a Linux desktop without a graphics card (a virtual X server) the way over X11 took 2 to
31 % of a processor and Vulkan 206 to 263 %, both at 57 to 60 pictures a second.

## To measure again

`hv/crates/vmlab-hv-viewer/tests/speed.rs` has both halves, and runs only when asked for.

1. In WSL: `pictures_per_second` opens the viewer, paints the three scenes and counts the
   pictures that the X server has. `VMLAB_VIEWER_TEST_BINARY` names the viewer. When the
   clicks come from outside, set `VMLAB_VIEWER_SPEED_CLICKS=off`.
2. At the same time on the host of the VM: `on_the_screen` counts the pictures on the
   screen of the VM and makes the clicks. `VMLAB_VIEWER_SPEED_SCREEN` is the `display.sock`
   of the VM.

A recording of the screen at the same time changes the result: it took so much of the
computer that the new viewer seemed slower than the old one.

## Not tested

- A real Windows computer, with and without a graphics card. Vulkan on a graphics card
  in WSL (`dzn`) was not there.
- More than one screen, and a screen with a scale other than 100 %.

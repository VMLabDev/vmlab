---
slug: phase-raspi-rc4
kind: verification
created: 2026-11-28
card: 1278
---

# RC4 of phase raspi: the framebuffer through the mailbox

The verification report of row RC4 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios (QEMU 11.1.3) on
2026-11-28 unless it says otherwise.

## What the card built

- **RD7, the tags.** `bcm2835/framebuffer.rs` answers the framebuffer tags
  of the property channel when the machine has a display: allocate and
  release, blank, the physical and the virtual size, the depth (8 with the
  palette, 16, 24, 32), the pixel order, the alpha mode, the pitch (get,
  and `SET_PITCH`), the virtual offset, overscan (none), the palette, the
  number of displays (one), `GET_DISPLAY_SETTINGS`, `SET_DISPLAY_NUM` and
  `SET_VSYNC`. Each `TEST_` tag answers what the matching `SET_` tag would
  set and sets nothing. A mode is clipped to 4096 x 4096, and a size of 0
  becomes QEMU's 592 x 488.
- **The first mode** is 1024 x 768 in 16 bits (`framebuffer_depth`
  defaults to 16). `config.txt` does not exist before RC3 and the machine
  description has no display size, so `Framebuffer::new` takes the size
  and RC3 passes the one of `config.txt`.
- **The buffer.** An allocation that names no buffer gets one at the start
  of `gpu_mem`, at the uncached bus alias `0xc000_0000` (`0xfc00_0000` on
  a board with 1 GiB or more below the peripherals). An allocation that
  names a base and a size gets that buffer. This refines RD7: the
  Raspberry Pi kernel's `bcm2708_fb` allocates its own buffer with
  `dma_alloc_coherent` and sends it with `SET_PITCH`, as the firmware has
  allowed since 2019. QEMU returns its own address, so on QEMU the driver
  frees its buffer and falls back to the firmware's. On this machine the
  driver keeps its own.
- **The scan-out.** `Video::Raspi` in `vmlab-hv-vmm/src/display.rs`. The
  display worker polls it every 16 ms. Each poll reads the visible part
  of the buffer from guest RAM, turns it into XRGB8888 (RGB565, RGB888,
  XRGB8888 in either pixel order, 8 bits through the palette), and sends
  only the 16 x 16 tiles that changed. A new mode, a new buffer or a
  release starts a new generation, which the frame protocol turns into a
  new surface.
- **`DisplayDevice::Bcm2835Fb`** (`"bcm2835-fb"`) in `vmlab-hv-proto`, the
  variant that RD7 names. A raspi machine takes no other display device,
  and it takes this one only at pci 00:00.0, with no ROM and no GPU. The
  x86 machines refuse it. vmlab's `describe.rs` gets a match arm and never
  picks it (RC8 does the vmlab side). Without a display the machine answers
  0 displays, as RC1 did, and the other framebuffer tags are not processed.
- **The DMA engine (`bcm2835/dma.rs`)**, which RD7 does not name. The
  console needs it: `bcm2708_fb` scrolls with channel 0 (the legacy DMA
  API), starts the channel by writing `ACTIVE` to `CS`, and busy-waits
  until `ACTIVE` clears. The T2 register file of RC1 kept the bit set, so
  the first scroll would hang. The model runs a channel's whole chain of
  control blocks when `ACTIVE` is set. It copies memory to memory in 1D
  and in 2D mode, with signed strides, source and destination increments,
  and the ignore bits. It sets `INT` where a block asks for it and ends
  with `END` set and `ACTIVE` clear. Channels 0 to 10 have their SPIs from
  the tree (80 to 88, channels 7 and 8 share 87, channels 9 and 10 share
  88). `INT_STATUS` and `ENABLE` are modelled. A transfer paced by a DREQ,
  or one to or from a peripheral, is logged once and skipped: no driver
  that this machine binds starts one. Channels 11 to 14 (the 40-bit engine)
  keep the T2 behaviour of RC1. `Kind::Dma` is removed from `regfile.rs`.
  RC11 builds the DREQ-paced transfers of B1.
- Snapshots of the framebuffer and of the DMA engine come with RG7 (RC7).
  The machine still refuses snapshots.

## Sources read

RS3: the wiki of the mailbox property interface, and the tree
`bcm2711-rpi-4-b.dtb` of `raspberrypi/firmware` at `46c2fa49` as data (the
DMA interrupts, `brcm,dma-channel-mask`, `/soc/fb`). RS6: QEMU's `raspi4b`
over qtest. RS7, all read and not copied: QEMU's `hw/display/bcm2835_fb.c`
and `hw/misc/bcm2835_property.c` (v10.1.0), and Linux's
`drivers/video/fbdev/bcm2708_fb.c`, `drivers/dma/bcm2708-dmaengine.c`,
`drivers/dma/bcm2835-dma.c`, `drivers/firmware/raspberrypi.c` and
`include/soc/bcm2835/raspberrypi-firmware.h` of `raspberrypi/linux`
`rpi-6.18.y`, under Q2's recommendation. RS1 *from memory*: the DMA
chapter (the control block, the `CS` bits, 2D mode). No file under
`target/arm` was read (X1).

## The proofs of the row

### RO1 for the tags

`scripts/raspi-devices-oracle.py` has a new run, `framebuffer`, of 401
qtest steps on QEMU 11.1.3's `raspi4b`. It covers the number of displays,
the first mode, a mode set tag by tag, an offset past the virtual size,
the allocation, test tags, overscan, a valid and an invalid palette, pixel
order, alpha, blank, a size of 0, the five-tag list that `bcm2708_fb`
sends, and the release. The run was recorded alone
(`python3 scripts/raspi-devices-oracle.py --output ... framebuffer`) and
put into `docs/hwref/raspi4b-devices-oracle.json` after the mailbox run.
The other six runs are unchanged. The replay
`the_framebuffer_tags_answer_as_qemu` (`bcm2835/oracle.rs`) passes inside
`just ci::check`. Six reads may differ, each with its reason in `ALLOWED`:
the first mode (1024 x 768 against QEMU's 640 x 480, two words in each of
two tags) and the base of the two allocations (our `gpu_mem` start at the
bus alias against QEMU's VideoCore memory plus 1 MiB with no alias). The
three tags that QEMU does not know (`GET_DISPLAY_SETTINGS`,
`SET_DISPLAY_NUM`, `SET_PITCH`) are not in the run. The unit tests of
`framebuffer.rs` and `property.rs` cover them, and so does the kernel boot
below.

### S1: a mode change resizes the frame stream

`a_mode_set_through_the_mailbox_is_shown_and_a_second_mode_resizes_the_frames`
(`vmlab-hv-tests/tests/s1_raspi.rs`) needs no inputs and runs in
`just ci::check`. The kernel is a 42-instruction program behind an arm64
image header, assembled with `llvm-mc -triple=aarch64`. It sets 720 x 480
in 32 bits through the mailbox and fills the buffer with red. Then it
waits for a byte on the PL011, sets 800 x 600 in 16 bits, fills that
buffer with green, and prints `ok`. The test reads the native frame
protocol on `display.sock`. It waits for a 720 x 480 frame that is red
from corner to corner, sends the byte on the console socket, waits for an
800 x 600 green frame on a new surface (a `SurfaceConfigure` after the
first one), and quits on the control socket. Result: 1 passed in 22.3 s (debug build).

### S1: a screenshot of the text console matches the text

`the_text_console_of_the_raspberry_pi_os_kernel_shows_what_it_printed`
runs in `just raspi-s1`, outside `just ci::check`, because its inputs are
fetched. `scripts/raspi-s1-inputs.sh` now also writes `raspi4b-tty.dtb`:
QEMU's tree with `console=tty1` before the PL011 console. The pinned
kernel 6.18.65-v8+ boots on the Pi 4B with 4 vCPUs, 2 GiB and the
`bcm2835-fb` display. The test takes a screenshot through a new connection
every 2 s and reads it with `tesseract --psm 6` at twice the size. It ends
when the screen shows the lines that the serial log ends with. Then it
checks the serial log for `bcm2708_fb soc:fb: FB found 1 display(s)` and
`Registered framebuffer for display 0, size 1024x768`. The kernel also
logs `Console: switching to colour frame buffer device 128x48`.

Result: 1 passed. The console showed the panic 20.0 s after the start (a
debug build). The bottom of the screen as `tesseract` read it:

```
[ 12.708416]1 Kernel panic - not syncing: UFS: Unable to mount root fs on unknown-block(0,0)
[ 12.7111241 CPU: 3 UID: 0 PID: 1 Comm: swapper~Q Mot tainted 6.18.65-uB+ #2024 PREEMPT
[ 12.7142971 Hardware name: Raspberry Pi 4 Model B (DT)
[ 12.7162701 Call trace:
...
[ 12.7346521 SMP: stopping secondary CPUs
[ 12.7388931 Kernel Offset: disabled
[ 12.7397301 CPU features: Ox080000,04007800,40000000,04004203
[ 12.7416141 Memory Limit: none
[ 12.745846]1 —-[ end Kernel panic - not syncing: UFS: Unable to mount root fs on unknown-block(0,0) 1-—
```

`tesseract` reads "VFS" as "UFS" in the 8 x 16 font, so the test compares
the words after it. The screen held about 48 rows of earlier log above
these lines, so the console had scrolled through the DMA model many times.
The test without a display, `the_raspberry_pi_os_kernel_logs_to_its_root_on_the_pi_4b`,
still passes and logs `Unable to determine number of FBs`, as RC1 did.

Two findings of the first try. With `console=tty1` last, tty1 became the
preferred console and ended the early PL011 console at 0.07 s, so the
serial log stopped there. tty1 now comes first. The first form of the test
also waited for the serial line before it looked at the screen. The screen
loop now runs first and checks the serial log afterwards.

## RU1: the desktop on the firmware framebuffer

*Measured* from the kernels' configurations. No desktop image was booted:
a desktop needs the SD card (RC2) and the firmware stage (RC3), and
neither is merged. The USB keyboard and tablet come with RC5.

| Kernel | `simpledrm` | `simplefb` (fbdev) | `bcm2708_fb` | How it was read |
|---|---|---|---|---|
| Raspberry Pi OS, 6.18.65-v8+ (`raspberrypi/firmware` `46c2fa49`, the S1 kernel) | no: not built in and not in `modules.dep` | built in (`CONFIG_FB_SIMPLE=y`) | built in | `modules.builtin`, `modules.dep` of `modules/6.18.65-v8+/` at that commit; `arch/arm64/configs/bcm2711_defconfig` of `rpi-6.18.y` (`CONFIG_FB_BCM2708=y`, `CONFIG_FB_SIMPLE=y`, `CONFIG_DRM=m`, `CONFIG_DRM_VC4=m`, no `CONFIG_DRM_SIMPLEDRM`) |
| Ubuntu 24.04 (noble) `linux-raspi` | no (`CONFIG_DRM_SIMPLEDRM=n`, "LP: #1976147") | built in (`CONFIG_FB_SIMPLE=y`) | module | `debian.raspi/config/annotations` of `linux-raspi` noble on git.launchpad.net |
| Ubuntu 25.10 (questing) `linux-raspi` | module (no raspi override of master's `CONFIG_DRM_SIMPLEDRM=m`) | module | not set in the raspi or master annotations | `debian.raspi/config/annotations` (includes master) and `debian.master/config/annotations` of `linux-raspi` questing |

The answer to RU1:

- **Raspberry Pi OS cannot run a DRM desktop on the firmware framebuffer.**
  Its kernel has no `simpledrm`, so a `simple-framebuffer` node under
  `/chosen` gives it only a second fbdev (`simplefb`) and no DRM device.
  The default Wayland session of Raspberry Pi OS needs DRM, so it needs
  the KMS phase. On `/dev/fb0` from `bcm2708_fb` it has the text console
  (proved above) and, if the image's X server has its fbdev driver,
  an X11 session. Whether the unmodified desktop image falls back to X11
  on `fbdev` was not measured, because no desktop image was booted.
  RO4's desktop image and RC9 measure it.
- **Ubuntu depends on the release.** 24.04's raspi kernel has no
  `simpledrm`. 25.10's has it as a module, so a `simple-framebuffer` node
  would give 25.10 a DRM device for a software-rendered desktop. The image
  that RQ1 names is Ubuntu Server, which has no desktop.
- **For RC3:** the firmware stage gains little from a `simple-framebuffer`
  node for the images of RQ1. Leave it out, or add it only for a kernel
  that has `simpledrm`. The console and fbdev are served by `bcm2708_fb`
  through the mailbox, which this card proves. The desktop of RQ3 needs
  either an X11 session on `fbdev` or the KMS phase. Which of the two
  is a decision for the operator (see "Left for later cards").

## Speed (the bench pin of #1205)

The aarch64 boot row of RC1 (`bench/run.py --backend vmlab-hv --arch
aarch64 --vcpus 1 --suite boot --guest debian-13 --repeats 3 --cpus
14-15,30-31`, release builds, governor `performance`, the AAVMF pair of
`/usr/share/AAVMF`). "Before" is `9e74a42e` (`next` at the start) and
"after" is `e1a86429` (this card). Each was built in its own worktree and
target directory under `b1278`. Two pairs ran, before then after, on the
same binaries. The eight rows are in `hv/bench/history/aarch64.jsonl`.

| Pair | Workload | Before | After |
|---|---|---|---|
| 1 (during this card's `just ci::check`) | `boot_to_agent_ready` (s, median of 3) | 47.18 (47.18, 42.05, 49.38) | 40.43 (40.43, 38.18, 40.53) |
| 1 | `boot_mips` | 384.52 | 452.96 |
| 2 (after it) | `boot_to_agent_ready` (s) | 45.13 (45.13, 44.76, 53.92) | 42.18 (48.57, 42.18, 37.38) |
| 2 | `boot_mips` | 402.23 | 427.20 |

The host was loaded the whole time: load average 8.6 to 15, 0.8 to 2.0
busy CPUs inside the pin and 4.9 to 10.3 of the other 28. Other cards ran
a riscv64 QEMU bench, an rv64 lockstep and builds. The spread within one
row is 9 to 11 s, more than the difference between the rows. So these
rows show no slowdown of the `virt` path, and they cannot show a gain:
RC1's rows on a quieter host were 33.00 and 32.76 s. The `virt` path
changes only by one more arm in the matches of `Video`, and the range
check in `Property::answer` is never reached from `virt`. The emulator core is
unchanged.

The Pi 4B's own times, from the S1 runs above (debug builds): the root
panic in 14.6 s without a display, and on the screen 20.0 s after the
start with the display.

## Status of the proofs of RC4

| Proof | Status |
|---|---|
| RO1 for the tags | Holds: the `framebuffer` run of 401 steps replays in `just ci::check`, with six allowed differences and their reasons. |
| S1: a screenshot of the text console matches the text | Holds (`just raspi-s1`, outside `just ci::check`: its inputs are fetched). |
| S1: a mode change resizes the frame stream | Holds, inside `just ci::check`. |
| The answer to RU1 | From the kernel configurations (above). The desktop boot itself waits for RC2, RC3 and RC5. |
| Speed before and after (#1205) | No slowdown seen: 45.13 s before and 42.18 s after, on a loaded host with a spread of 9 to 11 s (above). |
| `just ci::check` | Exit 0 on `f988543d` (5393 passed, 0 failed, 260 ignored). |

## Left for later cards

Snapshots of the framebuffer and the DMA engine (RC7, RG7). The first size
from `config.txt` (RC3). DREQ-paced DMA (RC11). The keyboard and the tablet
for the desktop (RC5). The desktop boot and the X11-or-KMS decision of
RQ3 (RC9, then the operator).

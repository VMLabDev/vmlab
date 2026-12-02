---
slug: phase-asahi-z17
kind: verification
created: 2026-12-01
card: 1490
---

# Z17 of phase asahi: the boot framebuffer, keyboard and tablet

The verification report of row Z17 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-01 and
2026-12-02 at the commits of the branch `card-1490`, unless it says
otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **N23, the boot framebuffer as a frame source**
  (`vmlab-hv-devices/src/apple/bootfb.rs`, `Video::Apple` in
  `vmlab-hv-vmm/src/display.rs`): a description's `display` of the new
  device `apple-boot-fb` (at pci 00:00.0, unused, as `bcm2835-fb`) is the
  scan-out of the framebuffer that the boot stage names in the video
  record of the boot arguments since Z1: 1024 by 768 at 32 bits, the top
  3 MiB of RAM, outside `mem_size`. Each frame reads it from guest RAM as
  XRGB8888, which is m1n1's `x8r8g8b8`, and only the 16 by 16 tiles that
  changed are damage. The geometry is the boot stage's, so the device has
  no registers and no snapshot section: the pixels are RAM, which the
  snapshot has. The display sockets are served and the control socket
  names `Display` and `Input`, as for the other machines with a display.
  E: m1n1 v1.9.9's `dt_set_fb` fills the `simple-framebuffer` node of the
  tree of the J274, and Linux's `simplefb` and `fbcon` draw the text
  console into it.
- **N19, a USB keyboard and a tablet on the DWC3 host**
  (`vmlab-hv-vmm/src/apple.rs`, `usb_port`): with `usb_keyboard` and
  `tablet` (at pci 00:00.0, unused) the keyboard and the tablet of
  `usb/keyboard.rs` and `usb/tablet.rs` are in type C port 0, in the USB 2
  root ports 6 and 7 of its xHCI core (`KEYBOARD_ROOT_PORT`,
  `TABLET_ROOT_PORT`), after root port 5, which the port's network
  adapter of Z14 takes. The display's input reaches that xHCI. Both need
  the display, because their input arrives over the display socket.
  E: Linux's `usbhid` and `hid-generic` behind the DART of Z14, with
  `evdev`. D: a real DWC3 of the M1 has one USB 2 root port, so a keyboard
  and a mouse beside an adapter would be behind a hub; the xHCI core has
  no route strings for a hub (F2).
- **The xHCI core finds its keyboard in any root port**
  (`usb/xhci.rs`, `has_keyboard`, `inject_key`), as it found its tablet
  already. The machines that put the keyboard in root port 5 see no
  change.
- **P7 for the row.** `tests/asahi/linux-z17.config` (the virtual
  terminals, `FB_SIMPLE`, `FRAMEBUFFER_CONSOLE`, evdev and USB HID) over
  the configurations of Z5 and Z14, the stage `z17` of
  `scripts/asahi-linux.sh` with the initramfs of G1, the test tree of Z14
  and `console=tty0` beside the serial console, which stays
  `/dev/console`. `asahi-g1.sh` builds it for `ci::hv-gate`, which hands
  it to the seam as `VMLAB_HV_TEST_APPLE_Z17_LINUX`. `just asahi-z17` in
  `hv/` builds the inputs and runs the seam.

## The proofs of the row

### P3

Unit tests in `just ci::check`:

- `vmlab-hv-devices/src/apple/bootfb.rs`:
  `the_pixels_are_ram_and_only_changed_tiles_are_damage` (one pixel
  written to RAM is one tile of damage, with the bytes m1n1 writes) and
  `a_stride_wider_than_a_row_is_skipped_and_a_buffer_outside_ram_is_black`.
- `vmlab-hv-vmm/src/apple/tests.rs`:
  `the_display_is_the_boot_framebuffer_and_the_input_needs_it` (another
  display device, another PCI address, a keyboard or a tablet without the
  display, a tablet at another address and `usb` are refused by name) and
  `the_scan_out_reads_the_video_record_and_the_input_is_in_type_c_port_0`
  (the video is the boot framebuffer at the base that the video record
  of the boot stage names, a pixel written to RAM is in the next frame;
  the adapter, the keyboard and the tablet are connected in root ports 5,
  6 and 7 of port 0 and nothing new is in port 1; the display's input
  controller is port 0's xHCI and has the keyboard).

### The seam: the text console in a screenshot, and keys that arrive

`the_text_console_shows_on_the_boot_framebuffer_and_keys_typed_on_the_usb_keyboard_arrive`
in `s1_apple.rs`, run on helios with `cargo test --release -p
vmlab-hv-tests --test s1_apple the_text_console_shows` against the inputs
of `asahi-m1n1.sh` and `asahi-linux.sh ... z17` (commit `1629d182`): the
16K Linux 6.18.36 at EL2 on `apple-m1`, 2 vCPUs, the display
`apple-boot-fb`, `usb_keyboard` and a tablet. Exit 0, 1 passed, 7.0 s.

- The control socket names `Display` and `Input`.
- m1n1 makes the framebuffer of the video record a node of the tree, 2.7 s
  before the shell:

  ```
  FDT: framebuffer@9ffd00000 base 0x9ffd00000 size 0x300000
  ```

  and Linux's log has `simple-framebuffer` and `Console: switching to
  colour frame buffer device 128x48`.
- The keyboard and the tablet enumerate on the first DWC3, behind its
  DART:

  ```
  hid-generic 0003:0627:0001.0001: input: USB HID v1.11 Keyboard [QEMU QEMU USB Keyboard] on usb-xhci-hcd.1.auto-2/input0
  hid-generic 0003:0627:0001.0002: input: USB HID v0.01 Mouse [QEMU QEMU USB Tablet] on usb-xhci-hcd.1.auto-3/input0
  ```

- **The screenshot matches the text.** The serial shell clears the
  console and writes two lines to `/dev/tty1`. A frame of the native frame
  protocol on `display.sock`, 1024 by 768, read with `tesseract`, holds
  both: "the boot framebuffer of the apple machine shows the text console
  of linux".
- **Keys typed through the display socket arrive.** With a shell on the
  console, the keys of `touch /tmp/z17keys` and Enter, sent as `Key`
  messages on the display socket that the control socket names as its
  input, reach the USB keyboard, and the serial shell finds the file.
- **The tablet.** Two absolute pointer positions and a click, sent the
  same way, give the tablet's event device 288 bytes: twelve events of 24
  bytes.
- The log of vmlab-hv has no undefined register or instruction.

### The seams of the stages before

The machine changes nothing when the description has no display, and the
xHCI core of port 0 holds what it held. Two seams of the stages before
ran again on helios at `1629d182` with their own kernels of
`asahi-linux.sh ... z5` and `... z14`: Z5's
`linux_with_16k_pages_reaches_the_shell_at_el2_on_8_vcpus_and_restores_a_snapshot_under_load`
and Z14's
`linux_gets_a_lease_and_moves_100_mib_each_way_through_a_usb_network_function_on_the_dwc3`.
Exit 0, 2 passed, 26.9 s.

## Findings

- **F1. `tesseract` reads a "v" of the console's 8 by 16 font as "u".**
  The first run of the seam saw "umlab hu" for "vmlab hv". The text of
  the seam has no "v", as the raspi seam of RD7 compares the words after
  a misread one.
- **F2. The keyboard and the tablet are not behind a hub.** A real DWC3
  of the M1 has one USB 2 root port, so a keyboard and a mouse beside a
  network adapter in one type C port would be behind a hub. The xHCI core
  of phase raspi has eight root ports and no route strings, so a hub
  behind it is not reachable; the machine uses two of its other USB 2
  root ports, as phase raspi's RP1 does for the Pi 5. A hub on the xHCI
  is a card of its own.
- **F3. The real machine's input is not on the type C ports.** The two
  USB A ports of the J274 are on an xHCI behind the PCIe host (B1), which
  is N24 and not built (Q6). The row names the DWC3 host of N18, which is
  what the guest has.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the boot of the z17
kernel without a display on `apple-m1`: release builds of `next` at
`0c0cf652` (the base of this card) and of this card at `1629d182`,
alternating, five rounds, helios at a load average of 13 to 16 (other
cards' jobs ran). The time is from the start of the process to `asahi
init: shell` in the serial log, polled every 20 ms (`b1490/bench.py` on
helios, not committed).

| Build | 1 vCPU (s) | median | 8 vCPUs (s) | median |
|---|---|---|---|---|
| base | 2.41, 2.38, 2.46, 2.46, 2.48 | 2.46 | 8.40, 8.36, 9.11, 8.38, 8.83 | 8.40 |
| branch | 2.40, 2.42, 2.48, 2.46, 2.50 | 2.46 | 8.56, 8.27, 9.29, 8.65, 8.73 | 8.65 |

The 1-vCPU medians are the same; the 8-vCPU difference is inside the
spread of either build on a loaded host. Without a display the card adds
no device and no work. With the display, the keyboard and the tablet, the
branch against itself without them, alternating, five rounds, at a load
average of 17 to 24: 1 vCPU medians 2.54 s without and 2.65 s with, 8
vCPUs 9.74 s without and 9.40 s with (the 8-vCPU times spread from 8.3
to 20.7 s with the host's load). The scan-out reads 3 MiB of RAM each
16 ms on the display thread. The aarch64 boot row of the bench
(`bench/run.py --arch aarch64 --suite boot --guest debian-13`) did not
run, as in Z3 to Z14: its inputs are not on helios, and the card changes
nothing of `virt`.

## Shared interfaces changed

- `vmlab-hv-proto`: `DisplayDevice::AppleBootFb` (`apple-boot-fb`). The
  machines other than the Apple M1 refuse it.
- `vmlab-hv-devices`: `apple::bootfb`; `usb::XhciController::has_keyboard`
  and `inject_key` find the keyboard in any root port.
- `vmlab-hv-vmm`: `display::Video::Apple`; `apple::framebuffer_base`,
  `apple::KEYBOARD_ROOT_PORT`, `apple::TABLET_ROOT_PORT`. An Apple machine
  takes `display`, `usb_keyboard` and `tablet`.
- `scripts/asahi-linux.sh` takes the stage `z17`; `asahi-g1.sh` builds it
  and `ci::hv-gate` passes `VMLAB_HV_TEST_APPLE_Z17_LINUX`.

## Open

- A hub on the xHCI core, for the keyboard and the mouse behind one port
  as on the real machine (F2).
- The display coprocessor (N25, Z19), which a distribution kernel's DRM
  driver needs beyond the boot framebuffer.
- The vmlab side of the display and the input (declare, describe, a
  profile) is with Z15.

## Sources read

- W2: m1n1 v1.9.9 (MIT): `src/kboot.c` (`dt_set_fb`: the node it fills,
  the formats of the depths; `dt_set_display` and
  `dt_vram_reserved_region`, which return early without a `dcp` alias).
  Read for facts, nothing copied.
- W4: the `chosen` node of `t8103-jxxx.dtsi` (the `framebuffer0` node that
  the loader fills). Read for facts, nothing copied.
- No Apple file, no Apple device tree, no macOS boot chain (D1, D2, O32).

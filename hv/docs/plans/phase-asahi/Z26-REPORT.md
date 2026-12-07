---
slug: phase-asahi-z26
kind: verification
created: 2026-12-07
card: 1719
---

# Z26 of phase asahi: the mode set, the swaps and the frame of the DCP

The verification report of row Z26 of `DESIGN.md` (I6 steps 4 and 5,
I13, and the formats of I7). The codes are those of the design. Every
number is *measured* on helios on 2026-12-07 at the commits of the branch
`card-1719` that each section names, unless it says otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, D for a
part known from the driver's source only.

- **The mode set** (I6 step 4, `vmlab-hv-devices/src/apple/iomfb.rs`).
  `A412` names a colour mode and a timing mode ID of `MODES`. The display
  takes that mode's size and frame time, and the call returns 0. An ID
  that is not ours keeps the display as it is and returns 1 (mark D: the
  driver reads no return). Until `A412` the display is in the preferred
  mode, 1024x768, the boot framebuffer's size. E: the fork's `apple-dcp`.
- **The swaps** (I6 step 5, `iomfb/scanout.rs`). `A407` answers a swap ID
  that counts up from 1, the client of the request as it came, and a
  return of 0. `A408` is read as 13.5's `dcp_swap_submit_req` of 0x1884
  bytes: the mask of `swap_enabled`, the background colour of
  `IOMFB_SET_BACKGROUND`, `clear`, and for each of the four surfaces its
  null flag, its `disp0_dart` address, its DCP fourcc, stride, size,
  premultiplied flag and source and destination rectangles. A surface of
  the mask is set or taken off, the others stay. The status is 0. A
  request of another size is declined with a status of 1, as Z25 declined
  every swap. E: `iomfb_flush`, `dcp_swap_started`, the clear of
  the first flush.
- **The frame** (I13, `apple/bootfb.rs`). The display of the machine
  (`apple-boot-fb`) shows the boot framebuffer until the first swap. From
  the first swap it shows the scene that the swaps left, in the size of
  the mode: the background, then surfaces 0 to 3, each scaled from its
  source rectangle to its destination rectangle with the nearest pixel and
  blended with its alpha, premultiplied or not as the request says. The
  surfaces are read through stream 0 of `disp0_dart` on each frame of the
  native frame protocol, so the console that fbdev draws into its buffer
  shows without a swap. The surface number changes with the size, so a
  client gets a new surface at the mode set. E for the first two surfaces
  that T8103 has (the primary plane and one overlay). D for surfaces 2 and 3.
- **The formats of I7.** `ARGB` (DRM's `XRGB8888` and `ARGB8888`),
  `ABGR` (`XBGR8888`, `ABGR8888`) and `r01l` (`XRGB2101010`,
  `ARGB2101010`, cut to 8 bits). A surface of another format shows
  nothing, with one warning. E for `ARGB` (fbdev's `XRGB8888`). D for
  the other two.
- **`D589` paced by the mode** (`Iomfb::tick`, `Asc::tick`). Each swap that
  is accepted is owed one `D589` swap_complete with its swap ID. The
  model sends it on the asynchronous context (3) at +0x40000, input
  0x6d7 bytes, at a vertical blank of the mode. Blanks fall on the
  multiples of the frame time (1/60 s for each mode of ours) of the
  machine's clock, which stops while the machine is paused and is restored
  with a snapshot. One `D589` is in flight at a time: the next waits for
  the AP's ack on context 3. The machine's events thread ticks the DCP at
  each poll, every millisecond. E: `dcpep_cb_swap_complete`, the DRM page
  flip of each swap.
- **The snapshot.** The DCP's section keeps the mode, the scene, the last
  swap ID, the swaps owed, the `D589` in flight and the next blank. A
  section from before this card restores with no scene and the preferred
  mode. A reset forgets them, and the display shows the boot framebuffer
  again. `SET_SHMEM` starts a new conversation and keeps the mode and the
  scene.
- **The stage `z26`** (`scripts/asahi-linux.sh`, `linux-z26.config`): the
  fork of Z23 with DRM's fbdev emulation and the text console, and the USB
  host and HID drivers. The tree is z24's, with the first type C port's
  DWC3 as z17 has it (the generic `snps,dwc3` in host mode). The command
  line asks for `video=HDMI-A-1:1280x720@60`. `just asahi-z26` builds it
  and runs the seam. `asahi-g1.sh` builds it for `ci::hv-gate`, which
  passes `VMLAB_HV_TEST_APPLE_Z26_LINUX`.

## Findings

- **F1. fbcon needs no swap after the first.** The fork's fbdev is
  `drm_fbdev_dma` on `XRGB8888`. fbcon writes into the buffer that the
  first swap put on surface 0, so the model reads the surfaces at each
  frame and does not copy them at the swap.
- **F2. `XRGB8888`'s fourth byte is not an alpha.** The driver marks the
  formats without alpha premultiplied (`plane.c`), so that a surface over
  the black background shows its colour whatever the fourth byte holds.
  The model blends premultiplied surfaces as `src + (1 - a) * dst`, which
  gives exactly that over black.
- **F3. The online snapshot of the seam needs a `vmstate` disk**, as row
  Z5's. The first run of the seam failed at `snapshot_save` without one
  ("online snapshots need one writable disk marked vmstate: true").

## The proofs of the row

### P3: the mode set, the swaps and `D589` through the DCP's registers

`vmlab-hv-devices`, `apple::iomfb::tests`. The AP's side holds the
conversation as the driver does:

- `a_mode_set_and_two_swaps_change_the_frame_and_complete_at_the_blanks`:
  `A412` sets 1280x720 and swaps nothing. The first swap clears the
  surfaces to black (mask `IOMFB_SET_BACKGROUND | 7`) and puts a 1280x720
  scene on the display. A second swap shows an 8 by 2 surface of `ARGB` at
  (100, 50), read back from the composed frame. Swap IDs count up. No
  `D589` comes before the first blank. At the blank `D589` comes on context
  3 with the first ID. The second waits for the ack of the first, and
  nothing is sent when nothing is owed.
- `a_mode_set_resizes_the_scene_and_clear_empties_it`: a mode set after
  the first swap resizes the scene to 1920x1080, an ID that is not ours
  returns 1 and keeps the mode, and `clear` takes every surface off.
- `the_formats_of_a_desktop_blend_scale_and_a_missing_surface_warns`:
  `ABGR` with alpha 0x80 over a blue background, `r01l` to 8 bits, a 2 by
  1 surface shown as 4 by 2, and one warning each for a surface that
  `disp0_dart` does not map and for a format that the model does not show.
- `a_snapshot_keeps_the_scene_the_mode_and_the_swap_owed`: a snapshot with
  a scene, mode 2 and a swap owed restores into a new DCP. Its display has
  the same scene, and the swap completes at the next blank. A section
  without the new fields restores with no scene and mode 1, and a reset
  forgets the scene.
- `an_unknown_call_gets_zeros_and_a_swap_it_cannot_read_is_declined`
  (Z25's test, changed): a request that is not 0x1884 bytes gets a status
  of 1 and no scene.

`cargo test -p vmlab-hv-devices --lib apple::` at `51486673` on helios:
139 passed, 0 failed.

### Seam: fbcon on `appledrm`, the mode set, a snapshot, and the keys of Z17

`the_dcp_sets_the_mode_shows_the_console_on_appledrm_and_a_snapshot_restores_the_picture`
(`s1_apple.rs`), as a release build at `ad6b23c9` with m1n1 v1.9.9 and
the fork at `asahi-7.3.4-2` of the stage `z26`, on `cpu_model =
"apple-m1"` at 8 vCPUs, the display `apple-boot-fb`, and a USB keyboard
and tablet. The test passed in 14.3 s, with the shell after 5.5 s. Linux:

```
[    4.218684] apple-dcp 231c00000.dcp: DCP booted
[    4.219194] apple-dcp 231c00000.dcp: DCP is_main_display: 0
[    4.360055] apple-dcp 231c00000.dcp: set_digital_out_mode(color:1 timing:2) "1280x720": 60 74250 1280 1390 1430 1650 720 725 730 750 0x60 0x0
[    4.360308] apple-dcp 231c00000.dcp: set_digital_out_mode finished:2125
[    4.363806] Console: switching to colour frame buffer device 160x45
[    4.378056] apple-drm soc:display-subsystem: [drm] fb0: appledrmfb frame buffer device
```

`/sys/class/graphics/fb0` is `appledrmfb` at `1280,720`. The log has no
"swap failed", no "set_digital_out_mode timed out" and no unknown
callback. The steps:

1. The two lines written to `/dev/tty1` are read with `tesseract` from a
   1280x720 frame of the display socket. The boot framebuffer that the
   display showed before the first swap is 1024x768 (Z17), so the frame
   changes with the mode set.
2. `snapshot_save`. A new line is written to the cleared console, and the
   screenshot holds it.
3. `snapshot_load`. The screenshot is 1280x720 and holds the first two
   lines again, without the line written after the save.
4. A shell on `/dev/tty1`. The keys of `touch /tmp/z26keys` and Enter,
   sent over the display socket, make the file.

vmlab-hv's log has no undefined register or instruction.

## Shared interfaces changed

- `vmlab-hv-devices`: `apple::asc::Asc` has `scanout()` and `tick(now)`.
  `apple::iomfb::Iomfb` has `scanout()`, `mode()`, `owed()` and `tick`,
  and the type `Scanout`. The module `apple::iomfb::scanout` is new.
  `apple::bootfb::BootFramebuffer::with_dcp` is new, and its
  `generation()` changes with the DCP's mode.
- `vmlab-hv-vmm`: `display_parts` gives back the DCP and a reader of
  `disp0_dart`'s stream 0. `Peripherals` ticks the DCP with the machine's
  clock at each poll.

## Open

- DPMS, the power calls and the unbind of the driver: Z27.
- AFK and the EDID: Z28. The DP-AV service's 2 s timeout stays.
- `A422` set_matrix is acked with zeros and the matrix is not applied to
  the frame (Z30).

## Sources read

W5 at `asahi-7.3.4-2`: `drivers/gpu/drm/apple/iomfb_template.c`
(`iomfb_modeset`, `iomfb_flush`, `do_swap`, `dcp_swap_started`,
`dcp_swapped`, `dcp_swap_cleared`, `dcpep_cb_swap_complete`, the clear
of the power-off), `iomfb_template.h`, `iomfb.h`, `iomfb_plane.h`,
`iomfb.c` (`dcpep_handle_cb`, `dcp_ack`, the channel offsets),
`iomfb_internal.h` (`TRAMPOLINE_IN`), `iomfb_v13_3.c` (callback 589),
`plane.c` (`drm_format_to_dcp`, `drm_to_dcp_rect`, the plane state),
`apple_drv.c` (fbdev's format), `Kconfig`, `drivers/gpu/drm/Kconfig` and
`drivers/gpu/drm/clients/Kconfig`, and `arch/arm64/boot/dts/apple/t8103.dtsi`
(the DWC3 of the first type C port). Read for facts under D3, nothing
copied. No Apple file and no Apple device tree (C2).

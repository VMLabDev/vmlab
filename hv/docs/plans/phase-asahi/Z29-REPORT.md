---
slug: phase-asahi-z29
kind: verification
created: 2026-12-07
card: 1740
---

# Z29 of phase asahi: m1n1's display interface on the DCP

The verification report of row Z29 of `DESIGN.md` (I12). The codes are
those of the design. Every number is *measured* on helios on 2026-12-08
at the commits of the branch `card-1740` that each section names, unless
it says otherwise.

## What the card built

- **The ADT of a J274's display** (`vmlab-hv-vmm/src/apple.rs`).
  `/arm-io/dcp` with the DCP's ASC as its first `reg` and a first child
  `iop-dcp-nub` with `asc-dram-mask` 0 and no firmware segments,
  `mapper-dcp` under `dart-dcp` with the DCP's stream 0, and
  `/arm-io/disp0` with `external`. The names are a J274's, the values
  vmlab-hv's own (V3 source 4). m1n1 v1.9.9 reads `Macmini9,1` as a Mac,
  so an external display makes it reconfigure the display before Linux
  (`display_init`). Every J274 machine has them, as every J274 has a DCP.
- **`disp0-service` on endpoint `0x23`** (`vmlab-hv-devices/src/apple/afk/disp0.rs`,
  `Asc::dcp`). The DCP announces `0x23` among its application endpoints
  and serves AFK on it as on `0x20` and `0x28`, with the service
  announced as `disp0-service` and no properties, which m1n1 matches by
  the name. The commands of sub type `0xc0` carry a request in the AP's
  transmit buffer (operation, length, two words, input) and get the
  answer in its receive buffer (operation, length, output); the reply's
  `rxlen` is the answer's length, which m1n1 copies. Mark D for the
  answers m1n1 does not check.
  - `SET_POWER` is taken: the display has no power state of its own.
  - `GET_HPD`: connected, Z25's three modes and one colour mode.
  - `GET_TIMING_MODES`: Z25's modes, each valid with its size and 60 Hz
    in 16.16, the preferred first.
  - `GET_COLOR_MODES`: one, BT.601/709, SDR, RGB, 24 bits a pixel.
  - `SET_MODE` sets the mode of IOMFB that has the size and the refresh
    rate, and refuses another with `0xe00002c7`.
  - `SET_SURFACE` puts one surface on the display, alone over black:
    the first plane's `disp0_dart` address, stride and size, in `w30r`,
    `BGRA` or `RGBA`, shown premultiplied because m1n1's pixels carry no
    alpha.
  - `SWAP_BEGIN` answers a swap ID of the counter of `A407`,
    `SWAP_SET_LAYER` stages a layer with its rectangles (the layouts
    before 13.3 and from 13.3), and `SWAP_END` shows the staged layers.
    m1n1 v1.9.9 uses none of the three (D for all of them).
  - Every other operation gets `0xe00002c7`.
- **One display for m1n1 and Linux.** The service sets the mode and the
  scene of IOMFB (`Iomfb::set_mode`, `Iomfb::show`), so the frame source
  of N23 shows m1n1's surface from its `SET_SURFACE` until Linux's first
  swap (I13). No `D589` is owed for m1n1's surface.
- **Snapshots**: the third endpoint is the last of the DCP's `afk`, and
  m1n1's staged swap is in IOMFB's state. A section of card Z28 with two
  endpoints restores with `disp0-service` at its reset state.
- **`just asahi-z29`** in `hv/` builds the input of Z24 and runs the seam.
  `ci::hv-gate` already passes `VMLAB_HV_TEST_APPLE_Z24_LINUX`, so it runs
  the new seam beside those of Z24, Z25 and Z28.

## Findings

- **F1. A colour mode of 24 bits keeps m1n1's framebuffer in place.**
  Without a wanted mode m1n1 picks the largest mode whose 4 bytes a pixel
  fit `/vram`, which is 1024x768 for the boot stage's 3 MiB. It then
  sizes the new framebuffer with the colour mode's bytes a pixel and 24
  pages: 3 bytes give 2.625 MiB, which fits, so m1n1 swaps the
  framebuffer it has in place. With 30 bits it would allocate a second
  one at the top of its memory and map it into both DARTs.
- **F2. m1n1 changes the depth of the video record to 30.** After the
  swap the boot arguments name the same framebuffer at depth 30, m1n1
  draws in its 30-bit pixel (`fb init: 1024x768 (30)`), and the Linux tree
  gets a `simple-framebuffer` of `x2r10g10b10`. The display shows it
  through the DCP's scene, decoded by the `r01l` path of Z26. Z17's seam
  reads its text there.
- **F3. The DCP boots twice.** m1n1 boots RTKit, puts it to sleep
  (`SLEEP`, then the ASC's CPU stops) and Linux boots it again. The
  coprocessor's line in its system log is therefore "the DCP is on (2)"
  in Linux's log, and the seam of Z24 now asks for that line.
- **F4. The mode set costs 256 ms of m1n1's time**: its fixed waits of
  100 ms after the power and 150 ms after the swap. The DCP answers
  `GET_HPD` connected at once ("waited 0 ms for display status").

## The proofs of the row

### P3

`vmlab-hv-devices`, `apple::afk::tests`, through the DCP's registers after
RTKit's boot, the AP's side held as m1n1 holds it:

- `m1n1_finds_the_display_sets_its_mode_and_puts_its_framebuffer_on_it`:
  the service matched by its name, the display connected, the modes and
  the colour mode read back, m1n1's choice of mode for 3 MiB and the in
  place size of F1, an unknown mode refused, two mode sets, a `w30r`
  surface composed into the frame, a swap of a second `BGRA` layer at its
  destination, an unknown operation refused, and the picture kept after
  the endpoint's shutdown.
- `a_section_of_two_afk_endpoints_restores_and_a_swap_in_progress_is_kept`.
- The test of Z24 in `apple::asc::tests` counts `0x23` in the endpoint
  map.

`cargo test -p vmlab-hv-devices --lib apple::` at `13032ef3` on helios:
179 passed, 0 failed. `cargo test -p vmlab-hv-vmm --lib apple`: 81
passed, 0 failed.

### Seam: m1n1 logs its mode set through the DCP

`m1n1_sets_the_mode_through_the_dcp_and_linux_boots_the_dcp_after_it`
(`s1_apple.rs`), as a release build at `13032ef3` with m1n1 v1.9.9 and the
fork at `asahi-7.3.4-2` with the tree of the stage `z24`, on `cpu_model =
"apple-m1"` at 8 vCPUs with the display `apple-boot-fb`. It passed, with
the shell after 3.6 s. m1n1:

```
display: Display is external
display: External display found, reconfiguring
rtkit(dcp): booting with version 12
display: waited 0 ms for display status
display: connected:1 timing_cnt:3 color_cnt:1
display: timing mode: valid=1 1024x768 60.00 Hz
display: color mode: valid=1 colorimetry=1 eotf=1 encoding=1 bpp=24
display: swapped! (swap_id=0)
display: Modeset took 256 ms
display: Sleeping DCP (external)
fb init: 1024x768 (30) [s=1024] @0x9ffd00000
```

Linux then:

```
[    2.181970] apple-dcp 231c00000.dcp: RTKit: syslog message: vmlab-hv: the DCP is on (2)
[    2.205785] apple-dcp 231c00000.dcp: AFK[ep:28]: new service vmlab-hv,dcpav on channel 0
[    2.214345] apple-dcp 231c00000.dcp: DCP booted
[    2.218220] apple-dcp 231c00000.dcp: dcp_hotplug() connected:1 valid_mode:0 nr_modes:3
```

m1n1's log has no failure of the display, the DCP, EPIC or AFK, the
connector is connected, a screenshot of the display is m1n1's framebuffer
in 1024x768, and vmlab-hv's log has no warning of the DCP.

### Seam: the boots of G3 pass

On the same build, with the inputs of `asahi-z24` and `asahi-z26` and the
Z17 input of `ci::hv-gate`'s cache, each passed (shell after):

| Seam | Row | Shell |
|---|---|---|
| `the_text_console_shows_on_the_boot_framebuffer_and_keys_typed_on_the_usb_keyboard_arrive` | Z17 | 3.0 s |
| `the_dcp_binds_and_boots_its_rtkit_behind_the_display_darts_and_memory_of_the_boot_stage` | Z24 | 3.3 s |
| `the_dcp_boots_iomfb_and_hdmi_a_1_is_connected_with_the_modes_of_ours` | Z25 | 3.3 s |
| `the_dcp_sets_the_mode_shows_the_console_on_appledrm_and_a_snapshot_restores_the_picture` | Z26 | 3.7 s |
| `the_dcp_serves_afk_and_the_edid_of_ours_reads_back_from_sysfs` | Z28 | 3.5 s |

The seam of Z24 failed at `13032ef3` on the line of F3 alone and passed
once it asked for "the DCP is on (2)". Three boots of G1 passed too:
`linux_reaches_the_initramfs_shell_at_1_2_and_8_vcpus_and_a_watchdog_reboot_comes_back`,
`linux_with_16k_pages_reaches_the_shell_at_el2_on_8_vcpus_and_restores_a_snapshot_under_load`
and `m1n1_prints_its_banner_and_runs_its_proxy_which_reads_and_writes_memory`.

## Shared interfaces changed

- `vmlab-hv-devices`: `apple::afk::disp0` is new, `Service::Disp0` was
  added, `Afk::receive` takes the DCP's `Iomfb`, `DCP_ENDPOINTS` has
  `0x23`, and `Iomfb` has `set_mode`, `next_swap_id`, `show` and `staged`.

## Open

- m1n1 names `DISP0_CPU0` in its `pmgr_reset` after the sleep. The
  ADT's power manager has no such device, and m1n1 logs nothing about
  it. The DCP model needs no reset to boot again (F3).

## Sources read

W2, m1n1 v1.9.9 (MIT): `src/display.c`, `src/dcp.c`, `src/dcp_iboot.c`,
`src/dcp_iboot.h`, `src/afk.c`, `src/afk.h`, `src/rtkit.c` (`rtkit_boot`,
`rtkit_sleep`), `src/dart.c` (`dart_init`, `dart_init_adt`,
`dart_shutdown`), `src/fb.c` (the 30-bit pixel), `src/main.c`
(`is_mac`, the order of `display_init` and `display_shutdown`) and
`src/kboot.c` (`dt_set_fb`, `dt_set_display`). Read for facts under D3,
nothing copied. No Apple file and no Apple device tree (C2).

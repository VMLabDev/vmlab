---
slug: phase-asahi-z30
kind: verification
created: 2026-12-08
card: 1741
---

# Z30 of phase asahi: a desktop on the DCP

The verification report of row Z30 of `DESIGN.md` (G3, I7). The codes are
those of the design. Every number is *measured* on helios on 2026-12-08
on the branch `card-1741` at the commit each section names, unless it
says otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, D for a
choice of ours where the driver does not say what the firmware does.

- **The colour matrix of `A422`** (`vmlab-hv-devices/src/apple/iomfb.rs`,
  `iomfb/scanout.rs`). `iomfb_set_matrix_req` is a location, nine 64-bit
  coefficients and `matrix_null`. The driver copies DRM's CTM into it,
  S31.32 in sign and magnitude by rows, or sends the identity without a
  CTM. It sends it at location 9 before the swap of a commit whose CTM
  changed, and on the first swap after the CRTC is enabled
  (`iomfb_flush`, `apple_crtc_atomic_enable`). The model keeps the last
  matrix and applies it to the blended frame, after the background and
  the surfaces, each channel clamped to 0..255. The identity and
  `matrix_null` take it off. It answers a return of 0, and 1 for a request
  of another size. D: the model applies the matrix at every location,
  because the driver names only 9. E: the fork's `apple-dcp` with the CTM
  of the compositor below.
- **The matrix outlives the conversation and is in the snapshot.** Like
  the mode, it stays over `SET_SHMEM` and over the restart of R5, and a
  reset forgets it. The section of IOMFB has `matrix`, and a section from
  before the card restores with none. The scene on the display carries a
  copy (`Scene::matrix`), so the frame source applies it with no other
  change.
- **The stage `z30`** (`scripts/asahi-linux.sh`, `linux-z30.config`): the
  fork of z26 with `CONFIG_NET` and `CONFIG_UNIX`, the sockets Wayland
  runs on. Its tree and command line are z26's (1280x720 on `HDMI-A-1`).
  Its initramfs has the userland of `scripts/asahi-desktop.sh`.
- **The desktop** (`scripts/asahi-desktop/`, ours, MIT). Built for aarch64
  in a Debian trixie container against the distribution's libwayland and
  libdrm, with glibc and those libraries copied into the initramfs, as
  gz3's Mesa is.
  - `z30-compositor` is a Wayland compositor with software rendering. It
    serves `wl_compositor` (version 4) and `wl_shm`, copies each committed
    shm buffer, and composes the desktop on the CPU into one of two dumb
    buffers of the mode's size: a background, a square that moves with
    each flip, and each client surface in a frame. That buffer goes on the
    primary plane in `XRGB8888`. A panel of 256x128 in `ARGB8888`,
    premultiplied, half alpha with an opaque edge, goes on the overlay
    plane. The first commit sets the CRTC's `CTM` to a matrix that trades
    red and blue. Every commit is one atomic page flip of both planes with
    `DRM_MODE_PAGE_FLIP_EVENT`. The next frame is composed when the event
    of the last arrives, and the clients' frame callbacks are answered at
    that event. So the compositor's frame rate is the rate of `D589`,
    whose callback in the driver sends the event (I6 step 5). After the
    number of flips it is given it prints its count and holds the display.
  - `z30-client` draws one 320x240 `XRGB8888` surface from `wl_shm`, a new
    frame at each frame callback.

The card does not use an existing compositor. The row asks for both
planes and the colour matrix with software rendering, and a compositor of
ours puts both in every commit, so the proof does not depend on another
compositor's plane and colour policy. Not measured: whether weston's
pixman renderer or a wlroots compositor would use the overlay plane or set
a CTM on this driver.

## Findings

- **F1. A commit with no surface and no colour change sends no swap.**
  `iomfb_flush` then schedules the vblank work and the DRM event comes
  without a `D589` (the branch on `has_surface` and
  `color_mgmt_changed`). A compositor that commits an empty CRTC would
  count a flip with no `D589`. The compositor of the card always has
  both planes on, and the seam checks one swap for each commit.
- **F2. The CTM rides the swap of its commit.** The driver calls `A422`
  and does the swap in its completion (`iomfb_set_matrix(..., do_swap)`),
  so a commit that changes the CTM is still one swap and one `D589`: the
  seam counts 240 of each for 240 commits, the first of which sets the
  CTM.
- **F3. A compositor that answers frame callbacks while it holds the
  display spins its client.** The first run of the seam answered them at
  once after the last flip, and the client drew more than 3,000 frames in
  the seconds before the screenshot. The compositor now keeps them
  until a flip that never comes.

## The proofs of the row

### P3: the matrix through the DCP's registers

`vmlab-hv-devices`,
`apple::iomfb::tests::the_colour_matrix_of_a_422_applies_to_both_planes_blended`,
the AP's side held as the driver holds it: `A422` at location 9 with a
matrix that trades red and blue swaps nothing by itself; the swap of the
same commit puts the primary (surface 0, `XRGB8888` scaled over 1024x768)
and the overlay (surface 1, `ARGB8888` at half alpha, premultiplied) on
the display, and the composed frame has both blended and then put through
the matrix. A swap without `A422` and a new `SET_SHMEM` keep it, a
snapshot restores it, and a section without `matrix` restores without it.
Halves and a negative coefficient give grey and clamp at 0 and 255. The
identity and `matrix_null` take it off, and a request of 12 bytes returns
1.

`cargo test -p vmlab-hv-devices --lib apple::` at `9cfb22df5` on helios:
193 passed, 0 failed.

### Seam: a screenshot of the desktop, and one `D589` for each page flip

`a_wayland_desktop_on_the_dcp_flips_both_planes_through_the_matrix_once_for_each_d589`
(`s1_apple.rs`, `just asahi-z30`), as a release build with m1n1 v1.9.9 and
the fork at `asahi-7.3.4-2` of the stage `z30`, on `cpu_model =
"apple-m1"` at 8 vCPUs with the display `apple-boot-fb`, the DCP's log at
debug. The steps:

1. `fb0` is `appledrmfb` at `1280,720`. The test waits for a second of the
   log without a `D589`, the console being drawn, and counts from there.
2. The serial shell starts `z30-compositor 240` and then `z30-client`.
   The compositor takes the CRTC from the console without a mode set,
   waits for the client's surface, and flips 240 times.
3. The compositor's report and the DCP's log agree: 240 page flips, 240
   swaps, each with surfaces 0 and 1 in its mask, and 240 `D589`, and none
   more a second after the last flip. The log has "the colour matrix at
   location 9 is set". The flips came every 16.868 ms of the guest's
   clock, the frame time of the mode's 60 Hz (asserted: no faster than 15
   ms).
4. The screenshot is 1280x720 and holds, each through the matrix: the
   background (red 0xc0, green 0x40, blue 0x20 from 0x20, 0x40, 0xc0),
   the client's window (0x30, 0x30, 0xc0 from 0xc0, 0x30, 0x30) and its
   grey frame, and the overlay's panel blended over the background (0x5f,
   0x9f, 0x0f from 0x0f, 0x9f, 0x5f) with its white edge.
5. The compositor is stopped. The serial log has no "swap failed",
   "swap_clear failed", "set_digital_out_mode timed out", unknown
   callback or rejected plane, and vmlab-hv's log no undefined register
   or instruction.

The test passed in 11.8 s at `9cfb22df5`. The compositor and the
client, from that run:

```
z30 compositor: HDMI-A 1280x720@60 on CRTC 47, primary plane 35, overlay plane 41
z30 compositor: serving wayland-0, 240 page flips once a surface is mapped
z30 compositor: a client's surface of 320x240 at 200,150
z30 compositor: the CTM is set
z30 compositor: 240 page flips, 16.868 ms each after the first, 240 frame callbacks answered
z30 client: 240 frames shown
apple Z30: 240 page flips, 240 D589, 240 swaps, 16.868 ms a flip
```

The screenshot of that run (`VMLAB_HV_TEST_APPLE_Z30_SCREENSHOT`), as the
test reads it: a red-brown background (the blue desktop through the
matrix), the client's window as a blue rectangle in a grey frame at
(200, 150) with its white bar, the compositor's white square at (664, 40)
after the 240th composition, and the green panel of the overlay plane at
(960, 528) with its white edge.

## Shared interfaces changed

- `vmlab-hv-devices`: `apple::iomfb::scanout::Scene` has the field
  `matrix`. The type `Matrix`, the constants `SET_MATRIX_SIZE` and
  `IDENTITY`, and the functions `parse_matrix`, `encode_matrix` and
  `apply_matrix` are new in `apple::iomfb::scanout`. `Iomfb::matrix()` is
  new.
- `vmlab-hv-tests`: `Running::start_logged` in `s1_apple.rs` takes a log
  filter.

## Open

- The stage `z30` is not in `ci::hv-gate`'s inputs (`asahi-g1.sh`): its
  userland needs docker, as gz3's does, which the gate does not build.
- The DCP's DART and surface formats beyond I7, a cursor plane (T8103 has
  none) and a GPU-rendered desktop (GS1-GPU.md) are outside the row.

## Sources read

W5 at `asahi-7.3.4-2`: `drivers/gpu/drm/apple/iomfb.h`
(`iomfb_set_matrix_req`, `_resp`), `iomfb_template.c` (`iomfb_flush`: the
CTM, the swap of a commit without surfaces), `apple_drv.c` (the planes of
`apple,iomfb-surfaces`, `drm_crtc_enable_color_mgmt`, the CTM forced on
enable), `plane.c` (`apple_plane_atomic_check`: the 32x32 minimum and the
64-byte pitch, the formats of the primary and overlay planes, the blend
modes), `iomfb_v13_3.c` (`A422`). Read for facts under D3, nothing copied.
No Apple file and no Apple device tree (C2).

---
slug: phase-asahi-gz11
kind: verification
created: 2026-12-08
card: 1760
---

# GZ11 of phase asahi GS1: the known picture on the screen

The verification report of row GZ11 of `GS1-GPU.md` (GP-d now, GU3). The
codes are those of `GS1-GPU.md`. Codes `F1` to `F4` and `L1` to `L3` are
new and belong to this report. No Apple file is in the repo or in CI (C1,
C2). Mesa and the Asahi fork were read for facts only (D3). The host GPU
was `renderD129` through RADV's ICD alone, under the lock
`win3d-gpu-AMD1.lock` (C2).

## What this card built

- **The program** `hv/scripts/asahi-mesa/gz11-scene.c`, ours, built by
  `asahi-mesa.sh` into the userland of gz3. With an OpenGL ES 2.0 context
  it renders one fixed scene of 256 by 192 pixels: the clear, a quad that
  samples a checkerboard texture (nearest) through a varying, a triangle of
  smooth colours in front of it, a yellow quad at half alpha behind both
  and blended over the clear colour, and a cyan quad at alpha 0.4 blended
  over the triangle. In the guest it renders into a GPU-tiled RGBA8 buffer
  object with a 16-bit depth renderbuffer five times, each timed to the
  return of `glFinish`, reads the last one back and copies it into the
  middle of `/dev/fb0`.
- **The reference** `hv/scripts/asahi-gz11-reference.sh`: the same source
  built for the host and run with `--reference` in an Ubuntu 24.04
  container, on Mesa's zink over lavapipe (Mesa 25.2.8, LLVM 20.1.2, the
  software Vulkan of the CI runner), with no device of the host. It writes
  the picture as a PPM. The script refuses a run whose `GL_RENDERER` is not
  zink on llvmpipe.
- **The kernel stage `gz11`** of `asahi-linux.sh`: gz3 with
  `linux-gz11.config` (`FB`, `FB_DEVICE`, `FB_SIMPLE`), so Linux binds the
  `simple-framebuffer` that m1n1 makes of the boot framebuffer (N23) and
  makes `/dev/fb0`. No text console draws on it. It builds in a directory of
  its own and writes `m1n1-linux-gz11.macho`.
- **The seam test**
  `the_known_picture_of_mesa_asahi_reaches_the_screen_and_matches_the_reference`
  in `s1_apple.rs`, and `just asahi-gz11`. It takes a screenshot through the
  native frame protocol after the program, and compares the picture's
  region with the reference: each pixel but the outer row and column must
  be within 4 of the reference in each channel. A pixel off by more is
  allowed only on an edge of the reference (a neighbour that differs from
  it by more than 24 in a channel), and those may be at most 2 % of the
  picture (GX5). It also needs the log line of a frame of four draws.
- **GU3 in the renderer** (`apple/agx/vulkan.rs`). `Timing` now has four
  parts: the walk and translation, the conversion of textures, the render
  pass with the read-back of its attachments, and the write-back to guest
  RAM in the guest layouts. Each fragment job logs them at debug level
  (`apple/agx: a frame of N draw(s): ...`). The GZ7c host test prints the
  parts and checks that the write-back is part of the render time.

## The seam

`measure/gz11/seam.sh` on helios at 909cdd986, log
`measure/gz11/logs/seam.log`:

- The guest program ran on `Apple M1 (G13G B1)`, in the modifier
  `0xc00000000000001` (GPU-tiled), and exited 0.
- `GZ11: 48260 pixels compared, 0 off the reference on its edges, 0
  elsewhere.` The picture on the screen is the same as the reference,
  every pixel within the tolerance of 4, also on the edges.
- `test result: ok. 1 passed`.

The reference: `measure/gz11/logs/reference.log`, sha256 `4f3b13f0...a382`
of the PPM.

## GU3: the time of a frame by part

The five frames of the guest program, on RADV, 8 vCPUs under the emulator.
Host parts from the log of vmlab-hv, guest times from the program:

| Frame | Translation | Conversion | Render pass | Write-back | Guest, draws to `glFinish` |
|---|---|---|---|---|---|
| 1 | 608 us | 13 us | 851,165 us | 10,551 us | 948,050 us |
| 2 | 525 us | 5 us | 1,711 us | 11,304 us | 21,412 us |
| 3 | 482 us | 5 us | 1,826 us | 11,382 us | 16,261 us |
| 4 | 521 us | 4 us | 1,778 us | 11,361 us | 15,776 us |
| 5 | 432 us | 3 us | 1,655 us | 11,430 us | 14,925 us |

`glReadPixels` took 0.5 ms in frames 3 to 5, and the copy into `/dev/fb0`
1.4 ms.

## Findings

- **F1. m1n1 hands Linux the boot framebuffer as `x2r10g10b10`.** On the
  machine with the DCP, m1n1 v1.9.9 sets the mode through the DCP and sets
  the depth of the video record to 30 (`display.c`), so `dt_set_fb` names
  `x2r10g10b10`, not the `x8r8g8b8` that `bootfb.rs` names for the depth of
  32. The scan-out is the DCP's scene then (Z26), which reads 10-bit
  channels right. The first seam run wrote 8-bit values into the 10-bit
  fields and the picture was a quarter as bright. The program now scales
  each channel to the field width that `FBIOGET_VSCREENINFO` gives.
- **F2. The write-back is most of a frame.** About 11.4 ms of a frame of
  15 ms, for 192 KiB of colour. The render pass is 1.7 ms and the
  translation 0.5 ms. The conversion of the texture is 5 us because the
  cache of GZ10b keeps it. The write-back is the CPU loop that stores the
  packed attachment in the GPU-tiled layout and writes it to guest RAM
  (GD6). It is the first place to look when frames must get faster (GX7
  names a compute shader for the conversion of layouts).
- **F3. The first frame takes 0.85 s in the render pass.** That includes
  the creation of the pipelines on RADV. Later frames reuse them (GD7).
- **F4. Mesa compresses the 16-bit depth buffer.** The renderer stores it
  with its tiles marked uncompressed (GD6), as for GZ9c's 32-bit one.

## What is left

- **L1. `ci::hv-gate` on the software Vulkan.** Done by card GZ11b: the
  stage `ci::hv-gate-gz11` runs the seam on lavapipe in a container, with
  `render_device = "software"` in the description
  (`docs/agents/hv-gate.md`, `measure/gz11b/logs/seam.log`). What follows
  is the state at GZ11. Not done. The gate builds no
  Mesa userland (`asahi-g1.sh` has no gz3 or gz11 stage), helios has no
  software Vulkan, and the machine description takes only a render node
  (`RenderNode::Render`), so a run on lavapipe needs a description value
  for the software device. The earlier seams (GZ7c, GZ9c, GZ10d) run on
  `renderD129` for the same reasons. Individual agents do not run the gate
  (`hv/CLAUDE.md`). A card that adds the Mesa build and the gz11 stage to
  `asahi-g1.sh` and a software choice to the description closes it.
- **L2. The manual checklist on the pinned Fedora image with a compositor.**
  Not done in this card. Card #1822 ran it: the section GZ11c below.
- **L3. The reference is rendered at each run.** The container installs
  Ubuntu's current Mesa 25.2 packages. A newer package can change the
  reference within the tolerance only if zink or lavapipe changes how it
  rasterises.

## GZ11c: the manual checklist on the pinned Fedora image

Card #1822, by hand on helios on 2026-12-08, the branch `card-1822` at
f1c1cbeb6. Codes `F5` to `F11` and `L4` to `L8` are new. The host GPU was
`renderD129` through RADV's ICD alone, under `win3d-gpu-AMD1.lock`, held
for 11 minutes (the run took 660 s). The host's kernel log that the
account vmlab can read has no `amdgpu` error line from the run. The
work folder is `b1822` on helios.

How it ran:

- **The machine** is the Fedora machine of Z16 (`s1_apple_acceptance.rs`)
  with `gpu = "agx"` and `render_node` in its display, driven by the
  ignored test `fedora_asahi_gz11c_by_hand`: after agent ready it runs
  the steps that are put as files into `b1822/cmd`, one at a time
  (`measure/gz11c/run.sh` and `step.sh`). The disk is the hv-gate's
  Fedora disk under a qcow2 overlay. The disk of the cache is not written.
- **The packages** (`measure/gz11c/rpms.sh`): dnf of a `fedora:44`
  container resolves `weston`, `mesa-demos` and `glmark2` for aarch64
  against the RPM database and repository files of the image's root. It
  downloads 34 packages (25 MB), with weston 15.0.1-2.fc44 and
  glmark2 2023.01-3.fc44, and replaces no installed package. The image's
  Mesa 26.2.7-1.fc44 stays. guestfish copies them into the overlay, and
  `rpm -Uvh` installs them in the guest.
- **The Mach-O** (`measure/gz11c/macho.sh`, replaced in GZ11d by L8): m1n1 v1.9.9 and U-Boot of
  the gate with the fork's tree of the J274 of the stage gz22 of
  `asahi-linux.sh` (the GPU kept), with the DCP, its mailbox and its DART
  enabled again and the alias `dcp` put back as z24 to z30 have them.
  The variables are those of `fedora.macho`. Only the tree differs from
  the boot of Z16.

The checklist:

| Item | Result |
|---|---|
| Fedora boots with the AGX on `renderD129` to agent ready | Yes, at 78 s. Kernel 7.3.4-401.asahi.fc44.aarch64+16k. |
| Fedora's `asahi` binds the GPU | Yes with the fork's tree (F6), not with `fedora.macho` (F5). `Initialized asahi 0.0.0 for 206400000.gpu on minor 1`, G13G, 8 cores. |
| Fedora's display driver drives the screen | Yes: `apple-dcp` and `appledrm`, `fb0: appledrmfb`, the mode 1024x768. |
| A compositor runs on the GPU | Yes: weston 15.0.1 on the DRM backend on `card2` (`apple`), `GL renderer: Apple M1 (G13G B1)`, `GL version: OpenGL ES 3.2 Mesa 26.2.7`, the rendering device `renderD128`. With `gbm-format=argb8888` only (F8), in a logind session (F7). |
| A GLES 2 program runs under it | `glmark2-es2-wayland --size 400x300`, the scene `build`: `GL_RENDERER: Apple M1 (G13G B1)`, `GL_VERSION: OpenGL ES 3.2 Mesa 26.2.7`, the model drawn and lit, and it moves. glmark2 reported FPS 161 when it was stopped, but fragment jobs were aborted while it ran (F10), so this number is not a measure of speed. |
| The GLES 2 scene of GZ11 | Not run (L7). |
| A desktop screenshot through vmlab-hv | Yes, through the native frame protocol: `measure/gz11c/desktop.png` (1024x768, 28 KB, no secret in it). The glmark2 window is right. The shell's background, its panel and a `weston-terminal` are not on it (F11). |

![The desktop of GZ11c](measure/gz11c/desktop.png)

Findings:

- **F5. The upstream tree of `fedora.macho` does not give Fedora the GPU.**
  The tree of Linux 7.3.7 (stage z12) names the GPU `apple,agx-g13g` only,
  and Fedora's `asahi.ko` matches `apple,agx-t8103` (its module aliases).
  The stage also removed the alias `gpu`, so m1n1 fills in nothing for the
  GPU. The display is `simpledrm` on the boot framebuffer, which Mesa has
  no `kmsro` entry for. The fork's tree of gz22 fixes both.
- **F6. The fork's tree with the DCP and the GPU together boots Fedora.**
  m1n1 fills in the GPU's reserved memory and the DCP's carveouts in one
  tree. The driver prints `Hwdata A first mismatch: 68`,
  `Hwdata B first mismatch: 4056` and `Globals match`: it compares its own
  tables with the values m1n1 gives. It goes on and binds.
- **F7. weston needs a seat.** The agent's commands have no logind
  session: weston stops at `fatal: your system should either provide the
  logind D-Bus API, or use seatd`. It runs as a `systemd-run` unit with
  `PAMName=login` on `/dev/tty2`, which gives a session on `seat0`. Its
  first commit fails with `Permission denied` until `chvt 2` activates the
  session. SELinux refuses the unit a standard output in a file that the
  agent created, so the output goes to the journal and the log to
  `/run/user/0`.
- **F8. weston's default output format is refused by the renderer.**
  `xrgb8888` is a render target of channels `0x28` (R8G8B8A8) with the
  swizzle `[2, 1, 0, 0]`, and `agx/target.rs` takes R8G8B8A8 only with the
  identity or `[2, 1, 0, 3]`: `not a format of GZ5`, and the fragment job
  is aborted (`GPU channel error`, pipe type 1). `gbm-format=argb8888` in
  `weston.ini` works around it.
- **F9. Mesa 26.2.7 launches compute kernels that sample a texture.** At
  weston's start and later (4 launches in the log), `agx/compute.rs`
  refuses them: `samples the texture of state slot 0, which a kernel does
  not yet`. Their jobs are aborted (9 channel errors on pipe type 2). Which
  of Mesa's kernels it is was not found.
- **F10. Fragment jobs are aborted while glmark2 runs.** The log has
  19,420 channel errors on pipe type 1, and they stop when glmark2 ends.
  Their cause is not in the log: the renderer logs each kind of refusal
  once. The kinds logged in the run are F8's format, F9's kernel, a
  compressed render target with image mode 0 that is `not written back
  (GD6)`, and four warnings of a triangle strip whose fragment shader
  reads the tile.
- **F11. The shell's surfaces are not on the screen.** The background
  colour (`0xff204060`), the panel and `weston-terminal` (shared-memory
  buffers) are black, and after glmark2 ended the screen stayed as it was
  (the screenshots before and after are identical). weston, its shell and
  the terminal still ran. The cause was not found in this run. F9 and F10
  are the candidates.

What is left:

- **L4.** The renderer takes R8G8B8A8 with the swizzle `[2, 1, 0, x]` (an
  XRGB target) (F8).
- **L5.** Compute kernels that sample a texture (F9).
- **L6.** One log line for each aborted job with its reason, then the
  cause of F10 and F11.
- **L7.** The GZ11 scene on Fedora's Mesa. `gz11-scene` of `asahi-mesa.sh`
  is linked against Debian's glibc and the pinned Mesa 26.3.1, and it
  writes to `/dev/fb0`, which the compositor holds. It needs a build
  against the image's libraries and a window under the compositor.
- **L8.** `macho.sh` takes the tree of gz22 from a work folder by hand.
  Neither the hv-gate nor `asahi-fedora.sh` builds it.

L4, L6, L7 and L8 are done by card #1834: the section GZ11d below.

## GZ11d: the fixes of L4, L6, L7 and L8, and the checklist again

Card #1834, on helios on 2026-12-09, the branch `card-1834` at 172392c33,
and the scene's source of ea30e3831. Codes `F12` to `F15` and `L9`
to `L11` are new. The host GPU was `renderD129` through RADV's ICD alone,
under `win3d-gpu-AMD1.lock`, held for about 10 minutes (the test took
560 s). The work folder is `b1834` on helios.

What changed:

- **L4.** `agx/target.rs` takes R8G8B8A8 with the swizzle `[2, 1, 0, x]`,
  `x` not 3, as a BGRA target: the fourth byte has no channel, so what the
  host writes there as alpha is never read as alpha. Test:
  `render_tests::an_xrgb_pbe_is_a_bgra_target`.
- **L6.** Each aborted job has one log line at `info` with its pipe, slot,
  value and reason (`a channel error on pipe 1 (slot 4, value 0x4003900):
  the renderer: ...`). A refusal past the 64 queues that can wait is said
  too. The warning of each distinct reason stays. Test:
  `tests::each_aborted_job_is_said_with_its_reason`.
- **L7.** `gz11-scene.c` built with `GZ11_WAYLAND` draws the scene in a
  window of 256 by 192 under the compositor (xdg-shell, EGL on Wayland,
  an opaque XRGB8888 config), one frame per `eglSwapBuffers`, and writes
  the last frame as a PPM. That build has no GBM and no `/dev/fb0` path.
  `measure/gz11c/rpms.sh` adds gcc, pkg-config, libglvnd's and Wayland's
  headers to the packages and copies the source beside them. It refuses a
  list that replaces the image's Mesa (Mesa's own development packages
  would pull 26.2.8). `measure/gz11c/scene.sh` is the step that builds it
  in the guest with Fedora's gcc 16.2.1 against Fedora's libraries.
- **L8.** `asahi-fedora.sh` takes the fork's tree of the stage gz2 (gz22's
  is the same) as a sixth argument and writes `fedora-gpu.macho` beside
  `fedora.macho`, with the DCP, its mailbox and its DART enabled and the
  alias `dcp` put back, as `macho.sh` of GZ11c did. `asahi-g1.sh` gives it
  the tree of its gz2 stage. `macho.sh` is gone, and `run.sh` boots
  `fedora-gpu.macho` by default. Run by hand on helios with the gate's
  cache and a tree built from the pinned fork: `fedora.macho` is
  byte-identical to the cache's, and the tree of `fedora-gpu.macho` has
  the GPU as `apple,agx-t8103 apple,agx-g13g` with the DCP enabled. The
  gate's cache on helios has no gz2 directory yet, so this run used that
  hand-built Mach-O. The next `ci::hv-gate` builds it.

The checklist:

| Item | Result |
|---|---|
| Fedora boots with the AGX on `renderD129` to agent ready | Yes, at 95 s, with `fedora-gpu.macho`. `asahi` probes the GPU. |
| A compositor runs on the GPU | weston 15.0.1 without `gbm-format`: `Chosen EGL config ... vis_id: XRGB8888`, `GL renderer: Apple M1 (G13G B1)`. No refusal of the 8-bit XRGB format in the run (L4). |
| The GLES 2 scene of GZ11 in a window | Yes: `gz11-scene --window 60`, built in the guest, `GL_VERSION OpenGL ES 3.2 Mesa 26.2.7`, 1349 frames in 60 s. |
| A desktop screenshot through vmlab-hv | `measure/gz11c/desktop-scene.png` (1024x768, 37 KB, no secret in it): the checkerboard, the smooth triangle, the yellow and the cyan quads blended, in the window. The shell's background, panel and the window's frame are black (F12). |
| A GLES 2 program | `glmark2-es2-wayland --size 400x300 -b build:duration=15`: FPS 94, with fragment jobs aborted (F13). |

![The desktop of GZ11d](measure/gz11c/desktop-scene.png)

The aborted jobs by reason and by phase, from the lines of L6 (4,665 in
all, none refused past the 64 queues):

| Phase | Strip reads the tile | Compressed target | XRGB2101010 | Kernel samples a texture |
|---|---|---|---|---|
| weston alone | 15 | 0 | 0 | 2 |
| the scene, a 10-bit config | 29 | 431 | 441 | 874 |
| the scene, XRGB8888 | 30 | 692 | 0 | 1350 |
| glmark2 | 2 | 772 | 0 | 1 |
| after | 55 | 0 | 0 | 0 |

Findings:

- **F12. The cause of F11.** Every fragment job that weston aborts before
  a client runs is refused with `draw 0: a TriangleStrip whose fragment
  shader reads the tile, which the host orders only one primitive at a
  time, in a list`. GZ11c logged it as one warning. The shell's surfaces
  are drawn as triangle strips by a fragment shader that reads the tile,
  so the background, the panel and the window frames never reach the
  screen.
- **F13. The cause of F10.** 772 of the 775 jobs aborted while glmark2
  ran are `render target 0: compressed true, image mode 0: not written
  back (GD6)`: Mesa compresses the colour buffers of the window, and the
  renderer writes back only uncompressed targets.
- **F14. A 10-bit window is refused.** `eglChooseConfig` sorts a
  10-bit XRGB2101010 config first. Its render target is channels `0x26`
  (R10G10B10A2) with the swizzle `[2, 1, 0, 0]`, which `target.rs` does
  not take: `not a format of GZ5`, every frame aborted, and the client
  waited in `eglSwapBuffers` until it was killed. The scene now takes the
  first config of 8 bits exactly.
- **F15. One compute kernel that samples a texture each frame.** With
  the scene running, 1350 compute jobs were aborted for 1349 frames, all
  F9's refusal. The kernel runs once per frame of a client, not only at
  weston's start.

What is left:

- **L9.** Triangle strips whose fragment shader reads the tile (F12): the
  shell of weston.
- **L10.** Compressed render targets, written back (F13, GD6).
- **L11.** R10G10B10A2 with the swizzle `[2, 1, 0, x]` (F14).
- L5 (F9 and F15) stays with GZ16c #1828 and GZ17c.

## GZ11e: L9 to L11, and the checklist again

Card #1850, on helios on 2026-12-09, the branch `card-1850`. Codes `F16`
to `F20` and `L12` to `L13` are new. The host GPU was `renderD129` through
RADV's ICD alone, under `win3d-gpu-AMD1.lock`, held for about 10 minutes
in each of two runs (596 s and 316 s). The work folder is `b1850` on helios.

What changed:

- **L9.** A draw whose fragment shader reads the tile and whose topology is
  a strip or a fan is drawn as the list of its primitives
  (`draw::as_list`), so that it is issued a primitive at a time as a list
  is. Each primitive keeps its vertices, its winding and its provoking
  vertex as the host's strip or fan gives it: an odd triangle of a strip
  is `(i, i + 2, i + 1)`, or its rotation `(i + 1, i, i + 2)` when the last
  vertex provokes, as GL's does; a fan's triangle is `(i + 1, i + 2, 0)` or
  `(0, i + 1, i + 2)`. A restart starts a new strip. The primitives are
  counted against `MAX_SPLIT_PRIMITIVES` before the list is made. Tests:
  `vdm_tests::a_strip_or_a_fan_that_reads_the_tile_is_drawn_as_its_list`,
  and on the host
  `render_tests::a_triangle_strip_that_reads_the_tile_blends_a_primitive_at_a_time`
  (a folded strip of Mesa's `smooth_blend`, 5042 pixels match the
  reference on lavapipe and on RADV).
- **L10.** GZ26 (9068da946, merged after GZ11d's run) already decodes a
  compressed target with its acceleration buffer and writes it back in the
  form of GD6. Mesa's GL driver writes the same form as the Vulkan driver
  (`agx_batch_upload_pbe`: `Compressed`, `Extended`, the metadata at the
  layer as the acceleration buffer), so GZ11d's refusal is gone without a
  change. The run found one more refusal (F17), fixed here: a target that
  the background program writes whole without reading it takes nothing
  from its metadata (`Background::overwrites`). Tests:
  `render_tests::the_gl_drivers_ten_bit_and_compressed_window_targets_decode`,
  `render_tests::a_background_that_overwrites_a_target_does_not_read_its_metadata`
  and on the host
  `render_tests::the_gl_drivers_ten_bit_and_compressed_window_targets_are_written_back`
  (a cleared compressed BGRA8 and a compressed 10-bit target over stale
  metadata, every pixel and the metadata of every tile checked; a load of
  the same target is refused by name).
- **L11.** GZ26 also takes R10G10B10A2 with the swizzle `[2, 1, 0, x]` as
  an `A2R10G10B10` attachment, blue in the low bits. The same tests cover
  the decode, the host format and the write-back of Mesa's
  `b10g10r10x2_unorm` clear and store.

The checklist, run 2 at 88fa4b005:

| Item | Result |
|---|---|
| Fedora boots with the AGX on `renderD129` to agent ready | Yes, with `fedora-gpu.macho` built by hand (F16). |
| A compositor runs on the GPU | weston 15.0.1, `XRGB8888`, `GL renderer: Apple M1 (G13G B1)`. No fragment job aborted. |
| The shell draws | The background colour `0xff204060` is on the screen (F12 fixed). The panel and the contents of `weston-terminal` are black (F18). |
| The GLES 2 scene of GZ11 in a window | `gz11-scene --window 60`: 1332 frames in 60 s, drawn. |
| A desktop screenshot through vmlab-hv | `measure/gz11c/desktop-gz11e.png` (1024x768, 39 KB, no secret in it): the shell's background, the scene's window, and the terminal's window black. |
| A GLES 2 program | `glmark2-es2-wayland --size 400x300 -b build:duration=15`: FPS 36 while `just ci::check` ran on the same host (run 1, without it: 78). No fragment job aborted. |

![The desktop of GZ11e](measure/gz11c/desktop-gz11e.png)

The aborted jobs of run 2 by reason, from the lines of L6 (8 in all):

| Phase | Strip reads the tile | Compressed target | 10-bit target | Kernel samples a texture |
|---|---|---|---|---|
| weston alone | 0 | 0 | 0 | 2 |
| `weston-terminal` | 0 | 0 | 0 | 2 |
| the scene | 0 | 0 | 0 | 1 |
| glmark2 | 0 | 0 | 0 | 3 |

Findings:

- **F16. The gate's cache still has no `fedora-gpu.macho`.** Its
  `asahi-g1` folder of 2026-12-05 has no stage of the fork. The Mach-O was
  made by hand as `asahi-fedora.sh` makes it, from the cache's m1n1 and
  U-Boot and the tree of a gz22 build of another card (gz22's tree is
  gz2's): `fedora.macho` made the same way is byte-identical to the
  cache's, and the GPU's node is `apple,agx-t8103 apple,agx-g13g`.
- **F17. Stale metadata under a clear.** Run 1 (9d1ebce24) aborted two
  glmark2 jobs: `the compressed tile (0, 0) of layer 0 is in mode
  0xff000000ff000000`, no mode of Mesa's layout. The buffer comes back from
  Mesa's cache with its metadata from an earlier use, and the job's
  background program clears it, so the GPU never reads those modes. The
  model read them for every compressed target. Run 2 has no such abort.
- **F18. The shell's shared-memory surfaces stay black.** The panel and
  `weston-terminal` are shared-memory buffers. No fragment job is aborted
  while they are drawn. The aborts that come with them are the compute
  kernels that sample a texture (F9, F15), one or more each time a client
  starts or uploads, so those kernels are the candidate. The cause was not
  proven in this run.
- **F19. Kernel aborts are fewer.** GZ11d counted 1350 kernel aborts for
  1349 frames of the scene. Run 2 counted one for 1332 frames. Why the
  scene's frames no longer launch that kernel was not found.
- **F20. No 10-bit window ran.** The scene takes an 8-bit config since
  GZ11d, and weston and glmark2 chose 8-bit configs. L11 is proven by the
  tests only.

What is left:

- **L12.** The black shared-memory surfaces (F18), after L5.
- **L13.** A 10-bit window under the compositor (F20).
- L5 (F9 and F15) stays with GZ16c #1828 and GZ17c.

## GZ11f: L5, compute kernels that sample a texture, and the checklist again

Card #2790, on helios on 2026-12-19, the branch `card-2790` at 7527b12c9
(`next` with no change of this card). Codes `F21` to `F24` are new. The host
GPU was `renderD129` through RADV's ICD alone, under `win3d-gpu-AMD1.lock`,
held for about 18 minutes (the test took 1062 s). The work folder is
`b2790` on helios. No change to the renderer was needed.

What closed L5: c38599780 of #1843 (merged as 65d7d44f5 on 2026-12-09, after
the run of GZ11e at 88fa4b005, which did not have it) removed the refusal
`samples the texture of state slot {ts}, which a kernel does not yet` from
`agx/compute.rs`. A kernel now samples its textures as a draw's shader
does: the texture words and state stores of its slots, bound as sampled
images and samplers of the host (`draw::sampled`), with
`vulkan_kernels.rs` running it on the host. The one refusal of that form
left is a loaded image in sparse mode (`agx/image.rs`).

The checklist, with `fedora-gpu.macho` of the gate's cache:

| Item | Result |
|---|---|
| Fedora boots with the AGX on `renderD129` to agent ready | Yes, at 87.5 s, with the gate's `fedora-gpu.macho` (F16 is gone: the cache of 2026-12-18 has it). |
| A compositor runs on the GPU | weston 15.0.2, `XRGB8888`, `GL renderer: Apple M1 (G13G B1)`. No job aborted. |
| The shell draws | The background, the panel with its clock, the frame of `weston-terminal` and its prompt are on the screen (F22). |
| The GLES 2 scene of GZ11 in a window | `gz11-scene --window 75`: 1723 frames in 75 s, drawn. |
| A desktop screenshot through vmlab-hv | `measure/gz11c/desktop-gz11f.png` with the scene, and `desktop-gz11f-glmark2.png` after glmark2 (1024x768, 47 KB and 14 KB, no secret in them). |
| A GLES 2 program | `glmark2-es2-wayland --size 400x300 -b build:duration=15`: FPS 159, score 158. No job aborted. |

![The desktop of GZ11f with the scene](measure/gz11c/desktop-gz11f.png)

![The desktop of GZ11f after glmark2](measure/gz11c/desktop-gz11f-glmark2.png)

The aborted jobs by phase, from the lines of L6 in the log of vmlab-hv,
counted after each phase, beside GZ11d and GZ11e:

| Phase | Kernel samples a texture, GZ11d | GZ11e | GZ11f | All reasons, GZ11f |
|---|---|---|---|---|
| weston alone | 2 | 2 | 0 | 0 |
| `weston-terminal` | not run | 2 | 0 | 0 |
| the scene | 1350 | 1 | 0 | 0 |
| glmark2 | 1 | 3 | 0 | 0 |

The log has no `a channel error` line and no warning of the renderer in
the whole run.

Findings:

- **F21. L5 is closed: 0 refusals of a kernel that samples a texture.**
  F9 and F15 counted 9 channel errors on pipe type 2 at weston's start and
  1350 aborted compute jobs for 1349 frames; this run has none of either
  kind and no other aborted job. Which of Mesa's kernels it was is still
  not named: the renderer logs a kernel only when it refuses it, and
  this run refused none.
- **F22. L12 is closed with it.** The shell's shared-memory surfaces (F18)
  are on the screen: the panel, the terminal's frame, its prompt and the
  scene's window over the background. GZ11e named the refused kernels as
  the candidate cause, and they were the only aborts left then.
- **F23. The package list changed.** `rpms.sh` resolved 60 packages, with
  weston 15.0.2-1.fc44 and glmark2 2023.01^20250221gitcebbb63-3.fc44,
  and glibc 2.43-10, which `rpm -Uvh` put over the image's 2.43-9. The
  image's Mesa 26.2.7-1.fc44 stayed. The transient unit of weston was
  started while systemd re-executed after that update, and it ran.
- **F24. glmark2 is faster.** FPS 159 for the `build` scene, beside 78
  in GZ11e run 1 and 36 in its run 2 (with `just ci::check` on the same
  host). No `ci::check` ran beside it this time, so the numbers are not a
  measure of the change.

What is left: L13 (a 10-bit window under the compositor) stays.

## How to run it again

`just asahi-gz11 <dir>` builds m1n1, Mesa with the program, the gz11
kernel and the reference, and runs the seam; set
`VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE` to another render node than
`renderD129` if needed, never `renderD128`, and take C2's lock.
`measure/gz11/seam.sh` is the run on helios, with the screenshot written
to `b1760/screenshot.ppm` (`VMLAB_HV_TEST_APPLE_GZ11_SCREENSHOT`).

GZ11c and GZ11d: `measure/gz11c/rpms.sh`, then `run.sh` (it boots the
gate's `fedora-gpu.macho`; give another Mach-O as its argument) from the
checkout of the branch as vmlab on helios. `GZ11C_WORK` names the work
folder (default `b1834`; GZ11e used `b1850`, GZ11f `b2790`). Give the steps with `step.sh <n> sh '<script>'`,
`step.sh <n> shot` and `step.sh <n> quit`, build the scene with the step
`scene.sh`, and convert a screenshot with `topng.py`.

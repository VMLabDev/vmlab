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
  Not done in this card. It needs the Fedora image of the gate with
  `gpu = "agx"` on `renderD129` and a compositor that runs the program; the
  desktop screenshot is still owed.
- **L3. The reference is rendered at each run.** The container installs
  Ubuntu's current Mesa 25.2 packages. A newer package can change the
  reference within the tolerance only if zink or lavapipe changes how it
  rasterises.

## How to run it again

`just asahi-gz11 <dir>` builds m1n1, Mesa with the program, the gz11
kernel and the reference, and runs the seam; set
`VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE` to another render node than
`renderD129` if needed, never `renderD128`, and take C2's lock.
`measure/gz11/seam.sh` is the run on helios, with the screenshot written
to `b1760/screenshot.ppm` (`VMLAB_HV_TEST_APPLE_GZ11_SCREENSHOT`).

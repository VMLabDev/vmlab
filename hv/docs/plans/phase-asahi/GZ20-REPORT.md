---
slug: phase-asahi-gz20
kind: verification
created: 2026-12-09
card: 1805
---

# GZ20 of phase asahi GS2: compute in the proof and the gate

The verification report of row GZ20 of `GS1-GPU.md` (GS2.4, the proof of
the compute stage; GU12, GU13). The codes are those of `GS1-GPU.md`. Codes
`F1` to `F5` and `L1` to `L3` are new and belong to this report. No Apple
file is in the repo or in CI (C1, C2). Nothing of Mesa was read or copied
for this card (D3). The work folder on helios is `b1805`.

## What this card built

- **The program** `gz20-scene`: `hv/scripts/asahi-mesa/gz11-scene.c`
  built with `-DGZ20`, so the framebuffer, the Wayland window and the
  reference modes of GZ11 are shared. An OpenGL ES 3.2 context and one
  fixed scene of 256 by 192 pixels. Each frame dispatches a compute shader
  that fills an RGBA8 image of 32 by 24 texels by `imageStore`, then draws
  a quad sampling it whose vertex shader is captured by transform
  feedback (`gl_Position` and the computed texture coordinates,
  interleaved) inside a `GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN` query,
  draws the captured buffer again as the vertex buffer of a second quad
  with its texels swizzled, and draws one patch in the quads domain
  tessellated at fixed levels (outer 2, 8, 2, 8, inner 8, 2) into a half
  ring. In the guest it renders five frames into a GPU-tiled buffer
  object, checks that each reads back the same as the first and that the
  captured buffer holds the six vertices exactly with the pattern after
  them and the query reads 2, and copies the last into `/dev/fb0`.
  `asahi-mesa.sh` builds it into the P7 tree beside `gz11-scene`, so the
  initramfs of the stage gz11 has it.
- **The reference**: `asahi-gz11-reference.sh <dir> gz20` builds the same
  source with `-DGZ20` and renders it on zink over lavapipe (Ubuntu
  24.04, Mesa 25.2.8) as for GZ11. Its sha256 is `ecff6002...86b3`. The
  GZ11 reference is unchanged by the shared source (`4f3b13f0...a382`).
- **The seam test**
  `the_proof_scene_of_gs2_on_mesa_asahi_reaches_the_screen_and_matches_the_reference`
  (`s1_apple.rs`). GZ11's seam body is now `SceneSeam::check`, which both
  tests use: boot the gz11 kernel, run the program, compare the
  screenshot of the native frame protocol with the reference by GZ11's
  rule of GX5, and assert the program's lines, vmlab-hv's lines (a compute
  job and a frame for GZ20, a frame of 4 draws for GZ11) and no complaint
  of vmlab-hv. `VMLAB_HV_TEST_APPLE_GZ20_DEBUG` sets the guest's
  `ASAHI_MESA_DEBUG`; the gate does not set it (Mesa's default).
- **The gate.** `asahi-g1.sh` renders the GZ20 reference with the GZ11
  inputs (also under `--gz11`), and `asahi-gz11-lavapipe.sh` runs the two
  seams in the same archlinux container on lavapipe, so the stage
  `ci::hv-gate-gz11` of `ci::hv-gate` runs both (MD15).
  `just asahi-gz20` runs the seam on a render node.
- **The e2e scenario of GZ12** (`vm.asahi.gpu`) runs `gz20-scene` after
  `gz11-scene` in the same machine and compares its screenshot with the
  reference of `VMLAB_E2E_ASAHI_GPU_GZ20_REFERENCE`. The suite was not run
  in this card (L3).
- **The manual and the PRD** (`reference/lab-file-vm`, §22.9) say what a
  `gpu {}` of an Apple M1 machine runs: Mesa's OpenGL ES driver up to 3.2,
  with compute, image writes, transform feedback, geometry shaders and
  tessellation, refusals by name, and Mesa's Vulkan driver not yet a
  supported surface.

## The seam in the gate, on lavapipe

`measure/gz20/run.sh` (the stage alone, cold cache) at `3343b6846`, exit 0
after 1293 s (`measure/gz20/logs/seam.log.gz`, the container's packages in
`logs/versions.txt`: lavapipe of Mesa 26.3.1):

```
gz20-scene: GL_RENDERER Apple M1 (G13G B1)
gz20-scene: GL_VERSION OpenGL ES 3.2 Mesa 26.3.1 (git-fec8830e9c)
gz20-scene: frame 5: draws to glFinish 16461 us, glReadPixels 827 us, 0 pixels differ from frame 1
GZ11: 48260 pixels compared, 0 off the reference on its edges, 0 elsewhere
GZ20: 48260 pixels compared, 0 off the reference on its edges, 0 elsewhere
test result: ok. 2 passed; 0 failed
```

The picture on the screen is the reference in every pixel
(`measure/gz20/screen.png`, `reference.png`), with Mesa's default
compression: GZ16d's `nocompress` is not needed any more.

## GU12: the time of the proof scene by part

Each frame is two compute jobs and one fragment job: the fill kernel (one
launch), then one job of 8 launches (the transform feedback chain of GF27
and the tessellation chain of GF29), then a frame of 3 draws (the capture,
the replay and the indirect draw of the patch). Frames 2 to 5:

| Part | lavapipe (gate) | RADV `renderD129` |
|---|---|---|
| fill kernel: translation | 97 to 146 us | 154 to 175 us |
| fill kernel: dispatch and wait | 380 to 606 us | 622 to 690 us |
| 8 launches: translation | 6,842 to 7,692 us | 6,870 to 7,286 us |
| 8 launches: dispatch and wait | 1,869 to 2,326 us | 1,842 to 2,313 us |
| frame: translation | 1,083 to 1,252 us | 1,051 to 1,136 us |
| frame: render pass | 1,496 to 1,830 us | 1,844 to 1,912 us |
| frame: write-back | 331 to 351 us | 12,427 to 15,064 us |
| guest, dispatch to `glFinish` | 15.2 to 28.3 ms | 28.5 to 72.4 ms |

The first frame includes the compilation of the shaders (4.1 s on
lavapipe, 1.7 s on RADV). F3 of GZ19 holds: the kernels of the 8 launches
are translated again in every job, 7 ms a frame.

## The manual checklist on the pinned Fedora image, by hand (GU13)

On helios with `renderD129` (RADV's ICD alone) under
`win3d-gpu-AMD1.lock`, held for the 430 s of the test
`fedora_asahi_gz11c_by_hand` and then for the 9 s of one seam run. The
Mach-O is `fedora-gpu.macho`, built by `asahi-fedora.sh` in `b1805/fedora`
with the tree of this card's gz11 build (gz2's, `apple,agx-t8103
apple,agx-g13g`). `fedora.macho` made the same way is byte-identical to the
gate cache's.

| Item | Result |
|---|---|
| Fedora boots with the AGX to agent ready | Yes. `7.3.4-401.asahi.fc44.aarch64+16k`, `Initialized asahi`, `/dev/dri/renderD128`. |
| A compositor runs on the GPU | weston 15.0.1, `GL renderer: Apple M1 (G13G B1)`, `OpenGL ES 3.2 Mesa 26.2.7`, `XRGB8888`, in a logind session on tty2 (GZ11c's F7). |
| The shell draws | The background colour is on the screen. |
| `gz20-scene` built in the guest | Yes, by `measure/gz11c/scene.sh` with Fedora's gcc against Fedora's libraries. |
| `gz20-scene --window 30` | 509 frames in 30 s, exit 0. The captured buffer and the query exact in every frame (a build of the window mode with the check of each frame, 19 frames). |
| Its picture | Not the reference: 2770 pixels off away from the edges (F1, F2). |
| A desktop screenshot | `measure/gz20/desktop-fedora.png` (1024x768, no secret in it). |
| vmlab-hv's log | No channel error and no refusal of the renderer. |

![The desktop of GZ20](measure/gz20/desktop-fedora.png)

## Findings

- **F1. On RADV the replayed quad is not drawn.** The second quad, drawn
  from the buffer that transform feedback filled, is missing on
  `renderD129` with the pinned Mesa too: the GZ20 seam there gives 2352
  pixels off the reference, all of them that quad
  (`measure/gz20/screen-radv.png`, `logs/seam-radv.log.gz`). The fill
  kernel's texture, the captured quad and the tessellated ring match. The
  draw is in the job (`a draw of 6 vertices from 0`), nothing is refused,
  and the guest's CPU reads the captured buffer back exact after each
  frame. On lavapipe the same draw is exact. So the vertex shader of the
  draw reads other values on RADV than the CPU sees after the frame. The
  cause was not found in this card. The vertex loads are 32-bit and
  4-aligned (`translate/vertex.rs`), so alignment is not it.
- **F2. Fedora's Mesa 26.2.7 also loses a wedge of the ring.** On the same
  host GPU the window of Fedora's build lacks F1's quad and part of the
  tessellated ring near its inner edge. The pinned Mesa on RADV draws the
  whole ring. So for tessellation the chains of 26.2.7 are not proven to
  be those of the pin (GU13): either they differ, or the wedge is a second
  symptom of F1's cause that the pin's order of jobs does not reach.
- **F3. The write-back is most of a frame on RADV and not on lavapipe.**
  12 to 15 ms on RADV against 0.35 ms on lavapipe for the same 192 KiB
  target (GZ11's F2 measured 11.4 ms on RADV).
- **F4. GZ11c's black shared-memory surfaces (F18 of GZ11e) are not seen
  here**: the shell's background is drawn. The panel was turned off in
  this run, so the terminal and the panel were not checked.
- **F5. Mesa's default compression no longer stops an image write.** The
  seam passes without `ASAHI_MESA_DEBUG=nocompress`, which GZ16d needed.

## What is left

- **L1.** F1, the replayed transform feedback buffer on RADV, and with it
  the wedge of F2. A card that finds why the render pass reads other values
  than the CPU after a compute job on a hardware Vulkan.
- **L2.** GU13 again once L1 is fixed: the Fedora window against the
  reference.
- **L3.** `just e2e::run --only asahi` with the four inputs, on a host GPU,
  where it meets F1 until L1 is fixed.

## How to run it again

`measure/gz20/run.sh` runs the stage `ci::hv-gate-gz11` alone. `just
asahi-gz20 <dir>` runs the seam on `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`
(never `renderD128`, under C2's lock). The Fedora checklist is GZ11c's
(`measure/gz11c/rpms.sh`, `run.sh`, steps), with `scene.sh` now building
`gz20-scene` as well.

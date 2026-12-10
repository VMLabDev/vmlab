---
slug: phase-asahi-gz30
kind: verification
created: 2026-12-11
card: 1953
---

# GZ30 of phase asahi GS3: GL through the Vulkan driver, measured

The verification report of row GZ30 of `GS1-GPU.md` (GU19, and GU15 for
zink). The codes are those of `GS1-GPU.md`. Codes `F1` to `F7` and `L1`
to `L4` are new and belong to this report. No Apple file is in the repo
or in CI (C1, C2). Nothing of Mesa was read or copied for this card (D3).
The work folder on helios is `b1953`.

Measured on helios on 2026-12-11, Mesa at `mesa-26.3.1` (commit
`fec8830e`) and VK-GL-CTS at `opengl-es-cts-3.2.14.1` (commit `067e8832`)
built from their pins, the branch at `b32c7ff8a` (scenes) and `56406c85b`
(versions and dEQP). The host GPU only on `renderD129` (amdgpu, PCI
`1002:13C0`, the host's RADV of Mesa 26.2.6) through RADV's ICD alone,
under `flock win3d-gpu-AMD1.lock` with `timeout 1800` a boot (C2). No Xid
and no lost device. The output kept is in `measure/gz30/logs/`.

## The result in short

- **zink runs on the Vulkan driver in the guest.** With
  `MESA_LOADER_DRIVER_OVERRIDE=zink`, Mesa's GL-on-Vulkan layer loads
  honeykrisp and states the same versions as Mesa's GL driver for the
  AGX: OpenGL ES 3.2, OpenGL 4.6 core and OpenGL 4.6 compatibility (GU19).
  A surfaceless EGL context with no surface draws (GX17): every program
  of this card renders that way, with no swapchain.
- **dEQP GLES 2: 10,088 of 10,101 through zink, 10,077 of 10,101 on the GL
  driver.** 19 cases differ: 15 fail on the GL driver only, 4 through zink
  only. 9 fail on both. Each difference is the model's (F2 to F4).
- **No draw took the probe** of GD18's rung 2: 0 of 29,672 draws through
  zink, 0 of 22,151 on the GL driver, 0 in the scenes (GU15 for zink).
- **The proof scenes.** GZ11's scene matches the reference both ways.
  GZ20's matches through zink in every pixel, and on the GL driver it
  still has GZ20's F1 (2,352 pixels off, the replayed quad), so F1 is not
  in the part both stacks share (F1). The fastest frame after the first:
  GZ11 15.1 to 16.4 ms on the GL driver, 18.4 to 20.0 ms through zink;
  GZ20 18.4 to 21.1 ms on the GL driver, 46.0 to 48.5 ms through zink
  (F5).

## What this card built

- **The switch** `VMLAB_HV_TEST_APPLE_GZ30_DRIVER=zink` (`s1_apple.rs`,
  `gz30_zink`): the seams of GZ11 and GZ20 and the dEQP GLES 2 test of
  GZ8b run their GL program with `MESA_LOADER_DRIVER_OVERRIDE=zink`. The
  scene seams then expect zink's renderer line
  (`GL_RENDERER zink ...`) and, for GZ11, a frame of any number of draws
  in place of GZ11's 4. Unset, every test is as before.
- **The version program** `gz30-version`
  (`hv/scripts/asahi-mesa/gz30-version.c`, ours), linked against EGL
  alone and built by `asahi-mesa.sh` into the userland of the stage gz11.
  On EGL's surfaceless platform it creates the highest context of OpenGL
  ES, OpenGL core and OpenGL compatibility that the driver gives from a
  fixed list and prints its strings. The seam
  `the_gl_versions_of_the_gl_driver_and_of_zink_are_stated_in_the_guest`
  runs it on both drivers in one boot.
- **The frame line** of the renderer (`vulkan.rs`, debug level) now ends
  with the count of its draws that ran a probe first:
  `..., write-back <n> us, <k> draw(s) with a probe`. It is a log field
  only; no behaviour of the model changed.
- **The measure** `measure/gz30/run.sh` (`assets`, `version`,
  `scene <gl|zink>`, `gles2 <gl|zink> <first> <last> [<per>]`) and
  `measure/gz30/table.py`, which puts the two dEQP runs side by side and
  counts the probe from vmlab-hv's frame lines.

## GU19: the versions

`logs/version-20261211-013541.txt`, one boot, both drivers:

| | GL driver | zink |
|---|---|---|
| `GL_RENDERER` | `Apple M1 (G13G B1)` | `zink Vulkan 1.4(Apple M1 (G13G B1) (MESA_HONEYKRISP))` |
| EGL | 1.5, `OpenGL OpenGL_ES` | 1.5, `OpenGL OpenGL_ES` |
| OpenGL ES | `OpenGL ES 3.2 Mesa 26.3.1`, GLSL ES 3.20 | the same |
| OpenGL core | `4.6 (Core Profile) Mesa 26.3.1`, GLSL 4.60 | the same |
| OpenGL compatibility | `4.6 (Compatibility Profile) Mesa 26.3.1`, GLSL 4.60 | the same |

So the statement of post 428 holds in the guest: GL programs run through
the Vulkan driver, and zink states as much as the GL driver does. GF42
said two items of zink's list up to OpenGL 3.3 are missing in the
driver; zink states 4.6 regardless, and nothing in this card's runs met
either item.

## dEQP GLES 2 both ways

The 10,101 cases of `dEQP-GLES2.functional.shaders` of the must-pass list
(the image of GZ8b, a pbuffer of 256 by 256 in `rgba8888d24s8ms0`, Mesa's
default compression), 51 files in 11 boots a driver: file 0 alone, then
five files a boot. Every case got a result; no case crashed and none was
`NotSupported`. The lines by case are in `logs/results-gl.txt` and
`logs/results-zink.txt`, the table in `logs/table.md`.

| Group | Cases | Pass, GL driver | Pass, zink |
|---|---|---|---|
| indexing | 568 | 560 | 556 |
| discard | 25 | 20 | 25 |
| struct | 102 | 92 | 102 |
| builtin_variable | 22 | 21 | 21 |
| the 25 other groups | 9,384 | 9,384 | 9,384 |
| **all** | 10,101 | 10,077 (99.76 %) | 10,088 (99.87 %) |

GZ8's run of Mesa as it ships passed 924. The model has gained most of
GLES 2 since; that run is not repeated here.

### Each difference and its side (GR20)

A case that fails on one stack and passes on the other runs the same
GLSL on the same host GPU through the same model; what differs is the
driver that compiled it and the streams it wrote. Both drivers are Mesa's
drivers for this GPU, conformant on the hardware (*from memory*), and
this card did not run either on an M1. So each side below is *inferred*.

| Cases | GL driver | zink | Side |
|---|---|---|---|
| `discard.basic_texture`, `dynamic_loop_texture`, `function_static_loop_texture`, `function_texture`, `static_loop_texture` (5) | Fail | Pass | the model, on what the GL driver writes (F2) |
| `struct.uniform.sampler_*` (10: `sampler`, `sampler_array`, `sampler_nested`, `sampler_in_function_arg`, `sampler_in_array_function_arg`, each vertex and fragment) | Fail | Pass | the model, on what the GL driver writes (F2) |
| `indexing.varying_array.vec4_{static,dynamic,static_loop,dynamic_loop}_write_dynamic_loop_read` (4) | Pass | Fail | the model: `iterproj` with a coefficient register named by a register is refused (F3) |

The 9 that fail on both: `indexing.tmp_array.vec4_const_write_dynamic_read`
and `..._dynamic_loop_read`, vertex and fragment (4),
`indexing.varying_array.vec4_{static,dynamic,static_loop,dynamic_loop}_write_dynamic_read`
(4), and `builtin_variable.pointcoord` (1, "Image comparison failed").
All are the model's (F4).

### vmlab-hv's lines

At warn level, with addresses as `0x_` (`table.py`; one line can stand for
many cases):

| Line | GL driver | zink |
|---|---|---|
| `iterproj: a coefficient register named by a register` | 1 | 8 |
| `the vertex shader: the main at 0x_: no entry at level 0` | 1 | 2 |
| `the fragment shader: the main at 0x_: no entry at level 0` | 1 | 2 |
| `a coefficient source 2 (a point coordinate, a primitive ID or barycentrics), which GZ9b does not bind` | 1 | 1 |
| `the kernel of the launch at 0x_: ... imgwblk: no image binding for ts2` | 2 | 0 |

### The time of a boot

The test's own time for five files (`logs/times.txt`; the wait for the
lock is not in it): 80 to 196 s on the GL driver and 82 to 203 s through
zink. zink took longer for files 1 to 15 (149, 190 and 156 s against 116,
124 and 131 s) and about the same from file 16 on. The GL boots of files
16 to 40 ran beside a `just ci::check` of this branch, so these are not a
measure of the driver. The renderer saw 15,677 fragment jobs of 22,151
draws on the GL driver and 29,597 jobs of 29,672 draws through zink.

## GU15 for zink: the probe

| Run | Draws | With a probe |
|---|---|---|
| dEQP GLES 2, GL driver | 22,151 | 0 |
| dEQP GLES 2, zink | 29,672 | 0 |
| GZ11 and GZ20 scenes, two runs both ways | every frame | 0 |

No program of these runs samples a texture at an offset the thread
computes. GR17's cost of the probe does not arise for GLES 2 through
zink. The other half of GU15, the instructions reached by zink's shaders
in the harness, was not measured here (L3). GZ30c counted it below: the
table decodes every one.

## The time of the proof scenes both ways

Two runs a driver (`logs/scene-*.txt`), the guest's time from the first
draw to `glFinish`, frames 2 to 5, and the renderer's jobs of a frame
after the first:

| Scene | GL driver | zink |
|---|---|---|
| GZ11, frames 2 to 5 | 15.1 to 22.0 ms | 18.4 to 89.1 ms (fastest 18.4, 20.0) |
| GZ11, `glReadPixels` | 0.4 to 1.8 ms | 3.1 to 20.2 ms |
| GZ11, first frame | 1.27, 1.34 s | 1.75, 1.80 s |
| GZ11, jobs a frame | a fragment job of 4 draws | a fragment job of 4 draws and a compute job of 1 launch |
| GZ20, frames 2 to 5 | 18.4 to 67.9 ms (fastest 18.4, 21.1) | 46.0 to 139.5 ms (fastest 48.5, 46.0) |
| GZ20, `glReadPixels` | 0.5 to 1.2 ms | 3.8 to 42.0 ms |
| GZ20, first frame | 1.26, 1.39 s | 2.19, 2.26 s |
| GZ20, jobs a frame | compute jobs of 1 and 8 launches, a fragment job of 3 draws | compute jobs of 6, 2, 1 and 1 launches, fragment jobs of 1 and 2 draws |
| a fragment job: render pass, write-back | 1.7 to 2.0 ms, 11.3 to 12.1 ms | 1.7 to 2.4 ms, 10.8 to 13.8 ms |

## Findings

- **F1. GZ20's F1 is not in the part both stacks share.** Through zink
  the replayed transform feedback quad is drawn and the whole picture
  matches the reference on `renderD129`; on the GL driver the same run
  still lacks that quad (2,352 pixels, as in GZ20). zink writes the frame
  as two fragment jobs and four compute jobs where the GL driver writes
  one and two, so the replay through zink reads the captured buffer in a
  later job. That points at the order within the GL driver's job, not at
  the vertex loads (GR20); the cause was not found here (L1).
- **F2. 15 texture cases fail on the GL driver only, and silently.** The
  five `discard.*_texture` cases and the ten `struct.uniform.sampler*`
  cases sample a texture in a shader that the GL driver compiles; zink
  passes all 15. vmlab-hv logs no refusal for them. GZ24's F5 found that
  the GL driver binds a sampler by its slot in a register; a sampler in a
  struct or a function argument may reach the same path (*inferred*, not
  checked) (L2).
- **F3. 4 cases fail through zink only, by a named refusal.** The
  `varying_array` cases that read the array in a dynamic loop; vmlab-hv
  refuses `iterproj` whose coefficient register is named by a register
  (8 lines through zink, 1 on the GL driver). Through zink this form is
  reached by the loop cases too. A model gap, likely the same one as the
  4 `_dynamic_read` cases that fail on both (*inferred*) (L2).
- **F4. 9 cases fail on both**: the `tmp_array` dynamic reads (4), the
  `varying_array` dynamic reads (4, F3's refusal) and `pointcoord`, which
  meets the refusal of a point coordinate as coefficient source 2 that
  GZ9b does not bind.
- **F5. zink costs a frame more jobs, and each fragment job pays the
  write-back.** GZ11's fastest frame through zink is 1.1 to 1.3 times the
  GL driver's; GZ20's 2.2 to 2.6 times, because zink's GZ20 frame is two
  fragment jobs and each pays the 11 to 14 ms write-back of RADV
  (GZ20's F3), and the compute work is four jobs in place of two.
  `glReadPixels` through zink is 3 to 20 ms against 0.4 to 1.8 ms: it
  adds a compute job and waits on it. The first frame through zink is
  0.4 to 0.5 s longer for GZ11 and 0.8 to 1.0 s for GZ20 (more
  programs to translate, *inferred*).
- **F6. zink submits about twice the fragment jobs in dEQP** (29,597
  against 15,677) for a third more draws: about one draw a job against
  1.4 on the GL driver.
- **F7. The GL driver's baseline has moved from GZ8's.** 10,077 of
  10,101 now against 924 at GZ8c. GZ8's tables are history; this
  card's `results-gl.txt` is the newer baseline.

## For GQ8

- The versions are the same both ways (GU19).
- zink passes 11 more GLES 2 cases than the GL driver; every one of the
  19 differences and of the 9 common failures is the model's (*inferred*),
  so one stack loses no case the model passes today.
- No draw needs the probe through zink (GU15), so GR17's slow path is
  not the cost.
- The cost is the job count: 1.1 to 1.3 times the fastest frame on
  GZ11's scene and 2.2 to 2.6 times on GZ20's on this host, with RADV's write-back the larger
  part (F5).
- A wrong picture of the GL driver can be checked through zink and the
  other way (F1, F2, F3), which is GR20's argument for keeping both.

## What is left

- **L1.** F1: why the GL driver's replay of the captured buffer reads
  other values on RADV, now that zink's order of jobs draws it right.
  Found and fixed by GZ30a (below).
- **L2.** The model's gaps that these runs name: F2's sampler path of the
  GL driver, F3's `iterproj` with a register-named coefficient, the
  point coordinate of F4, the `tmp_array` dynamic reads, and the two
  `no entry at level 0` and `imgwblk ... ts2` lines.
- **L3.** GU15's first half for zink: the instructions that zink's GLES 2
  shaders reach in the harness of GZ8, as GZ21 counted them for the
  Vulkan tests.
  Counted by GZ30c (below): 189,804 instructions, none refused.
- **L4.** dEQP's time by driver on a quiet host: the GL boots of files 16
  to 40 overlapped a `ci::check`.

## How to run it again

On helios as vmlab from a checkout of the branch:
`measure/gz30/run.sh assets`, then `run.sh version`,
`run.sh scene gl`, `run.sh scene zink`, `run.sh gles2 gl 0 50 5` and
`run.sh gles2 zink 0 50 5`, then `measure/gz30/table.py
<results>/gles2-gl.txt <results>/gles2-zink.txt
<assets>/deqp-gles2/root/caselists/groups.txt`. Each boot takes C2's lock
for at most 30 minutes.

## GZ30a: F1, the order within the GL driver's job (card 1975)

Measured on helios on 2026-12-11 at `946447339`, the same pins and
host GPU as above (`renderD129`, RADV of Mesa 26.2.6, under
`flock win3d-gpu-AMD1.lock`). No Xid and no lost device. Nothing of Mesa
was read or copied (D3). The work folder on helios is `b1975`.

- **The cause.** The GL driver writes GZ20's frame as one fragment job of
  three draws: the capture, whose vertex shader is the rasterization
  shader of Mesa's geometry shader path and stores the transform
  feedback to guest RAM (GZ18b), then the replay, whose vertex shader
  reads the captured buffer as its vertices, then the patch. The model
  recorded every draw of a fragment job in one Vulkan rendering with no
  barrier between draws (`vulkan.rs`). Vulkan orders no vertex stage
  store of one draw before the reads of a later draw in the same
  rendering. lavapipe runs the draws one after the other, so the replay
  saw the stores there. RADV may overlap the draws and does not make the
  stores visible, so the replay read the zeros or the last frame's
  values. zink writes the capture and the replay into different jobs,
  and the barrier between the jobs gave the order (F1).
- **The fix.** A draw after a draw whose vertex shader stores begins a
  rendering of its own (`draw::Plan::resumes_before`): the rendering
  ends, `store_barrier` makes the vertex stage's stores and the
  attachment writes visible to the vertex input, vertex shader, indirect
  and fragment stages, and a rendering that loads every attachment
  begins. The end of the job's barrier before the host reads guest RAM,
  and the suspicion of the texture cache after the job (GD14), now count
  a vertex shader's stores as they count a fragment shader's.
- **The tests.** `render_tests.rs`:
  `a_buffer_that_a_vertex_shader_captures_is_drawn_again_in_the_same_job`
  draws a triangle with Mesa's `pos2` vertex shader and a store of each
  vertex's position, then in the same job draws the captured buffer with
  `pos2` in another colour, with guest RAM imported and with GD4's copy
  fallback. On lavapipe (Arch's `vulkan-swrast` 26.3.1, in the container
  of `measure/gz6/run.sh`) it passes with the fix and without it. On
  `renderD129`, without the fix the replay is missing (`inside at (45,
  24): [255, 0, 0, 255]`, the capture's colour), with the fix it passes
  in both modes. `a_rendering_ends_after_each_draw_whose_vertex_shader_stores`
  checks the plan without a device: a new rendering after each storing
  draw and nowhere else.
- **GZ20's scene again** (`logs/gz30a-scene-gl-20261211.txt`,
  `logs/gz30a-scene-zink-20261211.txt`):

  | Scene | GL driver | zink |
  |---|---|---|
  | GZ11 | 0 off the reference | 0 off the reference |
  | GZ20 | 0 off the reference (2,352 before) | 0 off the reference |
  | GZ20, fastest frame after the first | 19.3 ms | 49.4 ms |
  | GZ20, render pass of a fragment job, frames 2 to 5 | 1.6 to 1.8 ms (one job) | 1.6 to 2.7 ms (two jobs) |

  The GL driver's frame is still one fragment job of 3 draws; the second
  rendering costs no measurable time (render pass 1.6 to 1.8 ms against
  1.7 to 2.0 ms in GZ30).
- **Not done here.** GZ20's L2 (the Fedora window against the reference)
  and L3 (`just e2e::run --only asahi`) were not run. Whether F2 of GZ20,
  the wedge of the ring in Fedora's Mesa 26.2.7, has the same cause was
  not checked.
- **Seen on the way.** On lavapipe 26.3.1
  `the_gl_drivers_ten_bit_and_compressed_window_targets_are_written_back`
  fails (its last case expects a refused fragment job, and the job runs).
  It fails the same on `next` at `9ca258718`, without this change.

To run it again: `measure/gz30/run.sh assets`, then `run.sh scene gl`
(`run.sh assets` also builds the image of dEQP, whose download was
refused with HTTP 429 in this run; this card built only the scene's
assets with the same scripts).

## GZ30c: L3, the instructions that zink's GLES 2 shaders reach (card 1978)

Measured on helios on 2026-12-10 at `3ccfeaf20`, Mesa at `mesa-26.3.1`
(`fec8830e`) and VK-GL-CTS at `opengl-es-cts-3.2.14.1` (`067e8832`), the
same pins as above, in an archlinux container given no device of the
host (LLVM 23.1.5, `measure/gz30c/logs/versions.txt`). No GPU was opened
and no software Vulkan ran (MD15). Nothing of Mesa was read or copied
(D3). The work folder on helios is `b1978`.

- **The harness** is GZ8's (`hv/scripts/agx-deqp.sh`): deqp-gles2 for the
  surfaceless platform on Mesa's noop asahi drm-shim with
  `AGX_MESA_DEBUG=shaders` and our fence preload, a pbuffer of 256 by 256.
  `measure/gz30c/shim.sh` builds one Mesa with the GL driver, zink and the
  Vulkan driver, and runs the 10,101 cases of
  `dEQP-GLES2.functional.shaders` of `gles2-main.txt` (the cases of
  GZ30's guest runs) twice: with `MESA_LOADER_DRIVER_OVERRIDE=zink` on the
  Vulkan driver's ICD, and with `asahi`, the GL driver, for the count
  beside it. `dEQP-GLES2.info.renderer` states
  `zink Vulkan 1.4(Apple M1 (G13G A0) (MESA_HONEYKRISP))` and
  `Apple M1 (G13G A0)` (`renderer.txt`). `shimrun.py` and
  `count.py` of GZ21 cut the runs into cases and the output into distinct
  parts; `decode.sh` and `decode.rs` of GZ21 put each part through the
  table of `vmlab-hv-agx` at this commit. The drm-shim executes nothing,
  so the pass rate of these runs means nothing. Each run took 19 s at 16
  processes.
- **The count** (`measure/gz30c/logs/`: `decode.txt`, `zink.json`, `gl.json`):

  | | zink | GL driver |
  |---|---|---|
  | Cases that compiled a program | 10,101 | 10,101 |
  | Shaders compiled | 18,514 (9,257 vertex, 9,257 fragment) | 27,841 (9,283 vertex, 18,558 fragment) |
  | Distinct parts | 5,195, of them 1,002 preambles | 5,096, of them 935 preambles |
  | Instructions | 189,804 | 106,673 |
  | Mnemonics | 54 | 50 |
  | Decoded and printed as Mesa prints them | 189,804 | 106,673 |
  | Printed in other words | 0 | 0 |
  | Refused | 0 | 0 |
  | Parts wholly in the table | 5,195 of 5,195 | 5,096 of 5,096 |

  **The table refuses no instruction that zink's GLES 2 shaders reach**,
  so no decoder entry is added and none is listed. zink reaches four
  mnemonics that the GL driver's programs do not: `ldcf` (33), `f_to_s16`
  (1,231), `s16_to_f` (503) and `shr` (172). Every one decodes. zink's
  programs are 1.8 times the GL driver's in instructions, 4.2 times in
  `discard` and about the same in `invariance`; `mov` is 36 % of them
  against 9.5 % (`measure/gz30c/logs/groups.md` has the parts and the
  instructions by group, each part under the first case that made it).
- **The texture forms** (`texture_instructions` of `measure/gz30c/logs/zink.json`):
  332 `smpf`, 124 with a texture and a sampler state register, 124 with a
  texture state register and a sampler by register, 84 with the texture
  from memory and a sampler by register, and 58 state stores of a
  preamble each for a texture and a sampler. The GL driver's 182 `smpf`
  all use two state registers. Of zink's shaders 197 have a texture
  handle: 157 a constant offset in the preamble and 43 an offset in the
  main part read from a uniform register that the preamble wrote (class
  C of GZ21), none an offset that the thread computes (class D). This is
  the reason that no draw took the probe above.
- **Decoding is the check D of GD5 only.** Whether each form translates
  is for the cards that own it. GZ30's guest runs passed every
  `texture_functions` case and every `struct.uniform.sampler*` case
  through zink, so the three `smpf` forms run there; the four
  `varying_array` failures of F3 are `iterproj`'s, not the decoder's.
- **L4 was not run.** helios was not quiet during this card (a load
  average of about 7 from other users' containers), so dEQP's time by
  driver in the guest was not measured again.

To run it again, on helios as vmlab with the files of `measure/gz21`
(`shimrun.py`, `count.py`, `decode.rs`, `decode.sh`), `shim.sh` and
`hv/scripts/agx-oracle/fence-shim.c` in `<src>`:
`JOBS=16 bash <src>/shim.sh <work> <src>`, then `bash <src>/decode.sh
<work> <src> <checkout>`. A `<work>/mesa` and `<work>/cts` (with its
fetched sources) at the pins are used when present.

### GZ30d: follow-up (card 1981)

Measured on helios on 2026-12-11 at `e22e9f983`, on `renderD129`
(RADV of Mesa 26.2.6, under `flock win3d-gpu-AMD1.lock`), and on lavapipe
(Arch's `vulkan-swrast` 1:26.3.1-3, in the container of
`measure/gz6/run.sh`). No Xid and no lost device. Nothing of Mesa was read
or copied (D3). The work folder on helios is `b1981`.

- **The ten-bit and compressed window targets.** The test expected the old
  behaviour. Its last case loads a compressed window target whose metadata
  holds the stale modes `0xff000000ff000000`, and it expected the refusal
  `which the model does not decode`. GZ28l (`c1e0effc4`, F10) changed
  `Target::load_meta` to load a tile that is neither plain nor solid as a
  plain tile, so the job runs. The model is right and the test was wrong.
  The case now writes a pattern into the target, loads it, and checks
  that every pixel comes back as guest RAM held it and that the metadata
  is marked uncompressed. Both tests of the pair pass on lavapipe. The
  merge bar runs no render test on lavapipe: `ci::hv-gate-gz11` runs only
  the seams of `s1_apple`, outside `ci::check`, and the render tests skip
  there. So no stage changes.
- **GZ20's seam again** (`measure/gz30/run.sh scene gl`): GZ11 and GZ20 both
  0 off the reference (48,260 pixels each).
- **F2 of GZ20 (the wedge of the ring in Fedora's Mesa 26.2.7).** GU13 was
  run again with the same steps on the pinned Fedora image: weston 15.0.1,
  `GL version: OpenGL ES 3.2 Mesa 26.2.7`, `gz20-scene --window`, and a
  screenshot through the native frame protocol. The window was compared
  with GZ20's reference (49,152 pixels, a pixel off when a channel differs
  by more than 2):

  | vmlab-hv | Window against the reference |
  |---|---|
  | `e22e9f983` (with GZ30a) | 0 off (`measure/gz30/gz30d-fedora.png`) |
  | `4fc89475b` (`next` before GZ30a) | 3,072 off: the replayed 64 by 48 quad of F1 is missing, and the ring is whole |

  The wedge did not appear in either run. So GZ30a's cause does not
  explain it: without GZ30a the ring is drawn whole. A change between GZ20
  and `4fc89475b` fixed it, or it does not happen every time. This card
  did not find which. The quad that Fedora's Mesa also lost (the first
  half of F2) is F1, and GZ30a fixes it. GZ20's L2 (the Fedora window
  against the reference) is met at `e22e9f983`.
- **N2 of #1972.** `WrittenImage::from_texture` turned a texture swizzle of
  one or zero into channel 0, a store to red. It now gives 4 (dropped)
  (`image.rs`). The test is
  `image_tests::a_loaded_textures_one_and_zero_are_dropped_from_its_stores`.

![Fedora's window of GZ20 at e22e9f983](measure/gz30/gz30d-fedora.png)

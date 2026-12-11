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

## GZ30b: the model gaps of F2 to F4 and L2 (card 1976)

Measured on helios on 2026-12-11, the same pins and host GPU as above
(`renderD129`, RADV of Mesa 26.2.6, under `flock win3d-gpu-AMD1.lock`).
No Xid and no lost device. Mesa's asahi sources at `mesa-26.3.1` were
read for facts (D3: `agx_link_varyings_vs_fs` of `agx_nir_lower_uvs.c`,
`agx_point_object_type` of `agx_state.c`); nothing was copied. The work
folder on helios is `b1976`. The 28 cases of F2 to F4 were run alone
from three case files written into the work folder's copy of the image
(`900.txt`, `901.txt`, `902.txt`), with a scratch build that logs every
program it translates; the rerun of the whole set is `run.sh gles2` as
above.

- **F2 is not the sampler path.** In the run of the 15 cases on `next`
  at `5ff723da7` (GL driver) no draw was refused and no program held a
  sampler in a register. What vmlab-hv refused were three launches of
  the GL driver's compute blit (`smpf` of `ts0`, then `imgwblk` into
  `ts2`): `imgwblk: no image binding for ts2`, the second line of L2.
  So the textures these cases sample were never written by the blit,
  and the picture was wrong with no draw refused. GZ30's guess (GZ24's
  F5) was wrong. #1972 (GZ28n, merged as `4fc89475b`) writes such a
  block into its image by address: the same 15 cases on its head
  `d352e507c` pass 15 of 15 on the GL driver, and so in the rerun
  below. No change of this card is in that path.
- **F3: modelled.** The GL driver's fragment shader of
  `varying_array.vec4_static_write_dynamic_read` reads `v[u]` with
  `iadd r0l, 1, u12.sx, lsl 2` and `iter r0l_r0h_r1l_r1h, r0l, cf0`
  (`iterproj` whose coefficient register is the number `r0l` holds:
  bit 23 of the source). An iterator whose coefficient register is named
  by a register now reads, for each of its components, the bound
  register whose number the register holds plus the component, chosen
  by `OpSelect` among every bound register the iterator can read (the
  perspective ones for `iterproj`, the linear ones and the position's z
  and w for `iter`); a number that names none reads 0, and an iterator
  with no register it can read is refused by name (`frag.rs`, `iter`).
  `ldcf` named by a register is still refused: no case of this card
  reaches it.
- **F4, the point coordinate: modelled.** Coefficient source 2 is
  `AGX_COEFFICIENT_SOURCE_POINT_COORD`, which Mesa's linker gives
  `gl_PointCoord` and a texture coordinate that `sprite_coord_enable`
  replaces. It is now a binding of `SLOT_POINT_COORD`: components 0 and
  1 are the host's `PointCoord`, 2 and 3 are 0 and 1, by `iter` and
  `iterproj` alike and by `ldcf` through its derivatives, and no input
  of the vertex stage. The GL driver writes the origin as the draw's
  object type (`Point sprite UV=01` for the upper left, `UV=10` for the
  lower left); `UV=10` takes `1 - y` (`Bindings::point_coord_lower_left`,
  from `Fragment face 2` in `draw.rs`). Sources 3 and up (a primitive
  ID, barycentrics) are still refused by name.
- **F4, `tmp_array`: fixed before this card.** The four dynamic reads
  pass on both drivers at `5ff723da7`, before any change of this card.
  The programs of that run hold `stack_store` and `stack_load`
  (scratch), which GZ28f (`489bf1ff7`) put in the decoder after GZ30's
  run at `56406c85b`; that these are the `tmp_array` programs, and that
  the two `no entry at level 0` lines of L2 were the decode of those
  ops running past the program, is *inferred*: the log does not name a
  program's case, and neither line is in any run of this card.
- **L2.** `imgwblk ... ts2` is F2's cause and #1972's fix (above). The
  two `no entry at level 0` lines are not seen again (above).

### What this card built

- `vmlab-hv-agx`, `translate/frag.rs`: the register-named coefficient
  register and `SLOT_POINT_COORD`; `exec.rs` gives `PointCoord` as
  `FragCoord`'s x and y over `POINT_SIDE` (64).
- `vmlab-hv-devices`, `draw.rs`: coefficient source 2 binds the point
  coordinate (`cf_bindings_of`), and the object type gives its origin
  (`point_coord_lower_left`), which is part of the fragment shader's key.
- Tests: `translate/frag_tests.rs` runs the GL driver's program of F3
  above and three encoded programs in the executor (every element of a
  three-element array, a read from the middle and past the end, the
  refusal, the point coordinate from both origins and as one candidate
  of a register-named read); `draw_bindings_tests.rs` checks the
  binding table with source 2 and the origin from the object type.

### The 28 cases alone

| Cases | Before (`5ff723da7`), GL | Branch (`86290e520`), GL | Branch, zink | #1972 (`d352e507c`), GL |
|---|---|---|---|---|
| F2: `discard.*_texture`, `struct.uniform.sampler*` (15) | 0 | not run | 15 | 15 |
| F3, F4: `varying_array` dynamic reads (8) | 4 | 8 | 8 | not run |
| F4: `tmp_array` dynamic reads (4) | 4 | 4 | 4 | not run |
| F4: `builtin_variable.pointcoord` (1) | 0 | 1 | 1 | not run |

The branch's runs logged no line at warn level (`logs/gz30b-cases.txt`).

### The rerun

`run.sh gles2 gl 0 50 5` and `run.sh gles2 zink 0 50 5` at `bb176275a`
(this card's changes on `next` at `e9b8e9bbb`, which holds #1972 and
#1975): every case of the 51 files got a result on both drivers, none
crashed and none failed (`logs/gz30b-results-gl.txt`,
`logs/gz30b-results-zink.txt`, `logs/gz30b-table.md`).

| | GL driver | zink |
|---|---|---|
| Pass | 10,101 of 10,101 (GZ30: 10,077) | 10,101 of 10,101 (GZ30: 10,088) |
| vmlab-hv lines at warn level | 0 | 0 |
| Draws with a probe | 0 | 0 of 29,685 |
| The test's time of a boot of five files | 64 to 186 s | 83 to 205 s |

So each of the 19 differences of GZ30 and each of its 9 common
failures is gone, and the two stacks agree on every case. The GL
driver's results file held files 0 to 4 twice, from a run of this card
that was stopped and restarted; both blocks pass every case, and the
table counts the last. Its frame lines count those files twice too, so
its draw count is not given here.

### What is left

- **L5.** `ldcf` whose coefficient register is named by a register, and
  coefficient sources 3 and up (a primitive ID, barycentrics), are
  still refused by name: no GLES 2 case reaches them.
- **L6.** The point coordinate of a draw that is not of points: Mesa's
  linker binds it only for points, and the model reads `PointCoord`
  whatever the draw.

To run the 28 cases alone again: write their names into new case files
of the image (`debugfs -w -R "write <list> caselists/900.txt" <image>`)
and give their numbers to `the_deqp_gles2_shader_cases_run_on_mesa_asahi`
(`VMLAB_HV_TEST_APPLE_GZ8B_FILES`), as `run.sh gles2` does.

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

## GZ30e: L5 and L6 of GZ30b, and review notes N1 and N2 of #1976 (card 1990)

Measured on helios on 2026-12-11, the same pins and host GPU as above
(`renderD129`, RADV of Mesa 26.2.6, under `flock win3d-gpu-AMD1.lock`).
No Xid and no lost device. Mesa's sources at `mesa-26.3.1` were read for
facts (D3: `agx_link_varyings_vs_fs` of `agx_nir_lower_uvs.c`,
`agx_encode_state` and `agx_point_object_type` of `agx_state.c`,
`translate_object_type` of `hk_cmd_draw.c`); nothing was copied. The
work folder on helios is `b1990`.

- **L5, `ldcf` named by a register: modelled.** As `iter` in GZ30b: the
  prologue computes the coefficients of every bound register it can
  (the position's w, every varying, the point coordinate, the primitive
  ID), and the instruction takes the three of the register whose number
  the register holds, by `OpSelect` among them; a number that names none
  reads 0, and an `ldcf` with no register it can read is refused by name
  (`frag.rs`, `ldcf_prologue`, `ldcf`).
- **L6, coefficient source 3: modelled.** Mesa's linker gives source 3,
  `AGX_COEFFICIENT_SOURCE_PRIMITIVE_ID`, to `VARYING_SLOT_PRIMITIVE_ID`
  when the vertex stage writes none, and the hardware generates it. It is
  now a binding of `SLOT_PRIMITIVE_ID`: the host's `PrimitiveId`, flat
  whatever its shade model, its bits read by `ldcf` as `(0, id, id)` as
  Mesa reads an integer varying; `iter` of it is refused by name. A module
  that reads it declares the `Geometry` capability, and a draw of it needs
  the host's `geometryShader` (`Interface::primitive_id`, refused by name
  on a host without it). That the AGX counts primitives as Vulkan does,
  from 0 in each draw and again in each instance, is *assumed*: no case
  of this card reads it.
- **L6, sources 4 and up: refused by name.** Source 5,
  `AGX_COEFFICIENT_SOURCE_BARYCENTRIC_COORD`, is written by no driver of
  Mesa, so no source names its components or their order, and the host
  would give it only through `VK_KHR_fragment_shader_barycentric`, which
  lavapipe lacks (GH4). It stays refused, now with that reason. Sources
  4, 6 and 7 have no name in the hardware state, and the entry is refused
  as it is read.
- **The point coordinate of a draw that is not of points: no longer
  read.** Mesa's GL driver gives a texture coordinate the point
  coordinate only in a draw of points (`sprite_coord_enable` is 0
  otherwise), GL leaves `gl_PointCoord` undefined in any other draw, and
  Vulkan leaves `PointCoord` undefined outside a point. The host
  rasterizes points only in a draw of points (its polygon mode is always
  fill). So a draw of another topology now reads `(0, 0, 0, 1)` for a
  binding of source 2 and declares no `PointCoord`; a draw of points
  reads it from the origin the object type gives
  (`translate::PointCoord`, `draw::point_coord`, part of the fragment
  shader's key). Both of Mesa's drivers write the object type and the
  primitive from one primitive (`reduced_prim` in `agx_encode_state`,
  `hk_rast_prim` in `hk_cmd_draw.c`), so a point sprite object type comes
  with a primitive of points.
- **N2: modelled.** A flat point coordinate or primitive ID names no
  provoking vertex, so it counts toward neither the first vertex nor the
  last, and a shade model of another vertex is no refusal for it
  (`cf_bindings_of`). Flat varyings of both vertices are still refused.
- **N1:** the doc comment of `POINT_SIDE` is above it again, and that of
  the built-ins above them (`exec.rs`).

### What this card built

- `vmlab-hv-agx`: `translate/frag.rs` as above; `exec.rs` gives every
  fragment invocation `PrimitiveId` 5 (`PRIMITIVE_ID`), so a read of it
  is told from a read of nothing.
- `vmlab-hv-devices`: `draw.rs` binds source 3, keeps sources 2 and 3 out
  of the provoking vertex and keys the point coordinate on the topology;
  `vulkan.rs` enables `geometryShader` where the host has it.
- Tests: `translate/frag_tests.rs` runs `ldcf` by a register against
  `ldcf` by number for every bound register of a flat, a linear and a
  perspective binding, and past them, the refusal, the primitive ID by
  number and by register with both shade models and the refusal of
  `iter` of it, and the point coordinate of a draw that is not of points
  by `iter` and `ldcf`; `draw_bindings_tests.rs` checks source 3, the
  refusals of sources 4 to 7, N2, and the point coordinate by topology
  and object type.

### The rerun

`run.sh gles2 gl 0 50 5` and `run.sh gles2 zink 0 50 5` at `71f1893a3`
(this card's code on `next` at `c13322884`): every case of the 51 files
got a result on both drivers, none crashed and none failed
(`logs/gz30e-results-gl.txt`, `logs/gz30e-results-zink.txt`,
`logs/gz30e-table.md`).

| | GL driver | zink |
|---|---|---|
| Pass | 10,101 of 10,101 (GZ30b: 10,101) | 10,101 of 10,101 (GZ30b: 10,101) |
| vmlab-hv lines at warn or error level | 0 | 0 |
| Draws with a probe | 0 of 22,169 | 0 of 29,685 |

So no case changed: no GLES 2 shader case reaches `ldcf` by a register,
the primitive ID or barycentrics, and the point-coordinate cases are draws
of points (`builtin_variable.pointcoord` passes both ways). The GL
driver's draw count is its own: GZ30b's counted files 0 to 4 twice. The
time of a boot is not given: the GPU lock was shared with another card's
runs throughout, so each boot of five files took 95 to 1,305 s, most of
it waiting for the lock.

### What is left

- Barycentrics (coefficient source 5), above: refused until a driver
  writes it and the host has `VK_KHR_fragment_shader_barycentric`.
- The primitive ID's numbering across instances is assumed, above.

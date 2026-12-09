---
slug: phase-asahi-gz19
kind: verification
created: 2026-12-09
card: 1804
---

# GZ19 of phase asahi GS2: geometry shaders and tessellation

The verification report of row GZ19 of `GS1-GPU.md` (GP-h step 3: the
chains of GF27 and GF29 with a program's own shaders, and what they show to
be missing). The codes are those of `GS1-GPU.md`. Codes `F1` to `F6` are new
and belong to this report. Mesa at `mesa-26.3.1` (commit `fec8830e`) was
read for facts (D3): `gallium/drivers/asahi/agx_blit.c`
(`asahi_compute_blit`), `asahi/lib/agx_usc.h` (`agx_usc_shared`) and
`asahi/compiler/agx_compile.c`. Nothing of Mesa was copied. No Apple file is
in the repo or in CI (C1, C2).

Measured on helios on 2026-12-09 in the work folder
`/home/vmlab/src/stc/b1804`, on RADV `renderD129` (C2,
`flock win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone) with guest
RAM imported as a udmabuf. The assets were built from their pins in that
folder (`measure/gz19/run.sh assets`).

## What this card built

- **The program** (`hv/scripts/asahi-mesa/gz19-gst.c`, ours, built into the
  P7 tree by `asahi-mesa.sh`). A GLES 3.2 context on the surfaceless
  platform and two scenes of 64 by 64 in an RGBA8 renderbuffer. `gs`: six
  points, each of its own flat colour, that a geometry shader turns into
  quads (a strip of four vertices), the half size 4 or 6 pixels by the
  parity of `gl_PrimitiveIDIn`, the top corners darker than the bottom
  ones. `tess`: one patch of four control points in the quads domain at
  fixed levels (outer 2, 4, 2, 4, inner 4, 2, equal spacing), bent by the
  evaluation shader into a half ring of radius 12 to 28 pixels whose outer
  arc is four chords; its colour depends on the radius only, so either
  diagonal of a cell gives the same picture. Each scene is drawn three
  times, each timed from the draw to the return of `glFinish` (GU12); every
  frame must read back the same as the first, and the last picture is
  printed as rows of hex RGB. With `--reference <dir>` the same program
  writes `gs.ppm` and `tess.ppm`.
- **The reference** (`hv/scripts/asahi-gz19-reference.sh`): the same source
  built for the host and run on Mesa's llvmpipe (Mesa 25.2.8, LLVM 20.1.2)
  in an Ubuntu 24.04 container with no device of the host. The script
  refuses a run whose `GL_RENDERER` is not llvmpipe. The pictures have 624
  and 904 drawn pixels: six quads of 8 and 12 pixels a side, and the area of
  the half ring of four chords.
- **The seam test**
  `a_geometry_shader_and_a_tessellated_patch_on_mesa_asahi_match_the_pictures_of_llvmpipe`
  (`s1_apple.rs`). It boots the stage gz22 with the image of the GLES 3.1
  tests as the ANS2's disk, runs `gz19-gst` with
  `ASAHI_MESA_DEBUG=nocompress` (as GZ18b), reads both pictures from the
  serial log and compares each with the reference as GZ11 does (GX5: each
  channel within 4, a pixel off by more only on an edge of the reference,
  those at most 2 %). It also asserts every frame line, the exit status and
  no complaint of vmlab-hv. A unit test checks how the rows are read
  (`the_rows_of_a_gz19_picture_are_read_top_row_first_in_the_order_of_rgb_at`).
- **The fix the chain showed to be missing** (F1): the model read at most
  0x1000 bytes of a program's code (`background::MAX_CODE`). A program is
  now read to the end of its page and then a page more each time its `stop`
  is not found, up to 64 KiB (`background::read_parsed`). Test:
  `a_kernel_longer_than_a_page_is_read_to_its_stop_across_pages`.
- **The baseline test**
  `the_deqp_gles31_geometry_and_tessellation_cases_run_on_mesa_asahi_in_the_guest`
  on GZ15b's body (`gles_deqp_baseline`), the cases of
  `VMLAB_HV_TEST_APPLE_GZ19_CASES`, else both groups.
- **The runner takes the must-pass configuration** (F2):
  `run-gles31.sh` passes `GZ15B_CONFIG` as `--deqp-gl-config-name` and
  `GZ15B_SIZE` as the pbuffer's width and height. `gles_deqp_baseline`
  sets them from `VMLAB_HV_TEST_APPLE_DEQP_CONFIG` and
  `VMLAB_HV_TEST_APPLE_DEQP_SIZE`. Unset, the runner behaves as before, so
  GZ15b and GZ18b are unchanged. `measure/gz19/run.sh` sets
  `rgba8888d24s8ms0` and 256.
- **The measure script** `measure/gz19/run.sh` and the recipe `just
  asahi-gz19`.

## The seam

At `5efec9a28` (`measure/gz19/logs/seam.txt`):

```
gz19-gst: GL_RENDERER Apple M1 (G13G B1)
gz19-gst: GL_VERSION OpenGL ES 3.2 Mesa 26.3.1 (git-fec8830e9c)
gz19-gst: gs frame 1: 1216237 us from the draw to glFinish, 624 pixels drawn, 0 differ from frame 1
gz19-gst: gs frame 2: 8972 us from the draw to glFinish, 624 pixels drawn, 0 differ from frame 1
gz19-gst: gs frame 3: 3967 us from the draw to glFinish, 624 pixels drawn, 0 differ from frame 1
gz19-gst: tess frame 1: 474670 us from the draw to glFinish, 904 pixels drawn, 0 differ from frame 1
gz19-gst: tess frame 2: 12092 us from the draw to glFinish, 904 pixels drawn, 0 differ from frame 1
gz19-gst: tess frame 3: 11517 us from the draw to glFinish, 904 pixels drawn, 0 differ from frame 1
gz19-gst: every frame of each scene is the same and drawn
GZ19 gs: 3844 pixels compared, 0 off the reference on its edges, 0 elsewhere
GZ19 tess: 3844 pixels compared, 0 off the reference on its edges, 0 elsewhere
test result: ok. 1 passed; 0 failed
```

vmlab-hv logged no warning. The seam passes: both pictures are the same as
llvmpipe's in every pixel, the edges included.

The first run, at `59069895e`, passed the `gs` scene and failed `tess`
(1,196 pixels off): the kernel of the third launch was refused with `main:
offset 0xffc: the code ends inside an instruction`, and the indirect draw
after it read a count of 4,294,395,424 indices. That is F1.

## What the chains are on the model

- **The geometry shader** is one compute launch and then a direct draw of 4
  vertices and 6 instances in the VDM stream: Mesa runs this shader, whose
  output is a fixed strip of four vertices, by instancing, one instance a
  point, and writes no index buffer into the heap. The chain of GF27 in
  full (count, prefix sum, indirect indexed draw) is not what this program
  makes.
- **Tessellation** is one compute job of 5 launches (the chain of GF29)
  and then an indirect indexed draw of 48 32-bit indices from the heap,
  without restart: 16 triangles, the 4 by 2 cells of the levels.

## GU12: the draws

Frames 2 and 3 of the seam, per draw (`logs/seam.txt`):

| Part | gs | tess |
|---|---|---|
| the compute job: launches | 1 | 5 |
| the compute job: translation | 134 to 166 us | 6,190 to 6,352 us |
| the compute job: dispatch and wait | 432 to 437 us | 1,390 to 1,610 us |
| the draw's frame: translation | 304 to 332 us | 368 to 392 us |
| the draw's frame: render pass | 374 to 423 us | 571 to 587 us |
| the draw's frame: write-back | 917 to 975 us | 970 to 1,047 us |
| the program, draw to `glFinish` | 4.0 to 9.0 ms | 11.5 to 12.1 ms |

The first frame of each includes the compilation of the shaders (1.2 s and
0.47 s in the program). The tessellation chain's translation, 6.2 ms a
job, is the largest part of its frame: the five kernels, the tessellator
among them, are translated again for every job (F3).

## The baselines

The must-pass list `gles31-main`, with `ASAHI_MESA_DEBUG=nocompress`, the
EGL config `rgba8888d24s8ms0` and a pbuffer of 256 by 256, in one machine,
one start of `deqp-gles31` a case (`measure/gz19/logs/baseline.txt.gz`:
the `@R` line of every case that did not pass, the `@C` counts of every
case, and each warning and channel error of vmlab-hv by case, one line for
each kind). In the two groups **357 of 613 cases pass (58.2%)**.

### geometry_shading (207 cases, at `67884c819`)

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| basic | 15 | 0 | 14 | 1 |
| input | 23 | 6 | 17 | 0 |
| conversion | 6 | 0 | 6 | 0 |
| emit | 23 | 15 | 8 | 0 |
| varying | 5 | 0 | 5 | 0 |
| layered | 24 | 0 | 24 | 0 |
| instanced | 26 | 0 | 26 | 0 |
| negative | 44 | 44 | 0 | 0 |
| query | 29 | 29 | 0 | 0 |
| vertex_transform_feedback | 12 | 12 | 0 | 0 |
| **all** | 207 | 106 | 100 | 1 |

The pass rate is **106 of 207 (51.2%)**. Every failure is dEQP's `Image
comparison failed` or `Detected invalid layer content`, and **every failing
case has a refusal of vmlab-hv** (`measure/gz19/logs/baseline.txt.gz`):

| Refusal in the case | Fail | Pass |
|---|---|---|
| the compute blit (F4) only | 66 | 21 |
| the compute blit and a layered render pass (GZ26b) | 24 | 0 |
| those and a multisampled array texture in a fragment shader | 8 | 0 |
| the compute blit and a derivative in a kernel (`smpf`) | 2 | 0 |
| none | 0 | 85 |

### tessellation (406 cases, at `2072d58e2`)

Run in four parts, each one hold of the lock, on the assets of the
geometry run (`GZ19_ASSETS=keep`): the `invariance` cases take up to 30 s
each, and the group in one hold would pass the 30 minutes of C2.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| winding | 4 | 0 | 4 |
| shader_input_output | 16 | 0 | 16 |
| misc_draw | 15 | 0 | 15 |
| common_edge | 12 | 0 | 12 |
| fractional_spacing | 2 | 2 | 0 |
| primitive_discard | 36 | 0 | 36 |
| tesscoord | 9 | 9 | 0 |
| invariance | 192 | 192 | 0 |
| user_defined_io | 83 | 11 | 72 |
| state_query | 37 | 37 | 0 |
| **all** | 406 | 251 | 155 |

The pass rate is **251 of 406 (61.8%)**. Every failure is dEQP's `Image
comparison failed` (95) or `Image verification failed` (60), and **every
failing case has the refusal of the compute blit (F4)**, and no other. No
passing case has a refusal. The cases that read their results through
transform feedback and not through a picture pass in full: all 192
`invariance` cases (the tessellator's vertices and primitives compared
across levels, spacings and windings), `tesscoord` and
`fractional_spacing`. So the chain of GF29 tessellates right in every case
dEQP checks without a picture.

## Findings

- **F1. A program's code was read to at most 0x1000 bytes.** The
  tessellator kernels of libagx are longer, so the third launch of the
  tessellation chain was refused at offset 0xffc and the draw after it read
  garbage counts. Fixed (`5efec9a28`): the code is read page by page to its
  `stop`, up to 64 KiB.
- **F2. The runner's 64 by 64 pbuffer of dEQP's default config is not the
  must-pass configuration.** With it, 89 of the 207 geometry cases fail in
  dEQP's reference context (`Can't map pixel format to texture format at
  sglrReferenceContext.cpp:203`) before they draw (at `5efec9a28`), and
  with the config but 64 by 64, 71 of the first 78 cases are
  `NotSupported` (`Render target size must be at least 256x256`; that run
  was stopped there). The runner now takes both, and GZ19 runs as the
  must-pass lists do.
- **F3. The tessellation chain's five kernels are translated for every
  job** (6.2 ms of its 11.5 ms frame). A cache of translated kernels by
  code address and bindings would remove it. Not done here (not a
  correctness item).
- **F4. The compute blit is the one refusal under every failing case.**
  It is the kernel that GZ18b's F4 could not place: Mesa's GL driver blits
  with a compute kernel (`asahi_compute_blit` in `agx_blit.c`) whose
  threads fetch a texel of the source, store it into the imageblock with
  explicit coordinates (`store_local_pixel_agx`), wait at a barrier, and
  then thread 0 writes the 32 by 32 block to the destination image through
  its PBE descriptor (`image_store_block_agx`). Its USC Shared word has the
  32 by 32 layout because the imageblock stride is set
  (`agx_usc_shared`), which `compute::local_bytes` refuses by name. dEQP
  reaches it in every case that draws; `gz19-gst` reads back a
  renderbuffer and does not. Modelling it needs, in a kernel, an
  imageblock in local memory, `st_tile` with explicit coordinates, and a
  block image store.
- **F5. The rest is already carded.** The layered cases also need a
  layered render pass (GZ26b), 8 of them a multisampled array texture in a
  fragment shader, and 2 a derivative in a kernel.
- **F6. No failure of the geometry or tessellation chains themselves was
  seen** once F1 was fixed: every case that fails, 255 of 613 in the two
  groups, also has one of the refusals of F4 and F5; the seam's pictures
  are exact; and every case that dEQP checks by transform feedback passes
  (the 192 `invariance` cases, `tesscoord`, `fractional_spacing` and the 12
  `vertex_transform_feedback` cases of the geometry group).

## What is left

The seam passes on renderD129 under the lock, and both baselines are
recorded with each failure sorted by its refusal. What the baselines show as
missing, for the next cards:

- the compute blit of F4 (an imageblock kernel: `st_tile` with explicit
  coordinates and a block image store in a kernel), which every failing
  dEQP case of both groups reaches; it should come first, since until it is
  modelled the baselines cannot show a fault of the chains;
- the layered render passes (GZ26b) and the multisampled array texture of
  F5;
- the cache of translated kernels of F3, for GU12.

## Recipe

On helios as vmlab, in a checkout of the branch:

```sh
hv/docs/plans/phase-asahi/measure/gz19/run.sh assets   # build the assets in b1804
hv/docs/plans/phase-asahi/measure/gz19/run.sh seam     # the seam
GZ19_OUT=$PWD/gs.txt hv/docs/plans/phase-asahi/measure/gz19/run.sh \
  dEQP-GLES31.functional.geometry_shading.
GZ19_OUT=$PWD/tess.txt hv/docs/plans/phase-asahi/measure/gz19/run.sh \
  dEQP-GLES31.functional.tessellation.
```

or `just asahi-gz19 dir=<dir> out=<file>` from `hv/`, which sets the same
configuration.

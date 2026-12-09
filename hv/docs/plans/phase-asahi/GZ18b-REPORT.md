---
slug: phase-asahi-gz18b
kind: verification
created: 2026-12-09
card: 1860
---

# GZ18b of phase asahi GS2: the transform feedback chain and its seam

The verification report of S2 of `GZ18-REPORT.md` (GP-h step 2 of
`GS1-GPU.md`, GD15) and of reviewer note F1 of #1803. The codes are those
of `GS1-GPU.md`. Codes `F1` to `F6` are new and belong to this report.
Mesa at `mesa-26.3.1` (commit `fec8830e`) was read for facts (D3):
`gallium/drivers/asahi/agx_state.c` (`agx_launch_gs_prerast`,
`agx_needs_passthrough_gs`) and `asahi/lib/agx_nir_lower_gs.c`
(`create_gs_rast_shader`, `load_uvs_index_agx`). Nothing of Mesa was
copied. Mesa's kernels of the chain were checked against references by
GZ17b and GZ17c and were not changed here. No Apple file is in the repo or
in CI (C1, C2).

Measured on helios on 2026-12-09 in the work folder
`/home/vmlab/src/stc/b1860`, on RADV `renderD129` (C2,
`flock win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone) with guest
RAM imported as a udmabuf. The assets were built from their pins in that
folder (`measure/gz18b/run.sh assets`).

## What this card built

- **A vertex shader that stores** (`translate/vertex.rs`, `draw.rs`,
  `vulkan.rs`; F1). A `store` by address in a vertex program is the same
  write through the address table of the draw's push constants as in a
  kernel. The vertex stage may run a vertex more than once, and those
  stores write the same value at the same address. A draw whose vertex
  shader stores needs `vertexPipelineStoresAndAtomics` on the host, which
  the renderer asks for.
- **`st_var` with its UVS index in a register** (`translate/vertex.rs`,
  F2). Every output of the draw's UVS (`Bindings::uvs_outputs`, the size
  of the UVS in the VDM state) takes the value when the index is its own
  and keeps what it holds otherwise. An index past them writes nothing.
  Every `Bindings` names its UVS size (0 when it is not known, and then a
  register index has no output to write).
- **The vertex and instance numbers after the preamble** (F3). The
  translator writes `r5` and `r6` after the vertex preamble runs, not
  before it.
- **The parts of a job in the log, for GU12** (`compute.rs`, `draw.rs`).
  At `debug` vmlab-hv logs each compute job with its launches, translation
  and dispatch time, each frame with its draws and parts, the indices of
  each indirect draw that a kernel wrote and the program of a vertex
  shader that stores. The seam's run sets that level for the GPU model.
- **The program** (`hv/scripts/asahi-mesa/gz18-xfb.c`, ours, built into
  the P7 tree by `asahi-mesa.sh`). A GLES 3.0 context on the surfaceless
  platform. One transform feedback in `GL_TRIANGLES` mode, inside one
  `GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN` query, holds two draws: one
  triangle, and then two from the fourth vertex. The vertex shader
  captures, interleaved, its `gl_Position` (exact in binary) and a flat
  `uint` from `gl_VertexID`. Each of five frames reads back the 80 words of
  the buffer (9 vertices of 5 words, the words after them the fill
  pattern), the query (3) and every pixel of the 64 by 64 picture of the
  same draws away from an edge (GX5), and is timed from the first draw to
  the return of `glFinish` (GU12).
- **The seam test**
  `a_gles_transform_feedback_on_mesa_asahi_reads_back_its_buffer_query_and_picture_exact`
  (`s1_apple.rs`). It boots the stage gz22 with the image of the GLES 3
  tests as the ANS2's disk, runs `gz18-xfb` with
  `ASAHI_MESA_DEBUG=nocompress` (as GZ16d: `glReadPixels` of a compressed
  target runs a kernel that samples), asserts every frame's line, the exit
  status and no complaint of vmlab-hv, and prints vmlab-hv's GPU lines.
- **The dEQP GLES 3 image** (`hv/scripts/asahi-deqp-gles31.sh <dir>
  gles3`): `deqp-gles3` of the same CTS pin, with the must-pass list
  `gles3-main` and the runner of GZ15b, which runs the module whose folder
  the image holds.
- **The baseline test**
  `the_deqp_gles3_transform_feedback_cases_run_on_mesa_asahi_in_the_guest`.
  It shares GZ15b's body (`gles_deqp_baseline`): every case of
  `VMLAB_HV_TEST_APPLE_GZ18B_CASES` (else
  `dEQP-GLES3.functional.transform_feedback.`), one start of the program a
  case, each GPU line of vmlab-hv kept with its case. The guest's
  `ASAHI_MESA_DEBUG` is `VMLAB_HV_TEST_APPLE_GZ18B_DEBUG`, which
  `measure/gz18b/run.sh` and `just asahi-gz18b` set to `nocompress`.
- **The measure scripts** (`measure/gz18b/run.sh`) and the recipe `just
  asahi-gz18b`. `measure/gz16d/table.py` takes the case group as a second
  argument.

## The seam

At `ba53c3348` (`measure/gz18b/logs/seam.txt`):

```
gz18-xfb: GL_RENDERER Apple M1 (G13G B1)
gz18-xfb: GL_VERSION OpenGL ES 3.2 Mesa 26.3.1 (git-fec8830e9c)
gz18-xfb: frame 1: 287841 us from the first draw to glFinish
gz18-xfb: frame 1: 3 primitives written, 0 of 80 words are wrong, 0 of 3568 pixels are wrong
gz18-xfb: frame 2: 9312 us from the first draw to glFinish
...
gz18-xfb: frame 5: 7595 us from the first draw to glFinish
gz18-xfb: frame 5: 3 primitives written, 0 of 80 words are wrong, 0 of 3568 pixels are wrong
gz18-xfb: the buffer, the query and the picture are exact
gz18-xfb: done
gz18-xfb exit 0
test result: ok. 1 passed; 0 failed
```

vmlab-hv logged no warning. The seam passes: the buffer, the query and the
picture are exact in every frame.

## GU12: the draw with transform feedback

Each draw of the program is, in vmlab-hv, one compute job of 3 launches in
the render batch, then a frame of one indirect indexed draw with 32-bit
indices and restart (4 indices for the first draw, 8 for the second: one
triangle, then two, each ended by `0xffffffff`). Each frame of the program
also has a frame of no draws, its clear. Frames 2 to 5 of the seam, per
draw (`logs/seam.txt`):

| Part | Time |
|---|---|
| the compute job: translation | 399 to 492 us |
| the compute job: dispatch and wait | 277 to 539 us |
| the draw's frame: translation | 653 to 718 us |
| the draw's frame: render pass | 360 to 418 us |
| the draw's frame: write-back | 944 to 1046 us |
| the program's frame, first draw to `glFinish` (two draws) | 7.6 to 9.3 ms |

Frame 1 takes 288 ms in the program, the compilation of Mesa's shaders
included. In vmlab-hv its first compute job waits 1405 us, its first draw's
render pass takes 1285 us, and the first clear's render pass 1.13 s (the
host pipelines built). After that a draw with transform feedback costs
about 2.7 ms in vmlab-hv, of which the chain's dispatch is under 0.6 ms;
translation and write-back, run again for every job, take the rest.

## The baseline

`dEQP-GLES3.functional.transform_feedback.` of the must-pass list
`gles3-main`: 1320 cases at `ba53c3348` with
`ASAHI_MESA_DEBUG=nocompress`, run in one machine, one start of
`deqp-gles3` a case, in about 16 minutes. Every case got a result, none
crashed (`measure/gz18b/logs/baseline.txt.gz`: the `@R` line of every case
that did not pass with dEQP's message, and the `@C` counts of every case).

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| position | 6 | 6 | 0 | 0 |
| point_size | 6 | 6 | 0 | 0 |
| basic_types | 378 | 81 | 297 | 0 |
| array | 378 | 0 | 378 | 0 |
| array_element | 378 | 54 | 216 | 108 |
| interpolation | 54 | 0 | 54 | 0 |
| random | 60 | 5 | 55 | 0 |
| random_full_array_capture | 60 | 5 | 55 | 0 |
| **all** | 1320 | 157 | 1055 | 108 |

The pass rate is **157 of 1320 (11.9%)**, 157 of the 1212 cases that the
driver supports. Every failure is dEQP's `Result comparison failed`: a
wrong captured value or a wrong picture, not a refusal that stops the run.
The 108 `NotSupported` cases are the `array_element` cases of `mat3`,
`mat3x2`, `mat3x4`, `mat4`, `mat4x2` and `mat4x3`, which exceed the
driver's limit on transform feedback components
(`Implementation limits execeeded`, at es3fTransformFeedbackTests.cpp:1035).

By mode and primitive, in `basic_types` and `array_element`:

| Subgroup | basic_types pass | array_element pass |
|---|---|---|
| separate (points, lines, triangles) | 0 of 63 each | 0 of 45 each (18 NotSupported) |
| interleaved (points, lines, triangles) | 27 of 63 each | 18 of 45 each (18 NotSupported) |

The interleaved passes are the scalar and the two- and three-component
types (`float`, `vec2`, `vec3`, `int`, `ivec2`, `ivec3`, `uint`, `uvec2`,
`uvec3`; in `array_element` the scalar and two-component ones). Every
`vec4`, matrix, array and interpolation case fails, and every separate case
but `position` and `point_size`.

The renderer refused one kind of launch, in 1212 cases, the passing ones
included: `the kernel of the launch at ...: a USC Shared word of layout
0x2f, not the Vertex/compute of a kernel` (14815 times in the run). Layout
0x2f is the 32x32 imageblock layout. `gz18-xfb` makes no such launch.

## Findings

- **F1. In Mesa 26.3.1 the transform feedback is written by the
  rasterization shader, not by a kernel.** GF27 says the geometry kernel
  writes the transform feedback data. In the pin the driver's pass-through
  geometry shader writes it from the vertex shader of the indirect draw
  that Mesa makes from the geometry shader (`create_gs_rast_shader`), a
  hardware vertex shader in the VDM stream. So the renderer needs a vertex
  shader that stores, and the host's `vertexPipelineStoresAndAtomics`. The
  compute job before the draw is 3 launches, not the chain of GF27 in full.
- **F2. That shader is not linked with its fragment shader**, so its
  `st_var` takes the UVS index from a register (`load_uvs_index_agx`). The
  translation is a select over every output of the draw's UVS size.
- **F3. The preamble clobbered the vertex number.** Mesa's preambles use
  `r5` and `r6` as temporaries. On the chip a preamble runs once for the
  draw with registers of its own, so the main program still starts with
  the vertex and instance numbers there. The translator ran the preamble
  with the main program's registers and wrote the numbers before it, so the
  rasterization shader read the preamble's values as its vertex and
  instance numbers and the captured words were wrong. With the numbers
  written after the preamble the words are exact (`fcf9055b5`).

- **F4. Every dEQP case makes a kernel with an imageblock layout**, which
  `compute.rs` refuses by name (`local_bytes`). It is refused in the
  passing cases too, so it is not what makes the 1055 cases fail, and the
  first-refusal column of `measure/gz16d/table.py` names it for every case
  (the table is not committed for that reason). Which of the driver's
  launches it is was not determined: `gz18-xfb`, which draws through the
  same chain into a 64 by 64 target as dEQP's pbuffer is, makes none.
- **F5. A separate capture of more than the position is wrong.** In
  `GL_SEPARATE_ATTRIBS` mode each varying goes to its own buffer. Only the
  cases with one captured varying (`position`, `point_size`) pass; every
  case with a second buffer fails. The binding of the second and later
  transform feedback buffers, or their offsets across draws, is the
  likely place (an inference from the pattern, not measured).
- **F6. An interleaved capture is right up to three components of a user
  varying beside the position, and wrong from four.** `vec3` passes and
  `vec4` and every matrix fail, in all three primitive types, and in
  `array_element` only the scalar and two-component types pass. So the
  translator's `st_var` with a register index, or the size of the UVS it
  selects over (F2), covers too few outputs once a vertex has more
  varying words (an inference from the pattern, not measured).

## What is left

The seam passes on renderD129 under the lock, and the baseline is recorded
with each failure named by its pattern. What the baseline shows as
missing, for the next card of the row:

- the second and later buffers of a separate capture (F5);
- a capture of four or more components of a user varying (F6), which also
  covers the `array`, `interpolation` and most `random` cases;
- the kernel with an imageblock layout that every dEQP case launches (F4),
  and which of the driver's launches it is.

## Recipe

On helios as vmlab, in a checkout of the branch:

```sh
hv/docs/plans/phase-asahi/measure/gz18b/run.sh assets   # build the assets in b1860
hv/docs/plans/phase-asahi/measure/gz18b/run.sh xfb      # the seam
GZ18B_OUT=$PWD/baseline.txt hv/docs/plans/phase-asahi/measure/gz18b/run.sh \
  dEQP-GLES3.functional.transform_feedback.
python3 hv/docs/plans/phase-asahi/measure/gz16d/table.py baseline.txt \
  dEQP-GLES3.functional.transform_feedback.
```

or `just asahi-gz18b dir=<dir> out=<file>` from `hv/`.

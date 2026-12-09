---
slug: phase-asahi-gz18c
kind: verification
created: 2026-12-09
card: 1886
---

# GZ18c of phase asahi GS2: the rest of transform feedback

The verification report of card #1886: findings F4, F5 and F6 of
`GZ18b-REPORT.md` and reviewer notes N2 and N4 of #1860. The codes are
those of `GS1-GPU.md` and of `GZ18b-REPORT.md`. Codes `M1` to `M4` are new
and belong to this report. Mesa at `mesa-26.3.1` (commit `fec8830e`) was
read for facts (D3): `asahi/lib/agx_usc.h` (`agx_usc_shared`),
`gallium/drivers/asahi/agx_blit.c` (`asahi_blit_compute_shader`,
`asahi_compute_blit`) and `poly/nir/poly_nir_lower_gs.c`. dEQP's
`es3fTransformFeedbackTests.cpp` at the CTS pin was read for what a case
captures and compares. Nothing of either was copied. No Apple file is in the
repo or in CI (C1, C2).

Measured on helios on 2026-12-10 in the work folder
`/home/vmlab/src/stc/b1886`, on RADV `renderD129` (C2,
`flock win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone) with guest
RAM imported as a udmabuf. The assets were built from their pins in that
folder (`measure/gz18b/run.sh assets` with `GZ18B_DIR`).

## The measurements

- **M1. The second buffer and four components capture right.**
  `gz18-xfb` got two modes: `separate` (gl_Position into buffer 0, the
  value into buffer 1, `GL_SEPARATE_ATTRIBS`) and `wide` (gl_Position, a
  vec4 user varying and the value interleaved, 9 words a vertex). Before
  any change of the renderer (`252d7e2ad`), every word of both modes was
  exact in all five frames. So F5 and F6 as GZ18b guessed them, the second
  buffer and the fourth component, are not what fails.
- **M2. The dEQP cases fail on the picture, not on the buffer.** The
  guest's runner now prints the error messages of dEQP's log of a case
  (`@Q` lines, `run-gles31.sh`). The failing cases print `ERROR: Rendering
  result comparison between TF enabled and TF disabled failed!`
  (`measure/gz18c/logs/cases.txt`): dEQP draws the same primitives with
  and without transform feedback, reads both pictures back and compares
  them. The captured values passed dEQP's own check. A basic case captures
  two varyings, `v_varA` and `v_varB` (`BasicTypeCase`), so separate mode
  always has a second buffer and a `vec4` case has 8 words a vertex: the
  pattern GZ18b read was a pattern of which pictures differ.
- **M3. The picture is read back by the kernel of F4.** With the GPU model
  at `debug`, the refused kernel is now logged with its program. It is
  Mesa's compute blit (`asahi_blit_compute_shader`): each thread samples
  the source at its place (`smpf`, implicit level), writes the texel into
  the block at its place in the group (`st_tile` with explicit
  coordinates, u8norm), the group meets at a barrier, and thread (0, 0)
  writes the 32 by 32 block into the image of slot 2 (`imgwblk` with
  explicit coordinates). Its `USC Shared` word has the 32x32 imageblock
  layout (`0x2f`, `agx_usc_shared` with an imageblock stride). The GL
  driver runs it when `glReadPixels` reads the render target, so with it
  refused a read-back held what the image held before. A case passed when
  its two pictures were equally stale.
- **M4. With the blit translated, every supported case passes.** See the
  baseline below.

## What this card built

- **The imageblock of a kernel** (`vmlab-hv-agx`, `translate/block.rs`).
  A kernel whose `USC Shared` word has the 32x32 layout has a block: work
  group memory of the host, a four-component texel of the class of the
  tile format for each thread of the group, in rows. `st_tile` with
  explicit coordinates writes the texel at its coordinate. `imgwblk` with
  explicit coordinates is a loop in the thread that runs it over the
  block, each texel written into the storage image of the PBE slot at the
  coordinate plus its place, and none past the extent of the image's view
  (`Bindings::imageblock`, `Imageblock::extents`): the host's storage image
  takes no write outside it.
- **The blit's sample.** Mesa's blit samples a view of the one level it
  copies (`asahi_compute_blit` sets the view's first and last level to the
  source level), so in a kernel with an imageblock an `smpf` at an implicit
  level with no bias reads level 0 of the view. Any other implicit level
  outside a fragment program is still refused by name. A kernel no longer
  takes quad derivatives ahead of such a sample (`flow.rs`): outside a
  fragment program the sample refuses or reads level 0 itself.
- **The device side** (`vmlab-hv-devices`, `apple/agx/compute.rs`). The
  32x32 layout is taken (`target::SHARED_LAYOUT_32X32`); any other
  imageblock layout is refused by name as before. The slot of an `imgwblk`
  is a written image of the launch, and its view's extent goes into the
  bindings. The block counts against the device's work group memory, 16
  bytes a thread. A refused kernel's program is logged at `debug`.
- **The seam** `a_gles_transform_feedback_on_mesa_asahi_reads_back_its_buffer_query_and_picture_exact`
  runs `gz18-xfb`, `gz18-xfb separate` and `gz18-xfb wide` in one machine.
- **The tables** (N2): `measure/gz16d/table.py` adds dEQP's first error
  of each case when the results hold `@Q` lines. The per-case tables are
  `measure/gz18c/table-before.md` (GZ18b's committed results at
  `ba53c3348`) and `measure/gz18c/table-after.md` (this card's,
  `measure/gz18c/baseline-after.txt.gz`). GZ18b's committed results kept
  no `@H` lines, so the before table names no refusal, though F4's was in
  every case.

## The tests

- F4: `the_compute_blit_writes_each_block_into_the_image_inside_its_extent`
  (`translate/block_tests.rs`) translates the main part of the blit as the
  guest's Mesa wrote it, runs it on the executor over two groups of 32 by
  32 into an image of 40 by 30, and checks every texel: the sample of its
  place at level 0 inside the image, nothing outside it, nothing twice.
  `st_tile_and_imgwblk_need_the_imageblock_in_a_kernel` checks the
  refusal without one. `cdm_tests.rs` checks that the 32x32 layout is
  taken with its block's bytes and that the 32x16 layout is refused.
- F5 and F6: the seam's `separate` and `wide` modes (M1), exact on
  renderD129 at `179993f05` (`measure/gz18c/logs/seam.txt`), and the dEQP
  cases of both kinds in the baseline after.

## The baseline

`dEQP-GLES3.functional.transform_feedback.` of the must-pass list
`gles3-main`, 1320 cases, one machine, one start of `deqp-gles3` a case,
with `ASAHI_MESA_DEBUG=nocompress`, in 1007 s.

| Group | Cases | Pass before | Pass after | NotSupported |
|---|---|---|---|---|
| position | 6 | 6 | 6 | 0 |
| point_size | 6 | 6 | 6 | 0 |
| basic_types | 378 | 81 | 378 | 0 |
| array | 378 | 0 | 378 | 0 |
| array_element | 378 | 54 | 270 | 108 |
| interpolation | 54 | 0 | 54 | 0 |
| random | 60 | 5 | 60 | 0 |
| random_full_array_capture | 60 | 5 | 60 | 0 |
| **all** | 1320 | 157 | 1212 | 108 |

After: **1212 of 1320 pass, every case the driver supports**, none fails,
none crashes, and vmlab-hv logged no warning and no channel error. The 108
`NotSupported` cases are those of GZ18b: the `mat3` and `mat4` kinds of
`array_element` past the driver's limit on transform feedback components.

## What is left

Nothing of F4 to F6. The blit is translated as the GL driver writes it for
a single-sampled 2D target; a multisampled or layered blit, another
imageblock layout and an `imgwblk` of a kernel whose images are reached by
address are refused by name.

## Recipe

On helios as vmlab, in a checkout of the branch:

```sh
export GZ18B_DIR=/home/vmlab/src/stc/b1886
hv/docs/plans/phase-asahi/measure/gz18b/run.sh assets
hv/docs/plans/phase-asahi/measure/gz18b/run.sh xfb
GZ18B_OUT=$GZ18B_DIR/results/after.txt hv/docs/plans/phase-asahi/measure/gz18b/run.sh \
  dEQP-GLES3.functional.transform_feedback.
python3 hv/docs/plans/phase-asahi/measure/gz16d/table.py $GZ18B_DIR/results/after.txt \
  dEQP-GLES3.functional.transform_feedback.
```

---
slug: phase-asahi-gz18
kind: verification
created: 2026-12-09
card: 1803
---

# GZ18 of phase asahi GS2: indirect draws, first part

The verification report of the first part of row GZ18 of `GS1-GPU.md`
(GP-h step 1, GD15). The codes are those of `GS1-GPU.md`. Codes `F1` to
`F4` and `S1` to `S2` are new and belong to this report. Mesa at
`mesa-26.3.1` (commit `fec8830e`) was read for facts (D3):
`libagx/libagx_dgc.h` (`agx_vdm_draw`, `agx_draw_index_buffer`,
`agx_draw_index_range_B`), `lib/decode.c` (the order of the words of an
index list), `gallium/drivers/asahi/agx_state.c` (`agx_upload_draw_params`,
`agx_launch_gs_prerast`, `agx_needs_passthrough_gs`, the rasterization draw
of a geometry shader in `agx_draw_vbo`) and `poly/geometry.h`
(`poly_gs_index_size`, `poly_gs_indexed`). Nothing of Mesa was copied. No
Apple file is in the repo or in CI (C1, C2).

## The split

The row has two parts, and this card did the first:

- **S1, this card: GP-h step 1 (GD15).** The indirect index list of the
  VDM stream, the 32-bit indices with restart that Mesa's geometry kernels
  write, a test for each, and the time of an indirect draw (GU12 for a
  draw, on lavapipe).
- **S2 (GZ18b): GP-h step 2 and the seam.** The chain of GF27 with the
  pass-through shader of GF28 through the translator, the counter and
  query kernels in a render batch, the guest program `gz18-xfb` (a GLES
  3.0 transform feedback of a triangle, the buffer and
  `GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN` read back exact, the picture
  of the same draw checked), the baseline of
  `dEQP-GLES3.functional.transform_feedback.*`, and GU12 for that draw on
  the guest. Not started. It needs the guest assets built from their pins
  in a work folder of its own (m1n1, the kernel, Mesa with the program),
  and the seam on `renderD129` under C2, which this run did not reach. The
  Mesa kernels of the chain are already checked against references by
  GZ17b and GZ17c (`prefix_sum_geom`, `gs_setup_indirect`, the query
  copies), so S2 is the chain as Mesa's GL driver launches it, and what
  the seam finds.

## What this card built

- **The indirect index list** (`apple/agx/vdm.rs`). An index list with
  `Indirect buffer present` carries no count, instances or start; it
  carries the address of the draw's words after the buffer's low word, and
  before its size (`decode.c`). The walk reads them: four for a direct
  draw (count, instances, first vertex, first instance), five for an
  indexed one (count, instances, first index, base vertex, first
  instance). The walk runs when the fragment job runs, which is after the
  compute job of its batch (GD9), so the words are those the kernels wrote
  (GD15). `vdm::Draw` keeps the address in `indirect`.
- **F1. The first index moves the buffer.** For an indirect draw Mesa
  writes the index buffer itself and its whole range, not offset by the
  first index as for a direct draw (`agx_draw_index_buffer`,
  `agx_draw_index_range_B`). So the walk adds the first index times the
  index size to the buffer and takes it from the range. A first index past
  the buffer leaves a range of no bytes, and the renderer refuses any count
  above zero in it by name, as for a direct draw.
- **F2. The first instance is not the hardware's.** Mesa points its
  shaders' table of draw parameters at the last two words of the indirect
  draw (`agx_upload_draw_params`), and a direct index list has no field
  for it. The walk leaves it.
- **F3. An indirect draw of no instances is a draw of nothing.** A kernel
  computes it (a transform feedback of no primitives), so it is not refused
  as an index list of no instances in line is. The renderer skips it.
- **Indices with restart in a list** (`apple/agx/draw.rs`,
  `index_data`). The rasterization draw of a geometry shader is indexed
  with restart for any output topology (`poly_gs_indexed`: 32-bit indices
  and the all-ones index, or 8-bit and 0xff), and the host restarts only in
  a strip or a fan. In a list a restart ends the primitive it falls in, so
  `index_data` drops the restart and the vertices of that primitive before
  it, and an incomplete primitive at the end, and gives the host the list
  without a restart. That is exact and needs no host extension. A strip or
  a fan keeps its restarts, with the all-ones index only, as before.
- **F4.** The old refusal of a restart in a list is gone with it, and so
  is the dead helper `Topology::strip`.

## Proofs

- `cargo test -p vmlab-hv-devices --lib apple::agx::vdm` on helios: 11
  passed, 0 failed. New:
  - `an_indirect_index_list_reads_its_draw_from_memory`: a direct and an
    indexed indirect draw read from their words, with the first index
    moving the buffer by 20 bytes and its range from 64 to 44, the base
    vertex -4, the first instance left, and the block after the list read
    where it ends;
  - `an_indirect_draw_of_nothing_is_kept_and_unmapped_words_are_refused`;
  - `indices_with_restart_are_given_to_the_host_exactly`: points,
    triangles and lines in a list without their restarts and the vertices
    each interrupts, a strip of 32-bit and of 8-bit indices with them, a
    restart index other than all ones in a strip refused, a restart with no
    index refused;
  - `what_gs1_does_not_model_is_refused_by_name` now refuses an indirect
    list that names its count in line.
- The render test `indirect_index_lists_draw_from_the_words_they_name`
  (`render_tests.rs`), on lavapipe in the container of `measure/gz6/run.sh`
  (`measure/gz18/run.sh`): see "The run on lavapipe" below.

## The run on lavapipe

`measure/gz18/run.sh` on helios at `de8b22284`, llvmpipe (LLVM
23.1.5), guest RAM imported as a udmabuf: `apple::agx` 282 passed, 0
failed, `exit 0`. The render test drew both triangles from two indirect
index lists (the indexed one from 32-bit indices with restart in a list)
and skipped the third of no instances.

**GU12 for a draw** (that run, debug build): 2 indirect draws, the walk
and translation 1,048 us, the render pass and write-back 7,133 us. The
walk's read of the indirect words is part of the first number. The time of
a draw with transform feedback, with its five launches, is GZ18b's.

## Left for GZ18b

S2 above. Also the row's other forms, which the chain may reach and which
stay refused by name: the tessellation words (GX10), and the two unknown
index list words.

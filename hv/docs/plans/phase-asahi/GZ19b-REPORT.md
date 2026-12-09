---
slug: phase-asahi-gz19b
kind: verification
created: 2026-12-09
card: 1894
---

# GZ19b of phase asahi GS2: the cache of translated kernels and the baselines after the compute blit

The verification report of card #1894: F3 of `GZ19-REPORT.md` (the
kernels of the tessellation chain translated for every job), and the
geometry and tessellation dEQP baselines of GZ19 again, now that the
compute blit of F4 is modelled (GZ18c). The codes are those of
`GS1-GPU.md` and of `GZ19-REPORT.md`. Codes `H1` to `H6` are new and
belong to this report. Nothing of Mesa was copied. No Apple file is in the
repo or in CI (C1, C2).

Measured on helios on 2026-12-10 in the work folder
`/home/vmlab/src/stc/b1894`, on RADV `renderD129` (C2,
`flock win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone) with guest
RAM imported as a udmabuf. The assets were built from their pins in that
folder (`measure/gz19/run.sh assets` with `GZ19_DIR`), at `e3836d795`;
the runs are at `215ea2caa`, whose code is that of this card.

## What this card built

- **The cache of translated kernels** (`vmlab-hv-devices`,
  `apple/agx/compute.rs`, `KernelCache`), held by the renderer and dropped
  at a reset of the GPU (GD7). It has two layers, both by the guest
  addresses of the kernel's code (the main part and the preamble):
  - the decoded program, with the bytes it was decoded from. At each
    launch the code is read again; when the bytes at those addresses are
    the bytes kept, the program is taken without decoding it again
    (`background::same_bytes`), else it is decoded and kept;
  - the translation, with the program and the `Bindings` it was made
    from. A translation is taken only when both are equal to the launch's
    (`Bindings` now derives `PartialEq`). A refusal is not kept.

  At most `MAX_CACHED_KERNELS` (256) translations and programs are kept;
  the one past that drops the rest (GR8). What a launch reads beside its
  code (descriptors, textures, uniforms) is read at every launch as before.
  The debug line of a compute job (GU12) now says how many of its launches
  came from the cache.
- **The tests** (`cdm_tests.rs`):
  `a_translated_kernel_is_taken_from_the_cache_only_for_the_same_code_and_bindings`
  runs a compute job twice and gets the same dispatch from the cache with no
  second decode; then new code at the same address, the same code at
  another address, another local size, and a `USC Shared` word that gives
  the kernel local memory (a binding, not code) each miss and are
  translated again, and the old code back at its address hits the entry
  of its program. `the_cache_of_translated_kernels_starts_again_past_its_limit`
  checks the limit.

## H1. The seam and GU12

`a_geometry_shader_and_a_tessellated_patch_on_mesa_asahi_match_the_pictures_of_llvmpipe`
at `215ea2caa` (`measure/gz19b/logs/seam.txt`): both pictures are the same
as llvmpipe's in every pixel, and vmlab-hv logged no warning. Frames 2 and
3, per draw, against GZ19's:

| Part | gs, GZ19 | gs, now | tess, GZ19 | tess, now |
|---|---|---|---|---|
| the compute job: launches from the cache | none | 1 of 1 | none | 5 of 5 |
| the compute job: translation | 134 to 166 us | 44 to 45 us | 6,190 to 6,352 us | 677 to 783 us |
| the compute job: dispatch and wait | 432 to 437 us | 465 to 469 us | 1,390 to 1,610 us | 851 to 904 us |
| the draw's frame: translation | 304 to 332 us | 383 to 385 us | 368 to 392 us | 395 to 400 us |
| the draw's frame: render pass | 374 to 423 us | 461 to 463 us | 571 to 587 us | 460 to 469 us |
| the draw's frame: write-back | 917 to 975 us | 1,016 to 1,023 us | 970 to 1,047 us | 933 to 979 us |
| the program, draw to `glFinish` | 4.0 to 9.0 ms | 12.2 to 36.0 ms | 11.5 to 12.1 ms | 4.7 to 5.4 ms |

The tessellation frame went from 11.5 ms to 4.7 ms. A first build with the
translation layer alone (`e3836d795`, `measure/gz19b/logs/seam.txt` holds
the run of the build with both) still took 2.35 to 2.41 ms of translation
a tessellation job: the rest was the decoding of the five kernels, which
the program layer removes. The `gs` program times of this run are longer
than GZ19's while every part the model logs is within 0.1 ms of GZ19's,
so the difference is in the guest and the host's scheduling, not in a
part of the model.

## The baselines

The must-pass list `gles31-main`, with `ASAHI_MESA_DEBUG=nocompress`, the
EGL config `rgba8888d24s8ms0` and a pbuffer of 256 by 256, in one machine,
one start of `deqp-gles31` a case, at `215ea2caa`. The results are
`measure/gz19b/baseline.txt.gz` (`@R`, `@C`, `@Q` and `@H` lines), the
per-case tables `measure/gz19b/table-gs.md` and `table-tess.md`
(`measure/gz16d/table.py`). Geometry ran in two holds of the lock (95 and
98 s), tessellation in three (247, 174 and 178 s). In the two groups
**483 of 613 cases pass (78.8%)**, against 357 in GZ19.

### geometry_shading (207 cases)

| Group | Cases | Pass, GZ19 | Pass | Fail | NotSupported |
|---|---|---|---|---|---|
| basic | 15 | 0 | 13 | 1 | 1 |
| input | 23 | 6 | 23 | 0 | 0 |
| conversion | 6 | 0 | 6 | 0 | 0 |
| emit | 23 | 15 | 23 | 0 | 0 |
| varying | 5 | 0 | 5 | 0 | 0 |
| layered | 24 | 0 | 18 | 6 | 0 |
| instanced | 26 | 0 | 23 | 3 | 0 |
| negative | 44 | 44 | 44 | 0 | 0 |
| query | 29 | 29 | 29 | 0 | 0 |
| vertex_transform_feedback | 12 | 12 | 12 | 0 | 0 |
| **all** | 207 | 106 | 196 | 10 | 1 |

The pass rate is **196 of 207 (94.7%)**. Every failing case has a
refusal of vmlab-hv, and no passing case has one:

| Refusals in the case | Fail |
|---|---|
| the end-of-tile program's `imgwblk` into a `2d_ms_array` image, and a fragment shader's sample of a multisampled array texture (`texture: dimension 8, multisampled`) | 8 |
| an `smpf` at an implicit level in a vertex shader and in a kernel (`an implicit level outside a fragment program`) | 2 |

The 8 are the `*_2d_multisample_array` cases of `layered` (6) and
`instanced` (2), the 2 `basic.output_vary_by_texture` and
`instanced.invocation_output_vary_by_texture`. The other 18 layered cases,
which failed in GZ19 on the blit, pass: the layered render pass of GZ26b
(GZ26b2b) holds for 2D arrays, 3D textures and cube maps.

### tessellation (406 cases)

| Group | Cases | Pass, GZ19 | Pass | Fail |
|---|---|---|---|---|
| winding | 4 | 0 | 0 | 4 |
| shader_input_output | 16 | 0 | 3 | 13 |
| misc_draw | 15 | 0 | 3 | 12 |
| common_edge | 12 | 0 | 0 | 12 |
| fractional_spacing | 2 | 2 | 2 | 0 |
| primitive_discard | 36 | 0 | 34 | 2 |
| tesscoord | 9 | 9 | 9 | 0 |
| invariance | 192 | 192 | 140 | 52 |
| user_defined_io | 83 | 11 | 59 | 24 |
| state_query | 37 | 37 | 37 | 0 |
| **all** | 406 | 251 | 287 | 119 |

The pass rate is **287 of 406 (70.7%)**. **No case has a refusal or a
warning of vmlab-hv**: every one of the 119 failures is a wrong result of
a chain the model takes.

## Findings

- **H1. F3 is done.** See the seam above: the tessellation chain's
  translation is 0.7 ms a job, not 6.2 ms, and its frame 4.7 ms.
- **H2. The cache changes no result.** The tessellation cases of the first
  hold (all groups but `invariance`, `tesscoord`, `fractional_spacing` and
  `state_query`, 168 cases) and of the second (96 `invariance` cases) were
  run again on `7d8616384`, the `next` this card started from, with no
  cache: every case has the same result
  (`measure/gz19b/logs/baseline-7d8616384.txt.gz`).
- **H3. The geometry failures are those of F5, with one more refusal.**
  The multisampled array of F5 is now two refusals, both of a
  multisampled layered target: its end-of-tile store as an `imgwblk` of a
  `2d_ms_array` image, and the fragment shader's sample of it
  (multisampled textures in a draw are GZ26b2c's F4). The derivative in a
  kernel of F5 is, since GZ18c, the refusal of an implicit level outside a
  fragment program; the same two cases also sample at an implicit level in
  a **vertex shader**, which F5 did not name.
- **H4. 52 `invariance` cases that passed in GZ19 fail now, by
  `d5ff48956`** (#1619, card #1882, "bound the steps of a kernel's thread
  and keep the page of each access in a loop"). The failing ones are the
  triangle and quad cases not in point mode of `primitive_set`,
  `tess_coord_component_range`, the triangle sets, `outer_edge_division`,
  `outer_edge_symmetry` and `outer_edge_index_independence` (dEQP: `Invalid
  set of primitives`, `Invalid set of vertices`, `Invalid tessellation
  coordinate component`). Bisected on three of them
  (`primitive_set.triangles_equal_spacing_ccw`,
  `primitive_set.quads_equal_spacing_cw`,
  `outer_edge_division.quads_equal_spacing`) with GZ19's harness at
  `9544ddfca` and vmlab-hv built in `b1894/hvsrc`: GZ19's `2072d58e2`
  passes; with `next`'s #1606 (`caebaf129`), #1616 (`dc4568c88`) and the
  first half of #1619 (`03c75bc47`) merged onto it, it passes; with
  `d5ff48956` merged as well, all three fail. GZ19's baseline was taken on
  a branch that did not yet have #1619.
- **H5. The mechanism is the page an access keeps in a loop.** An
  experiment build (`215ea2caa` with `device_address` in
  `vmlab-hv-agx/src/translate/vertex.rs` walking the address table at
  every access, as before #1882, not committed) passes the three cases of
  H4 and the nine other failures sampled from H6 (`winding`, all four;
  `user_defined_io.per_vertex.vertex_io_array_size_implicit.triangles`,
  `misc_draw.fill_cover_triangles_equal_spacing`,
  `common_edge.triangles_equal_spacing`,
  `shader_input_output.tess_level_outer_0_tes`,
  `shader_input_output.primitive_id_tcs`). The tessellator kernels write
  their vertices and indices in loops, so a page kept across a page
  boundary, or across a branch that does not run the access, would give
  such results; which of the two it is is for the next card. The step
  budget of the same commit is not it: a thread past its budget sets the
  status word and the job is refused by name, and no case logged a
  refusal. That build is slow, as #1882 found: its runs of all 119
  failures, and then of the 67 of H6, each passed the 30 minutes of a hold
  and were stopped with no result, so only the sample of 12 is measured.
- **H6. The other 67 failures were hidden by F4.** In GZ19 every one also
  had the blit's refusal. They are: `winding` (4: the `cw` cases expect
  everything culled, the `ccw` ones count the wrong number of pixels);
  `shader_input_output` (13: `patch_vertices_in_*` and the
  `tess_level_*_tes` cases expect all white pixels, and
  `patch_vertices_5_in_10_out`, `patch_vertices_10_in_5_out`,
  `primitive_id_tcs`, `primitive_id_tes` and `barrier` differ from the
  reference picture); `misc_draw` (12: every `fill_cover` and
  `fill_overlap` case; the `isolines` cases pass); `common_edge` (12);
  `primitive_discard` (2: `triangles_fractional_odd_spacing` not in point
  mode); and `user_defined_io` (24: every `.triangles` case; quads and
  isolines pass). They are the same without the cache (H2), and the nine
  sampled in H5 pass on the experiment build.

## What is left

F3 is done. The next items, none of them in F5:

- the page kept by an access in a loop (H4, H5), which is the cause of the
  52 `invariance` failures and, by the sample, of the others of H6; a fix
  should keep #1882's speed on dEQP's `commonPrograms` copy and run the
  tessellation group again;
- after it, whatever of H6 still fails;
- an `smpf` at an implicit level in a vertex shader (H3).

Still of F5: the multisampled layered target, its end-of-tile store and
its sample (H3), and an implicit level in a kernel outside the blit.

## Recipe

On helios as vmlab, in a checkout of the branch:

```sh
export GZ19_DIR=/home/vmlab/src/stc/b1894
hv/docs/plans/phase-asahi/measure/gz19/run.sh assets
GZ19_ASSETS=keep hv/docs/plans/phase-asahi/measure/gz19/run.sh seam
g=dEQP-GLES31.functional.geometry_shading
GZ19_ASSETS=keep GZ19_OUT=$GZ19_DIR/results/gs.txt \
  hv/docs/plans/phase-asahi/measure/gz19/run.sh $g.basic. $g.input. \
  $g.conversion. $g.emit. $g.varying. $g.layered.
GZ19_ASSETS=keep GZ19_OUT=$GZ19_DIR/results/gs.txt \
  hv/docs/plans/phase-asahi/measure/gz19/run.sh $g.instanced. $g.negative. \
  $g.query. $g.vertex_transform_feedback.
t=dEQP-GLES31.functional.tessellation
GZ19_ASSETS=keep GZ19_OUT=$GZ19_DIR/results/tess.txt \
  hv/docs/plans/phase-asahi/measure/gz19/run.sh $t.winding. \
  $t.shader_input_output. $t.misc_draw. $t.common_edge. \
  $t.fractional_spacing. $t.primitive_discard. $t.tesscoord. \
  $t.user_defined_io. $t.state_query.
i=$t.invariance
GZ19_ASSETS=keep GZ19_OUT=$GZ19_DIR/results/tess.txt \
  hv/docs/plans/phase-asahi/measure/gz19/run.sh $i.primitive_set. \
  $i.tess_coord_component_range. $i.inner_triangle_set. \
  $i.outer_triangle_set. $i.triangle_set. $i.outer_edge_division.
GZ19_ASSETS=keep GZ19_OUT=$GZ19_DIR/results/tess.txt \
  hv/docs/plans/phase-asahi/measure/gz19/run.sh \
  $i.one_minus_tess_coord_component. $i.outer_edge_symmetry. \
  $i.outer_edge_index_independence.
python3 hv/docs/plans/phase-asahi/measure/gz16d/table.py \
  $GZ19_DIR/results/gs.txt $g.
python3 hv/docs/plans/phase-asahi/measure/gz16d/table.py \
  $GZ19_DIR/results/tess.txt $t.
```

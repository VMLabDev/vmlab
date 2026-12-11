---
slug: phase-asahi-gz28
kind: verification
created: 2026-12-10
card: 1921
---

# GZ28 of phase asahi GS3: the baseline of the Vulkan tests

The verification report of card #1921: GS3's groups of dEQP-VK run in the
guest of the `j274` machine under Mesa's honeykrisp, every failure named
and sorted by kind, the harness count of instructions for the same groups,
and a fixed sample of passing cases for the gate. Codes `F1` to `F7` are
new and belong to this report. Mesa's `hk_cmd_meta.c`, `hk_cmd_draw.c` and
the AGX compiler were read for facts (D3), nothing was copied. No Apple
file is in the repo or in CI (C1, C2).

Measured on helios on 2026-12-10 in the work folder
`/home/vmlab/src/stc/b1921`, on RADV `renderD129` (`flock
win3d-gpu-AMD1.lock`, `timeout 1800` per run, RADV's ICD alone) with
`measure/gz28/run.sh`. The baseline is of the code at `772e0a84f`; the
sample was added at `57cc917a3` and changes no code of the model.

## What this card built

- **The runner** (`measure/gz28/run.sh`, `tests/s1_apple.rs`,
  `the_deqp_vk_cases_of_gz28_each_give_a_result`): one start of deqp-vk
  per case on GZ22's machine and image, a list from
  `VMLAB_HV_TEST_APPLE_GZ28_LIST` with `_FROM`, `_COUNT` and `_EVERY` (one
  case in N), each case's `@R` and `@H` lines written to `_OUT` as it
  ends, so a run that a timeout cuts keeps what it ran.
  `measure/gz28/table.py` makes the tables below from those lines.
- **F1. hk's meta copy writes a block into a 2D array**
  (`translate/block.rs`). With `.image_array` hk's copy kernel gives
  `imgwblk` the dimension `2d_array` with the layer in the third
  coordinate register. It was refused, and every case of `basic_draw`
  that copies its picture out failed (76 of the first 76). The layer is
  now read and the write is to a 3-component coordinate; a 3D or other
  image is still refused by name.
- **F2. A direct index list of no instances is a draw of nothing**
  (`agx/vdm.rs`). hk passes `instanceCount = 0` through, and the VDM
  refused it: about a hundred cases of `indexed_draw` and
  `indirect_draw`.
- **F3. `mfsr is_active_thread` in a fragment program** (sr 63,
  `translate/mod.rs`) is `HelperInvocation` negated. Mesa compiles
  `load_helper_invocation` to it. 16 cases; they now reach GX15 (see the kinds
  below), which refuses `total_active_threads_in_simdgroup` by name.
- **F4. An index past the end of the index buffer reads 0**
  (`agx/draw.rs`). hk binds a null index buffer as 4 bytes of the zero
  page (`hk_needs_index_robustness`) and a draw of 3 indices was refused.
  That 0 is what robustness gives is inferred from hk's binding, not from
  a document.
- **F5. A tile offset set before the ifs around an `imgwblk` stays known**
  (`translate/flow.rs`). The translator cleared its map of constant
  register halves after every guarded run; `copy_image_to_ssbo` sets the
  tile offset with an `ldimm` before its ifs. Now, outside loops and at an
  if depth the walk knows, a guarded run removes only the halves it
  writes; a loop entry still clears the map.
- **The gate's sample** (`GZ28_SAMPLE`,
  `the_deqp_vk_sample_of_gz28_passes`, added to `just ci::hv-gate-gz11`
  by `hv/scripts/asahi-gz11-lavapipe.sh`, built by `asahi-g1.sh --gz11`).
- **Unit tests**: `a_block_written_into_a_2d_array_lands_in_the_layer_of_its_third_coordinate`,
  `a_block_written_into_a_3d_image_is_refused_by_name`,
  `a_tile_offset_set_before_the_if_around_the_imgwblk_is_known`
  (`block_tests.rs`), case `(63, 1, 0, 1)` in the sample-mask test of
  `kernel_tests.rs`, and
  `an_index_list_of_no_instances_in_line_is_a_draw_of_nothing`
  (`vdm_tests.rs`).

## The baseline

`measure/gz28/baseline.txt.gz` holds every `@R` (result) and `@H` (line
of vmlab-hv) of the runs, 2,466 cases. The groups and how much of each ran:

- `api.smoke`: all 6.
- `draw.dynamic_rendering.primary_cmd_buff` `basic_draw`, `indexed_draw`,
  `indirect_draw`: all 675.
- `compute.pipeline.basic`: all 78.
- `glsl`: one case in 24 of 23,927 (996).
- `geometry`: all 199 of GS3's list.
- `tessellation`: one case in 4 (276).
- `query_pool`: one case in 100 (183).
- `texture`: one case in 100 was asked; 53 ran before `timeout 1800`
  ended the run (F7).

By group:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| api | 6 | 6 | 0 | 0 |
| compute | 78 | 72 | 1 | 5 |
| draw | 675 | 651 | 24 | 0 |
| geometry | 199 | 156 | 23 | 20 |
| glsl | 996 | 616 | 220 | 160 |
| query_pool | 183 | 171 | 12 | 0 |
| tessellation | 276 | 55 | 42 | 179 |
| texture | 53 | 2 | 39 | 12 |
| **all** | 2466 | 1729 | 361 | 376 |

By group, two levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| api.smoke | 6 | 6 | 0 | 0 |
| compute.pipeline | 78 | 72 | 1 | 5 |
| draw.dynamic_rendering | 675 | 651 | 24 | 0 |
| geometry.basic | 14 | 10 | 2 | 2 |
| geometry.builtin_variable | 5 | 5 | 0 | 0 |
| geometry.emit | 23 | 23 | 0 | 0 |
| geometry.input | 28 | 27 | 1 | 0 |
| geometry.instanced | 24 | 16 | 0 | 8 |
| geometry.layered | 100 | 70 | 20 | 10 |
| geometry.varying | 5 | 5 | 0 | 0 |
| glsl.440 | 3 | 2 | 1 | 0 |
| glsl.arrays | 5 | 5 | 0 | 0 |
| glsl.atomic_operations | 43 | 0 | 3 | 40 |
| glsl.bfloat16 | 1 | 0 | 0 | 1 |
| glsl.builtin | 98 | 50 | 0 | 48 |
| glsl.builtin_var | 4 | 1 | 2 | 1 |
| glsl.combined_operations | 1 | 1 | 0 | 0 |
| glsl.constant_expressions | 2 | 2 | 0 | 0 |
| glsl.constants | 4 | 4 | 0 | 0 |
| glsl.conversions | 44 | 44 | 0 | 0 |
| glsl.crash_test | 1 | 0 | 1 | 0 |
| glsl.demote | 1 | 0 | 1 | 0 |
| glsl.derivate | 69 | 53 | 16 | 0 |
| glsl.discard | 1 | 0 | 1 | 0 |
| glsl.functions | 8 | 8 | 0 | 0 |
| glsl.indexing | 32 | 31 | 1 | 0 |
| glsl.invariance | 3 | 3 | 0 | 0 |
| glsl.limits | 1 | 1 | 0 | 0 |
| glsl.linkage | 3 | 3 | 0 | 0 |
| glsl.loops | 26 | 26 | 0 | 0 |
| glsl.matrix | 73 | 73 | 0 | 0 |
| glsl.opaque_type_indexing | 16 | 4 | 4 | 8 |
| glsl.operator | 151 | 151 | 0 | 0 |
| glsl.precise | 5 | 5 | 0 | 0 |
| glsl.return | 1 | 1 | 0 | 0 |
| glsl.scoping | 2 | 2 | 0 | 0 |
| glsl.shader_expect_assume | 6 | 6 | 0 | 0 |
| glsl.struct | 3 | 3 | 0 | 0 |
| glsl.switch | 5 | 5 | 0 | 0 |
| glsl.swizzles | 27 | 27 | 0 | 0 |
| glsl.texture_functions | 272 | 88 | 155 | 29 |
| glsl.texture_gather | 85 | 17 | 35 | 33 |
| query_pool.concurrent_queries | 1 | 0 | 1 | 0 |
| query_pool.occlusion_query | 4 | 4 | 0 | 0 |
| query_pool.statistics_query | 178 | 167 | 11 | 0 |
| tessellation.common_edge | 3 | 3 | 0 | 0 |
| tessellation.fractional_spacing | 1 | 0 | 0 | 1 |
| tessellation.geometry_interaction | 5 | 5 | 0 | 0 |
| tessellation.invariance | 48 | 0 | 0 | 48 |
| tessellation.limits | 2 | 2 | 0 | 0 |
| tessellation.misc_draw | 27 | 26 | 0 | 1 |
| tessellation.primitive_discard | 11 | 0 | 0 | 11 |
| tessellation.shader_input_output | 7 | 7 | 0 | 0 |
| tessellation.tess_io | 142 | 0 | 42 | 100 |
| tessellation.tesscoord | 5 | 0 | 0 | 5 |
| tessellation.user_defined_io | 13 | 0 | 0 | 13 |
| tessellation.winding | 12 | 12 | 0 | 0 |
| texture.compressed | 10 | 0 | 10 | 0 |
| texture.compressed_3D | 9 | 0 | 6 | 3 |
| texture.explicit_lod | 4 | 1 | 3 | 0 |
| texture.filtering | 30 | 1 | 20 | 9 |
| **all** | 2466 | 1729 | 361 | 376 |

## The failures by kind

None of the 361 failures is the host driver's (GX5): the same cases were
not run on lavapipe, and no failure has a line of RADV or a lost device.
The kinds:

- **GX15** (refused by a GX): 33 cases, a subgroup special register in a
  fragment or vertex program (`total_active_threads_in_simdgroup`,
  `thread_index_in_simdgroup` and the like), 16 of them in `draw`.
- **model**: the rest. The causes, by count of cases:
  - a kernel writes a compressed image: 81 (texture, glsl, query_pool);
  - `smpf`/`smpi` with an offset that is not a constant (Vulkan allows it
    on a gather only, so the model refuses it): about 100 (glsl);
  - more viewports than the one GZ7c draws: 42 (tessellation);
  - a job that took too long on the host: 19;
  - `smpi` read-write outside a kernel's fetch: 20 (geometry);
  - a written image with a different number of levels named than in its
    layout: 16;
  - no line of vmlab-hv: 21, of which the 8 `maintenance6` cases of
    `indexed_draw` with a non-null buffer (the image differs from the
    clear, the draw has no indices; cause not traced),
    `compute.pipeline.basic.image_atomic_op_local_size_1` (pixel 0 differs;
    `local_size_8` passes; not traced) and glsl image mismatches;
  - the background program writes a render target as Uint: 8;
  - smaller ones: `query_lod`, the `backfacing` register, the sparse
    sample of a cube, a `tex_state_store` offset the preamble computes, no
    entry at level N, a depth comparison (GZ9b), one `imgw` through a state
    slot.
- **NotSupported**: 376 cases whose feature honeykrisp does not state
  (mostly tessellation's and geometry's), not failures.

Every failure by its first line of vmlab-hv, numbers masked
(`table.py baseline.txt.gz 1`):

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 47 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: slot N: a written image: compressed |
| model | Fail | 46 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: smpf: an offset that is not a constant, which Vulkan takes on a gather only |
| model | Fail | 41 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: N viewports, of which GZ7c draws one |
| model | Fail | 34 | apple/agx@N: the renderer: the kernel of the launch at X: slot N: a written image: compressed |
| model | Fail | 21 | (no line of vmlab-hv) |
| model | Fail | 19 | apple/agx@N: a job of pipe N at X took N ns on the host |
| model | Fail | 19 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: smpf: an offset that is not a constant, which Vulkan takes on a gather only |
| model | Fail | 16 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the vertex shader at X: main offset X: smpf: an offset that is not a constant, which Vulkan takes on a gather only |
| model | Fail | 16 | apple/agx@N: the renderer: the kernel of the launch at X: slot N: a written image: N levels named, N in the layout |
| GX15 | Fail | 14 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register total_active_threads_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask and is_active_thread |
| model | Fail | 14 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: smpi: rw outside a fetch of a kernel |
| model | Fail | 10 | apple/agx@N: the renderer: draw N: the vertex shader at X: main offset X: smpf: an offset that is not a constant, which Vulkan takes on a gather only |
| model | Fail | 8 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: smpi: an offset that is not a constant, which Vulkan takes on a gather only |
| model | Fail | 6 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the background program: it writes render target N as Uint, which is Some(Format { channels: N, kind: N, srgb: false, bgra: false }) |
| model | Fail | 6 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: smpi: rw outside a fetch of a kernel |
| GX15 | Fail | 6 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register active_thread_index_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask and is_active_thread |
| GX15 | Fail | 5 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register thread_index_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask and is_active_thread |
| model | Fail | 4 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: smpi: an offset that is not a constant, which Vulkan takes on a gather only |
| GX15 | Fail | 3 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register thread_index_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask and is_active_thread |
| GX15 | Fail | 3 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register active_thread_index_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask and is_active_thread |
| model | Fail | 3 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader reads the varying at location N, component N, which the vertex shader does not write |
| GX15 | Fail | 2 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register total_active_threads_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask and is_active_thread |
| model | Fail | 2 | apple/agx@N: the renderer: the background program: it writes render target N as Uint, which is Some(Format { channels: N, kind: N, srgb: false, bgra: false }) |
| model | Fail | 2 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: the main at X: no entry at level N |
| model | Fail | 2 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: smpf: the sparse form of a sample of a cube |
| model | Fail | 1 | apple/agx@N: the renderer: the kernel of the launch at X: the main at X: no entry at level N |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: imgw: imgw in a fragment program through a state slot: only a spilled render target's, from the heap (GZ26b3) |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register backfacing: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask and is_active_thread |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the vertex shader: the main at X: no entry at level N |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X, texture N: a depth comparison, which samples a depth texture (GZ9b) |
| model | Fail | 1 | apple/agx@N: the renderer: the kernel of the launch at X: main offset X: smpf: a texture at an offset the thread computes, and the draw ran no probe (rung N of GD18, GZ24) |
| model | Fail | 1 | apple/agx@N: the renderer: the kernel of the launch at X: preamble offset X: tex_state_store: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X: preamble offset X: tex_state_store: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: smpf: query_lod |
| model | Fail | 1 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: smpf: query_lod |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the vertex shader at X: main offset X: smpf: the sparse form of a sample of a cube |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: N viewports, of which GZ7c draws one |

## Other findings

- **F6. vmlab-hv ended twice with SIGSEGV** on thread `vcpu-7` in
  `glsl.texture_functions`, after
  `texture.isamplercubearray_bias_fragment` and
  `textureoffset.repeat.sparse_sampler2dshadow_vertex`. The crash report
  holds no backtrace; `sampler2d_fixed_vertex` alone ran to a result. The
  cause is not known. Those runs went on from the next case.
- **F7. `texture` is too slow to run.**
  `texture.filtering.3d.combinations.linear_mipmap_linear.linear.clamp_to_border.repeat.repeat`
  ran past 20 minutes and the run ended at its 1800 s limit; 53 of the
  281 cases of the one-in-100 sample ran.

## The time per case (GU18)

Each run includes the build and boot of its first case.

| Group | Cases | Time |
|---|---|---|
| api.smoke | 6 | 31 s |
| compute.pipeline.basic | 78 | 149 s |
| basic_draw | 163 | about 3 s a case |
| indexed_draw | 160 | 176 s |
| indirect_draw | 352 | 505 s (1,223 s before F2) |
| glsl, 500 cases | 500 | 450 s; `texture_functions` 194 in 1,716 s |
| geometry | 199 | 195 s |
| tessellation | 276 | 272 s |
| query_pool | 183 | 231 s |
| texture | 53 | the 1800 s limit |

All of `glsl` at about 1 s a case is about 6.6 hours; all of `texture`
(28,069 cases) and `query_pool` at their rates are days.

## The harness count

GZ21's `decode.sh` over the corpus rebuilt for these groups
(`measure/gz28/logs/decode.txt`): 498,279 instructions, 496,847 matched to
Mesa's line, 1,432 refused, all stack ops in `glsl` (`stack_store` 890,
`stack_load` 520, `stack_adjust` 22). 8,098 of 8,120 distinct parts are
wholly in the table. GZ21 had 492,369 instructions and 5,910 refused. The
shim counted 23,927 cases in `glsl` and 28,069 in `texture`.

## The gate's sample

25 passing cases, chosen to cover each group run and the fixes of this
card: 3 of `api.smoke`; 3 of `basic_draw` (a line list, an indexed strip,
an indirect strip); 2 of `indexed_draw` including the null-buffer
`maintenance6` case (F4); 2 of `indirect_draw` including an instanced
multi draw (F2); 3 of `compute.pipeline.basic` including
`copy_image_to_ssbo_small` (F5); 8 of `glsl` across linkage, conversions,
derivatives, indexing, loops, matrices, operators and swizzles; 2 of
`geometry`; 2 of `tessellation`. A sample case that ever failed or
crashed in the baseline was not taken.

- On lavapipe in the container: `just ci::hv-gate-gz11` at `57cc917a3`
  (with `VMLAB_TARGET_ROOT=/home/vmlab/src/stc/b1921/gate`): 4 passed, 0
  failed in 62.06 s, the sample 25 of 25, `asahi-gz11-lavapipe: exit 0`.
- On RADV `renderD129` by hand: `measure/gz28/run.sh sample`: 1 passed,
  25 of 25 Pass, 36.21 s.

No Xid and no lost device was seen in any run.

### GZ28g2: one case of each cause GZ28a to GZ28z fixed (#2072)

The 25 cases above were chosen before any fix of GZ28a to GZ28z, so the
gate held none of them. Card #2072 added 37 cases, one for each cause
those cards fixed, each named in `GZ28_SAMPLE` with its card. Each was
taken from the rerun of its card (the `@R` lines under `measure/`), where it
went from Fail, or from a refused job, to Pass, and preferably from a
lavapipe run. The sample is now 62 cases.

| Card | Cause | Case (`dEQP-VK.`) |
|---|---|---|
| #1945 (GZ28a) | F6, a vertex module's texture in the set of its stage | `glsl.texture_functions.textureoffset.repeat.usampler2d_vertex` |
| #1945 (GZ28a) | S5, a fast clear read through its metadata | `draw...indexed_draw.draw_indexed_bindindexbuffer2_maintenance6` |
| #1946 (GZ28b) | a kernel writes a compressed image | `glsl.texture_functions.texturegradclamp.usampler2d_fragment` |
| #1946 (GZ28b) | the levels a PBE names | `texture.compressed_3D.etc2_r8g8b8a8_unorm_block_3d_npot` |
| #1947 (GZ28c) | an offset that is not a constant, outside a gather | `glsl.texture_functions.textureprojoffset_pcoffset.mirrored_repeat.isampler2d_vec4_bias_fragment` |
| #1948 (GZ28d) | more than one viewport | `tessellation.tess_io.max_in_out.32_bits_only.permutation_0.tcs_patch_writes_reads_tes_reads` |
| #1949 (GZ28e) | F12, storage images of a fragment shader by address | `geometry.layered.1d_array.12_1_6.secondary_cmd_buffer` |
| #1949 (GZ28e) | F13, an integer store into a signed target | `glsl.440.linkage.varying.component.frag_out.ivec2.as_int_int` |
| #1949 (GZ28e) | F14, `backfacing` | `glsl.builtin_var.frontfacing.add_ubo_load.triangle_list.front_and_back` |
| #1950 (GZ28f) | the stack ops, a temporary array | `glsl.indexing.tmp_array.vec3_const_write_dynamic_read_fragment` |
| #1950 (GZ28f) | the stack ops, a shared atomic | `glsl.atomic_operations.add_signed_compute_shared` |
| #1951 (GZ28g), #1969 (GZ28m, T4) | F7's 3D filtering, a loaded view past its sides' levels | `texture.filtering.3d.combinations.linear_mipmap_linear.linear.clamp_to_border.repeat.repeat` |
| #1958 (GZ28i) | F8, the vertex jobs that lost the device | `glsl.texture_functions.texturegrad.sampler2d_float_vertex` |
| #1959 (GZ28j), #1965 (GZ28l) | F9, a one-level view that reads past its image | `texture.compressed.bc1_rgba_srgb_block_2d_compute_pot_compute` |
| #1959 (GZ28j) | F10, metadata that is not metadata | `glsl.texture_gather.offset.min_required_offset.2d.rgba8.size_npot.mirrored_repeat_clamp_to_edge` |
| #1960 (GZ28k) | the depth comparison of a shadow sample | `glsl.texture_functions.textureoffset.clamp_to_edge.sampler2dshadow_fragment` |
| #1965 (GZ28l) | the channel a component of a store takes | `compute.pipeline.basic.image_atomic_op_local_size_1` |
| #1969 (GZ28m) | F16, a no-op fragment program | `query_pool.statistics_query.vertex_shader_invocations.secondary.32bits_triangle_strip` |
| #1969 (GZ28m) | F17, a store by address of fewer than four channels | `glsl.builtin_var.fragdepth.line_list_d32_sfloat_no_depth_clamp` |
| #1977 (GZ28o) | the tile mode of the multisample cases | `glsl.builtin_var.fragdepth.triangle_list_d32_sfloat_multisample_4` |
| #1993 (GZ28q) | a cube without seamless filtering | `texture.filtering.cube.combinations.linear.linear.clamp_to_edge.repeat.non_seamless` |
| #1994 (GZ28r) | R1, a load of `rg11b10f` | `texture.filtering.2d.formats.b10g11r11_ufloat.linear` |
| #1994 (GZ28r) | R1, a load of `rgb9e5` | `texture.filtering.2d.formats.e5b9g9r9_ufloat.nearest_mipmap_linear` |
| #1994 (GZ28r) | R2, the packed channels with a one-bit alpha | `texture.filtering.2d.formats.a1r5g5b5_unorm.linear_mipmap_linear` |
| #1994 (GZ28r) | R3, unnormalised coordinates | `texture.filtering.unnormal.formats.r8g8b8a8_unorm.linear` |
| #1994 (GZ28r) | R4, a texel buffer read to its last element | `texture.texel_buffer.uniform.packed.a8b8g8r8-unorm-pack32` |
| #1995 (GZ28s), #2055 (GZ28z) | ASTC LDR decoded at upload | `texture.compressed.astc_10x10_unorm_block_2d_npot` |
| #2004 (GZ28t) | `query_lod` | `glsl.texture_functions.query.texturequerylod.sampler2d_float_fragment` |
| #2005 (GZ28u) | the sparse form of a sample of a cube | `glsl.texture_functions.texture.sparse_isamplercube_fragment` |
| #2006 (GZ28v) | a state store at an offset the preamble computes | `glsl.opaque_type_indexing.sampler.uniform.fragment.sampler2d` |
| #2006 (GZ28v) | a kernel runs the probe | `glsl.opaque_type_indexing.sampler.dynamically_uniform.compute.sampler2d` |
| #2007 (GZ28w, W3) | a device atomic in a fragment shader | `glsl.opaque_type_indexing.atomic_counter.dynamically_uniform_fragment` |
| #2048 (GZ28x) | registers 58 and 59 outside a kernel | `draw...indexed_draw.draw_indexed_count_nulldescriptor_maintenance6` |
| #2053 (GZ28y) | Y1, more than 65,535 groups on an axis | `glsl.builtin.precision_fconvert.f16_to_f32_size_1` |
| #2053 (GZ28y) | Y2, fp16 conversions | `glsl.builtin.precision_fp16_storage16b.inverse.compute.mat4` |
| #2053 (GZ28y) | Y3, registers bound past the UVS | `glsl.indexing.varying_array.float_dynamic_write_dynamic_read` |
| #2053 (GZ28y) | Y4, a level under a tile is not compressed | `glsl.texture_gather.offset.min_required_offset.2d.rgba8i.size_npot.mirrored_repeat_clamp_to_edge` |

`draw...` is `draw.dynamic_rendering.primary_cmd_buff`. Not in the
sample, because no case shows them: GZ28h, GZ28p and GZ28w's W1 measured
and fixed nothing; GZ28l's viewport index past the count and F10 for
render targets and depth buffers, and GZ28o's layer stride of a view of
more than one layer, are reached by no recorded case (their reports say
so); GZ28n (#1972) is of GLES 3, not of `deqp-vk`; GZ28z changed only the
decode time. Y4 depends on what memory Mesa's allocator gives the image
again, so its case passes with the fix whatever that memory holds, but
reaches the fix only when the memory is stale.

Measured on helios on 2026-12-11 in the work folder
`/home/vmlab/src/stc/b2072`, at `b838929e8`. No assets were left on
helios (the folder of #2053 is gone), so `run.sh assets` built them again
there. Lavapipe in the container (Mesa 26.3.1), with
`GZ28_LAVAPIPE=1 measure/gz28/run.sh sample` three times: 62 of 62 Pass
each time, the test 91.41 s, 88.92 s and 88.49 s (the runs 112 s, 111 s
and 105 s with the container's start). The test now prints the host time
of each case beside its result, a measurement and not a limit. No case
took more than 3.7 s; the slowest are
`tessellation.common_edge.quads_equal_spacing` and the `max_in_out` case
(3.6 to 3.7 s), `api.smoke.triangle` (the first case, 3.5 to 3.6 s) and
`a1r5g5b5_unorm.linear_mipmap_linear` (3.4 s). The 37 new cases took
51.6 to 52.8 s of each run, the first 25 30.4 to 34.3 s.

The gate, `just ci::hv-gate-gz11` at `b838929e8` with
`VMLAB_TARGET_ROOT=/home/vmlab/src/stc/b2072/gate` (its cache of Mesa,
`deqp-vk`, m1n1 and the gz22 kernel copied from `run.sh`'s assets; the
gz11 kernel, the references and virglrenderer built): 4 passed, 0 failed
in 123.58 s, the sample 62 of 62 in 92.4 s of case time,
`asahi-gz11-lavapipe: exit 0`. Before, the four tests took 62.06 s. The
recipe took 846 s with its builds.

No Xid and no lost device was seen. The GPU of helios was not used.

## What is left

A proposed split for the leader, none of it built here:

- **S1**: all of `glsl` (23,927 cases, about 7 hours on one GPU), in
  slices of `_FROM`/`_COUNT`.
- **S2**: `texture` and `query_pool` in full, which first need F7's slow
  3D filtering made faster or those cases skipped.
- **S3**: the rest of `tessellation` (three of four cases).
- **S4**: the model's largest causes: a kernel writing a compressed image
  (81), a non-constant sample offset outside a gather (about 100, check
  whether Mesa emits it for a gather only), more than one viewport (42),
  `smpi` read-write outside a kernel's fetch (20), the level count of a
  written image (16). The viewports are done (GZ28d, #1948).
- **S5**: F6's SIGSEGV, the 8 `maintenance6` mismatches and
  `image_atomic_op_local_size_1`.
- **S6**: the `stack_*` ops in the decoder's table (1,432 instructions).
  Done (GZ28f, #1950).

## GZ28b: a kernel that writes a compressed image, and the levels a PBE names

Card #1946, S4's first and last causes. Mesa's `hk_image_view.c`
(`pack_pbe`), `hk_cmd_meta.c` (the copy kernels) and `layout/layout.c`,
`layout.h` (`ail_make_miptree`, `ail_initialize_compression`) at
`mesa-26.3.1` were read for facts (D3), nothing was copied. Codes `F8` to
`F11` continue the list above.

What was built:

- **Decompression before the kernel** (`image.rs`, `Compressed`;
  `compute.rs`, `decompress`). The copy into an image (`vkCmdCopyBufferToImage`
  and the like) is a kernel that writes whole tiles with an `imgwblk`
  through a PBE descriptor whose `Compressed` and `Extended` bits are set
  and whose extended word is the metadata of the view's first layer, and
  that loads the tiles it does not cover through the image's compressed
  texture descriptor. The model now decodes both (`decode_written`), and
  before the launch, after the launches before it have been waited for and
  the job's host copies forgotten, decompresses the view's level in guest
  memory: a tile marked uncompressed, or zero as fresh metadata is, keeps
  its texels, a solid tile (`libagx_fast_clear`) is filled with its colour,
  every tile of the level is then marked uncompressed, and any other mode
  is refused by name (GD8). The kernel then reaches the image as one that
  is not compressed, which is GD6's form. `decode_pbe` still refuses a
  compressed PBE for every other caller.
- **The levels a PBE names** (`miptree.rs`, `Shape::min_levels`). `pack_pbe`
  writes `Levels` as the image's levels. A 3D image viewed as a 2D array
  (the copy kernels' view) counts its depth, which its sides alone do not:
  a 1 by 1 by 4 image has three levels and a layer stride of three levels,
  not one. A view of more than one layer, or at a level its sides do not
  give, is now laid out with every level it names (at most 16). A view of
  one layer at a level its sides give (the one-level view of a level of a
  block-compressed image in a format of its blocks, whose sides are the
  level's) takes the levels of its sides. More than one level named of an
  image that is not mipmapped is refused by name.
- **The runner** takes `GZ28_CASES` (`VMLAB_HV_TEST_APPLE_GZ28_CASES`), a
  file of case names: only the cases of the list that it names run.

Unit tests (`image_compressed_tests.rs`, `cdm_tests.rs`):
`a_compressed_pbe_names_its_metadata_and_decode_pbe_refuses_it`,
`a_compressed_level_is_decompressed_in_place_and_marked_uncompressed`,
`a_compressed_tile_the_model_does_not_decode_is_refused_by_name`,
`a_solid_tile_of_a_multisampled_image_fills_every_sample_of_its_pixels`,
`a_view_of_more_layers_than_its_sides_levels_is_laid_out_with_the_levels_it_names`,
`a_view_of_one_layer_takes_more_levels_named_than_its_sides_give` and
`a_kernel_that_writes_a_compressed_image_has_it_decompressed_before_its_launch`
(the job at the renderer: forget, the solid tile filled in guest memory,
the metadata marked, one storage image of the host). The references are
Mesa's layout functions, not a host driver: no host Vulkan holds the
model's metadata, so these are not lavapipe tests.

### The rerun

The 104 cases of the baseline with either line (88 with `a written image:
compressed`, 18 with `N levels named`, 2 with both), rerun on RADV
`renderD129` at `14dbb4133` with `GZ28_CASES` (`glsl` in 407 s, `texture`
in 83 s); the lines are in `measure/gz28/rerun-gz28b.txt.gz`. No case logs
either line now.

| Cause | Cases | Pass before | Pass now | Fail now |
|---|---|---|---|---|
| a written image: compressed | 88 | 7 | 57 | 31 |
| N levels named, N in the layout | 18 | 2 | 7 | 11 |

What the cases that still fail stop on, by their first line now:

| Cases | First line of vmlab-hv now |
|---|---|
| 8 | a depth comparison, which samples a depth texture (GZ9b) |
| 7 | the background program writes a render target as Uint |
| 7 | the image at X (slot N): no entry at level N (F9) |
| 6 | (no line of vmlab-hv; image mismatches) |
| 5 | `smpf`: `query_lod` |
| 4 | an ASTC texture, which RADV does not sample (GH15) |
| 2 | the host lost the Vulkan device (F8) |
| 2 | a compressed tile in a mode the model does not decode (F10) |
| 1 | `load`: the format rgb9e5 converts |

- **F8. The host lost the Vulkan device twice.**
  `glsl.texture_functions.texturegrad.sampler2d_float_vertex` and
  `textureproj.isampler2d_vec4_vertex`: a job of pipe 1 ran 122 s on the
  host and `vkGetQueryPoolResults` returned a lost device; both cases
  failed with an image mismatch. Before this card both stopped at the
  compressed refusal, so their draws never ran. By the card's rule the
  GPU runs stopped there; the cause is not traced.
- **F9. A one-level view near the end of an image reads past it.** Seven
  cases of the level cause, all of `texture.compressed` (five ASTC, one
  BC1, one EAC), now fault reading the view's span: `no entry at level 0`
  is a missing leaf of the page table. Not traced on the device. The
  likely cause: the PBE carries the image's `Page-aligned layers`, so
  `Miptree::size` of the one-level view is a whole page from the level's
  address, which runs past the image's last page. A span that ends at the
  view's last level would not.
- **F10. Metadata that is not metadata.** In
  `texture_gather.offset.min_required_offset.2d.rgba8.size_npot` and
  `.2d.rgba8ui` (and in the two `texturesize` cases of 3D samplers, which
  pass because they read no texel) the metadata words are texel bytes,
  ASCII and a user pointer: memory the image never wrote, whose contents
  Vulkan leaves undefined. The model refuses them by name (GD8). Taking a
  word that is neither plain nor solid as undefined texels (the model is
  the only writer of compressed tiles) is a decision for the leader.
- **F11. A flaky test of the main crate.** The first `just ci::check` at
  `14dbb4133` failed in `net::nat::tests::forwarded_connections_are_bounded`
  and `..._across_forwards` while the rerun loaded the machine; both pass
  alone.

## GZ28i: F8 traced, the vertex jobs that lost the device

Card #1958. Measured on helios on 2026-12-10 in `/home/vmlab/src/stc/b1958`,
the assets copied from #1949's folder. Lavapipe ran in a throwaway
`archlinux:latest` container (MD15, Mesa 26.3.1), through the new
`GZ28_LAVAPIPE=1` of `measure/gz28/run.sh`, with Khronos validation where
`GZ28_VALIDATE=1` says so. The GPU ran twice, on RADV `renderD129` under
`win3d-gpu-AMD1.lock` (26 s and 66 s). Mesa was not read for this part. No
Apple file is in the repo or in CI (C2). The lines are in `measure/gz28i/`.

### The cause

- **F12. The runs that lost the device predate #1941.** The GZ28b rerun
  (`14dbb4133`), the GZ28c rerun (`dad044f0c`) and the baseline
  (`772e0a84f`) all ran before `8523da677` (#1941), which moved a vertex
  shader's texture and sampler from set 0 to the vertex set
  (`translate::VERTEX_SET`). Before it, the vertex module named set 0
  bindings that the draw's layout gives only to the fragment shader, and
  that set 0 of these draws does not hold at all. Proof on lavapipe at this branch with only #1941's change to
  `sample.rs` undone: validation reports
  `VUID-VkGraphicsPipelineCreateInfo-layout-07988`, "the vertex stage uses
  descriptor [Set 0, Binding 256]" and "[Set 0, Binding 4096]", which
  `pSetLayouts[0]` does not declare, and its GPU-assisted check then aborts
  vmlab-hv on the same lookup (`vvl-before-1941.txt.gz`,
  `f8-lavapipe-before-1941-tail.log.gz`).
- **Why no bound held.** The vertex shaders of both cases have no loop,
  so they count no steps (#1889) and no budget applies, and a draw is not
  split. The job was not long in steps: RADV read whatever lay at a
  binding that is not there as a texture descriptor, the texture unit did
  not finish, and the job ran until the kernel reset the GPU (122 s). The
  step budget and `SUBMISSION_BOUND_NS` bound the work a shader does; they
  cannot bound a descriptor that is not one. That all 24 lost devices of
  the baseline are vertex jobs of `texture_functions` fits this cause; it
  is inferred, not rerun case by case.

### What this card built

- **A module that reads outside its layout is refused by name**
  (`draw::module_bindings`, `draw::check_layout`, called by
  `Gpu::draw_pipeline`). Before a draw's pipeline is made, the
  `(set, binding)` of every descriptor its vertex and fragment modules
  declare must be one that the draw's layout gives that stage: set 1 for
  the vertex shader, set 0 for the fragment shader, each with the bindings
  that `draw_pipeline` builds. Anything else is refused before the host
  compiles the module, with the bindings named. A bug like the one #1941
  fixed is then a channel error, not a lost device.
- **The runner on lavapipe** (`measure/gz28/run.sh`): `GZ28_LAVAPIPE=1`
  runs the same cases in the container, `GZ28_VALIDATE=1` adds Khronos
  validation with GPU-assisted checks, `GZ28_LOG` is vmlab-hv's log filter
  and `GZ28_TIMEOUT` the seconds of a lavapipe run.
- **Tests** (`draw_bindings_tests.rs`):
  `a_vertex_module_that_samples_from_the_fragment_set_is_refused_by_name`
  (the module of before #1941, its texture and sampler in set 0, against
  the layout of set 1: refused naming both bindings; the module of #1941
  taken), `a_binding_the_layout_does_not_hold_is_refused`,
  `the_bindings_of_a_module_are_read_from_its_decorations` and
  `a_module_that_is_not_instructions_is_refused`. The same check on the
  device: lavapipe at `27d3ac271` with #1941 undone refuses both F8 cases
  by name ("the vertex shader reads set 0 binding 256, set 0 binding 4096,
  which the draw's layout does not give it (set 1, bindings [0, 256,
  4096]) (#1958)"), where without the check validation aborted
  (`f8-lavapipe-1941-undone-guard.txt.gz`).

### The two cases of F8

| Run, at `27d3ac271` | `texturegrad.sampler2d_float_vertex` | `textureproj.isampler2d_vec4_vertex` | Longest render, device | Longest dispatch, device |
|---|---|---|---|---|
| lavapipe | Pass | Pass | 78.3 ms | 244.4 ms (the run's first), then 44.1 ms |
| RADV | Pass | Pass | 359 us | 599 us |

On lavapipe every submission was under 100 ms but the first of the run, a
dispatch of 244.4 ms that is lavapipe's start-up counted as device time
(G21 of GZ27j); the same launch first in the second case took 40.2 ms.
The RADV run followed. No device was lost, and no `lost` or `amdgpu` line
was logged (`f8-lavapipe.txt.gz`, `f8-radv.txt.gz`).

### The 23 cases of GZ28c

The 23 `_vertex` cases of `measure/gz28c/not-run.txt`, at `27d3ac271`:

| Run | Pass | Fail | Lost device |
|---|---|---|---|
| lavapipe | 19 | 4 | 0 |
| RADV | 19 | 4 | 0 |

The four failures are the shadow cases
(`textureprojgradoffset.mirrored.sampler2dshadow_vertex`,
`textureprojgradoffset_pcoffset.mirrored_repeat.sampler2dshadow_vertex`,
`textureprojlodoffset.mirrored_repeat.sampler2dshadow_vertex`,
`textureprojlodoffset_pcoffset.repeat.sampler2dshadow_vertex`), refused
by name at "a depth comparison, which samples a depth texture (GZ9b)",
as GZ28c's other shadow cases are. Both runs give every case the same
result. On RADV the longest render took 360 us on the device. On lavapipe
one render took 1,873 ms (`textureprojgradoffset_pcoffset.mirrored.isampler1d_vec2_vertex`)
while other work loaded helios; alone it took 64.6 ms
(`not-run-lavapipe.txt.gz`, `not-run-radv.txt.gz`).

### What is left

- The other 22 lost devices of the baseline are not rerun here; S1's
  slices of `glsl` will rerun them.
- The 11 shadow cases stay at GZ9b's depth comparison.

## GZ28d: draws of more than one viewport (#1948)

The cause of S4 with 42 cases: `draw N: 2 viewports, of which GZ7c draws
one`, every one in `tessellation.tess_io` (`level_io` 2, `max_in_out` 40).
Mesa's `hk_flush_vp_state` and `agx_nir_lower_uvs.c` were read for facts
(D3), nothing was copied. Codes `V1` to `V4` are new and belong to this
section.

- **V1. A draw keeps every viewport and a scissor for each**
  (`draw::views`, `Draw::viewports`, `Draw::scissors`). hk writes one
  hardware scissor per viewport, in order, and names the first in `Depth
  bias/Scissor`, so viewport `i` takes entry `index + i` of the job's
  scissor array. That the hardware picks the entry by the viewport index
  is *inferred* from that layout. A viewport of no area is given to the
  host as one pixel under an empty scissor, and a draw whose every
  scissor is empty draws nothing. A draw of more than 16 viewports
  (`HK_MAX_VIEWPORTS`) is refused by name.
- **V2. The viewport index is the high half of the layer and viewport
  word** (`agx_nir_lower_uvs.c` packs the layer low and the viewport
  high). The vertex translation now writes `ViewportIndex` from it beside
  `Layer` (`translate/vertex.rs`, both the immediate and the register
  index of `st_var`). On AGX the tessellation and geometry stages run as
  kernels ahead of one hardware vertex shader, so this one word is the
  index for all three stages. A vertex shader that writes no such word
  draws into viewport 0, whatever the count, which is what the 42 cases
  need.
- **V3. The host takes the count of viewports as dynamic state**
  (`VIEWPORT_WITH_COUNT` and `SCISSOR_WITH_COUNT`, Vulkan 1.3) in every
  pipeline of the renderer, and `multiViewport` is enabled where the host
  has it. A draw of several viewports on a host without it, or past its
  `maxViewports`, is refused by name.
- **V4. Tests**:
  `st_var_of_the_layer_word_writes_the_layer_and_the_viewport_from_its_halves`
  (`vertex_tests.rs`, on the executor),
  `the_views_of_a_draw_take_one_scissor_each_from_the_first_entry`, and the
  host test `a_draw_of_two_viewports_lands_in_the_one_its_vertex_shader_names`
  (`render_tests.rs`): one triangle, two viewports (the left and the right
  half) and two scissors, drawn with no word (viewport 0), with viewport
  0 and with viewport 1, whose scissor (entry 1) cuts the bottom half.
  It passed on RADV `renderD129` at `85a9165c4`, 6 of 6 with the
  triangle and layered render tests.

The rerun, on RADV `renderD129` at `85a9165c4` in `/home/vmlab/src/stc/b1948`
(`flock win3d-gpu-AMD1.lock`, `timeout 1800`), with the baseline's slices:

| Run | Cases | Pass | Fail | NotSupported | Time |
|---|---|---|---|---|---|
| `run.sh tessellation 0 "" 4`, baseline | 276 | 55 | 42 | 179 | 272 s |
| the same, at `85a9165c4` | 276 | 97 | 0 | 179 | 241 s |
| `run.sh geometry`, baseline | 199 | 156 | 23 | 20 | 195 s |
| the same, at `85a9165c4` | 199 | 158 | 21 | 20 | 201 s |

Each of the 42 cases of this cause went from Fail to Pass, and no other
case of `tessellation` changed. `geometry` was rerun for its layered draws,
whose vertex shaders write the word and now write `ViewportIndex` too:
none of them changed; `geometry.basic.output_vary_by_texture` and
`output_vary_by_texture_instancing` went from Fail to Pass, which is #1941's
fix of a vertex shader's texture bindings, merged since the baseline. The
`@R` and `@H` lines are in `measure/gz28/gz28d-tessellation.txt.gz` and
`measure/gz28/gz28d-geometry.txt.gz`. No Xid and no lost device was
seen.

## GZ28e: storage images in a fragment shader, signed render targets, and the smaller refusals

Card #1949, S4's `smpi` cause and the smaller causes of the baseline's
kinds, in the order of their counts. Mesa's `hk_cmd_draw.c`,
`hk_image.c`, `agx_compile.c`, `agx_nir_lower_texture.c`,
`agx_tilebuffer.c` and `agx_uvs.h` at `mesa-26.3.1`, and lines of dEQP's
`vktShaderRenderBuiltinVarTests.cpp`, were read for facts (D3), nothing
was copied. Codes `F12` to `F17` continue the list above. The causes were found from a run of the cases
with vmlab-hv's GPU log at debug, which prints each refused program.

What was built:

- **F12. A fragment shader's storage images go by address**
  (`draw::fragment_storage_images`, `translate/image.rs`). The 20 cases of
  `geometry.layered.*.secondary_cmd_buffer*` draw with a fragment shader
  that loads the storage image's texel at its pixel and layer (`smpi`
  marked `rw`, state slot 0) and stores a texel there (`imgw`, slot 1),
  the two descriptors its preamble copies from the descriptor set. The
  draw now decodes both, the texture and the PBE descriptor, into images
  by address (GZ16c), as a spilled render target's are (GZ26b3): the
  translation reads and writes guest memory, the draw counts as one that
  stores, and the texture cache checks the address space after it. Mesa's
  Vulkan driver never compresses a storage image (`hk_image.c`), so a
  compressed one is refused by name. The same path takes the case of the
  `imgw` through a state slot (`fragcoord_msaa_input`).
- **F13. An integer store into a signed render target is signed**
  (`Bindings::sint_targets`). A `st_tile` of `i8`, `i16` or `i32` gave a
  `Uint` output for every integer target, and the renderer refused it on
  an `rgba8i` or `rg32i` target: Mesa's background program clears such a
  target so, and a fragment shader writes an `ivec` output so. Into a
  signed target the output, and a tile load of it, are now of the signed
  class, a 16-bit register sign-extended.
- **F14. `backfacing` in a fragment program** (sr 62) is `FrontFacing`
  negated: Mesa compiles `load_front_face` to the negation of
  `load_back_face_agx`, which reads it.
- The refusal of a varying that the vertex shader does not write now
  names what the vertex shader writes and the UVS of the draw (F16).

Unit tests: `a_fragment_shader_loads_and_stores_a_storage_image_by_address`
(`spill_tests.rs`: the instructions of the dEQP shader, the refusal
without images by address, then the texel of each pixel and layer read
and written at `Miptree::offset` and no other word),
`an_integer_store_into_a_signed_target_is_a_signed_output` and case
`(62, 1, 0, 0)` of the special registers (`kernel_tests.rs`).

### The rerun

The 82 cases of the baseline with any line of these causes, rerun on RADV
`renderD129` with `GZ28_CASES` (`geometry` in 45 s, `glsl` in 91 s,
`query_pool` in 49 s); the lines are in `measure/gz28/rerun-gz28e.txt.gz`.
By the cause of the case's first line in the baseline:

| Cause | Cases | Pass before | Pass now | Fail now |
|---|---|---|---|---|
| `smpi`: rw outside a fetch of a kernel | 20 | 0 | 20 | 0 |
| the background program writes a target as Uint | 8 | 0 | 6 | 2 |
| a varying the vertex shader does not write | 20 | 17 | 17 | 3 |
| `smpf`: `query_lod` | 2 | 0 | 0 | 2 |
| the `backfacing` special register | 1 | 0 | 1 | 0 |
| the sparse form of a sample of a cube | 3 | 0 | 0 | 3 |
| no entry at level N | 4 | 0 | 0 | 4 |
| a depth comparison (GZ9b) | 1 | 0 | 0 | 1 |
| `imgw` in a fragment program through a state slot | 2 | 1 | 1 | 1 |

The other 21 cases had another first line; 7 of them, the `rgba8i`
gathers that GZ28b's rerun left at the Uint line, pass now.

What the cases that still fail stop on, and why (named, not built):

- **The sparse sample of a cube** (5 cases, the 2 cube `rgba8i` gathers
  of the Uint cause among them): refused by GZ27b's design, which places
  no residency code of a cube.
- **F15. `query_lod`** (2 cases; 5 more `texturequerylod` cases stop on
  it). The host's `OpImageQueryLod` gives the level and the level of
  detail, but the model applies hk's sampler bias (the uniform the
  preamble loads) in the shader, and how the hardware adds that bias and
  clamps in the two results is shown by no source read. It needs that
  decision.
- **No entry at level N** (4 cases): the read of the program runs into a
  page that is not mapped. The decoder finds no end of the program in the
  pages read, so the read goes on a page at a time until a page is not
  mapped. Inferred: these programs hold `stack_*` instructions, which the
  decoder does not take (S6).
- **A depth comparison** (1 case; 8 more gathers of `depth32f` stop on
  it): GZ9b's refusal.
- **F16. A varying the vertex shader does not write** (3 cases, all of a
  secondary command buffer). The new message shows the cause: the VDM
  state gives a UVS of 5 indices with the layer at 4 (an Output Select of
  a layered pass), while the vertex shader writes no user varying or
  indices 5 to 7, past that UVS, and the fragment shader reads index 4.
  The UVS the renderer takes for the draw is not the one the two shaders
  were linked for. Not traced.
- **F17. `fragdepth.line_list_d32_sfloat_no_depth_clamp` passed only
  because its draws were refused.** Its two fragment shaders store one
  uniform word in all four components of an `imgw` where a sample is
  covered, as the `imageStore(storageImage, imageCoord, uvec4(1))` of
  dEQP's source does. Inferred: the check compares the depth only where
  that image is marked, so a draw that never ran passed. With F12 the
  draws run, and the check fails with no line of vmlab-hv. The cause is
  not traced.

## Commands

```
measure/gz28/run.sh assets
measure/gz28/run.sh dEQP-VK.api.smoke 0 6
measure/gz28/run.sh <list> <from> <count> <every>
measure/gz28/run.sh sample
GZ28_LAVAPIPE=1 GZ28_NAMES=<file> measure/gz28/run.sh glsl
python3 measure/gz28/table.py measure/gz28/baseline.txt.gz 1
just ci::hv-gate-gz11
```

## GZ28a: F6 and S5

Card #1945 took F6 and S5. Measured on helios on 2026-12-10 in the work
folder `/home/vmlab/src/stc/b1945`, on RADV `renderD129` (`flock
win3d-gpu-AMD1.lock`, `timeout 1800` per run) and on lavapipe in the
container, at `179140167`. Mesa's `hk_cmd_meta.c` and `libagx` were read
for facts (D3), nothing was copied.

**F6, the SIGSEGV on a vCPU, is fixed** (`57e7a299b`). The draw pipeline
layout keeps the fragment program's bindings in set 0 and the vertex
program's in set 1, but the translator put the texture, the sampler and
the heap of every module in set 0. A vertex module that samples thus read
the fragment program's descriptors. Under gdb on lavapipe the crash was in
`vkCreateGraphicsPipelines` (from `draw_pipeline`) or in the JIT code of a
worker thread. On RADV it was the SIGSEGV after a lost device, the 48 lines
below. The texture, the sampler and
the heap now take the set of the module's stage. The test
`the_textures_and_samplers_of_a_module_are_in_the_set_of_its_stage`
(`vmlab-hv-agx`, `tests/sample.rs`, `1b7451e53`) failed before the fix
("Vertex: binding 1 is in set 0") and passes after it.

Correction to "The failures by kind": the baseline does hold lost devices.
48 lines of `baseline.txt.gz` say the host lost the Vulkan device, in 24
cases, all `glsl.texture_functions.*_vertex`. That is F6.

**The 8 `maintenance6` mismatches of S5 are fixed** (`0b8c111fd`). Their
`indexed_draw` render pass draws nothing, which honeykrisp turns into a
clear of the image. On a compressed image that clear is the kernel
`libagx_fast_clear`: it writes only the metadata (every subtile solid) and
8 copies of the colour at the start of each 16x16 tile. The model read the
image without its metadata, so a copy of it out held the colour in 8
texels of each tile and 0 in the rest. The texture reader of draws and
kernels now reads the metadata (`vulkan::metadata_span`) and resolves an
all-solid tile to its colour (`Miptree::resolve_compression`). A tile in
any other mode, a short metadata buffer, a solid tile of a multisampled
image and a solid tile whose 8 copies differ are refused by name (GD6).
The test `a_solid_tile_of_a_compressed_texture_is_its_colour_in_every_texel`
(`vmlab-hv-devices`, `texture_tests.rs`) covers it. The `count` variants
use a 32x32 image, which is not compressed, and passed before. Splitting
the launch into parts (#1882) was ruled out: the cases failed the same
with the split turned off. The 16 `nulldescriptor` cases of the `count`
variants that fail are not S5 (a null index buffer) and were not run here.

**`image_atomic_op_local_size_1` is not traced.** It fails on RADV and on
lavapipe with "Comparison failed for pixel 0" (the CTS stops at the first
mismatch), and `image_atomic_op_local_size_8` passes. It is not the split
of the launch. The two kernels differ: local_size_1 writes 0 to the image
through `ts0` under `thread_index_in_threadgroup == 0`, then does a global
`atomic add`, and its preamble writes 64-bit uniforms at odd indices
(`mov du15, dr4`) and adds the base uniforms `u20`/`u21` to both the
thread and the group ids. local_size_8 reduces with `simd iadd` first. The
translator's `UniformStore` copies the halves one by one, so an odd index
is not the cause by itself. The next step is the ordering of the image
write against the atomic, and the values of `u20`/`u21`.

The reruns at `179140167`:

| case | before | RADV | lavapipe |
| --- | --- | --- | --- |
| `indexed_draw.*_maintenance6` (10 cases, the 8 of S5 among them) | 8 Fail | 10 Pass | |
| `texture.sampler2d_fixed_vertex` | Fail, lost device | Fail, image mismatch (S4) | Fail, image mismatch (S4) |
| `textureoffset.repeat.usampler2d_vertex` | no result (the SIGSEGV) | Pass | Pass |
| `texture.isamplercubearray_bias_fragment` | Fail | Fail | Fail |
| `textureoffset.repeat.sparse_sampler2dshadow_vertex` | NotSupported | NotSupported | NotSupported |
| `image_atomic_op_local_size_1` | Fail | Fail | Fail |
| `image_atomic_op_local_size_8` | Pass | Pass | Pass |

`sampler2d_fixed_vertex` now fails on a kernel writing a compressed image,
which is S4's largest cause, and no longer on F6.

A wider run on lavapipe, `glsl 16032 160 24` (160 cases of
`texture_functions`, one in 24): every case gave a result, with no fatal signal and no lost
device. 54 passed, 79 failed with an image mismatch and 27 were not
supported. Those mismatches are lavapipe's and are not compared with the
RADV baseline here.

What is left of S5: `image_atomic_op_local_size_1`.

Commands (in the work folder of `measure/gz28/run.sh`; set
`VMLAB_HV_TEST_APPLE_GZ28_IMAGES=1` to have each case's result and
reference images logged as `@I` lines, the `.qpa`'s `<Image>` elements):

```
measure/gz28/run.sh draw.dynamic_rendering.primary_cmd_buff.indexed_draw 0 2
measure/gz28/run.sh draw.dynamic_rendering.primary_cmd_buff.indexed_draw 52 8
measure/gz28/run.sh compute.pipeline.basic 16 2
measure/gz28/run.sh glsl 16416 2 24
measure/gz28/run.sh glsl 19224 2 24
```

## GZ28j: F9, F10, N2 and N3

Card #1959 took F9 and F10 of GZ28b and the review notes N2 and N3 of
#1946.

- **F9, a one-level view that reads past its image, is fixed.** A view of
  one level of a block-compressed image in a format of its blocks starts
  at the level's address and names the image's `Page-aligned layers`, so
  `Miptree::size` of its layout is a whole page from that address.
  `Miptree::through_level` drops the levels after the view's and ends the
  span at the last byte of an element of the levels it keeps, in the last
  layer. The kernel's storage image (`vulkan_kernels.rs`) reads and writes
  back that span. Test: `a_one_level_view_spans_to_its_last_element_and_no_further`
  (`image_compressed_tests.rs`): 224 bytes of a 4 by 3 level whose layout
  is a page, read and written back as from the padded span.
- **N3.** `compute::decompress` reads and writes the same span. Test:
  `a_compressed_image_whose_level_ends_at_the_last_mapped_page_is_decompressed`
  (`cdm_tests.rs`): the image of the GZ28b scene placed so that its level
  ends at the last mapped page, with its layer padded to the page after.
- **F10, decided by the leader.** A metadata word that is neither plain
  nor solid is memory the image never wrote (the model writes no other
  word), whose texels Vulkan leaves undefined. `Miptree::resolve_compression`
  (the texture reader of draws and kernels) and `Compressed::decompress`
  read such a tile as a plain one and count it; the caller logs one debug
  line per image read with its address. A solid tile whose eight copies
  differ, and a solid tile of a multisampled image, are still refused by
  name. `Target::load_meta` (a render target's load) and `zs::check_plain`
  keep their refusal. Tests:
  `a_tile_neither_plain_nor_solid_is_undefined_texels_and_a_solid_one_is_checked`,
  `a_solid_tile_of_a_compressed_texture_is_its_colour_in_every_texel`
  (changed: another mode and a mix are now read as plain), and the GZ28b
  job test (an undefined tile dispatches and is marked uncompressed, a
  solid tile whose copies differ fails the job).
- **N2.** A compressed image that a kernel only loads is still
  decompressed in guest memory. Decompressing into host memory only would
  not serve a kernel that reaches the image by address, which reads guest
  memory. The change is safe because no reader sees it: every reader of a
  compressed image's texels is the model and goes through the metadata,
  which gives the same texels before and after; the texels are written
  before the metadata (a word read at any time names texels that hold its
  values); the guest CPU reads no optimally tiled image's memory in a
  defined way; and Mesa's `libagx_decompress` rewrites an image in place
  the same way. The reason is in `compute.rs`. Test:
  `decompressing_an_image_for_a_load_changes_no_texel_any_reader_sees`.

### The rerun

The nine cases, rerun on RADV `renderD129` at `2262badbe` with
`GZ28_CASES` (`texture` in 37 s, `glsl` in 26 s, work folder `b1959`); the
lines are in `measure/gz28/rerun-gz28j.txt.gz`. No case logs `no entry at
level` or a refused metadata mode.

| Case | Before (GZ28b) | Now |
|---|---|---|
| `glsl.texture_gather.offset.min_required_offset.2d.rgba8.size_npot.mirrored_repeat_clamp_to_edge` | Fail, F10 | Pass |
| `glsl.texture_gather.offset.min_required_offset.2d.rgba8ui.size_npot.mirrored_repeat_clamp_to_edge` | Fail, F10 | Pass |
| `texture.compressed.bc1_rgba_srgb_block_2d_compute_pot_compute` | Fail, F9 | Pass |
| `texture.compressed.eac_r11g11_unorm_block_2d_compute_npot_compute` | Fail, F9 | Pass |
| `texture.compressed.astc_10x10_srgb_block_2d_compute_npot_compute` | Fail, F9 | Fail, GH15 |
| `texture.compressed.astc_10x6_srgb_block_2d_compute_pot_compute` | Fail, F9 | Fail, GH15 |
| `texture.compressed.astc_4x4_srgb_block_voidextent_2d_npot` | Fail, F9 | Fail, GH15 |
| `texture.compressed.astc_6x6_srgb_block_voidextent_2d_pot` | Fail, F9 | Fail, GH15 |
| `texture.compressed.astc_8x6_unorm_block_2d_compute_npot_compute` | Fail, F9 | Fail, GH15 |

The five ASTC cases now pass the kernel that wrote their view and stop at
the draw that samples it: RADV samples no ASTC texture and the renderer
decodes none (GH15).

Command (in the checkout of the branch):

```
GZ28_DIR=<work folder> GZ28_CASES=<file of the nine names> measure/gz28/run.sh texture 0
GZ28_DIR=<work folder> GZ28_CASES=<file of the nine names> measure/gz28/run.sh glsl 0
```

## GZ28g: F7, the slow 3D filtering of `texture` (#1951)

Card #1951 took F7. Measured on helios on 2026-12-10 and 11 in the work
folder `/home/vmlab/src/stc/b1951`, on RADV `renderD129` (`flock
win3d-gpu-AMD1.lock`, `timeout 1800` per run) with `measure/gz28/run.sh`.
Codes `T1` to `T4` are new and belong to this section.

- **T1. The host time of F7 was the guest's CPU, not the model.** At the
  baseline's `772e0a84f` the case
  (`texture 5300 1`) logged `a written image: compressed` for hk's copy
  kernel into the 3D texture 1.3 s after its first compute job, and its
  first fragment job was done 0.2 s later. After that vmlab-hv logged no
  GPU line, and one vCPU thread (`vcpu-7`) used 287 s of CPU in 292 s
  (per-thread CPU time from `/proc`, every 10 s), while the model's
  threads were idle. The case ran more than 8 minutes and was stopped by
  hand. The copy was refused, so the texture held no texels, the
  rendered image was wrong, and deqp-vk's check of a wrong trilinear 3D
  image on the emulated CPU is what took the time. That this check is
  slow only when the image is wrong is *inferred* from the timing (the
  same draws pass in 1.7 s, T2); deqp-vk's source was not read.
- **T2. GZ28b fixed it.** The decompression before a kernel that
  writes a compressed image (GZ28b, #1946) lets the copy run. At
  `363abc368` (`next`) the F7 case alone passes; the whole test,
  boot included, took 14.71 s. No change of the model was needed, so this
  card has no fix of the model and no case to skip.
- **T3. The runner names a slow case.** `deqp_vk_cases_each_give_a_result`
  (`tests/s1_apple.rs`) now writes `@T <case> <seconds>`, the host time of
  each case, beside its `@R` line, so a slow case is named by the run and
  not only by the timeout that ends it. `table.py` ignores the line. This
  is a measurement, not a limit.
- **T4. A refusal that changes no result.** 30 cases of the sample log
  `a written image: level N of an image of N` for a kernel (F7 among
  them: `level 6 of an image of 6`); all 30 pass. The cause is not
  traced. It is left for the leader.

### The rerun

The one-in-100 sample of `texture` (`run.sh texture 0 "" 100`, 281
cases), at `9bafab106`: every case gave a result in 314 s (the test
329.84 s, the run 342 s with the build), against the baseline's 53 cases
in the 1800 s limit. The slowest case took 9.8 s
(`explicit_lod.2d.sizes.57x35_linear_linear_mipmap_linear_clamp`), F7
1.7 s. A run at `363abc368` before T3 gave the same result for each of
the 281 cases. The lines are in `measure/gz28/gz28g-texture.txt.gz`.

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| texture.compressed | 10 | 3 | 7 | 0 |
| texture.compressed_3D | 9 | 4 | 2 | 3 |
| texture.explicit_lod | 4 | 4 | 0 | 0 |
| texture.filtering | 75 | 61 | 4 | 10 |
| texture.filtering_anisotropy | 1 | 1 | 0 | 0 |
| texture.mipmap | 5 | 3 | 0 | 2 |
| texture.shadow | 62 | 4 | 7 | 51 |
| texture.swizzle | 115 | 0 | 0 | 115 |
| **all** | 281 | 80 | 20 | 181 |

Of the baseline's 53 cases, 29 went from Fail to Pass (every `filtering`
case but one, the BC, EAC and ETC2 cases of `compressed` and
`compressed_3D`, and three of `explicit_lod`), 10 still fail (nine ASTC
cases and `2d_array.formats.e5b9g9r9_ufloat`) and 14 are as before (2
Pass, 12 NotSupported). The 20 that fail, by their first line of
vmlab-hv: 9 ASTC textures that RADV does not sample (GH15), 7 `shadow`
cases with a depth comparison (GZ9b), 2 kernel loads of a format that
converts (`rgb9e5` in `2d_array.formats.e5b9g9r9_ufloat`, `rg11b10f` in
`3d.formats.b10g11r11_ufloat_linear`), 1 `imgwblk` of a block in two
classes (`cube.formats.a4b4g4r4_unorm.linear.seamless`) and 1 sampler of
unnormalised coordinates (`unnormal.formats.r8g8b8a8_unorm.linear`). The
115 `swizzle` cases are NotSupported. No Xid and no lost device was
seen.

At this rate all of `texture` (28,069 cases) is about 9 hours on one GPU,
which S2 can run in slices of `_FROM`/`_COUNT`. A case whose image is
wrong can still be slow in deqp-vk's check (T1); `@T` names it.

Commands (in the checkout of the branch):

```
GZ28_DIR=<work folder> GZ28_CASES=<file with the F7 case> measure/gz28/run.sh texture 0
GZ28_DIR=<work folder> measure/gz28/run.sh texture 0 "" 100
```

## GZ28l: the rest of F9 and F10, a viewport index past the count, and `image_atomic_op_local_size_1` (#1965)

**F10 for the other readers.** `Target::load_meta` (`agx/target.rs`) and
`zs::check_plain` (`agx/zs.rs`) now apply GZ28j's rule: a metadata word
that is neither plain nor solid is read as plain, counted and logged once
at debug level per target or depth buffer. The refusals GZ28j kept stay:
metadata shorter than the image, a solid tile whose colour copies differ
or that lies past the image. A solid tile of a compressed depth or stencil
buffer is still refused by name ("is solid, which the model does not
decode"), because the model has no decoder for it. No recorded case had
stopped on these refusals, so the change is covered by unit tests
(`target_tests`, `zs` tests, the depth test of `render_tests`) and by no
rerun.

**F9 for texture paths.** A draw's texture reader (`vulkan.rs`) and
`vulkan_kernels::texture` read `Texture::read_tree()`: the miptree cut at
the view's last level, the whole tree for a sparse texture. The first
rerun of `texture.compressed` crashed vmlab-hv in `resolve_compression`
(`miptree.rs`, a slice end 4 bytes past the span): a solid last tile keeps
8 colour copies at its start, and the span ended at the last element of
the level. `through_level` now also keeps the metadata levels of the kept
levels and ends at the later of the last element and the last tile's
copies. `a_texture_view_is_read_through_its_last_level` covers a one-level
view, a compressed two-level span and a 50x34 image whose solid last tile
reaches past the last element.

**N3: a viewport index past the count is clamped to viewport 0.** Read
for facts (D3): Honeykrisp (`hk_flush_vp_state`) programs the draw's
viewports and scissors and passes the index from the shader unchecked, so
on the hardware the result is undefined, and gallium's draw module, under
lavapipe, maps an index outside [0, 16) to 0 (`draw_clamp_viewport_idx`).
No driver drops the primitive. The translator now clamps an index at or
past 16 to 0 (`vertex.rs`, `layer_viewport`), and a draw whose vertex
shader writes the viewport gives the host the most viewports it has
(`min(16, maxViewports)`) padded with copies of viewport 0 and scissor 0
(`draw::host_views`), so an index past the draw's count lands on viewport
0. On a host without `multiViewport` an index past 0 is still undefined.
Tests: `a_viewport_at_or_past_sixteen_is_viewport_0`,
`a_draw_that_writes_the_viewport_gives_the_host_its_first_past_its_count`
and two more words in the two-viewport host test of `render_tests`.

**`compute.pipeline.basic.image_atomic_op_local_size_1`.** Traced with a
local patch (not committed): every texel was the expected value plus
0x10000002 (input 0x0ea1f462, texel 0x1ea1f464), the PBE descriptor's word
3 that the preamble leaves in `r11`. The image is `r32`, and Mesa's
`pack_pbe` sets the swizzle only for the format's channels, so the PBE
names memory channel 0 for all four components. `TexelFormat::sources()`
let the last component (alpha, `r11`) take channel 0. The first component
that names a channel now takes it (`texel.rs`,
`a_channel_named_by_several_components_takes_the_first`).
`local_size_8` passed before because its `r11` held 0.

**Reruns** at 0c45d866f (the code of this card), RADV on renderD129 under
`run.sh`'s lock, lavapipe in its container, recorded in
`measure/gz28/rerun-gz28l.txt.gz` (657 cases) and
`rerun-gz28l-lavapipe.txt.gz` (9 cases):

| group | cases | Pass | Fail | NotSupported | against the baseline |
|---|---|---|---|---|---|
| compute.pipeline.basic | 78 | 73 | 0 | 5 | `image_atomic_op_local_size_1` Fail to Pass |
| texture (GZ28b list) | 39 | 29 | 10 | 0 | no Pass to Fail, no crash |
| glsl (GZ28b list) | 65 | 52 | 13 | 0 | 8 `*_vertex` cases Fail to Pass |
| tessellation (first 4 groups) | 276 | 97 | 0 | 179 | no change |
| geometry | 199 | 179 | 0 | 20 | `input.triangle_strip_adjacency.vertex_count_0` Fail to Pass |

Over texture, glsl and compute: 145 Pass to Pass, 9 Fail to Pass, 23 Fail
to Fail, 5 NotSupported, none Pass to Fail. The ones that still fail are 9
ASTC textures (GH15), `2d_array.formats.e5b9g9r9_ufloat`, 5
`texturequerylod` and 8 `texture_gather` cases on `d32f`. The 8 glsl and
the geometry case that now pass were not traced, and are not claimed for
this card: other changes of `next` since GZ28b and GZ28d touch them.
Under lavapipe both `image_atomic_op` cases pass, `bc1` and `eac` pass and
the 5 ASTC cases fail image verification as before. No Xid and no lost
device was seen.

No Apple file is in the repo or the run. Mesa's sources were read for the
facts above and nothing was copied.

Commands (in the checkout of the branch):

```
GZ28_DIR=<work folder> GZ28_CASES=<case file> measure/gz28/run.sh compute 0
GZ28_DIR=<work folder> measure/gz28/run.sh tessellation 0 "" 4
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_CASES=<case file> measure/gz28/run.sh texture 0
```

## GZ28f: the stack ops in the decoder table (S6)

Card #1950, S6. Mesa's `src/asahi/isa/AGX2.xml`, `agx_pack.c`,
`agx_compile.c` and `agx_lower_spill.c` at `mesa-26.3.1` (`fec8830e`) were
read for facts (D3), nothing was copied. No Apple file is in the repo or
in CI (C1, C2). Measured on helios on 2026-12-10 in the work folder
`/home/vmlab/src/stc/b1950`.

What was built:

- **The table** (`isa.rs`): `stack_load`, `stack_store` and
  `stack_adjust`, 6 or 8 bytes, with AGX2's operand fields. The index is a
  byte offset into the thread's stack: an immediate, or a 32-bit register
  (`load_scratch` and `store_scratch` of an indexed temporary). In Mesa's
  GLES2 corpus the offset of a dynamic read is the index shifted left by
  4, the stride of the `vec4` elements whose constant spills are at 0, 16,
  32 and so on, so the unit is a byte. `stack_adjust` takes the size in
  32-bit words, signed: Mesa writes it once at the start of a part that
  uses the stack, and once more negated at the end of a fragment program
  that runs once per sample.
- **The translation** (`translate/stack.rs`): the stack is a `Private`
  array of 16-bit halves of each invocation, as long as the largest
  `stack_adjust` of the program. `i16` and `i32` elements are one or two
  whole halves. An `i8` store changes only its byte. An element past the
  array reads 0 and is not written. These are refused by name: a stack
  access in a program with no `stack_adjust`, a shifted index, a
  converting format, and a 32-bit element in 16-bit registers. Mesa's
  compiler writes none of them. A kernel with a stack gets no save area
  of #1912 (`resume.rs`), because the record does not hold the stack.
- **Tests**: `the_stack_instructions_print_as_mesa_prints_them` (`isa.rs`,
  lines of the GLES2 corpus and of GZ21's corpus) and the four tests of
  `translate/stack_tests.rs` (the refusals, and the stack's length);
  `tests/deqp.rs` and the swept encodings of `tests/alu.rs` now decode
  their stack lines as Mesa prints them. The program that spills is
  `linear` of the compute corpus with its value taken through the stack:
  `stack_adjust 16`, an `i32` spill at byte 4 and an `i16` spill at byte
  2, both registers overwritten, an `i32` fill with the offset in a
  register and an `i16` fill from an immediate, then their sum stored.
  Each of 16 threads must store `4i + 7`.
  `a_kernel_that_spills_to_its_stack_fills_what_each_thread_spilled`
  (`tests/stack.rs`) runs it on the executor, and
  `a_kernel_that_spills_to_its_stack_stores_what_it_filled`
  (`vmlab-hv-devices`, `render_tests.rs`) runs it as a compute job on the
  host's Vulkan.
  With `measure/gz6/run.sh` at `32f817334` the device test passes on
  lavapipe in the container (Mesa 26.3.1, all 373 tests of `apple::agx`
  pass) and on RADV `renderD129` under `win3d-gpu-AMD1.lock` (Mesa
  26.2.6, the 73 of `render_tests` pass).

The harness count, `decode.sh` again over a corpus rebuilt with
`measure/gz21/build.sh` and `shim.sh glsl` (the same 7,165 distinct
parts and 251,507 instructions as GZ21), at `32f817334`
(`measure/gz28f/decode.txt`): every instruction is matched to Mesa's
line, and none is refused. Before, 1,432 were refused (`stack_store` 890,
`stack_load` 520, `stack_adjust` 22).

The rerun: the glsl cases whose programs hold a stack instruction in the
shim run's disassembly, 28 cases (`measure/gz28f/cases.txt`): 12 of
`indexing.tmp_array` (`*_const_write_dynamic_*read_*`) and 16
`atomic_operations.*_compute_shared`. The cases ran with
`GZ28_NAMES=measure/gz28f/cases.txt measure/gz28/run.sh glsl` on RADV
`renderD129` under `win3d-gpu-AMD1.lock`, once at `next` (`78501f809`)
and once at `32f817334`:

| Cases | `next` | this card |
|---|---|---|
| `indexing.tmp_array` (12) | 12 Fail (image mismatch) | 12 Pass |
| `atomic_operations.*_compute_shared` (16) | 16 Fail (result value check) | 16 Pass |

The lines are in `measure/gz28f/next.txt.gz` and `radv.txt.gz`. No Xid
was seen and no device was lost.

Other finding: at `next` these cases did not fail on the refused
instruction by name. The code reader (`background::program_code`, with
`read_parsed_bytes`) treats a decode failure as code that goes on past
the bytes read, reads the next page, and ends at the first page that maps
nothing: "the main at ...: no entry at level 0". So the decoder's refusal
never reached the log. This card does not change that.

Commands:

```
cargo test -p vmlab-hv-agx --test stack
cargo test -p vmlab-hv-agx --lib stack
JOBS=12 measure/gz21/build.sh <work>
JOBS=12 measure/gz21/shim.sh <work> measure/gz21 glsl
measure/gz21/decode.sh <work> measure/gz21 <checkout>
GZ28_DIR=<work> GZ28_NAMES=<repo>/hv/docs/plans/phase-asahi/measure/gz28f/cases.txt \
    measure/gz28/run.sh glsl
```

## GZ28m: the causes of F16, F17 and T4 (#1969)

Card #1969 traced the three causes that GZ28e (F16, F17) and GZ28g (T4)
left open. Mesa's `hk_cmd_draw.c`, `hk_cmd_meta.c`, `hk_image_view.c`,
`agx_linker.c`, `agx_nir_lower_uvs.c` and `agx_compile.c` at `mesa-26.3.1`,
and dEQP's `vktQueryPoolStatisticsTests.cpp` and
`vktShaderRenderBuiltinVarTests.cpp`, were read for facts (D3), nothing
was copied. The causes were found on lavapipe in the container (MD15) with
vmlab-hv's GPU log at debug, which now prints both programs of a varying
mismatch, and with `GZ28_PRINT=1`, new in `run.sh`, which puts each
case's `.qpa` end into the run's log. Measured on helios on 2026-12-11 in
the work folder `/home/vmlab/src/stc/b1969`.

- **F16. A no-op fragment program keeps the previous one's words**
  (`draw::drawn_fragment_shader`). The refused draw of the 20
  `query_pool.statistics_query.*` cases is not the test's: it is the
  depth-only clear of `vkCmdClearAttachments` (`vk_meta`), whose vertex
  shader loads the rectangle and writes the layer and viewport word at
  UVS index 4 (Output Select `Viewport target` and `Render target`, no
  `Varyings`). Its fragment program writes nothing, so Mesa's linker marks
  it a no-op (`tag_write_disable`) and the Vulkan driver writes no
  Fragment Shader words for it (`dirty.fragment_shader &= !no_op`): the
  PPP state still named the test's fragment shader, which reads its
  colour at UVS index 4. The second Fragment Control word's `Tag write
  disable` now gives the draw no fragment shader (`Shader::none` of
  GZ25d), as the hardware runs none. The three `secondary` cases that
  failed did so because the clear was refused; the other 17 passed with
  the refusal logged.
- **F17. A store by address of a format of fewer than four channels**
  (`TexelFormat::sources`, `translate/texel.rs`). The depth of pass 1 was
  right: the depth buffer the job wrote back and the texture pass 2
  sampled held the 19 values of the marked pixels. Pass 2 stores the
  sampled depth into an `r32f` storage image by address (F12). Mesa's
  `pack_pbe` sets the store swizzle of a component only for the format's
  channels and leaves the others 0, so the PBE of an `R32` image has the
  swizzle `[0, 0, 0, 0]`, and the store took the last component that
  names channel 0, the alpha, which the `smpi` of one channel leaves 0:
  every texel of the validation image was 0. A store now keeps only the
  first components, as many as the format has channels, which is what
  the model's host storage images already did (`storage_format`). The
  case's sibling `fragdepth` cases failed the same way: every
  `*_no_depth_clamp` case of a supported format and every
  `*_multisample_4` case; the `depth_clamp` cases expect 0 and passed.
- **T4. A loaded view past the levels of its sides**
  (`WrittenImage::from_texture`, `image.rs`). The copy kernel of
  `hk_cmd_meta.c` that writes a level of a 3D texture loads the 2D array
  view of the compressed 3D image (63 by 57 by 64 in
  `texture.filtering.3d.combinations.*`), a layer and a level at a time.
  At level 6 the view's sides give 6 levels and the image has 7 (its
  depth), and a texture descriptor, unlike a PBE (GZ28b), names no count
  of levels, so the load's layout had no level 6. The view's level
  follows the levels of its sides, as the 3D image's does, so a view of
  one layer is now laid out with the levels up to its own; a view of more
  layers past its sides' levels is refused by name, as its layer stride
  depends on a count the descriptor does not give. The 30 cases passed
  before because the refused copy wrote the 1 by 1 level, which their
  filtering does not reach.

Unit tests: `a_draw_with_tag_writes_disabled_runs_no_fragment_shader`
(`draw_bindings_tests.rs`), `a_store_keeps_only_the_components_of_the_formats_channels`
(`texel_tests.rs`: `R32` float with `[0, 0, 0, 0]`, two-channel formats in
both orders and BGRA) and `a_loaded_view_past_its_sides_levels_is_laid_out_up_to_its_level`
(`image_compressed_tests.rs`: the descriptor the F7 copy kernel loaded,
laid out at level 6 where a 3D image of 63 by 57 by 64 has it, and the
refusal of two layers).

### The rerun

The 95 cases of the three causes (`b1969/all.txt`: the 20 `query_pool`
cases of F16, all 45 `fragdepth` cases, and the 30 `texture` cases of
T4) ran with `GZ28_NAMES` at `0454bdbf8`, first on lavapipe in the
container (Mesa 26.3.1) and then on RADV `renderD129` (`flock
win3d-gpu-AMD1.lock`). The lines are in `measure/gz28/gz28m-lavapipe.txt.gz`
and `gz28m-radv.txt.gz`. Before is lavapipe at `next` (`1c309e2cb`, and
`ce113231b`, which only adds the logs, for the 44 `fragdepth` cases not
in the first run); GZ28e's and GZ28g's RADV reruns gave the same for the
cases they hold.

| Cause | Cases | Pass before | Pass now (lavapipe) | Pass now (RADV) |
|---|---|---|---|---|
| F16: the no-op clear's stale fragment shader | 20 | 17, all 20 refused | 20 | 20 |
| F17: `fragdepth`, supported | 21 | 9 | 21 | 21 |
| F17: `fragdepth`, NotSupported | 24 | - | - | - |
| T4: `texture`, a level past its sides | 30 | 30, all refused | 30 | 30 |

No case logs F16's or T4's refusal now. Each `*_multisample_2` and
`*_multisample_4` case (6) still logs one refused job and passes: render
target 0 of a later job has a compressed tile in mode
`0xff000000ff000000`, which the model does not decode (GD6); the check
of the case does not read it. On lavapipe the `multisample_2` cases
instead refuse a render pass of 2 samples, which llvmpipe does not give
every colour framebuffer (GZ26b2c), so their pass there says nothing of
F17. No Xid was seen and no device was lost.

Commands (in the checkout of the branch):

```
GZ28_DIR=<work> GZ28_LAVAPIPE=1 GZ28_NAMES=<names> measure/gz28/run.sh query_pool
GZ28_DIR=<work> GZ28_NAMES=<names> measure/gz28/run.sh glsl
GZ28_DIR=<work> GZ28_PRINT=1 GZ28_LOG=warn,vmlab_hv_devices::apple::agx=debug \
    GZ28_LAVAPIPE=1 GZ28_NAMES=<names> measure/gz28/run.sh texture
cargo test -p vmlab-hv-agx --lib texel
cargo test -p vmlab-hv-devices --lib -- tag_writes image_compressed
```

## GZ28o: the tile mode of the multisample cases, the layer stride of a view past its sides' levels, and a one-channel store (#1977)

Card #1977 took the two leftovers of GZ28m (N2 of #1969) and its review
note N1. Mesa's `layout.c`, `layout.h`, `compression.cl`,
`hk_image_view.c`, `hk_image.c`, `hk_cmd_clear.c`, `layout/formats.c`
and the GL driver's `agx_state.c` at `mesa-26.3.1` were read for facts
(D3), nothing was copied. Measured on helios on 2026-12-11 in the work
folder `/home/vmlab/src/stc/b1977`.

- **The tile mode `0xff000000ff000000` of the six multisample cases is no
  mode.** A temporary debug line (not committed) printed each render
  target the model loads with its metadata words, on lavapipe, for
  `line_list_d32_sfloat_multisample_2` and
  `triangle_list_d32_sfloat_multisample_4`. In the second case the first
  job renders a 16 by 16 rgba8 image of four samples at `0x2ffff30000`,
  its body the 4096 bytes up to its metadata at `0x2ffff31000`. A later
  job loads a 16 by 16 rgba8 image of one sample at the same address,
  whose metadata is at `0x2ffff30400`, inside the first image's body, and
  whose tile (0, 0) holds `0xff000000ff000000`: two texels of opaque
  black, the first image's. Mesa initialises no metadata when it makes an
  image (its kernels write it only to clear or decompress one), and
  the render pass of the later job loads the new image (no background
  clear covers it) before anything stored it, so its contents are
  undefined in Vulkan. That is the rule of F10 (GZ28l), which was not in
  the commit GZ28m measured (`0454bdbf8`): the tile loads as a plain one,
  logged at debug, and the store marks it plain. At `next`
  (`4fc89475b`) on RADV each of the six cases logs that debug line once
  and no refused job. Nothing in the model changes; the test
  `the_mode_of_the_multisample_cases_is_the_texels_of_the_image_before`
  (`target_tests.rs`) builds the two images at those addresses and checks
  the word, the undefined tile, its plain texels and the plain mark.
- **The layer stride of a loaded view past its sides' levels**
  (`Shape::stride_levels`, `miptree.rs`; `WrittenImage::from_texture`,
  `image.rs`). GZ28m refused a texture view of more than one layer at a
  level past those its sides give, because a texture descriptor names no
  count of levels. `ail_make_miptree` gives the hardware's rule: "Hardware
  strides are based on the maximum number of levels", the levels of the
  sides (and of the depth of a 3D image). So the hardware strides the
  layers of such a view by the chain of the levels of its sides, page
  aligned when the descriptor says so, and the view's level lies after
  that chain in each layer, past the stride. The model lays the view out
  so: the levels up to the view's, the layer stride from the sides'
  levels, and the span to the last layer's last level. A view of one
  layer is laid out as before. Mesa's copy kernels load one layer at a
  time, so no case reaches a view of more.
- **N1 of #1969: the store swizzle of a one-channel format**
  (`TexelFormat::sources`, `translate/texel.rs`). `pack_pbe` (and the GL
  driver's `agx_batch_upload_pbe`) loops over the format's count of
  channels and sets the field of the memory channel each of those
  components names. For a one-channel format that is component 0, or
  nothing for an alpha-only one, whose component 0 is a constant: its PBE
  is `[0, 0, 0, 0]` either way, which the device inverts (GZ28n,
  `store_swizzle`) to `[0, 4, 4, 4]`, red into channel 0. No alpha-,
  luminance- or intensity-only format is written through a PBE at all:
  they are texture-only in `formats.c`, and the Vulkan driver hides
  `VK_FORMAT_A8_UNORM_KHR`. The model's rule kept only the first
  components, as many as the format has channels. Since GZ28n inverts the
  PBE's swizzle before the store, that cut only dropped what the PBE
  names: a PBE whose channel 0 takes alpha (`[3, 0, 0, 0]`, inverted
  `[1, 4, 4, 0]`) stored 0, not alpha. The cut is gone. A channel still
  takes the first component that names it, which keeps the cases of F17
  and GZ28l.

Unit tests: `the_mode_of_the_multisample_cases_is_the_texels_of_the_image_before`
(`target_tests.rs`),
`a_loaded_view_past_its_sides_levels_is_laid_out_up_to_its_level`
(`image_compressed_tests.rs`: the refusal of two layers replaced by their
layout, layer 1's level 6 at one stride of the sides' 6 levels from
layer 0's) and `a_one_channel_store_takes_the_component_its_channel_names`
(`texel_tests.rs`).

### The rerun

The 95 cases of GZ28m (`b1977/all.txt`, the names of
`gz28m-lavapipe.txt.gz`) ran with `GZ28_NAMES` at `5a0208f40`, first on
lavapipe in the container (Mesa 26.3.1) and then on RADV `renderD129`
(`flock win3d-gpu-AMD1.lock`). The lines are in
`measure/gz28/gz28o-lavapipe.txt.gz` and `gz28o-radv.txt.gz`. Before is
GZ28m's rerun.

| Cases | Count | Pass GZ28m (RADV) | Pass now (lavapipe) | Pass now (RADV) |
|---|---|---|---|---|
| `query_pool.statistics_query.*` | 20 | 20 | 20 | 20 |
| `fragdepth`, supported | 21 | 21, 6 with a refused job | 21 | 21, no refused job |
| `fragdepth`, NotSupported | 24 | - | - | - |
| `texture.filtering.3d.combinations.*` | 30 | 30 | 30 | 30 |

On RADV no case logs a refused job or a channel error. On lavapipe the
`multisample_2` cases still refuse a render pass and a texture of 2
samples, which llvmpipe does not give (GZ26b2c), so their pass there says
nothing of this card. No Xid was seen and no device was lost.

Commands (in the checkout of the branch):

```
GZ28_DIR=<work> GZ28_LAVAPIPE=1 GZ28_NAMES=<names> measure/gz28/run.sh query_pool
GZ28_DIR=<work> GZ28_LAVAPIPE=1 GZ28_NAMES=<names> measure/gz28/run.sh glsl
GZ28_DIR=<work> GZ28_LAVAPIPE=1 GZ28_NAMES=<names> measure/gz28/run.sh texture
GZ28_DIR=<work> GZ28_NAMES=<names> measure/gz28/run.sh glsl     # RADV, and the other two lists
cargo test -p vmlab-hv-agx --lib texel
cargo test -p vmlab-hv-devices --lib -- target_tests image_compressed
```

## GZ28h: the full `tessellation` and `glsl` baselines (#1952)

S1 and S3 of What is left above; S2 (`texture` and `query_pool`) moved to
a card of its own. No code changed. Measured on helios on 2026-12-11 in
the work folder `/home/vmlab/src/stc/b1952`, all of it on the code at
`de8884d81` (the first run's checkout, kept for the second so that the
table is of one code), on RADV `renderD129` (`flock
win3d-gpu-AMD1.lock`, `timeout 1800` per run) with `measure/gz28/run.sh`
in slices of 400 cases (`tessellation` in two of 600). The lines are in
`measure/gz28h/`; `measure/gz28/table.py <file> 2` makes the tables.

### `tessellation`

All 1,103 cases (`measure/gz28h/tessellation.txt.gz`), in about 15
minutes: 390 Pass, 713 NotSupported, no failure. GZ28d's 42 failures of
`tess_io` are gone with its viewports.

| Group | Cases | Pass | NotSupported |
|---|---|---|---|
| tessellation.common_edge | 12 | 12 | 0 |
| tessellation.fractional_spacing | 4 | 0 | 4 |
| tessellation.geometry_interaction | 18 | 18 | 0 |
| tessellation.invariance | 192 | 0 | 192 |
| tessellation.limits | 8 | 8 | 0 |
| tessellation.matrix_multiplication | 2 | 2 | 0 |
| tessellation.misc_draw | 107 | 106 | 1 |
| tessellation.primitive_discard | 44 | 0 | 44 |
| tessellation.shader_input_output | 28 | 28 | 0 |
| tessellation.tess_io | 568 | 168 | 400 |
| tessellation.tesscoord | 18 | 0 | 18 |
| tessellation.user_defined_io | 54 | 0 | 54 |
| tessellation.winding | 48 | 48 | 0 |
| **all** | 1103 | 390 | 713 |

### `glsl`

22,076 of the 23,927 cases (`measure/gz28h/glsl.txt.gz`): the cases 0 to
19,999, `texture_gather` in full (21,867 to 23,926), and by name the 25
cases below. **Not run: `texture_functions` from 20,000 to 21,866**, 1,851
cases (16 of the baseline's lost devices in that range ran by name). The
second run stopped there at a committed point because of the factory's
time limit; the rest is about 50 minutes of the GPU in five slices:
`run.sh glsl 20000 400` and on to 21,866.

The time per case (GU18): outside `texture` about 0.7 s;
`texture_functions` from 1.2 to 2.7 s, about 400 cases in 10 to 15
minutes; `texture_gather` 400 cases in 8 to 12 minutes. The run of
`texture` of the next card held the same lock in turns, so a slice often
waited up to 20 minutes for it.

- **The lost devices of the baseline.** Its 24 lost devices, all
  `_vertex` cases of `texture_functions` (GZ28i), ran alone with
  `GZ28_NAMES` (`b1952/names.txt`): 24 of 24 Pass. The 8 of them in the
  range 0 to 19,999 passed in their slices too. No device was lost in any
  run of this card, and no line of the runs names one.
- **One case the runner could not read.** In the first run the guest
  kernel printed `random: crng init done` into the middle of the `@R`
  line of
  `glsl.loops.special.do_while_uniform_iterations.conditional_break_vertex`
  (that slice's run exited 101). The cut line is left out of the file and
  the case ran again with the 24 above: Pass.
- **The largest causes** for the leader to card: GX15's subgroup
  registers in a fragment shader (296), `smpf: query_lod` (183, all
  `texture_functions.query`), the
  sparse form of a sample of a cube (83), `tex_state_store` with an
  offset the preamble computes (46), and `smpf` at an offset the thread
  computes (23).

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| glsl.440 | 68 | 68 | 0 | 0 |
| glsl.arrays | 106 | 106 | 0 | 0 |
| glsl.atomic_operations | 1040 | 48 | 32 | 960 |
| glsl.bfloat16 | 16 | 0 | 0 | 16 |
| glsl.builtin | 2355 | 1428 | 9 | 918 |
| glsl.builtin_var | 111 | 53 | 18 | 40 |
| glsl.combined_operations | 2 | 2 | 0 | 0 |
| glsl.conditionals | 18 | 18 | 0 | 0 |
| glsl.constant_expressions | 42 | 42 | 0 | 0 |
| glsl.constants | 98 | 98 | 0 | 0 |
| glsl.conversions | 1060 | 1060 | 0 | 0 |
| glsl.crash_test | 6 | 6 | 0 | 0 |
| glsl.demote | 30 | 30 | 0 | 0 |
| glsl.derivate | 1656 | 1395 | 261 | 0 |
| glsl.discard | 25 | 25 | 0 | 0 |
| glsl.functions | 198 | 198 | 0 | 0 |
| glsl.helper_invocations | 6 | 6 | 0 | 0 |
| glsl.indexing | 760 | 744 | 16 | 0 |
| glsl.invariance | 72 | 72 | 0 | 0 |
| glsl.limits | 15 | 5 | 0 | 10 |
| glsl.linkage | 69 | 69 | 0 | 0 |
| glsl.loops | 624 | 624 | 0 | 0 |
| glsl.matrix | 1764 | 1764 | 0 | 0 |
| glsl.opaque_type_indexing | 372 | 143 | 73 | 156 |
| glsl.operator | 3630 | 3630 | 0 | 0 |
| glsl.precise | 117 | 117 | 0 | 0 |
| glsl.return | 38 | 38 | 0 | 0 |
| glsl.scoping | 34 | 34 | 0 | 0 |
| glsl.shader_clock | 12 | 0 | 0 | 12 |
| glsl.shader_expect_assume | 141 | 141 | 0 | 0 |
| glsl.struct | 80 | 80 | 0 | 0 |
| glsl.switch | 122 | 122 | 0 | 0 |
| glsl.swizzles | 648 | 648 | 0 | 0 |
| glsl.texture_functions | 4681 | 3844 | 219 | 618 |
| glsl.texture_gather | 2060 | 1222 | 71 | 767 |
| **all** | 22076 | 17880 | 699 | 3497 |

Every failure by its first line of vmlab-hv, numbers masked, sorted by count:

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| GX15 | Fail | 251 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register thread_index_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask, is_active_thread and backfacing |
| model | Fail | 181 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: smpf: query_lod |
| model | Fail | 83 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: smpf: the sparse form of a sample of a cube |
| GX15 | Fail | 30 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register total_active_threads_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask, is_active_thread and backfacing |
| model | Fail | 17 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: preamble offset X: tex_state_store: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 17 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: preamble offset X: tex_state_store: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 15 | (no line of vmlab-hv) |
| model | Fail | 14 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: iterproj: a coefficient register named by a register |
| model | Fail | 13 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: main offset X: smpf: a texture at an offset the thread computes, and the draw ran no probe (rung N of GD18, GZ24) |
| GX15 | Fail | 10 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register thread_index_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask, is_active_thread and backfacing |
| model | Fail | 10 | apple/agx@N: the renderer: the kernel of the launch at X: main offset X: smpf: a texture at an offset the thread computes, and the draw ran no probe (rung N of GD18, GZ24) |
| model | Fail | 9 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the vertex shader at X: main offset X: smpf: the sparse form of a sample of a cube |
| model | Fail | 8 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: smpf: the sparse form of a sample of a cube |
| model | Fail | 6 | apple/agx@N: the renderer: the kernel of the launch at X: preamble offset X: tex_state_store: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 6 | apple/agx@N: the renderer: draw N: the fragment shader at X: preamble offset X: tex_state_store: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| GX15 | Fail | 5 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register total_active_threads_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask, is_active_thread and backfacing |
| model | Fail | 5 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: render target N: the compressed tile (N, N) of layer N is in mode X, which the model does not decode |
| model | Fail | 3 | apple/agx@N: the renderer: draw N: the vertex shader at X: main offset X: smpf: the sparse form of a sample of a cube |
| model | Fail | 2 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the CDM stream at X: the launch at X: N thread groups on axis N, more than N |
| model | Fail | 2 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: a coefficient source N (a point coordinate, a primitive ID or barycentrics), which GZ9b does not bind |
| model | Fail | 2 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: iterproj: a coefficient register named by a register |
| model | Fail | 2 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: smpf: query_lod |
| model | Fail | 2 | apple/agx@N: the renderer: the kernel of the launch at X: the compressed image at X: a compressed image: the solid tile (N, N) of layer N holds copies that differ |
| model | Fail | 2 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: the compressed image at X: a compressed image: the solid tile (N, N) of layer N holds copies that differ |
| model | Fail | 1 | apple/agx@N: the renderer: the CDM stream at X: the launch at X: N thread groups on axis N, more than N |
| model | Fail | 1 | apple/agx@N: the renderer: render target N: the compressed tile (N, N) of layer N is in mode X, which the model does not decode |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: a coefficient source N (a point coordinate, a primitive ID or barycentrics), which GZ9b does not bind |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: atomic: atomic outside a kernel |

Commands (in the checkout of `de8884d81`, `GZ28_DIR=/home/vmlab/src/stc/b1952`):

```
measure/gz28/run.sh tessellation 0 600
measure/gz28/run.sh glsl <from> 400
GZ28_NAMES=<names> measure/gz28/run.sh glsl
python3 measure/gz28/table.py measure/gz28h/glsl.txt.gz 2
```

## GZ28p: the `texture` and `query_pool` baselines (#1988)

S2 of the list above, split from GZ28h (#1952). Measured on helios on
2026-12-11 in the work folder `/home/vmlab/src/stc/b1988`, on RADV
`renderD129` (`flock win3d-gpu-AMD1.lock`, `timeout 1800` per run) with
`measure/gz28/run.sh`, at `40305c21e`, with the assets of `b1952` copied
and not rebuilt. This card changes no code. Codes `P1` to `P4` are new and
belong to this section.

Both lists ran as a fixed sample of one case in 10 (every tenth case of
the list from case 0, `_EVERY=10`), in slices of 600 sampled cases. In
full, `texture` (28,069 cases) and `query_pool` (18,256 cases) are about
8.3 and 5.4 hours of case time on one GPU, which does not fit one run of
this card. Every sampled case gave a result: 2,807 of `texture` and 1,826
of `query_pool`, no case skipped and no case twice. No run ended at its
timeout. No Xid and no lost device was seen. The lines are in
`measure/gz28/gz28p-texture.txt.gz` and `gz28p-query_pool.txt.gz`.

### `texture`

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| texture.compressed | 99 | 31 | 68 | 0 |
| texture.compressed_3D | 83 | 32 | 32 | 19 |
| texture.conversion | 4 | 1 | 0 | 3 |
| texture.explicit_lod | 38 | 37 | 1 | 0 |
| texture.filtering | 751 | 563 | 87 | 101 |
| texture.filtering_anisotropy | 12 | 12 | 0 | 0 |
| texture.mipmap | 52 | 39 | 0 | 13 |
| texture.multisample | 1 | 0 | 0 | 1 |
| texture.shadow | 614 | 81 | 13 | 520 |
| texture.subgroup_lod | 1 | 1 | 0 | 0 |
| texture.swizzle | 1150 | 0 | 0 | 1150 |
| texture.texel_buffer | 2 | 0 | 1 | 1 |
| **all** | 2807 | 797 | 202 | 1808 |

The 202 failures by their first line of vmlab-hv. `table.py` gives each
ASTC format a row of its own (`table.py gz28p-texture.txt.gz 1`); here
those rows are one, and the prefix `a channel error on pipe N (slot N,
value X): ` is dropped, so a line with and without it is one row:

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 100 | apple/agx@N: the renderer: an ASTC texture (ASTC_*), which AMD Ryzen N 9950X N-Core Processor (RADV RAPHAEL_MENDOCINO) does not sample and the renderer does not decode (GH15) |
| model | Fail | 72 | (no line of vmlab-hv) |
| model | Fail | 9 | apple/agx@N: the renderer: the kernel of the launch at X: main offset X: load: the format rg11b10f converts, which only i8, i16 and i32 do not |
| model | Fail | 7 | apple/agx@N: the renderer: draw N: the fragment shader at X, sampler N: a sampler of unnormalised coordinates |
| model | Fail | 7 | apple/agx@N: the renderer: the kernel of the launch at X: slot N: an image by address of channels X, the N-bit packed channels with a one-bit alpha, whose bit order no source gives |
| model | Fail | 6 | apple/agx@N: the renderer: the kernel of the launch at X: main offset X: load: the format rgb9e5 converts, which only i8, i16 and i32 do not |
| model | Fail | 1 | apple/agx@N: the renderer: the texture at X: at X: no entry at level N |

- **P1. A cube sampled without seamless filtering gives a wrong image
  when it filters.** 59 of the 72 failures with no line of vmlab-hv are
  `filtering.cube.*.non_seamless` cases (`Image verification failed`).
  Of the 82 `non_seamless` cases 63 fail (the 59, and 4 with the format
  lines of P3), 2 are NotSupported and 17 pass. In `combinations` (the
  minification filter, then the magnification filter) every case with a
  `linear` filter of either fails and every case of `nearest` and
  `nearest` passes, whatever its mipmap mode. In `formats` and `sizes`
  the cases of the filter `nearest` pass and those of a mipmap or
  `linear` filter fail. Of the 82 `seamless` cases 76 pass, 3 fail with
  the format lines of P3 and 3 are NotSupported. That the model or the
  host sampler reads across the cube's faces where the sampler asks it
  not to is *inferred* from this split, not traced.
- **P2. 13 `shadow.cube` and `shadow.cube_array` cases give a wrong
  image** (`Image verification failed`, no line of vmlab-hv), the other 13
  failures with no line. 33 cases of those two groups pass. Not traced.
- **P3. The formats a kernel cannot load or write.** `b10g11r11_ufloat`
  (9 cases) and `e5b9g9r9_ufloat` (6) are loads of a format that
  converts, `a1r5g5b5_unorm` (7) an image by address whose bit order no
  source gives, across `2d`, `2d_array`, `3d`, `cube`, `unnormal` and
  `explicit_lod`. These are the causes GZ28g named for one case each.
- **P4. The smaller ones.** 7 `filtering.unnormal` cases refuse a
  sampler of unnormalised coordinates; one `texel_buffer.uniform.packed.a8b8g8r8-unorm-pack32`
  logs `no entry at level N`. The 100 ASTC cases are RADV's: the host
  does not sample ASTC and the renderer does not decode it (GH15), so
  their kind `model` is `table.py`'s word, not a fault of the model.

The NotSupported cases are all 1,150 of `swizzle` and 520 of `shadow`,
features that honeykrisp does not state.

GZ28g's one-in-100 sample (281 cases) is a part of this one. Its cases
gave the same result here but 7, which went from Fail to Pass: 6 `shadow`
cases of `d32_sfloat` (GZ28g's depth comparison, GZ9b) and
`cube.formats.a4b4g4r4_unorm.linear.seamless` (GZ28g's `imgwblk` of a
block in two classes).

### `query_pool`

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| query_pool.concurrent_queries | 1 | 0 | 1 | 0 |
| query_pool.discard | 3 | 2 | 0 | 1 |
| query_pool.frag_invocations | 1 | 1 | 0 | 0 |
| query_pool.occlusion_query | 43 | 43 | 0 | 0 |
| query_pool.performance_query | 2 | 0 | 0 | 2 |
| query_pool.statistics_query | 1776 | 1711 | 65 | 0 |
| **all** | 1826 | 1757 | 66 | 3 |

Every failure by its first line of vmlab-hv (`table.py
gz28p-query_pool.txt.gz 1`):

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| GX15 | Fail | 55 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register active_thread_index_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask, is_active_thread and backfacing |
| GX15 | Fail | 11 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: mfsr: special register active_thread_index_in_simdgroup: only thread_in_grid_x and _y, threadgroup_in_grid_z, samples_log2, internal_coverage_mask, input_sample_mask, is_active_thread and backfacing |

All 66 are one cause: the fragment shader that counts fragment shader
invocations reads `active_thread_index_in_simdgroup`, which GX15 refuses.
64 are `statistics_query` cases of `fragment_shader_invocations` (24 of
those pass), one is `multiple_queries.input_assembly_vertex_fragment_wait_cmdcopy`
and one `concurrent_queries.primary_command_buffer`.

### The time per case

| List | Cases | Runs | Time of the runs | Host time of the cases | Slowest case |
|---|---|---|---|---|---|
| texture | 2807 | 5 | 4,799 s | 2,971 s, 1.06 s a case | 59.1 s, `explicit_lod.2d.sizes.128x128_nearest_linear_mipmap_linear_clamp` |
| query_pool | 1826 | 4 | 4,467 s | 1,948 s, 1.07 s a case | 3.4 s |

The time of the runs includes the build, the boot of each run and the
wait for the lock, which other cards held too.

Commands (in the checkout of the branch; `<from>` is ten times the
sampled case a slice starts at):

```
GZ28_DIR=<work folder> measure/gz28/run.sh texture <from> 600 10
GZ28_DIR=<work folder> measure/gz28/run.sh query_pool <from> 600 10
python3 measure/gz28/table.py measure/gz28/gz28p-texture.txt.gz 2
python3 measure/gz28/table.py measure/gz28/gz28p-query_pool.txt.gz 1
```

## GZ28q: a cube sampled without seamless filtering (#1993)

P1 and P2 of GZ28p, one cause. Measured on helios on 2026-12-11 in the
work folder `/home/vmlab/src/stc/b1993`, on RADV `renderD129` (`flock
win3d-gpu-AMD1.lock`) with `measure/gz28/run.sh`, at `b940cd645`, with the
assets of `b1952` copied and not rebuilt. Codes `Q1` to `Q3` are new and
belong to this section.

- **Q1. The cause.** `decode_sampler` reads the sampler's `Seamful cube
  maps` bit into `Sampler::seamful_cubes` (`texture.rs`), and nothing read
  it after that: `host_sampler` built every host sampler without
  `VK_SAMPLER_CREATE_NON_SEAMLESS_CUBE_MAP_BIT_EXT`, so the host filtered
  every cube across its faces' edges (GZ10's F9 named this for GLES 2 and
  left it). A `non_seamless` case whose filter, or whose mipmap level,
  reads a texel next to an edge then sees the neighbouring face where the
  reference clamps to its own face. `nearest` with `nearest` on level 0
  reads no neighbour, which is why those cases passed.
- **Q2. P2 is the same cause.** All 13 failing `shadow.cube` and
  `shadow.cube_array` cases of GZ28p are `non_seamless` ones; no case
  without `non_seamless` in those groups failed.
- **Q3. The fix.** `HostSampler` carries `non_seamless` from the guest's
  bit, `sampling::sampler_flags` turns it into the create flag, and the
  renderer enables `VK_EXT_non_seamless_cube_map` where the device states
  `nonSeamlessCubeMap`; a device without it refuses such a sampler by name
  rather than sample it seamless. The test is
  `sampling_tests::a_seamful_sampler_filters_a_cube_within_one_face`
  (the descriptor's bytes to the create flag, with and without a depth
  comparison).

The rerun: every sampled case of GZ28p in `filtering.cube` (165) and every
sampled case of `shadow.cube` and `shadow.cube_array` that GZ28p did not
find NotSupported (46), 211 cases (`GZ28_NAMES`), one run of 1,031 s.
The lines are in `measure/gz28/gz28q-cube.txt.gz`.

| Cases | GZ28p Pass | GZ28p Fail | GZ28q Pass | GZ28q Fail | NotSupported |
|---|---|---|---|---|---|
| `filtering.cube`, `non_seamless` | 17 | 63 | 76 | 4 | 2 |
| `filtering.cube`, the rest | 77 | 3 | 77 | 3 | 3 |
| `shadow.cube` and `cube_array`, `non_seamless` | 10 | 13 | 23 | 0 | 0 |
| `shadow.cube` and `cube_array`, the rest | 23 | 0 | 23 | 0 | 0 |
| **all** | 127 | 79 | 199 | 7 | 5 |

72 cases went from Fail to Pass, none from Pass to Fail. The 7 that still
fail are P3's formats (`a1r5g5b5_unorm`, `b10g11r11_ufloat`,
`e5b9g9r9_ufloat`), with the same lines of vmlab-hv as in GZ28p. No case
took more than 4.0 s; no Xid and no lost device was seen.

Command (in the checkout of the branch; the names file is the 211 cases):

```
GZ28_DIR=<work folder> GZ28_NAMES=<names file> measure/gz28/run.sh texture
```

## GZ28u: the sparse form of a sample of a cube (#2005)

The cause `smpf: the sparse form of a sample of a cube` of GZ28h's `glsl`
failures, 103 cases (91 fragment, 12 vertex; 120 lines of
`measure/gz28h/glsl.txt.gz`, some cases twice). Measured on helios on
2026-12-11 in the work folder `/home/vmlab/src/stc/b2005`, on RADV
`renderD129` with `measure/gz28/run.sh`, at `ecd3a4efe`, with the assets
of `b1952` copied (through `b1995`) and not rebuilt. Codes `U1` to `U4`
are new and belong to this section.

- **U1. What Mesa writes.** The vk-sparse oracle at mesa-26.3.1 with a new
  shader (`hv/scripts/agx-oracle/vk-sparse/sparse_cube.frag`) shows that
  the driver keeps a cube's sparse sample a native `smpf ... sparse, cube`
  (and `cube_array`) with the direction as three floats and, for an array,
  the cube's index (not times six) in the next element, clamped in the
  preamble to the cubes of the descriptor; a gather is `auto_lod,
  gather_r`; `textureGrad` on a cube becomes an explicit level
  (`lower_txd_cube_map`) that the program computes. A fetch of a cube is
  not written, and stays refused by name.
- **U2. The model.** The translator refused the sparse form on a cube
  (GZ27b). Its residency lookup (`translate/residency.rs`) now treats a
  cube as a 2D array of six layers a cube, which is how the renderer's
  residency block of a cube already counts its layers: the direction
  selects the face by Vulkan's cube map face selection (a tie to z over y
  over x), the face's coordinate takes the place of a 2D coordinate, the
  layer is `6 cube + face`, and the gradients of an implicit level (a
  fragment shader's `texture` of a cube, with or without bias) are carried
  onto the face by Vulkan's cube map derivative transformation. Like the
  2D lookup it does not follow a filter across a tile's edge, nor here
  across a face's.
- **U3. The tests.** `residency_tests::a_direction_selects_the_face_and_the_coordinate_of_vulkans_table`
  (the centre and an off-centre point of each face against the
  specification's table, and the ties),
  `residency_tests::the_gradient_on_a_face_is_the_derivative_of_its_coordinate`
  (the transformed gradients against a difference on each face), and in
  `tests/vk_sample.rs`
  `the_sparse_forms_of_a_cube_give_the_residency_of_the_face_they_read`:
  Mesa's program of `sparse_cube` decoded against its disassembly,
  translated, validated, and run at four pixels of three descriptor sets
  with residency blocks whose faces -x and +z are not resident and whose
  other faces have one tile that is not. Each of the four samples (explicit
  level, gather, lowered gradients, cube array at cube 1, whose cube 0 is
  not resident) reads a resident and a non-resident tile, five faces in
  all, and each code picks the colour the GLSL says. The corpus
  `tests/corpus/vk_sparse.jsonl` holds the two programs; the first is
  unchanged.
- **U4. The rerun.** The 103 cases by name (`GZ28_NAMES`), one run of
  218 s (194 s in cases, none longer than 5.1 s): **103 Pass**, from 103
  Fail. No line of vmlab-hv above INFO, no Xid and no lost device. The
  lines are in `measure/gz28/rerun-gz28u.txt.gz`.

| Group | Cases | GZ28h Fail | GZ28u Pass |
|---|---|---|---|
| glsl.texture_functions (`texture`, `textureclamp`, `texturegrad`, `texturegradclamp`, `texturelod`) | 36 | 36 | 36 |
| glsl.texture_gather (`basic.cube`) | 67 | 67 | 67 |
| **all** | 103 | 103 | 103 |

Commands (in the checkout of the branch; the names file is the 103
cases, the oracle's work folder a folder of its own):

```
GZ28_DIR=<work folder> GZ28_NAMES=<names file> measure/gz28/run.sh glsl
python3 measure/gz28/table.py measure/gz28/rerun-gz28u.txt.gz 2
SHADERS=vk-sparse hv/scripts/agx-vk-oracle.sh <oracle work folder>
```

## GZ28t: the level query `smpf: query_lod` (#2004)

The second largest cause of GZ28h: 183 of the 190 cases of
`glsl.texture_functions.query.texturequerylod` failed on `smpf:
query_lod`, which the translation refused. Measured on helios on
2026-12-11 in the work folder `/home/vmlab/src/stc/b2004`, on RADV
`renderD129` (`flock win3d-gpu-AMD1.lock`) with `measure/gz28/run.sh`, at
`089d616d0`, with the assets of `b1952` copied (from `b1994`, which holds
a copy of them, as `b1952` is gone) and not rebuilt. Codes `T1` to `T4`
are new and belong to this section.

- **T1. The form (D3, Mesa 26.3.1).** `textureQueryLod` is NIR's
  `nir_texop_lod`, which `agx_emit_tex` writes as an `smpf` with
  `query_lod` (bit 31) at `auto_lod`, or at `auto_lod_bias` where the
  Vulkan driver adds the sampler's LOD bias from its descriptor
  (`lower_sampler_lod_bias`, the half at byte 36 of the sampled image
  descriptor). The coordinate has no layer (`agx_coordinate_registers`:
  "LOD queries do not take a layer"; `lower_regular_texture` leaves the
  array index out for it). The result is NIR's two components in the
  first two registers: the level the sample would use, clamped, and the
  level it computed, unclamped. 1D is 2D with a constant `t`, as for a
  sample.
- **T2. The model.** The query is `OpImageQueryLod` (capability
  `ImageQuery`) at the coordinate, through the same sampler, which the
  host computes from the coordinate's derivatives in the quad; the
  host's sampler carries the guest's minimum and maximum level. A bias
  `b` scales the coordinate by 2^b, which adds `b` to the level of 2D, 2D
  array and 3D exactly. A cube's face coordinates do not change with the
  scale, so for a cube `b` is added to both components of the answer,
  which is exact unless the clamp of the first applies (not traced by a
  case: the dEQP samplers have no bias). In a structured part the query
  is taken whole ahead of the selection, where the quad runs (GR3), and
  only its write runs under the flag. The SPIR-V executor answers
  `OpImageQueryLod` through its texture unit (`SampleKind::QueryLod`).
- **T3. The tests.**
  `sample::a_level_query_asks_the_host_for_the_level_at_the_coordinate`
  (vmlab-hv-agx): `tex_2d`, `tex_2d_array`, `tex_3d`, `tex_cube`, `bias`,
  `bias` made a cube and `bias_in_branch` of the corpus with the query bit
  set translate, pass `spirv-val`, and ask the host for the query at the
  coordinate without its layer (scaled by the bias), at 112 points.
  `render_tests::a_level_query_gives_the_level_the_host_computes_from_the_derivatives`
  (vmlab-hv-devices) runs the query of `tex2d`'s preamble on a mipmapped
  2D, 2D array and cube texture, with a bias of 0 and -0.5 and a minimum
  level of 0.75: all nine within 1/255 of the level computed by hand
  (0.585, the clamp to 0.75 in red) on lavapipe (the container of
  `measure/gz6/run.sh`) and on RADV `renderD129`;
  `the_level_query_of_the_lod_scene_disassembles_as_meant` checks its
  code.
- **T4. The rerun.** All 190 `texturequerylod` cases (`GZ28_NAMES`), one
  run of 287 s: 190 Pass. The 183 that failed pass, and the 7 that
  passed still pass. No case took more than 4.1 s; no Xid and no lost
  device was seen. The lines are in `measure/gz28/gz28t-querylod.txt.gz`.

| Cases | GZ28h Pass | GZ28h Fail | GZ28t Pass | GZ28t Fail |
|---|---|---|---|---|
| `texture_functions.query.texturequerylod` | 7 | 183 | 190 | 0 |

Command (in the checkout of the branch; the names file is the 190 cases):

```
GZ28_DIR=<work folder> GZ28_NAMES=<names file> measure/gz28/run.sh glsl
```

## GZ28r: the packed float and one-bit alpha formats, unnormalised samplers and a texel buffer (#1994)

P3 and P4 of GZ28p. Codes `R1` to `R4` are new and belong to this section.

- **R1. A `load` and a `store` of `rg11b10f` and `rgb9e5`.** Mesa's
  Vulkan driver copies an image of these formats to and from a buffer
  with the ISA's own conversion (`hk_cmd_meta.c`, `load_store_formatted`):
  a load of four 32-bit components with a mask of all four, the element one
  32-bit word. The translator now converts them (`vertex.rs` `load`,
  `kernel.rs` `store_packed`) with the conversions `texel.rs` already
  had for images by address: R in the low bits, a 16-bit register taking
  the half float. The fourth component of a load reads 1.0, an
  assumption: no source says what the chip gives there, and the copy drops
  it. The `_rtz` forms, which Mesa never writes, are still refused.
  Tests: `a_load_of_a_packed_float_format_converts_its_three_channels`
  (`vertex_tests.rs`) and
  `a_store_of_a_packed_float_format_converts_three_components_into_one_word`
  (`kernel_tests.rs`).
- **R2. The bit order of the 16-bit packed channels with a one-bit
  alpha** is in the Mesa sources (D3): the meta copy gives each `Channels`
  a format of its bits (`hk_cmd_meta.c`, `canonical_format_pipe`),
  `B5G5R5A1_UNORM` to `R5G5B5A1` (0x0e) and `A1R5G5B5_UNORM` to
  `A1R5G5B5` (0x0d), whose channels `u_format.yaml` lists from the low
  bits as `UN5 UN5 UN5 UN1` and `UN1 UN5 UN5 UN5`. An image by address
  takes that order (`image.rs` `texel_format`). A sampled texture is the
  host's `A1R5G5B5_UNORM_PACK16` (B in the low bits) or
  `R5G5B5A1_UNORM_PACK16` (A in the low bits), and the view and a custom
  border take each memory channel from the host component that holds it
  (`HostFormat::host_channel`). Vulkan's `a1r5g5b5_unorm_pack16` is
  0x0e with the swizzle B, G, R, A, so its host view swizzles nothing.
  Tests: `the_packed_channels_with_a_one_bit_alpha_put_their_first_channel_in_the_low_bits`,
  the two formats added to the store and load runs of
  `image_address_tests.rs`, and
  `a_texture_of_a_one_bit_alpha_takes_each_channel_from_its_host_component`.
- **R3. A sampler of `Pixel coordinates`** is the host's of
  unnormalised coordinates, as Mesa packs Vulkan's (`hk_sampler.c`): one
  filter (the magnification one), the base level (a level of detail of
  0, mip filter nearest) and no anisotropy, the forms Vulkan allows. A wrap
  other than the edge or the border on its two axes and a depth comparison
  are refused by name. Test:
  `unnormalised_coordinates_are_the_hosts_on_the_base_level`.
- **R4. The `no entry at level 0` of the texel buffer** was the read of the
  last row of the buffer's image. Mesa's Vulkan driver makes a texel buffer
  a linear 2D image 16384 elements wide (`AGX_TEXTURE_BUFFER_WIDTH`), the
  height its elements fill, and puts the count in `Buffer size (sw)` and
  the elements before the first in `Buffer offset (sw)`
  (`hk_buffer_view.c`); a shader reads no element at or past the count
  (`lower_buffer_texture`). The renderer read the whole row, 64 KiB for
  this case's four-byte elements, past the end of the buffer's 16 KiB
  page. It now reads such a texture to its last element and zeroes the
  rest (`texture::read_span`, in the draw's and the kernel's reads). Test:
  `a_texel_buffer_is_read_to_its_last_element`.

The 30 cases of P3 and P4 (every failure of GZ28p with one of their
lines, `GZ28_NAMES`) were rerun on helios on 2026-12-11 in the
work folder `/home/vmlab/src/stc/b1994`, on RADV `renderD129` under
`win3d-gpu-AMD1.lock`, at `4e4a3bd29`, with the assets of `b1952`
copied and not rebuilt. The lines are in `measure/gz28/gz28r-texture.txt.gz`.
51.3 s of case time, the slowest case 5.0 s. No Xid and no lost device.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| texture.explicit_lod | 1 | 1 | 0 |
| texture.filtering | 28 | 24 | 4 |
| texture.texel_buffer | 1 | 1 | 0 |
| **all** | 30 | 26 | 4 |

No case logs a line of vmlab-hv now. The 4 failures are `cube` cases of
`non_seamless` (`Image verification failed`): P1 of GZ28p, which this
card does not change. Their `seamless` neighbours of the same formats
pass.

```
GZ28_DIR=<work folder> GZ28_NAMES=<the 30 names> measure/gz28/run.sh texture
python3 measure/gz28/table.py measure/gz28/gz28r-texture.txt.gz 2
```

## GZ28w: the `glsl` range GZ28h did not run, and a rerun of its smaller causes (#2007)

Measured on helios on 2026-12-11 in the work folder
`/home/vmlab/src/stc/b2007`, on RADV `renderD129` (`flock
win3d-gpu-AMD1.lock`) with `measure/gz28/run.sh`, with the assets of
`b1952` copied (from `b2005`, which holds a copy of them) and not
rebuilt. The range and the first rerun are of the code of `next` at
`4ce32afd4`; the rerun of W3 is of this card's `b97d48610`. No Xid and
no lost device was seen, and no log of a run names one. Codes `W1` to
`W5` are new and belong to this section.

- **W1. `texture_functions` from 20,000 to 21,866.** All 1,867 cases
  in five slices (four of 400 and one of 267), 639 to 679 s each:
  1,842 Pass, 25 NotSupported, no failure. The lines are in
  `measure/gz28w/glsl-20000.txt.gz`. With GZ28h's 22,076 cases (16 of
  them in this range, run by name there) all 23,927 cases of `glsl` have
  a result.

  | Group | Cases | Pass | NotSupported |
  |---|---|---|---|
  | texture_functions.textureoffsetclamp_pcoffset | 173 | 148 | 25 |
  | texture_functions.textureproj | 66 | 66 | 0 |
  | texture_functions.textureprojgrad | 44 | 44 | 0 |
  | texture_functions.textureprojgradoffset | 220 | 220 | 0 |
  | texture_functions.textureprojgradoffset_pcoffset | 220 | 220 | 0 |
  | texture_functions.textureprojlod | 44 | 44 | 0 |
  | texture_functions.textureprojlodoffset | 220 | 220 | 0 |
  | texture_functions.textureprojlodoffset_pcoffset | 220 | 220 | 0 |
  | texture_functions.textureprojoffset | 330 | 330 | 0 |
  | texture_functions.textureprojoffset_pcoffset | 330 | 330 | 0 |
  | **all** | 1867 | 1842 | 25 |

- **W2. The rerun by name.** Every failure of GZ28h's table except GX15,
  `query_lod` (GZ28t), the sparse sample of a cube (GZ28u) and the rungs
  of GD18 (GZ28v): 48 cases (`measure/gz28w/names.txt`), one run of
  103 s at `4ce32afd4`, lines in `measure/gz28w/rerun-names.txt.gz`.
  22 pass now, fixed by GZ30b, GZ30e and GZ28o to GZ28q:

  | GZ28h cause | Cases | Pass now | Fail now, and its first line now |
  |---|---|---|---|
  | `iterproj`: a coefficient register named by a register | 16 | 4 | 12: the fragment shader reads a varying the vertex shader does not write (W4) |
  | no line of vmlab-hv | 15 | 9 | 6: no line (W4) |
  | a compressed tile in a mode the model does not decode | 6 | 6 | 0 |
  | a solid tile whose copies differ | 4 | 0 | 4: the same |
  | more thread groups on an axis than 65,535 | 3 | 0 | 3: the same |
  | a coefficient source GZ9b does not bind | 3 | 3 | 0 |
  | an atomic outside a kernel | 1 | 0 | 1: the same, fixed by W3 |
  | **all** | 48 | 22 | 26 |

- **W3. An atomic on a storage buffer in a fragment shader.**
  `opaque_type_indexing.atomic_counter.dynamically_uniform_fragment`
  writes GLSL's `atomicAdd` on a buffer in a fragment shader, which Mesa
  writes as the device `atomic` (`agx_emit_atomic`). The translator took
  it in a kernel only. It now takes it in a fragment shader too, as the
  stores of a draw (GZ26b2d): the same atomic through the address table,
  and the draw marked as one that writes guest memory
  (`Interface::stores`). A vertex shader's stays refused by name, as the
  vertex stage may run a vertex more than once, which repeats a store's
  value but not an atomic's. Test:
  `a_device_atomic_runs_in_a_kernel_and_a_fragment_shader`
  (`memory_tests.rs`). The case, rerun at `b97d48610`: Pass
  (`measure/gz28w/rerun-atomic.txt.gz`).
- **W4. What is left, for the leader**, 25 cases in four causes, none of
  them small:
  - 12 `indexing.varying_array.*_dynamic_read` (`float`, `vec2`, `vec3`;
    the `iterproj` of GZ28h): the fragment shader reads location 2,
    component 0, where the vertex shader writes location 1, components 0
    to 3 of a UVS of 8 (`draw.rs`, the check of GZ9b). The fragment
    shader's inputs of a register-named coefficient are every bound
    coefficient register (GZ30e), so the binding table names a place
    that the vertex shader's UVS places differently: a follow-up of
    GZ30b's dynamic index, in the placing of an array of varyings.
  - 6 `builtin.precision_fp16_storage16b`, `atan2_y_subnormal.compute`
    (4) and `inverse.compute.mat3` and `mat4`: wrong values, no line of
    vmlab-hv; the precision of 16-bit arithmetic in a kernel.
  - 4 `texture_gather.offset.*.2d.rgba8i.size_npot.*`: the decompression
    of GZ28b refuses a solid tile whose eight copies differ, tile (0, 0)
    of an `rgba8i` image.
  - 3 `builtin.precision_fconvert.f16_to_{f32,i32,u32}_size_1`: 66,264
    thread groups on axis 0, past the host's 65,535. The guest's
    driver launches it as one, and `vkCmdDispatchBase` cannot split it on
    the host (its base counts toward the limit): the translation would
    need a base of its own in the work group ID.
- **W5. The time.** The five slices took 3,251 s with the build and
  the boot, about 1.7 s a case.

```
GZ28_DIR=<work folder> measure/gz28/run.sh glsl 20000 400   # and 20400, 20800, 21200; 21600 267
GZ28_DIR=<work folder> GZ28_NAMES=measure/gz28w/names.txt measure/gz28/run.sh glsl
python3 measure/gz28/table.py measure/gz28w/glsl-20000.txt.gz 3
```

## GZ28y: the 25 cases GZ28w left, and N1 of #2005 and #2006 (#2053)

Measured on helios on 2026-12-11 in the work folder
`/home/vmlab/src/stc/b2053`, on RADV `renderD129` (`flock
win3d-gpu-AMD1.lock`) with `measure/gz28/run.sh` and `GZ28_NAMES` of the
25 cases of W4 (`measure/gz28y/names.txt`). No assets were left on
helios, so the Mesa userland, `deqp-vk`, m1n1 and the kernel of the stage
gz22 were built again there (`run.sh assets`). Mesa's
`agx_nir_lower_uvs.c`, `layout.h`, `layout.c`, `compression.cl` and
`hk_cmd_clear.c` at `mesa-26.3.1` were read for facts (D3), nothing was
copied. No Xid and no lost device was seen. Codes `Y1` to `Y7` are new and
belong to this section.

- **Y1. Launches past 65,535 thread groups on an axis** (3
  `precision_fconvert.f16_to_*_size_1`, 66,264 groups on axis 0). The
  M1 runs such a launch, so the model now does too (`cdm::check` refuses
  only a launch of more than 2^32 groups, so a count of the grid fits 64
  bits). A part of a split launch has at most `cdm::MAX_GROUPS` (65,535,
  the Vulkan minimum of `maxComputeWorkGroupCount`) groups on each axis
  (`cdm::part`), and its first group is in the kernel's push constants
  (`translate::PUSH_GROUP_BASE`, `KERNEL_PUSH_BYTES` now 112): the host
  dispatches each part from group 0 with `vkCmdDispatch`, and the kernel
  adds the base to `WorkgroupId` and the base times the local size to
  `GlobalInvocationId` (the guard of the global size in 64 bits). The
  pipelines no longer take `DISPATCH_BASE`. W4 of GZ28w read the spec of
  `vkCmdDispatchBase` (its base counts toward the limit,
  VUID-vkCmdDispatchBase-groupCountX-00421); this design does not use a
  base at all, so it was not probed on the host. The 66,264 groups ran
  on RADV in these parts and the three cases pass. Tests:
  `a_part_has_at_most_the_hosts_groups_on_each_axis` (`cdm_tests.rs`),
  `the_grid_limits_are_held`,
  `a_part_of_a_launch_reads_its_place_from_its_first_group`
  (`kernel_tests.rs`, the executor) and, on a device,
  `a_launch_of_more_groups_on_an_axis_than_the_host_runs_in_parts`
  (`render_tests.rs`: 66,300 groups on x, and 2 by 66,000).
- **Y2. fp16 precision** (4 `atan2_y_subnormal.compute` and
  `inverse.compute.mat3`, `mat4`). The translator widened a half with
  `unpackHalf2x16` and narrowed a result with `packHalf2x16`, whose
  rounding and treatment of subnormal halves the host chooses; the AGX
  keeps subnormal halves. Both are now integer operations (`alu.rs`,
  `half_to_float` and `float_to_half`): a half widens exactly, and a float
  narrows to the nearest even half, subnormal halves and the step to the
  infinity included, a NaN to a quiet NaN of its sign and payload. Test:
  `a_half_converts_exactly_and_a_float_to_the_nearest_even_half`
  (`tests/alu.rs`: Mesa's `f2f32` of 16 bits on all 65,536 halves, and
  its `f2f16` of 32 bits on the floats about every edge of the half, both
  signs). The six cases pass.
- **Y3. `varying_array.{float,vec2,vec3}_*_dynamic_read`** (12). Mesa
  binds the fragment shader's array read at a computed index four
  coefficient registers an element (`agx_link_varyings_vs_fs`, from each
  element's UVS index), and the vertex shader packs each element into
  only the components it writes (`agx_assign_uvs`). So the registers of
  the last element reach past the UVS: UVS index 8 of a UVS of 8 for
  `float`, 12 of 12 for `vec2`; `vec4` fits, which is why it passed. The
  program never chooses those registers; since GZ30e the translation reads
  every bound register, and the model refused the draw because no vertex
  shader writes those places. A register bound past the vertex shader's
  UVS now reads 0 and has no input of the host (`frag.rs`, `unwritten`;
  `draw.rs` gives the fragment link the vertex shader's UVS size, and
  keys the shader by it). Test:
  `registers_bound_past_the_vertex_shaders_uvs_read_zero_and_have_no_input`
  (`frag_tests.rs`). The twelve cases pass.
- **Y4. The solid tiles whose copies differ**
  (`texture_gather.offset.*.2d.rgba8i.size_npot.*`, 4). Neither the guest
  nor the model wrote them. The debug line this card adds
  (`image.rs`) gave: level 1 of a mipmapped 17 by 23 image, 8 by 11
  pixels, metadata `0x0303030303030303` (solid) over texels
  `00 42 42 00 42 42 42 42 ...`, the image's data. Level 1 has metadata
  because its larger side, padded to 16, is 16
  (`ail_is_level_allocated_compressed`), but it is not compressed, as its
  smaller side is under 16 (`ail_is_level_logically_compressed`): the GPU
  reads its texels plainly and never reads its metadata, which holds what
  a buffer Mesa's allocator gave again held: no code of `hk` at the pin
  writes the metadata of a new image. The model now keeps, for each compressed image, the levels
  that are compressed (`miptree::Metadata::compressed`) and leaves the
  others plain in the decompression before a kernel, in the reader of a
  texture and in a render target. Test:
  `a_level_whose_smaller_side_is_under_a_tile_is_not_compressed`
  (`image_compressed_tests.rs`). The four cases pass.
- **Y5. N1 of #2006.** A real launch with a table logged its GX16 misses
  only in `wait()`, so a launch whose last part was submitted as it was
  recorded (#1912) lost them. The misses are now taken after every
  submission (`probe_set::take_misses`: read and set back to 0) and logged
  for that launch (`Dispatches::log_misses`), so each is logged once.
  Test: `the_misses_of_a_launch_are_taken_at_each_submission`
  (`probe_set_tests.rs`).
- **Y6. N1 of #2005.** The command block of GZ28t was not closed, so
  every later block of this report was off by one; it is closed.
- **Y7. The rerun.** The 25 cases at `80c42eb21` (Y1 to Y3, Y5):
  21 Pass, the 4 of Y4 Fail on its debug line
  (`measure/gz28y/rerun-80c42eb21.txt.gz`); at `b09ba7213` (Y4 too):
  25 Pass, no case over 3.2 s, no warning
  (`measure/gz28y/rerun-b09ba7213.txt.gz`).

| GZ28w cause (W4) | Cases | Pass now |
|---|---|---|
| `varying_array` dynamic reads | 12 | 12 |
| fp16 precision | 6 | 6 |
| a solid tile whose copies differ | 4 | 4 |
| more thread groups on an axis than 65,535 | 3 | 3 |
| **all** | 25 | 25 |

```
GZ28_DIR=<work folder> measure/gz28/run.sh assets
GZ28_DIR=<work folder> GZ28_NAMES=measure/gz28y/names.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx::image=debug measure/gz28/run.sh glsl
```

## GZ28v: a descriptor offset that the preamble computes, and a texture at an offset a kernel thread computes (#2006)

Two causes of GZ28h's `glsl` failures, 69 cases of
`glsl.opaque_type_indexing.sampler`. Codes `V1` to `V4` are new and
belong to this section.

- **V1. The programs.** A run of the cases with the debug log of the
  model on lavapipe printed them. In `sampler.uniform.compute` and
  `sampler.uniform.fragment` (46 cases, class B of GZ21) the index of the
  array of combined image samplers is a uniform, and the preamble
  computes the offset into the set (`shl r4, r2, 6`) and copies both
  halves of the element: `load ts0, du4, r4` and, after
  `iadd r4, r4, 24`, `load ss1, du4, r4`. So a sampler state store at a
  computed offset is as common as a texture one; GZ28h's line named only
  the first. In `sampler.dynamically_uniform.compute` (23 cases, class D)
  a kernel samples in the memory form at an offset the thread computes
  (`smpf ..., du4, r9, r10l`), its sampler a heap index, which is rung 2
  of GZ24 in a kernel, and no kernel ran a probe.
- **V2. A state store at an offset the preamble computes takes rung 2**
  (GZ21's O2, not O1: the probe exists, and it takes the samplers by the
  same path). `bindless::find` keeps such a store's slot
  (`Found::computed_slots`) instead of refusing it. The translated
  preamble keeps the store's key, the base plus the offset, in a private
  variable of its slot, and each sample of that texture slot, or with that
  sampler slot, is a computed sample by that key. A sampler's key carries
  `SAMPLER_KEY` (bit 63): the probe puts it into the same set, the
  renderer reads 8 bytes there (`draw::read_table`), and the sorted keys
  hold the textures first and then the samplers. The real form looks a
  sampler up among the second and samples element `i` of a host sampler
  array at `SAMPLER_TABLE_BINDING`; a miss of either counts in GX16 and
  gives zero. A probe that found no sampler gets one default sampler, as
  one that found no texture gets the blank image. A second store into
  the same slot is refused by name. Draws bind the sampler array in
  `vulkan.rs`. Tests (`computed_tests.rs`):
  `a_state_store_at_an_offset_the_preamble_computes_takes_the_probe`,
  `the_real_draw_samples_the_texture_and_the_sampler_of_their_keys`,
  `a_second_store_into_a_computed_slot_is_refused`.
- **V3. A kernel runs the probe.** A kernel's push constants are now 88
  bytes: the table's keys at `PUSH_KERNEL_LOOKUP` (72) and the probe's
  buffer at `PUSH_KERNEL_PROBE` (80). `compute::run` translates a kernel
  with a computed descriptor in the probe form, waits for the launches
  before it, runs the probe (`Dispatcher::probe`, a dispatch and a wait
  that gives back the set), reads the descriptors at its keys and runs the
  real form with the table (`KernelComputed::Table`), whose images,
  blank image and samplers `vulkan_kernels.rs` binds as arrays beside the
  kernel's own textures. A lost key and the real launch's misses are
  logged as GX16. The device must have the features of GZ24, else the
  launch is refused by name. Tests:
  `a_kernel_probes_and_takes_its_table_at_the_words_of_a_kernel`,
  `a_kernel_takes_a_state_store_at_an_offset_the_preamble_computes`
  (`computed_tests.rs`, run by the executor) and
  `a_kernel_with_a_descriptor_at_a_computed_offset_runs_its_probe_first`
  (`cdm_tests.rs`).
- **V4. The shared table code.** `draw::table_parts` makes the images,
  the blank image and the samplers of a table for a draw's shader and a
  kernel alike, and `Computed::Table` names the count of texture keys and
  of sampler keys.

The 69 cases (every GZ28h failure with one of the two lines,
`GZ28_NAMES`) were rerun on helios on 2026-12-11 in the work folder
`/home/vmlab/src/stc/b2006`, with the assets of `b1952` copied (through
`b1995`) and not rebuilt: on lavapipe at `e3e88c8ff`, 69 Pass, and on
RADV `renderD129` under `win3d-gpu-AMD1.lock` at `d94a407d1` (the same
code, formatted), 69 Pass in 76.7 s of case time, the slowest case 4.0 s.
No case logs a line of vmlab-hv now, no Xid and no lost device. The lines
are in `measure/gz28/gz28v-glsl.txt.gz`.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| opaque_type_indexing.sampler.uniform.compute | 23 | 23 | 0 |
| opaque_type_indexing.sampler.uniform.fragment | 23 | 23 | 0 |
| opaque_type_indexing.sampler.dynamically_uniform.compute | 23 | 23 | 0 |
| **all** | 69 | 69 | 0 |

The whole group `glsl.opaque_type_indexing` (372 cases) ran on RADV
after it, at `d94a407d1`, as a check of its other cases
(`measure/gz28/gz28v-opaque_type_indexing.txt.gz`): 212 Pass, 4 Fail, 156
NotSupported, against 143, 73 and 156 in GZ28h. The 4 failures are the
`atomic_counter` fragment cases that failed in GZ28h too, on GX15
(`total_active_threads_in_simdgroup`) and `atomic outside a kernel`.

```
GZ28_DIR=<work folder> GZ28_NAMES=<the 69 names> measure/gz28/run.sh glsl
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 69 names> measure/gz28/run.sh glsl
python3 measure/gz28/table.py measure/gz28/gz28v-glsl.txt.gz 3
```

## GZ28s: ASTC LDR decoded on the host at upload (#1995)

GH15 of `GS1-GPU.md`, for the 100 `texture` cases of GZ28p that stopped at
`an ASTC texture (ASTC_*), which ... does not sample and the renderer does
not decode (GH15)`. Codes `S1` to `S4` are new and belong to this section.

- **S1. The decoder.** `agx/astc.rs` decodes ASTC LDR from the Khronos
  Data Format Specification: the block modes, the integer sequence
  encoding, the unquantization of endpoints and weights, the partition
  hash, the weight infill, dual planes, the LDR endpoint modes and the void
  extent. A UNORM texture becomes `R16G16B16A16_UNORM` (the 16-bit value of
  the interpolation) and an sRGB one `R8G8B8A8_SRGB` (its top 8 bits),
  which `sampling::host_format` names with `Decoded::Astc` beside GH6's
  `Decoded::Etc`; the three upload paths (a draw's texture, a sparse
  texture, a kernel's texture) call `Decoded::decode_host`. The decode
  runs on every host and is not conditional on the device: GZ1 measured
  that neither RADV nor lavapipe samples ASTC, and a native path would be
  a branch that no host here can test. The AGX descriptor names only the
  14 two-dimensional footprints, so the `compressed_3D` cases are 3D
  textures of 2D blocks; the cases of Vulkan's 3D
  footprints (`VK_EXT_texture_compression_astc_3d`) were NotSupported in
  GZ28p.
- **S2. The tests.** `astc_tests.rs` holds the decoder to ARM's astcenc
  (`astc-encoder-py` 0.1.12) through `astc_vectors.txt`, which
  `hv/scripts/agx-oracle/astc_vectors.py` generates: for each footprint one
  block of every block mode that astcenc decodes for it (with a random
  partition count), 48 more multi-partition blocks, 16 error blocks, 4
  blocks with an HDR endpoint mode and 12 void extents, 6,195 lines. Each
  line is compared in both the UNORM and the sRGB decode. astcenc gives an
  LDR UNORM value as float16 truncated from the 16-bit value, which the
  script checked for all 65,536 values and the test repeats; the sRGB
  bytes compare exactly. Beside the vectors, 23,468 random blocks without
  an HDR endpoint mode matched astcenc in a run by hand. The fuzz target
  `apple_agx_texture` decodes its input as ASTC blocks and an ASTC miptree.
- **S3. An HDR endpoint mode in the LDR profile.** The first rerun (at
  `f09950d2d`) passed 48 of the 100; each of the 52 failures had one
  magenta block in the result (`ErrorMask`: one 6x6 block of 36 texels in
  `astc_6x6_unorm_block_2d_npot`). The block (`13d580b05b00619b3e38bb04518fca2e`)
  has three partitions, the second with endpoint mode 2 (HDR luminance),
  and that partition holds no texel. The conformance tests' reference
  makes only the texels of an HDR partition the error colour, so to it the
  block is valid and decodes in full; the decoder had made the whole block
  magenta. astcenc decodes an HDR mode in the LDR profile, so the vectors'
  `hdr` lines carry a digest per texel and a texel passes as either the
  oracle's or the error colour. The fix is `3ea3de628`; the test is
  `an_hdr_partition_without_a_texel_leaves_the_block_whole`, on that block.
- **S4. What is not built.** HDR (`*_SFLOAT_BLOCK`, GH15 names LDR only)
  and the decode-mode extension `VK_EXT_astc_decode_mode`.

The rerun: the 100 cases (`GZ28_NAMES`, the names of the GH15 line in
`gz28p-texture.txt.gz`) at `3ea3de628` on RADV `renderD129` under
`flock win3d-gpu-AMD1.lock`, with the assets of `b1952` copied, in the
work folder `/home/vmlab/src/stc/b1995`. The lines are in
`measure/gz28/gz28s-radv.txt.gz`.

| Cases | Count | Pass GZ28p | Pass at `f09950d2d` | Pass at `3ea3de628` |
|---|---|---|---|---|
| `compressed`, void extent | 34 | 0 | 34 | 34 |
| `compressed`, the rest | 34 | 0 | 6 | 34 |
| `compressed_3D` | 32 | 0 | 8 | 32 |
| **all** | 100 | 0 | 48 | 100 |

No case logs a line of vmlab-hv past `INFO`, no case took more than 3.3 s,
and no Xid and no lost device was seen. The same 100 then ran on lavapipe in the
container (`GZ28_LAVAPIPE=1`, Mesa 26.3.1): 100 passed
(`measure/gz28/gz28s-lavapipe.txt.gz`).

Commands (in the checkout of the branch):

```
GZ28_DIR=<work folder> GZ28_NAMES=<the 100 names> measure/gz28/run.sh texture
cargo test -p vmlab-hv-devices --lib astc
uv run --no-project --with astc-encoder-py --with numpy python -I hv/scripts/agx-oracle/astc_vectors.py
```

### GZ28z: the decode time (N4 of the review, #2055)

`endpoints` collected the values of each partition of each block into a
`Vec`; it copies them into a fixed array of 8 now (`18f51dea4`), and the
decoder allocates nothing per block (the one allocation is the level's
output). The ignored test `astc_decode_time` decodes a 2048x2048 texture of
each footprint, its blocks the decodable vectors of that footprint repeated,
five times, on the CPU of helios in a release build:

| Footprint | Blocks | Before (`f73f2d35c`), best / median | After (`18f51dea4`), best / median |
|---|---|---|---|
| 4x4 | 262,144 | 81.2 ms / 81.7 ms | 77.0 ms / 79.8 ms |
| 12x12 | 29,241 | 45.6 ms / 46.1 ms | 43.4 ms / 45.3 ms |

The output digests are the same before and after (`910ea1c81b3787d5`,
`66bfe64695ac8d67`), and the decoder's tests pass. The gain is about 5%:
the time is in the per-texel infill and partition hash, not the allocation.

```
cargo test -p vmlab-hv-devices --release --lib astc_decode_time -- --ignored --nocapture
```

## GZ28x (design row GZ28r of GX15 narrowed): the two subgroup registers of Mesa's rewrite (#2048)

Part 1 of row GZ28r of "GX15 narrowed" (GS1-GPU.md): GD26 for the two
registers of GF46, `active_thread_index_in_simdgroup` (58) and
`total_active_threads_in_simdgroup` (59), in a vertex or fragment program.
Codes `X1` to `X5` are new and belong to this section.

- **X1. What is built.** In a vertex or fragment program the thread alone
  is its SIMD group (`subgroup::alone_sr`, `Tx::thread_alone`): register 58
  is 0, and register 59 is 1, or in a fragment program `is_active_thread`
  as GZ28 built it (0 in a helper invocation). The execution flag guards
  the write as for any instruction. A vertex program reads these two and
  no other special register. `thread_index_in_simdgroup`,
  `simdgroup_index_in_threadgroup`, the two quad registers and every
  `ballot`, `shuffle`, `simd` and `quad` stay refused outside a kernel by
  name (GQ13, card GZ28x2).
- **X2. The harness.** `tests/vk_sg.rs` over `tests/corpus/vk_sg.jsonl`:
  the shaders of `hv/scripts/agx-oracle/vk-sg/`, compiled by Mesa's Vulkan
  driver at mesa-26.3.1 on the drm-shim (`SHADERS=vk-sg
  hv/scripts/agx-vk-oracle.sh`, which now also takes a vertex shader,
  `vs_*.vert`, in a pipeline of its own). `elect.frag` and `vs_elect.vert`
  read register 58, straight and in a branch, `count.frag` and
  `vs_count.vert` register 59. `atomic_count.frag` is K2's form
  (`atomicAdd(counter, 1)`): after one run at each of four pixels the
  counter is 4. 6 programs, 20 points, each against the GLSL's meaning.
  `atomic_samples.frag` is K1's form in GLSL (the covered samples of an
  invocation that is not a helper, added to one word, as
  `agx_nir_lower_stats_fs` does): the test holds that it is refused at its
  `simd`, see X3. In a branch Mesa writes `ballot(true)` as a ballot of the
  branch's condition, so register 59 is tested straight only.
- **X3. K1 is not cleared: its operand differs by thread.** The statistic
  adds `bit_count(sample_mask_in)`, which differs by thread, so
  `nir_opt_uniform_atomics` leaves `reduce(iadd)`, which Mesa writes as
  `simd r1, r1, iadd` after register 58 (GF46 says so for an operand that
  differs, and the oracle's `atomic_samples` shows the same form). The
  estimate of GX15 narrowed that the two registers clear the 82 cases is
  wrong for the 66 of K1. Under GD26 `simd` without `prefix` is its
  operand (the table of GX15 narrowed), but this card leaves a `simd` of a
  fragment program refused, and the translator cannot tell Mesa's from
  the guest's. Clearing K1 needs that row, which is GQ13's (card GZ28x2).
- **X4. The fragment atomic.** K2 and `atomic_count` need an atomic in a
  fragment shader, GZ28w's (#2007, `b80253177` and `b97d48610`), which
  was not on `next` when this card started. The two commits are
  cherry-picked unchanged onto this branch.
- **X5. GU22 is not settled here.** No program of the driver's dump of K1
  or K2 was taken. In the oracle's K2 form Mesa puts the whole rewrite
  under `if is_active_thread`, so a helper invocation reaches neither
  register.

### The rerun

At `03f21e9b3`, in the work folder `/home/vmlab/src/stc/b2048`, with the
assets of `b2007` copied. The 82 cases are the 66 of K1 (the failures of
`gz28p-query_pool.txt.gz` whose first line is register 58) and the 16 of
K2 (those of `baseline.txt.gz` whose first line is register 59). First in
the lavapipe container (`GZ28_LAVAPIPE=1`, Mesa 26.3.1), then on RADV
`renderD129` under `flock win3d-gpu-AMD1.lock`. The lines are in
`measure/gz28/gz28x-lavapipe.txt.gz` and `gz28x-radv.txt.gz`.

| Kind | Cases | lavapipe | RADV | New first line of the failures |
|---|---|---|---|---|
| K2, `draw...indexed_draw.*nulldescriptor*` | 16 | 16 Pass | 16 Pass | none |
| K1, `query_pool` | 66 | 66 Fail | 66 Fail | `simd: a subgroup instruction outside a kernel (GD13)` (X3) |

No case took more than 4.2 s, and no Xid and no lost device was seen.

**The GZ28h glsl table (N2 of #1996).** Of its 296 GX15 failures, 35 had
register 59 as their first line and 261 `thread_index_in_simdgroup`
(`table.py measure/gz28h/glsl.txt.gz`). The sample of 50 is all 35 and
every 17th of the 261 (15), on lavapipe (in `gz28x-lavapipe.txt.gz`):

| Cases | Count | Pass | New first line |
|---|---|---|---|
| `atomic_operations.*_fragment*` and `opaque_type_indexing.atomic_counter.*` | 35 | 0 | `icmp_ballot: a subgroup instruction outside a kernel (GD13)` |
| `derivate.*` | 15 | 0 | `thread_index_in_simdgroup`, unchanged |

This card clears none of the 296. The 35 use the atomic's result, so
Mesa also reads the first invocation and an exclusive scan (GF46), which
need `ballot` and `simd` with `prefix`. The 261 read register 52, which
stays refused (K3's register).

Commands (in the checkout of the branch):

```
SHADERS=vk-sg hv/scripts/agx-vk-oracle.sh <work folder>
cargo test -p vmlab-hv-agx --test vk_sg
GZ28_DIR=<work folder> GZ28_LAVAPIPE=1 GZ28_CASES=<the 66 names> measure/gz28/run.sh query_pool
GZ28_DIR=<work folder> GZ28_CASES=<the 16 names> measure/gz28/run.sh draw.dynamic_rendering.primary_cmd_buff.indexed_draw
GZ28_DIR=<work folder> GZ28_LAVAPIPE=1 GZ28_CASES=<the 50 names> measure/gz28/run.sh glsl
python3 measure/gz28/table.py measure/gz28/gz28x-radv.txt.gz 3
```

## GZ28x2 (design row GZ28r of GX15 narrowed): ballot, shuffle, simd and quad of a draw program (#2049)

Part 2 of row GZ28r of "GX15 narrowed" (GS1-GPU.md), under the operator's
answer to GQ13 (MD18: O1, GD26 as written, the quad stays refused). Codes
`Y1` to `Y7` are new and belong to this section.

- **Y1. What is built.** The translator chooses the SIMD group of a
  program before it translates (`subgroup::group`, a value): GD13's
  exchange in a kernel, GD26's thread alone in a vertex program and in a
  fragment program without an instruction of the quad, none in an
  end-of-tile program. Under GD26 (`Tx::alone`, `Tx::thread_alone`), by the
  table of GX15 narrowed: `thread_index_in_simdgroup` (52) is 0, register
  58 is 0 and 59 is 1 for an active thread (as in GZ28x); a ballot gives
  bit 0, the condition (`ballot`, `icmp_ballot`, `fcmp_ballot`); `simd` and
  `quad` without `prefix` give the operand and with `prefix` the identity
  of the operation; `shuffle` gives the operand. In a vertex program the
  quad forms and the quad's two registers (56, 57) are the thread's own as
  well. No exchange, no barrier and no host feature is used.
- **Y2. What stays refused, by name.** A fragment program with an
  instruction of the quad (`quad`, the quad forms of the ballots and of
  `shuffle`, registers 56 and 57) is refused at that instruction, before
  translation: `an instruction of the quad in a fragment program, refused
  (GX15, MD18: GQ13 O1)`. `simdgroup_index_in_threadgroup` (53) outside a
  kernel is refused as having no thread group to index. `table.py` counts
  both as GX15: its pattern now also takes `GX15`.
- **Y3. The harness.** `tests/vk_sg.rs` over `tests/corpus/vk_sg.jsonl`,
  now 19 programs of Mesa's Vulkan driver at mesa-26.3.1 on the drm-shim
  (`SHADERS=vk-sg hv/scripts/agx-vk-oracle.sh`): for each row of the table
  a fragment and a vertex program (`sg_index`, `ballot`, `reduce`, `scan`,
  `shuffle`, with `elect` and `count` of GZ28x), `vs_quad` with the quad
  forms in a vertex program, `quad`, a fragment program with a quad
  `shuffle` that the test holds refused, the two programs of GF47
  (`atomic_count`, `atomic_samples`) and `atomic_result`, an atomic whose
  result is used (GF46's ballot, first invocation and exclusive count).
  Each line equals Mesa's, each program but `quad` translates with no
  exchange, and the executor's result equals a reference written in the
  test: 73 points, and the sum of each atomic after one run at each of
  four pixels is 4. Mesa lowers `subgroupMin` of a float, a clustered OR
  and `subgroupShuffleXor` to loops of plain `shuffle`s with a ballot of
  `true` compared with the full mask; under GD26 those loops give the
  operand too.
- **Y4. `fcmp_ballot` with an 8-bit immediate past 6 bits.** Mesa packs
  the immediate's two high bits where AGX2 reads `abs` and `neg` of a
  float source (Mesa's own disassembler prints `9.5` as `0.59375.abs`).
  The translator refuses an `fcmp_ballot` source with `abs` or `neg` by
  name, as it did in a kernel since GZ17. `ballot.frag` compares two
  registers. Not seen in any rerun below.
- **Y5. GU22 settled for K1 and K2.** The driver's programs of one K1 case
  and one K2 case, dumped at the debug level in the lavapipe container
  (`gz28x2-gu22.txt.gz`): both read `is_active_thread` first and then
  registers 58 and 59, and neither has a `sample_mask`, a `zs_emit` or a
  discard before them, so no sample is killed when the registers are read.
  The 82 cases do not depend on GU22. Whether `is_active_thread` is clear
  for a thread whose samples `sample_mask` killed earlier stays open in
  general; no program of the reruns reaches that order.
- **Y6. K1's last case.** `query_pool.concurrent_queries.primary_command_buffer`
  passes the subgroup instructions now and stops at GZ26b4's line: an
  occlusion query of a draw that writes a spilled render target by
  address. It is a model case, not GX15.
- **Y7. The quad cases.** Every case that fails in the reruns fails at a
  quad `shuffle` of a fragment program: `dfdxsubgroup` and `dfdysubgroup`
  build a derivative with `subgroupQuadBroadcast` (GF48). They stay
  refused under MD18.

### The rerun

At `cf6e4fb04`, in the work folder `/home/vmlab/src/stc/b2049`, with the
assets of `b2071` copied, in the lavapipe container (`GZ28_LAVAPIPE=1`,
`vulkan-swrast 1:26.3.1-3`). The 82 cases of K1 and K2 are those of
`gz28x-lavapipe.txt.gz`; the 8 of K3 the GX15 failures of `glsl` in
`baseline.txt.gz`; the 296 the GX15 failures of `gz28h/glsl.txt.gz`. The
lines are in `measure/gz28/gz28x2-lavapipe.txt.gz`. No case took more than
4.3 s. Nothing ran on a host GPU.

| Kind | Cases | Pass | Fail | First line of the failures |
|---|---|---|---|---|
| K2, `draw...indexed_draw.*nulldescriptor*` | 16 | 16 | 0 | none |
| K1, `query_pool` | 66 | 65 | 1 | GZ26b4's spilled render target under an occlusion query (Y6) |
| K3, the 6 `dynamic_*` | 6 | 6 | 0 | none |
| K3, `dfdxsubgroup`, `dfdysubgroup` | 2 | 0 | 2 | the quad `shuffle` (Y2) |
| GZ28h's 296 GX15 failures of `glsl` | 296 | 233 | 63 | the quad `shuffle` (Y2), all 63 |

Of the 296: the 32 `atomic_operations.*_fragment*` and the 3
`opaque_type_indexing.atomic_counter.*` pass, and of the 261 `derivate`
cases the 198 `dynamic_*` pass and the 63 `*subgroup` stay refused. With
GZ28x, 87 of the design's 90 cases pass (16 K2, 65 K1, 6 K3), 2 stay
refused under MD18, and 1 stops at GZ26b4.

Commands (in the checkout of the branch):

```
SHADERS=vk-sg hv/scripts/agx-vk-oracle.sh <work folder>
cargo test -p vmlab-hv-agx --test vk_sg
cargo test -p vmlab-hv-agx --lib translate::subgroup
GZ28_DIR=<work folder> GZ28_LAVAPIPE=1 GZ28_PRINT=1 GZ28_LOG=info,vmlab_hv_devices::apple::agx::draw=debug GZ28_CASES=<one K1 case> measure/gz28/run.sh query_pool
GZ28_DIR=<work folder> GZ28_LAVAPIPE=1 GZ28_CASES=<the 66 names> measure/gz28/run.sh query_pool
GZ28_DIR=<work folder> GZ28_LAVAPIPE=1 GZ28_CASES=<the 16 names> measure/gz28/run.sh draw.dynamic_rendering.primary_cmd_buff.indexed_draw
GZ28_DIR=<work folder> GZ28_LAVAPIPE=1 GZ28_CASES=<the 8 or the 296 names> measure/gz28/run.sh glsl
python3 measure/gz28/table.py measure/gz28/gz28x2-lavapipe.txt.gz 3
```

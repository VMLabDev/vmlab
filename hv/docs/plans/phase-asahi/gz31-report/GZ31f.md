## GZ31f: the sample, part 2 (card #2086)

Codes `G1` to `G6` and `K1` to `K7` are new and belong to this
section. No model code changed. No Apple file is in the repo or in CI (C2).

- **G1. What ran.** The six small groups of GZ31's Reach at one case in
  20, as the card asks: `memory`, `ssbo`, `ubo`, `rasterization`,
  `fragment_operations` and `clipping`, all of their sample (2,366 cases).
  Then `pipeline.monolithic` at one case in 200, from the start of its
  list: all of its sample, 1,491 cases of 298,049 (the list's cases
  0, 200, 400 and on to 298,000).
- **G2. Where.** On helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2086`, on the code at `fad0b2fa4` (`next` at the
  start of the card), on RADV `renderD129` with RADV's ICD alone, under
  `win3d-gpu-AMD1.lock` and `timeout 1800` per run, by
  `measure/gz28/run.sh <list> <from> 300 <every>`, slice after slice, by
  the helper `b2086-run.sh` on helios (`b2071-run.sh` with the sampling
  rate as an argument and 300 cases a slice). No device was lost and no
  line of any run names one or an Xid.
- **G3. The assets were copied, not built.** `b2071/assets` was no longer
  on helios, so they were copied from `b2084/assets`, the same image of
  deqp-vk with the lists of GZ31 that `b2085` runs on.
- **G4. The lines** of each group are in `measure/gz31/gz31f-<group>.txt.gz`
  (the `@R`, `@T` and `@H` lines, the `@H` lines at the level INFO that
  are not channel errors left out, as GZ31 did).
- **G5. The two samples of `pipeline.monolithic` overlap.** GZ31's 403
  cases at one in 20 were the list's cases 0 to 8,059, so the 41 cases of
  this sample in that range (22 of them in `blend.dual_source`) ran there
  too. 39 give the same result. Two `dual_source` cases of
  `a2b10g10r10_unorm_pack32` and `a2r10g10b10_unorm_pack32` failed in
  GZ31 and pass now, after GZ31c's `rgb10a2` conversion.
- **G6. No case was skipped**, and no slice ended at the timeout: each
  run of 300 cases of `pipeline.monolithic` took 21 to 24 minutes of the
  GPU. Its second slice waited 18 minutes for the lock first.

### The time per case

| Group | Cases | Pass | Fail | NotSupported | Time per case | Case time | Wall time |
|---|---|---|---|---|---|---|---|
| memory | 314 | 246 | 1 | 67 | 0.37 s | 2 min | 3 min |
| ssbo | 612 | 609 | 0 | 3 | 1.12 s | 11 min | 15 min |
| ubo | 662 | 501 | 0 | 161 | 1.21 s | 13 min | 26 min |
| rasterization | 754 | 155 | 3 | 596 | 0.58 s | 7 min | 8 min |
| fragment_operations | 8 | 5 | 0 | 3 | 1.21 s | 10 s | 27 s |
| clipping | 16 | 2 | 14 | 0 | 1.26 s | 20 s | 38 s |
| pipeline.monolithic (one in 200) | 1,491 | 614 | 34 | 843 | 4.30 s | 107 min | 111 min |

The time per case is the host time of `@T`. The wall time is that of the
runs (each also builds and boots once) without the wait for the lock.
The slowest case was 8.4 s
(`pipeline.monolithic.attachment_feedback_loop_layout.misc.no_color_draw`).
`pipeline.monolithic` at one in 20, the rest of GZ31's sample of it
(14,500 cases), would be about 17 hours of the GPU at this rate.

### `memory`

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| memory.address_binding_report | 3 | 0 | 0 | 3 |
| memory.allocation | 10 | 10 | 0 | 0 |
| memory.binding | 16 | 5 | 0 | 11 |
| memory.decompression | 4 | 0 | 0 | 4 |
| memory.device_group_allocation | 10 | 0 | 0 | 10 |
| memory.device_memory_report | 3 | 0 | 0 | 3 |
| memory.external_memory_host | 1 | 0 | 0 | 1 |
| memory.mapping | 223 | 223 | 0 | 0 |
| memory.pageable_allocation | 10 | 0 | 0 | 10 |
| memory.pipeline_barrier | 5 | 4 | 1 | 0 |
| memory.requirements | 4 | 4 | 0 | 0 |
| memory.zero_initialize_device_memory | 25 | 0 | 0 | 25 |
| **all** | 314 | 246 | 1 | 67 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the vertex shader at X: main offset X: smpi: rw outside a fetch of a kernel |

### `ssbo`

| Group | Cases | Pass | NotSupported |
|---|---|---|---|
| ssbo.corner_case | 1 | 1 | 0 |
| ssbo.layout | 263 | 262 | 1 |
| ssbo.phys | 264 | 263 | 1 |
| ssbo.readonly | 83 | 83 | 0 |
| ssbo.unsized_array_length | 1 | 0 | 1 |
| **all** | 612 | 609 | 3 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|

### `ubo`

| Group | Cases | Pass | NotSupported |
|---|---|---|---|
| ubo.2_level_array | 76 | 76 | 0 |
| ubo.2_level_struct_array | 3 | 3 | 0 |
| ubo.3_level_array | 75 | 38 | 37 |
| ubo.instance_array_basic_type | 76 | 38 | 38 |
| ubo.multi_basic_types | 6 | 6 | 0 |
| ubo.multi_nested_struct | 6 | 6 | 0 |
| ubo.random | 113 | 30 | 83 |
| ubo.single_basic_array | 75 | 75 | 0 |
| ubo.single_basic_type | 169 | 169 | 0 |
| ubo.single_nested_struct | 4 | 3 | 1 |
| ubo.single_nested_struct_array | 4 | 3 | 1 |
| ubo.single_struct | 3 | 3 | 0 |
| ubo.single_struct_array | 4 | 3 | 1 |
| ubo.unsized_array | 48 | 48 | 0 |
| **all** | 662 | 501 | 161 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|

### `rasterization`

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| rasterization.conservative | 18 | 0 | 0 | 18 |
| rasterization.culling | 2 | 0 | 2 | 0 |
| rasterization.depth_bias_control | 405 | 143 | 0 | 262 |
| rasterization.discard | 1 | 1 | 0 | 0 |
| rasterization.fill_rules_multisample_16_bit | 1 | 0 | 0 | 1 |
| rasterization.fill_rules_multisample_64_bit | 1 | 0 | 0 | 1 |
| rasterization.flatshading | 1 | 1 | 0 | 0 |
| rasterization.frag_side_effects | 1 | 1 | 0 | 0 |
| rasterization.interpolation | 1 | 1 | 0 | 0 |
| rasterization.interpolation_multisample_2_bit | 1 | 1 | 0 | 0 |
| rasterization.interpolation_multisample_64_bit | 1 | 0 | 0 | 1 |
| rasterization.polygon_as_large_points | 1 | 0 | 0 | 1 |
| rasterization.primitive_size | 1 | 1 | 0 | 0 |
| rasterization.primitives | 11 | 1 | 1 | 9 |
| rasterization.primitives_multisample_16_bit | 3 | 0 | 0 | 3 |
| rasterization.primitives_multisample_2_bit | 3 | 0 | 0 | 3 |
| rasterization.primitives_multisample_32_bit | 2 | 0 | 0 | 2 |
| rasterization.primitives_multisample_4_bit | 3 | 1 | 0 | 2 |
| rasterization.primitives_multisample_64_bit | 3 | 0 | 0 | 3 |
| rasterization.primitives_multisample_8_bit | 2 | 0 | 0 | 2 |
| rasterization.provoking_vertex | 4 | 4 | 0 | 0 |
| rasterization.rasterization_order_attachment_access | 14 | 0 | 0 | 14 |
| rasterization.shader_tile_image | 274 | 0 | 0 | 274 |
| **all** | 754 | 155 | 3 | 596 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 3 | (no line of vmlab-hv) |

### `fragment_operations`

| Group | Cases | Pass | NotSupported |
|---|---|---|---|
| fragment_operations.early_fragment | 3 | 0 | 3 |
| fragment_operations.occlusion_query | 3 | 3 | 0 |
| fragment_operations.scissor | 2 | 2 | 0 |
| **all** | 8 | 5 | 3 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|

### `clipping`

| Group | Cases | Pass | Fail |
|---|---|---|---|
| clipping.clip_volume | 3 | 2 | 1 |
| clipping.user_defined | 13 | 0 | 13 |
| **all** | 16 | 2 | 14 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 12 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: an Output Select of clip distances, which GZ9b does not draw |
| model | Fail | 1 | (no line of vmlab-hv) |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: an Output Select of clip distances, which GZ9b does not draw |

### `pipeline.monolithic` (one in 200)

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| pipeline.monolithic.attachment_feedback_loop_layout | 12 | 2 | 0 | 10 |
| pipeline.monolithic.bind_buffers_2 | 1 | 1 | 0 | 0 |
| pipeline.monolithic.bind_point | 6 | 2 | 0 | 4 |
| pipeline.monolithic.blend | 61 | 36 | 6 | 19 |
| pipeline.monolithic.blend_operation_advanced | 24 | 19 | 0 | 5 |
| pipeline.monolithic.cache | 4 | 4 | 0 | 0 |
| pipeline.monolithic.color_write_enable | 2 | 1 | 1 | 0 |
| pipeline.monolithic.color_write_enable_maxa | 1 | 0 | 1 | 0 |
| pipeline.monolithic.depth | 42 | 8 | 0 | 34 |
| pipeline.monolithic.depth_range_unrestricted | 10 | 0 | 0 | 10 |
| pipeline.monolithic.descriptor_limits | 2 | 2 | 0 | 0 |
| pipeline.monolithic.dynamic_offset | 2 | 2 | 0 | 0 |
| pipeline.monolithic.early_destroy | 1 | 1 | 0 | 0 |
| pipeline.monolithic.extended_dynamic_state | 20 | 8 | 0 | 12 |
| pipeline.monolithic.image | 307 | 191 | 2 | 114 |
| pipeline.monolithic.image_2d_view_3d_image | 1 | 0 | 0 | 1 |
| pipeline.monolithic.image_view | 69 | 37 | 0 | 32 |
| pipeline.monolithic.input_assembly | 1 | 1 | 0 | 0 |
| pipeline.monolithic.input_attribute_offset | 1 | 1 | 0 | 0 |
| pipeline.monolithic.interface_matching | 8 | 7 | 0 | 1 |
| pipeline.monolithic.logic_op | 1 | 0 | 0 | 1 |
| pipeline.monolithic.logic_op_na_formats | 3 | 3 | 0 | 0 |
| pipeline.monolithic.multisample | 50 | 6 | 5 | 39 |
| pipeline.monolithic.multisample_interpolation | 2 | 1 | 0 | 1 |
| pipeline.monolithic.multisample_with_fragment_shading_rate | 18 | 0 | 0 | 18 |
| pipeline.monolithic.no_position | 1 | 0 | 0 | 1 |
| pipeline.monolithic.pipeline_binary | 1 | 0 | 0 | 1 |
| pipeline.monolithic.render_to_image | 7 | 2 | 5 | 0 |
| pipeline.monolithic.sampler | 470 | 143 | 0 | 327 |
| pipeline.monolithic.shader_module_identifier | 8 | 1 | 0 | 7 |
| pipeline.monolithic.sliced_view_of_3d_image | 1 | 0 | 0 | 1 |
| pipeline.monolithic.spec_constant | 7 | 1 | 0 | 6 |
| pipeline.monolithic.stencil | 293 | 125 | 0 | 168 |
| pipeline.monolithic.timestamp | 1 | 1 | 0 | 0 |
| pipeline.monolithic.vertex_input | 53 | 8 | 14 | 31 |
| **all** | 1491 | 614 | 34 | 843 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 5 | apple/agx@N: the renderer: draw N: the vertex shader at X: main offset X: load: the format u8norm converts, which only i8, i16 and i32 do not |
| model | Fail | 4 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: true }, which the renderer gives no host colour attachment |
| model | Fail | 4 | apple/agx@N: the renderer: draw N: the vertex shader at X: main offset X: load: the format s8norm converts, which only i8, i16 and i32 do not |
| model | Fail | 3 | apple/agx@N: the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: true }, which the renderer gives no host colour attachment |
| model | Fail | 3 | apple/agx@N: the renderer: draw N: the vertex shader at X: main offset X: load: the format u16norm converts, which only i8, i16 and i32 do not |
| model | Fail | 2 | apple/agx@N: the renderer: render target N: channels X, type N, swizzle [N, N, N, N]: a swizzle the renderer does not store |
| model | Fail | 2 | (no line of vmlab-hv) |
| model | Fail | 2 | apple/agx@N: the renderer: AMD Ryzen N 9950X N-Core Processor (RADV RAPHAEL_MENDOCINO) samples no image of A2B10G10R10_SINT_PACK32 |
| model | Fail | 2 | apple/agx@N: the renderer: draw N: the vertex shader at X: main offset X: load: the format s16norm converts, which only i8, i16 and i32 do not |
| model | Fail | 1 | apple/agx@N: the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: false }, which the renderer gives no host colour attachment |
| model | Fail | 1 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: false }, which the renderer gives no host colour attachment |
| model | Fail | 1 | apple/agx@N: the renderer: sample locations X at N sample(s), set by the program: the renderer draws only the standard locations, with no VK_EXT_sample_locations on the host (GH16, GX18) |
| model | Fail | 1 | apple/agx@N: the renderer: a compressed stencil buffer whose tile (N, N) is solid, which the model does not decode |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X writes the stencil reference, which GZ9b does not draw |
| model | Fail | 1 | apple/agx@N: the renderer: a compressed depth buffer whose tile (N, N) is solid, which the model does not decode |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: smpi: an image of N sample(s) reached with a dimension that is multisampled |

The failures with no line of vmlab-hv, by case and the message of
deqp-vk:

| Case | Message |
|---|---|
| rasterization.culling.back_triangles_reverse_point | Incorrect rendering |
| rasterization.culling.front_triangles_line | Incorrect rendering |
| rasterization.primitives.no_stipple.bresenham_lines_with_adjacency_wide | Incorrect rasterization |
| clipping.clip_volume.depth_clip.triangle_list_with_adjacency | Rendered image(s) are incorrect (depth clip with depth clamp disabled) |
| pipeline.monolithic.color_write_enable.alpha_channel.two_draws_static.enable_first_and_second | Incorrect value found in attachments |
| pipeline.monolithic.color_write_enable_maxa.cwe_before_bind.attachments3_more0 | Unexpected output value found at position (0, 0) |

`back_triangles_reverse_point` logged only lines at the level INFO, so
it counts as no line, as in GZ31.

### The causes for the leader to card

By first line of vmlab-hv, all seven groups together, each with and
without the `channel error` prefix:

- **K1. A vertex attribute in a normalized format of 8 or 16 bits** ("load:
  the format u8norm converts, which only i8, i16 and i32 do not", and
  `s8norm`, `u16norm`, `s16norm`): 14 of `pipeline.monolithic`, all in
  `vertex_input` (5 `u8norm`, 4 `s8norm`, 3 `u16norm`, 2 `s16norm`). New:
  the same refusal of a load as GZ31's C3, which GZ31c lifted for
  `rgb10a2` only.
- **K2. Clip distances in the Output Select** ("an Output Select of clip
  distances, which GZ9b does not draw", `draw.rs`): 13 of `clipping`,
  every case of the sample in `clipping.user_defined`. New in this
  report.
- **K3. A render target with no host colour attachment** (GZ31's C4): 9
  of `pipeline.monolithic` (`render_to_image` 5, `blend.dual_source` 3,
  `blend.format` 1).
- **K4. Wrong results with no line** (the table above): 3 of
  `rasterization` (culling with a point or line polygon mode, wide
  Bresenham lines with adjacency), 1 of `clipping` (depth clip of
  triangles with adjacency), 2 of `pipeline.monolithic`
  (`color_write_enable`).
- **K5. A render target swizzle the renderer does not store** (GZ31's
  C5): 2 of `pipeline.monolithic` (`blend.dual_source`).
- **K6. The host does not sample `A2B10G10R10_SINT_PACK32`** (the new
  line of GZ31c): 2 of `pipeline.monolithic` (`image.suballocation`).
- **K7. Smaller ones, one case each**: `smpi: rw outside a fetch of a
  kernel` in a vertex shader (`memory.pipeline_barrier`,
  `translate/sample.rs`). In `pipeline.monolithic.multisample`: a solid
  tile of a compressed stencil buffer, a solid tile of a compressed depth
  buffer, a fragment shader that writes the stencil reference (GZ9b's
  refusal, C6 of GZ31), an image of one sample reached with a multisampled
  dimension (`smpi`), and sample locations set by the program (GH16,
  GX18).

`ssbo`, `ubo` and `fragment_operations` failed no case.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets of
an earlier card copied to `<work folder>/assets`:

```
GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh memory 0 300 20
GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 0 300 200
python3 hv/docs/plans/phase-asahi/measure/gz28/table.py hv/docs/plans/phase-asahi/measure/gz31/gz31f-pipeline.monolithic.txt.gz 3
```

Each next slice starts at `<from>` plus `<every>` times the cases of the
slice before. `b2086-run.sh <every> <group>...` on helios runs the slices
one after the other.


---
slug: phase-asahi-gz31
kind: verification
created: 2026-12-12
card: 2071
---

# GZ31 of phase asahi GS3: a sample baseline of the Vulkan groups GZ28 left out

The verification report of card #2071: a fixed one-in-20 sample of the
groups of dEQP-VK that GZ28 did not run (GR18 of `GS1-GPU.md`), in the
order of the card, with the time per case and every failure by its first
line of vmlab-hv, sorted by count, so that the causes can be carded. No
model code changed. Codes `D1` to `D5` and `C1` to `C6` are new and belong to
this report. No Apple file is in the repo or in CI (C2).

Measured on helios on 2026-12-11 and 12 in the work folder
`/home/vmlab/src/stc/b2071`, on the code at `d0c054b74`, on RADV
`renderD129` (`flock win3d-gpu-AMD1.lock`, `timeout 1800` per run, RADV's
ICD alone) with `measure/gz28/run.sh <list> <from> 500 20`, slice after
slice, by the helper `b2071-run.sh` on helios. No device was lost and no
line of any run names one or an Xid.

## Reach

The sample was asked of fifteen groups, about 62,000 cases at one in 20.
At the measured rate that is about 10 hours of the GPU, so this run
reached two groups:

- `api` without `api.smoke`: all of the sample, 16,112 of 322,237 cases,
  23:02 to 02:00 (178 minutes of wall time, 130 of case time).
- `pipeline.monolithic`: the first 403 cases of the sample (the list's
  cases 0 to 8,059 of 298,049), in one run of 30 minutes. It ended at
  `timeout 1800` in `blend.dual_source`.
- **Not run**: the rest of `pipeline.monolithic`, then `image`, `memory`,
  `ssbo`, `ubo`, `binding_model`, `synchronization`, `spirv_assembly`,
  `renderpasses`, `renderpasses.dynamic_rendering`, `robustness`,
  `rasterization`, `fragment_operations` and `clipping`.

What the next runs need, one in 20 of each list at the pin:

| List | Cases | Sample |
|---|---|---|
| api (without smoke) | 322,237 | 16,112 (done) |
| pipeline.monolithic | 298,049 | 14,903 (403 done) |
| image | 135,790 | 6,790 |
| memory | 6,270 | 314 |
| ssbo | 12,224 | 612 |
| ubo | 13,240 | 662 |
| binding_model | 146,471 | 7,324 |
| synchronization | 64,823 | 3,242 |
| spirv_assembly | 61,631 | 3,082 |
| renderpasses (without dynamic_rendering) | 51,982 | 2,600 |
| renderpasses.dynamic_rendering | 27,425 | 1,372 |
| robustness | 96,531 | 4,827 |
| rasterization | 15,079 | 754 |
| fragment_operations | 151 | 8 |
| clipping | 308 | 16 |

The small groups (`memory`, `ssbo`, `ubo`, `rasterization`,
`fragment_operations`, `clipping`, about 2,400 cases) fit in one more run of
about 30 minutes; `pipeline.monolithic` alone, at its 4.3 s a case so far,
is about 17 hours.

## Decisions

- **D1. The names at the pin.** The deqp-vk of the image is at the tag
  `opengl-es-cts-3.2.14.1`. Its `renderpass` group is `renderpasses` (as
  GZ26c found), and `dynamic_rendering` is `renderpasses.dynamic_rendering`.
  The list `renderpasses` leaves that subgroup out, so no case is counted
  twice.
- **D2. `pipeline` is `pipeline.monolithic`.** The `pipeline` of
  vk-default is 864,820 cases in eight folders (`monolithic`,
  `fast_linked_library`, `pipeline_library`, the four `shader_object_*`
  and `no_queues`) that run the same tests with another way of building
  the pipeline. The sample takes the monolithic one; the others are for a
  later card once it is known.
- **D3. The folders of vk-default.** `pipeline` and `image` are lists in
  folders of `vk-default/`; GZ28's lists read only its top level. The lists
  of GZ31 read both.
- **D4. The assets were built, not copied.** The folder
  `b2053/assets` that the card names was no longer on helios, and no other
  copy of the image was found; the image had to be built again anyway for
  the new lists. `run.sh assets` built them in `b2071/assets`. GitHub
  answered the Asahi kernel's tarball with HTTP 429, so that tarball was
  copied from `b2072/assets` (the script checks its pinned sha256).
- **D5. The card's order was kept**, so `api` took the run.

## What changed in the repo

- `hv/scripts/asahi-deqp-vk.sh`: the fifteen case lists of GZ31 on the
  image (`api`, `pipeline.monolithic`, `image`, `memory`, `ssbo`, `ubo`,
  `binding_model`, `synchronization`, `spirv_assembly`, `renderpasses`,
  `renderpasses.dynamic_rendering`, `robustness`, `rasterization`,
  `fragment_operations`, `clipping`), read from the folders of vk-default
  too, without duplicates.
- `measure/gz31/api.txt.gz` and `measure/gz31/pipeline.monolithic.txt.gz`:
  the `@R`, `@T` and `@H` lines of the runs. The `@H` lines at the level
  INFO that are not channel errors were left out, as `table.py` does not
  read them; `measure/gz28/table.py <file> <depth>` makes the tables below.

## The time per case (GU18)

| Group | Cases | Pass | Fail | NotSupported | Time per case | Case time |
|---|---|---|---|---|---|---|
| api | 16,112 | 3,397 | 1,934 | 10,781 | 0.49 s | 130 min |
| pipeline.monolithic (part) | 403 | 139 | 64 | 200 | 4.28 s | 29 min |

The time per case is the host time of `@T`; a run of 500 cases also
builds and boots once, about 30 s. `api.copy_and_blit` is 0.4 to 0.9 s a
case. `pipeline.monolithic.blend.dual_source` is about 4.6 s a case.

## `api`

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| api.buffer | 154 | 154 | 0 | 0 |
| api.buffer_marker | 8 | 0 | 0 | 8 |
| api.buffer_memory_requirements | 12 | 10 | 0 | 2 |
| api.buffer_view | 50 | 31 | 0 | 19 |
| api.command_buffers | 7 | 3 | 0 | 4 |
| api.copy_and_blit | 12998 | 2377 | 1463 | 9158 |
| api.device_init | 12 | 12 | 0 | 0 |
| api.ds_color_copy | 66 | 9 | 0 | 57 |
| api.external | 28 | 11 | 1 | 16 |
| api.fill_and_update_buffer | 3 | 2 | 0 | 1 |
| api.format_feature_flags2 | 10 | 10 | 0 | 0 |
| api.fragment_shader_output | 4 | 4 | 0 | 0 |
| api.frame_boundary | 1 | 0 | 0 | 1 |
| api.granularity | 32 | 12 | 0 | 20 |
| api.image_clearing | 2238 | 384 | 470 | 1384 |
| api.image_compression_control | 46 | 0 | 0 | 46 |
| api.info | 409 | 344 | 0 | 65 |
| api.maintenance3_check | 9 | 9 | 0 | 0 |
| api.maintenance7 | 1 | 1 | 0 | 0 |
| api.null_handle | 1 | 1 | 0 | 0 |
| api.object_management | 23 | 23 | 0 | 0 |
| **all** | 16112 | 3397 | 1934 | 10781 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 732 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X, texture N: a view of levels N to N of an image of N |
| model | Fail | 407 | (no line of vmlab-hv) |
| model | Fail | 332 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: main offset X: load: the format rgb10a2 converts, which only i8, i16 and i32 do not |
| model | Fail | 97 | apple/agx@N: the renderer: the kernel of the launch at X: main offset X: load: the format rgb10a2 converts, which only i8, i16 and i32 do not |
| model | Fail | 78 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: false }, which the renderer gives no host colour attachment |
| model | Fail | 47 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: render target N: channels X, type N, swizzle [N, N, N, N]: a swizzle the renderer does not store |
| model | Fail | 43 | apple/agx@N: the renderer: the kernel of the launch at X, texture N: a view of levels N to N of an image of N |
| model | Fail | 39 | apple/agx@N: the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: false }, which the renderer gives no host colour attachment |
| model | Fail | 37 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: true }, which the renderer gives no host colour attachment |
| model | Fail | 35 | apple/agx@N: the renderer: render target N: channels X, type N, swizzle [N, N, N, N]: a swizzle the renderer does not store |
| model | Fail | 32 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: render target N: a linear layered target |
| model | Fail | 25 | apple/agx@N: the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: true }, which the renderer gives no host colour attachment |
| model | Fail | 13 | apple/agx@N: the renderer: the kernel of the launch at X: main offset X: store: the format rgb10a2 converts, which only i8, i16 and i32 do not |
| model | Fail | 8 | apple/agx@N: the renderer: render target N: a linear layered target |
| model | Fail | 4 | apple/agx@N: the renderer: a render of N layers whose end-of-tile program stores one layer |
| model | Fail | 2 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: a render of N layers whose end-of-tile program stores one layer |
| model | Fail | 2 | apple/agx@N: the renderer: the texture at X: a solid tile (N, N) of level N, layer N whose N colours differ, which the model does not decode (GD6) |
| model | Fail | 1 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: main offset X: store: the format rgb10a2 converts, which only i8, i16 and i32 do not |

The `api.copy_and_blit` and `api.image_clearing` groups one level deeper:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| api.copy_and_blit.copy_commands2 | 1939 | 368 | 151 | 1420 |
| api.copy_and_blit.copy_memory_indirect | 3 | 0 | 0 | 3 |
| api.copy_and_blit.core | 9374 | 1625 | 1160 | 6589 |
| api.copy_and_blit.dedicated_allocation | 1568 | 381 | 152 | 1035 |
| api.copy_and_blit.dynamic_state | 1 | 0 | 0 | 1 |
| api.copy_and_blit.multiplanar_xfer | 110 | 0 | 0 | 110 |
| api.copy_and_blit.reinterpret | 1 | 1 | 0 | 0 |
| api.copy_and_blit.sparse | 2 | 2 | 0 | 0 |
| api.image_clearing.core | 1119 | 208 | 222 | 689 |
| api.image_clearing.dedicated_allocation | 1119 | 176 | 248 | 695 |

The 407 failures with no line of vmlab-hv, by group and the message of
deqp-vk:

| Group | Message | Cases |
|---|---|---|
| api.image_clearing.dedicated_allocation.clear_color_image | Color value mismatch | 198 |
| api.image_clearing.core.clear_color_image | Color value mismatch | 175 |
| api.copy_and_blit.*.image_to_image | CopiesAndBlitting test | 21 |
| api.image_clearing.*.clear_depth_stencil_image | Stencil value mismatch | 8 |
| api.image_clearing.*.clear_depth_stencil_image | Depth value mismatch | 4 |
| api.external.memory.opaque_fd | Failed to create socket pair | 1 |

`clear_color_image` fails in each of its kinds with no line of the model
(of the optimal cases: `single_layer` 127 Fail and 78 Pass,
`multiple_layers` 102 and 43, `remaining_array_layers` 89 and 41,
`remaining_array_layers_twostep` 52 and 16; of the linear ones
`single_layer` 36 Fail and 6 Pass, the rest NotSupported), and in 1D, 2D
and 3D. So it is a wrong result, not a refusal.

## `pipeline.monolithic` (the first 403 cases of the sample)

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| pipeline.monolithic.attachment_feedback_loop_layout.misc | 1 | 1 | 0 | 0 |
| pipeline.monolithic.attachment_feedback_loop_layout.sampler | 119 | 7 | 4 | 108 |
| pipeline.monolithic.bind_buffers_2.maintenance5 | 2 | 2 | 0 | 0 |
| pipeline.monolithic.bind_buffers_2.separate | 1 | 1 | 0 | 0 |
| pipeline.monolithic.bind_buffers_2.single | 1 | 1 | 0 | 0 |
| pipeline.monolithic.bind_point.compute_raytracing | 22 | 0 | 0 | 22 |
| pipeline.monolithic.bind_point.graphics_compute | 22 | 22 | 0 | 0 |
| pipeline.monolithic.bind_point.graphics_raytracing | 21 | 0 | 0 | 21 |
| pipeline.monolithic.blend.clamp | 1 | 1 | 0 | 0 |
| pipeline.monolithic.blend.dual_source | 213 | 104 | 60 | 49 |
| **all** | 403 | 139 | 64 | 200 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 19 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: main offset X: store: the format rgb10a2 converts, which only i8, i16 and i32 do not |
| model | Fail | 18 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: true }, which the renderer gives no host colour attachment |
| model | Fail | 9 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: render target N: channels X, type N, swizzle [N, N, N, N]: a swizzle the renderer does not store |
| model | Fail | 8 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: false }, which the renderer gives no host colour attachment |
| model | Fail | 3 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X writes the stencil reference, which GZ9b does not draw |
| model | Fail | 2 | apple/agx@N: the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: true }, which the renderer gives no host colour attachment |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X writes the stencil reference, which GZ9b does not draw |
| model | Fail | 1 | apple/agx@N: the renderer: the kernel of the launch at X: main offset X: store: the format rgb10a2 converts, which only i8, i16 and i32 do not |
| model | Fail | 1 | apple/agx@N: the renderer: render target N: Format { channels: N, kind: N, srgb: false, bgra: false }, which the renderer gives no host colour attachment |
| model | Fail | 1 | apple/agx@N: the renderer: render target N: channels X, type N, swizzle [N, N, N, N]: a swizzle the renderer does not store |
| model | Fail | 1 | (no line of vmlab-hv) |

## The causes for the leader to card

By first line of vmlab-hv, both groups together, each with and without
the `channel error` prefix:

- **C1. A view of some levels of an image in a kernel** ("the kernel of
  the launch at X, texture N: a view of levels N to N of an image of N"):
  775 of `api`, mostly `copy_and_blit` (hk's meta copy kernels).
- **C2. A colour clear that gives the wrong values with no line**: 373
  `clear_color_image` cases of `api` plus 12 depth and stencil clears
  (above).
- **C3. A format conversion of `rgb10a2` in a kernel** ("load: the format
  rgb10a2 converts, which only i8, i16 and i32 do not"): 429 of `api` on
  loads, 14 of `api` and 20 of `pipeline` on stores.
- **C4. A render target with no host colour attachment** ("Format {
  channels: N, kind: N, ... }, which the renderer gives no host colour
  attachment"): 179 of `api` and 29 of `pipeline`.
- **C5. A render target swizzle the renderer does not store**: 82 of `api`
  and 10 of `pipeline`.
- **C6. Smaller ones**: a linear layered render target (40, `api`), a
  fragment shader that writes the stencil reference (4, `pipeline`, GZ9b's
  refusal), a render of several layers whose end-of-tile program stores
  one layer (6), a solid tile of different colours (GD6, 2), 21
  `image_to_image` copies of `api` wrong with no line, and one case of
  `pipeline.monolithic` that failed with no line.

## Commands

On helios, as vmlab, from a checkout of the branch:

```
GZ28_DIR=/home/vmlab/src/stc/b2071 hv/docs/plans/phase-asahi/measure/gz28/run.sh assets
GZ28_DIR=/home/vmlab/src/stc/b2071 hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 500 20
GZ28_DIR=/home/vmlab/src/stc/b2071 hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 8060 500 20
```

`<from>` counts the cases of the list before the sample; the next slice of
`pipeline.monolithic` starts at 8,060. `b2071-run.sh` on helios runs the
slices one after the other and resumes a slice that the timeout cut after
its last recorded case.

## GZ31k: user clip distances, and the rasterization state behind the failures with no line (card #2100)

Codes `M1` to `M9` belong to this section. No Apple file is in the repo or
in CI (C2). Asahi and Mesa sources were read for facts only (D3), at
`mesa-26.1` (`src/asahi/lib/agx_nir_lower_uvs.c`, `agx_uvs.h`,
`agx_helpers.h`, `src/asahi/vulkan/hk_cmd_draw.c`,
`hk_physical_device.c`, `src/asahi/compiler/agx_nir_lower_cull_distance.c`).
The card is on lavapipe only: every case below ran in the lavapipe
container (MD15), none on the host GPU.

- **M1. User clip distances (13 of the 14 `clipping` failures).** Mesa
  puts the clip distances last in the UVS (`enum uvs_group`: position,
  varyings, point size, layer and viewport, clip distances), one index a
  plane, and names planes 0 to the count less one in the Output Select
  (`clip_distance_plane_N = sizes[UVS_CLIP_DIST] > N`). The renderer now
  reads the count from the Output Select (`draw::clip_planes`; a set of
  planes that is not 0 to n less one is refused by name, as where its
  distances sit is not known), places the layer word and the point size
  before them, and gives the translation the first index and the count
  (`Bindings::uvs_clip`). The vertex module writes each to its element of
  the host's `ClipDistance` (capability `ClipDistance`, each 0 until the
  program writes it, also through a `st_var` whose index is in a
  register). A draw needs `shaderClipDistance` and as many
  `maxClipDistances`, refused by name otherwise. Cull distances need
  nothing more: Mesa's Vulkan driver lowers them to varyings and a
  discard in the fragment prolog (`agx_nir_lower_cull_distance`), which
  the model already runs, and the `clip_cull_distance` cases pass.
- **M2. `clip_volume.depth_clip.triangle_list_with_adjacency`: the depth
  clip and the depth clamp of the `Cull` word.** The case draws across the
  near and far planes with `depthClipEnable` false and depth clamp off.
  Mesa's Vulkan driver writes `Depth clip` from `depthClipEnable` and
  `Depth clamp` as its opposite; the renderer ignored both and the host
  always clipped. Now `draw::raster` reads them and the host pipeline takes
  `depthClampEnable` and, where the two are not opposites,
  `VK_EXT_depth_clip_enable`'s `depthClipEnable`. A word of neither, which
  no driver writes, clips. The host clamps to the viewport's depth range,
  as Mesa's Vulkan driver gives the scissor's `Min Z` and `Max Z` of a
  draw that clamps.
- **M3. `rasterization.culling.back_triangles_reverse_point` and
  `front_triangles_line`: the polygon mode.** The `Polygon mode` of the
  front `Fragment face` word is `VkPolygonMode` (`translate_polygon_mode`);
  the host pipeline was always `FILL`. It now takes the draw's mode for a
  draw of triangles (`fillModeNonSolid`, refused by name without it), in
  the pipeline's key.
- **M4. `rasterization.primitives.no_stipple.bresenham_lines_with_adjacency_wide`:
  the line width and Bresenham lines.** The `Line width` of that word is a
  4:4 fixed point width less one sixteenth (`agx_pack_line_width`); the
  host drew every line one pixel wide. It is now dynamic state of every
  draw (`wideLines`, at most the host's widest). With the width alone the
  case still failed: the host drew wide lines as rectangles. Mesa's Vulkan
  driver sets the `Cull` word's `Primitive MSAA` for the lines of
  `VK_LINE_RASTERIZATION_MODE_BRESENHAM` alone, so a draw of lines with
  that bit is drawn with `VK_EXT_line_rasterization`'s Bresenham mode.
- **M5. Tests.** In the translator (`vertex_tests.rs`):
  `st_var_of_a_clip_distance_writes_its_plane_of_clip_distance`,
  `st_var_with_its_index_in_a_register_writes_the_clip_distance_of_that_index`,
  through the SPIR-V interpreter, which now reports `ClipDistance`. In
  the renderer (`draw_bindings_tests.rs`):
  `the_clip_planes_of_an_output_select_are_0_to_a_count`,
  `the_fragment_face_names_the_polygon_mode_and_the_line_width`,
  `the_cull_word_names_the_depth_clip_and_the_depth_clamp`,
  `primitive_msaa_names_the_bresenham_lines_of_a_draw_of_lines`. Against
  the host (`render_tests.rs`, on lavapipe in the container, MD15):
  `a_user_clip_distance_clips_the_triangle_where_it_is_negative`,
  `a_draw_in_the_polygon_mode_line_draws_the_edges_of_its_triangles` and
  `a_draw_that_clamps_its_depth_draws_what_a_depth_clip_removes`. The
  merge bar has no host GPU, so the last three run there only as far as
  they find no device.
- **M6. Where.** On helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2100`, lavapipe (Mesa 26.3.1, llvmpipe) in its
  container, by `measure/gz28/run.sh` with `GZ28_LAVAPIPE=1`. The assets
  were copied from `b2087/assets` once card #2087 had built them. No Xid
  and no lost device. The lines are in `measure/gz31k/` (the `@R`, `@T`
  and `@H` lines, the `@H` lines at the level INFO that are not channel
  errors left out, as GZ31 did).
- **M7. The cases of the causes, before and after.** The 16 cases of
  GZ31f's `clipping` sample and its 3 failing `rasterization` cases, at
  `next` (`caf8ab87f`) and on the card's code (`1a692f663`; the later
  commits change tests only):

| Run | Code | Cases | Pass | Fail | Case time |
|---|---|---|---|---|---|
| `clipping`, before | `caf8ab87f` | 16 | 2 | 14 | 23.7 s |
| `clipping`, after | `1a692f663` | 16 | 16 | 0 | 27.4 s |
| the 3 of `rasterization`, before | `caf8ab87f` | 3 | 0 | 3 | 6.5 s |
| the 3 of `rasterization`, after | `1a692f663` | 3 | 3 | 0 | 5.2 s |

Before, the failures are the ones GZ31f found on RADV, on lavapipe too:
13 with the line of M1 (here each also as a channel error) and the four
with no line of vmlab-hv. The commit `0d406a8e2` (M1 to M3, before M4) passed
the 16 and two of the three, and failed `bresenham_lines_with_adjacency_wide`
with no line, which M4's Bresenham mode then fixed.

- **M8. The regression rerun.** The changes reach every draw's pipeline
  (its polygon mode, depth clip and clamp, line width and line mode), so
  the cases of GZ31f's samples that were not NotSupported ran again on
  the card's code: all of `rasterization` (158, of which GZ31f passed 155
  on RADV) and of `pipeline.monolithic` at one in 200 (648 of 1,491).

| Group | Cases | Pass | Fail | Case time |
|---|---|---|---|---|
| rasterization | 158 | 158 | 0 | 173.0 s |
| pipeline.monolithic (one in 200) | 648 | 608 | 40 | 3,197.7 s |

No case of `rasterization` fails. Of `pipeline.monolithic`, against
GZ31f on RADV: 593 pass on both, 19 fail on both (on the lines of C6
and the other causes GZ31f lists: converting vertex formats, sample
locations, a compressed stencil buffer, and one multisample case with no
line, as in GZ31f), and 15 that failed in GZ31f pass now. Those are of
the formats and masks of GZ31i's write mask and its
`A2B10G10R10_SINT` upload (#2093, merged after GZ31f's code), most
likely fixed there, none of them a case of clip, polygon, line or depth
state. The 21 that passed in GZ31f and fail here are lavapipe's
refusals by name, none of this card: 17 of `R8_SRGB` and `R8G8_SRGB`,
which llvmpipe neither samples nor renders to, and 4 render passes of 2
samples, which it does not give every colour framebuffer. The slowest
case took 21.6 s.

- **M9. Commands.**

```
GZ28_DIR=/home/vmlab/src/stc/b2100 GZ28_LAVAPIPE=1 GZ28_CASES=/home/vmlab/src/stc/b2100/b2100-clipping.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh clipping 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2100 GZ28_LAVAPIPE=1 GZ28_CASES=/home/vmlab/src/stc/b2100/b2100-rasterization.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh rasterization 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2100 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=7200 hv/docs/plans/phase-asahi/measure/gz28/run.sh clipping 0 100000 20
GZ28_DIR=/home/vmlab/src/stc/b2100 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=7200 GZ28_CASES=/home/vmlab/src/stc/b2100/b2100-rast-all.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh rasterization 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2100 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=7200 GZ28_CASES=/home/vmlab/src/stc/b2100/b2100-pm.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 0 1000000 1
```

`b2100-clipping.txt` names the 16 cases of `measure/gz31/gz31f-clipping.txt.gz`,
`b2100-rasterization.txt` its 3 failing cases of
`gz31f-rasterization.txt.gz`, `b2100-rast-all.txt` the 158 cases of that
file and `b2100-pm.txt` the 648 of `gz31f-pipeline.monolithic.txt.gz`,
each whose result is not NotSupported. The host tests ran by the helper
`b2100-devlvp.sh` on helios (the lavapipe container of `b2085-lvp.sh`).

## GZ31l: the render target formats and swizzles, a solid stencil tile, and the stencil reference (card #2101)

Codes `L1` to `L7` belong to this section. No Apple file is in the repo or
in CI (C2). The card ran on lavapipe only, in the container of MD15: no
host GPU and no lock.

- **L1. No render target format or swizzle is left.** GZ31f ran on
  `fad0b2fa4`, before GZ31d (#2084) and GZ31e (#2085) were merged. Its 11
  cases of K3 and K5 (the card counted 12 and 2) are of three formats and
  two swizzles, all of them GZ31d's: `R5G5B5A1` with blue in the low bits
  (channels 14, `bgra` true: `a1r5g5b5_unorm_pack16`, 6 cases), `R4G4B4A4`
  in both orders (channels 12: `a4b4g4r4` and `a4r4g4b4`, 3 cases), and
  the alpha-first swizzles `[3, 0, 1, 2]` and `[3, 2, 1, 0]` of the 4-bit
  channels (`b4g4r4a4`, `r4g4b4a4`, 2 cases). Nothing was added for them.
- **L2. A solid tile of a compressed depth or stencil buffer is decoded.**
  The load of a compressed depth or stencil buffer refused a tile whose
  metadata is solid (`zs::check_plain`). It is the fast clear of Mesa's
  driver, as on a render target: the value eight times at the start of
  the tile. `zs::load_meta` (in place of `check_plain`) gives the buffer,
  as a target, the decode of a render target's solid tiles
  (`Target::load_meta`), so each value of the tile, each sample of a
  multisampled buffer, is the tile's value. A tile neither plain nor solid
  is still read as plain (F10), and copies that differ are refused by
  name. This also decodes a solid tile of a compressed depth buffer (the
  other K7 line of the same group).
- **L3. Tests.** `zs.rs`:
  `a_solid_tile_of_a_compressed_stencil_buffer_is_its_value` (a corner
  tile cut by the edge, and copies that differ),
  `a_solid_tile_of_a_4_sample_stencil_or_a_depth_buffer_is_its_value`,
  and `metadata_marked_uncompressed_or_zero_is_plain_and_another_mode_undefined`
  in place of the test of `check_plain`. `render_tests.rs`:
  `a_compressed_depth_buffer_is_stored_marked_uncompressed_and_a_solid_tile_is_decoded`
  renders a job that loads a compressed depth buffer with one solid tile
  of 0.75 and checks that every pixel of that tile stores 0.75 and every
  other pixel its value.
- **L4. The stencil reference.** GZ31e's draw of a fragment shader that
  writes the stencil reference (`VK_EXT_shader_stencil_export`) is the fix
  of the K7 line: the three cases with it no longer name it, and in
  `random_111` deqp-vk verifies the depth and the stencil attachment.
  Nothing was added for it.

**The rerun.** The 14 cases of `measure/gz31l/cases.txt` (every case of
`gz31f-pipeline.monolithic.txt.gz` with a line of K3, K5, the solid
stencil tile or the stencil reference), on helios on 2026-12-12, in
`/home/vmlab/src/stc/b2101` (assets copied from `b2087/assets`), on
`3afad4e2b`, on lavapipe (Mesa 26.3.1, `vulkan-swrast 1:26.3.1-3`) in its
container, one run of 193 s, 90 s of it in the cases. The lines are in
`measure/gz31l/lavapipe-pipeline.monolithic.txt.gz`.

| Cause | Cases | Pass | Fail |
|---|---|---|---|
| K3 render target format | 9 | 9 | 0 |
| K5 swizzle | 2 | 2 | 0 |
| solid stencil tile and stencil reference (`ds_resolve_sample_zero`) | 1 | 1 | 0 |
| stencil reference (`random_111`) | 1 | 0 | 1 |
| solid depth tile and stencil reference (`random_191`) | 1 | 0 | 1 |
| **all** | 14 | 12 | 2 |

What is left:

- **L5. `random_111`**
  (`multisample.misc.dynamic_rendering.multi_renderpass...random_111`)
  fails with no line of vmlab-hv: "Verification failed for color
  attachment 3 for 4503 pixel(s)", the `r16g16b16a16_sint` attachment;
  colour attachments 1 and 2, the depth and the stencil pass. A new cause,
  not looked into.
- **L6. `random_191`** is refused by lavapipe: "a render pass of 2
  samples, which llvmpipe ... does not give every colour framebuffer
  (GZ26b2c)", as GZ31d's E4. Before it, four textures fail on "a solid
  tile (0, 0) of level 0, layer 0 of a multisampled image": a compressed
  multisampled image sampled with a solid tile, which
  `Miptree::resolve_compression` refuses. A cause of its own, for the
  leader to card. Its depth tile no longer fails.
- **L7. The tests of `apple::agx` on lavapipe** (`measure/gz6/run.sh`'s
  lavapipe half, without its RADV run, by `b2101-gz6.sh` on helios), on
  `146f46cec`: 425 passed, 0 failed, 1 ignored, the new tests among them.

```
GZ28_DIR=/home/vmlab/src/stc/b2101 GZ28_LAVAPIPE=1 GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz31l/cases.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 0
```

## GZ31m: an integer attachment of a partial write mask (L5), and a solid tile of a multisampled texture (L6, card #2106)

Codes `N1` to `N6` belong to this section. No Apple file is in the repo or
in CI (C2). The card ran on lavapipe only, in the container of MD15: no
host GPU and no lock.

- **N1. The cause of L5.** In `random_111` the `r16g16b16a16_sint`
  attachment is written one channel per pass, red, green, then blue,
  through the colour write mask of each pass (blending off), and it moves
  between render targets 2, 3 and 1. Mesa's fragment program stores the
  channel with a masked `st_tile`, and since GZ31i the output takes the
  store's components, so the host pipeline's `colorWriteMask` is that one
  channel. Probes of one pixel showed the first pass correct, the second
  pass loading the target correctly, and the store after it holding green
  with red, blue and alpha zero. A pipeline whose mask for the target was
  empty still wrote it at attachment 3, while the mask was kept at
  attachment 2: lavapipe wrote every component of the `R16G16B16A16_SINT`
  attachment whose write mask was partial at attachment indices 1 and 3.
  This is what was seen, and llvmpipe's source was not traced to the
  line. The deqp image of the attachment then had only the last pass's
  channel, so all 4,503 pixels (79 by 57) failed.
- **N2. The fix of L5.** The model no longer depends on the host's
  partial write mask for an integer target. `Bindings::target_components`
  gives the translator the component count of each render target's format
  (`draw.rs`). When the `st_tile`s of a fragment program write only some
  of the components of a `Uint` or `Sint` target, the output starts at the
  target's value: it is read as an input attachment, as `tile_prologue`
  reads a tile the program loads (`frag.rs`, the new `load_tile`).
  The output then holds every component and its mask is all four, so the
  host attachment takes the whole value. A float target, a store of every
  component and a target with no known format are as before.
- **N3. The fix of L6.** `Miptree::resolve_compression` decodes a solid
  tile of a multisampled compressed image as GZ28a does for one sample.
  A tile is 16 by 16 samples, which is 8 by 8 pixels of 4 samples and 16
  by 8 of 2. Mesa's `libagx_fast_clear` writes the colour into every
  sample of the tile's first 8 pixels, so each sample of each pixel of the
  tile becomes that colour. Copies that differ are refused by name.
- **N4. Tests.** `translate::frag::tests::a_partial_store_into_an_integer_target_loads_the_target_and_writes_all`
  checks five cases. A partial store into an integer target of 4, 3 or
  2 components reads one input attachment and writes all four. A target
  of unknown format keeps the store's mask, and so do a full store and a
  float target. `texture_tests::a_solid_tile_of_a_multisampled_texture_is_its_colour_in_every_sample`
  covers 4 and 2 samples on a 40 by 20 image. It uses an inner solid tile
  and a tile cut by the edge, checks every sample of every pixel, and
  checks the refusal of copies that differ. The tests of `apple::agx` on
  lavapipe (`b2106-devlvp.sh apple::agx`, as `measure/gz6/run.sh`'s
  lavapipe half) on `b8d516fe4`: 434 passed, 0 failed, 1 ignored.

**The rerun.** Before: on `3ca507aa6` (the `next` the card started from).
After: on `b8d516fe4`. Both ran on helios on 2026-12-12, in
`/home/vmlab/src/stc/b2106` (assets copied from `b2087/assets`), on
lavapipe (Mesa 26.3.1, `vulkan-swrast 1:26.3.1-3`) in its container. The
cases are the two of the card, and the 20 cases of the same format set
(`r8g8b8a8_unorm_r16g16b16a16_sfloat_r16g16b16a16_sint_d32_sfloat_s8_uint`)
in both groups, `multi_renderpass` and `dynamic_rendering.multi_renderpass`
(`measure/gz31m/cases.txt`). The lines are in
`measure/gz31m/lavapipe-before-pipeline.monolithic.txt.gz` and
`measure/gz31m/lavapipe-pipeline.monolithic.txt.gz`. The after runs took
113 s for the two cases and 204 s for the 20.

| Cases | Before: pass | Before: fail | After: pass | After: fail |
|---|---|---|---|---|
| `random_111` (dynamic rendering, L5) | 0 | 1 | 1 | 0 |
| the 20 of the format set (both `random_111` among them) | 2 | 18 | 20 | 0 |
| `random_191` (L6) | 0 | 1 | 0 | 1 |

Before, 16 of the 18 failed on colour attachment 3 and `random_79` (both
groups) failed on attachments 1 and 2. Every one is the integer
attachment of a pass with a partial mask.

What is left:

- **N5. `random_191`** is still refused by lavapipe, as before (GZ31l's
  L6). The solid tile line ("a solid tile (0, 0) of level 0, layer 0 of a
  multisampled image") is gone. Its four textures now stop at the host:
  "a texture of `R32_SFLOAT` (and `R8G8B8A8_UNORM`, `R16G16B16A16_SINT`,
  `R16G16B16A16_SFLOAT`) of 2 samples, which llvmpipe ... has no host
  image of", beside the 2-sample render pass of GZ26b2c. Both are limits
  of llvmpipe. The case needs a GPU that has 2-sample images, and this
  card did not use one.
- **N6. The fix is in the model for every driver.** A program with a
  partial store into an integer target now reads the target as an input
  attachment. This costs a read where the host honours the mask. Nothing
  was measured on a GPU: this card did not use the host GPU.

```
GZ28_DIR=/home/vmlab/src/stc/b2106 GZ28_LAVAPIPE=1 GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz31m/cases.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 0
```

## GZ31j: normalised vertex loads and a vertex shader's image load (K1 and K7's `smpi`, card #2099)

Codes `J1` to `J4` are new and belong to this section. No Apple file is
in the repo or in CI (C2).

- **J1. The normalised formats of a `load`.** `TexelFormat::isa_norm`
  (`texel.rs`) gives `u8norm`, `s8norm`, `u16norm` and `s16norm` as the
  format of one component: an element of 1 or 2 bytes whose one channel
  is a unorm or snorm of 8 or 16 bits. A `load` (`vertex.rs`) reads each
  component of the mask from the next element, as it does for `i8` and
  `i16`, and converts it with the conversion images by address already
  had (`decode_texel`): a unorm channel over its largest value, a snorm
  channel over its largest positive value and at least -1, Vulkan's
  rules. A 16-bit register takes the half float, as for the packed
  formats of GZ28r and GZ31c. `f16` and the other formats that convert
  are still refused by name. Test:
  `a_load_of_a_normalised_format_converts_each_element`
  (`vertex_tests.rs`), the four formats over four vertices with the
  largest, smallest, middle and most negative values, against
  Vulkan's conversions written out in the test, the translated module
  and the model (`TexelFormat::decode`).
- **J2. A vertex shader's storage image load.** The vertex shader of
  `memory.pipeline_barrier.all.8192_vertex_buffer_stride_4` loads a
  storage image through a state slot (an `smpi` marked `rw`). As GZ28e
  did for a fragment shader, the draw now names each storage image of a
  vertex shader's state slots by address (`draw::storage_images`, the
  former `fragment_storage_images`), and the translation reads the texel
  from guest memory (`sample.rs`, and `texel.rs`, whose read by address
  refused every stage but a kernel and a fragment program). A vertex
  shader's `imgw` stays refused by name. Test:
  `a_vertex_shader_loads_a_storage_image_by_address` (`spill_tests.rs`),
  the refusal without the image by address and each vertex's texel with
  it.
- **J3. The assets.** Copied from `b2087/assets`, which card #2087 built
  with `run.sh assets` on 2026-12-12.
- **J4. The rerun.** The 15 cases of the two causes in GZ31f (14 of K1 in
  `pipeline.monolithic.vertex_input`, the `smpi` case of K7 in `memory`)
  were rerun on helios on 2026-12-12 in the work folder
  `/home/vmlab/src/stc/b2099`, on lavapipe in the archlinux container
  (`GZ28_LAVAPIPE=1`, Mesa 26.3.1, MD15), at `452a61824`. No host GPU and
  no lock. All 15 pass. No case logs a line of vmlab-hv at the level WARN.
  84.6 s of case time, the slowest case 7.7 s. The lines are in
  `measure/gz31/gz31j-pipeline.monolithic.txt.gz` and
  `measure/gz31/gz31j-memory.txt.gz`.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| memory.pipeline_barrier | 1 | 1 | 0 |
| pipeline.monolithic.vertex_input | 14 | 14 | 0 |
| **all** | 15 | 15 | 0 |

```
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 14 names> measure/gz28/run.sh pipeline.monolithic
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 1 name> measure/gz28/run.sh memory
python3 measure/gz28/table.py measure/gz31/gz31j-pipeline.monolithic.txt.gz 3
```

## GZ31i: a sampled `A2B10G10R10_SINT`, a masked tile store, and E1 of GZ31d (card #2093)

Codes `F1` to `F4` belong to this section.

- **F1. `A2B10G10R10_SINT_PACK32` is widened at upload.** RADV
  (RAPHAEL_MENDOCINO) has no `SAMPLED_IMAGE` for that format, so the six
  `blit_image` cases of GZ31c's table that read it were refused ("samples
  no image of A2B10G10R10_SINT_PACK32"). A texture of one sample of that
  format is now uploaded as `R16G16B16A16_SINT`, each channel
  sign-extended from its 10 or 2 bits on the host CPU
  (`sampling::Decoded::Rgb10a2Sint`, `widen_rgb10a2_sint`), as GH6 does
  for ETC2 and GH15 for ASTC. The values a shader reads are the same, and
  a custom border is still packed in the guest's channels. Not
  conditional on the device: no format query, and the refusals stay
  before the device opens (GD8). A storage image keeps its raw format
  (`host_format` is unchanged), as it is written back word for word, and a
  multisampled texture too, as the pass that fills it renders its raw
  format. Test: `a_sampled_a2b10g10r10_sint_texture_is_widened_to_r16g16b16a16_sint`
  (`sampling_tests.rs`).
- **F2. E2 of GZ31d was a `st_tile` with a partial mask.** The images of
  the case (`VMLAB_HV_TEST_APPLE_GZ28_IMAGES`) differ only where the
  quad of the second state is drawn: red and alpha are 0 where the
  reference keeps the clear colour's (result `00ff0000`, reference
  `63ff00ff`). That quad's colour write mask is G and B, and its colour
  is `src * SRC1_ALPHA - dst * ZERO`, so the blend reads nothing of the
  destination. Mesa's compiler then stores G and B alone with a `st_tile`
  of mask `yz`, and loads no tile, as the tile of `a1r5g5b5` masks natively
  (`agx_tilebuffer_supports_mask`, read for facts under D3). The
  translator started the colour output at 0 and the host attachment's
  write mask was all of RGBA, so the components outside the mask were
  written as 0. The other dual-source cases load the tile (their factors
  read the destination) or store every channel, which is why only this
  one failed.
- **F3. The fix.** Each colour output of a translated fragment program
  records the components it writes (`translate::Output::mask`): the
  union of its `st_tile` masks, or all four when the program reads the
  tile, whose output then holds all of it. The draw's pipeline gives each
  render target that write mask (`vulkan::write_mask`, from
  `draw::Shader::writes`), so a component outside it keeps what the
  attachment held, as the tile does. A target the shader does not name
  takes every component, as before. Tests:
  `an_output_writes_the_components_of_its_stores_or_all_when_it_reads_the_tile`
  (`frag_tests.rs`) and
  `a_render_target_takes_only_the_components_its_shader_writes`
  (`target_tests.rs`).
- **F4. The rerun.** On helios in `/home/vmlab/src/stc/b2093` (assets
  copied from `b2086/assets`), RADV `renderD129` under
  `win3d-gpu-AMD1.lock`, lavapipe (Mesa 26.3.1) in its container. No Xid
  and no lost device. The lines are in `measure/gz31i/`.

| Run | Code | Cases | Pass | Fail |
|---|---|---|---|---|
| RADV, `api` | `08b9d0557` | 12 | 12 | 0 |
| lavapipe, `api` | `08b9d0557` | 12 | 9 | 3 |
| RADV, `pipeline.monolithic` | `08b9d0557` | 203 | 199 | 4 |
| lavapipe, `pipeline.monolithic` | `08b9d0557` | 203 | 199 | 4 |

The 12 of `api` are the six blits of E1 of GZ31d (no line of C3 now) and
the six of F1. All pass on RADV. On lavapipe the three of them that blit
into `E5B9G9R9_UFLOAT_PACK32` are E3 of GZ31d, refused by name. The 12
passed on RADV at `b001e32a4` too, before F3.

The 203 of `pipeline.monolithic` are every case of GZ31's 403 that was
not NotSupported, E2 among them, so that the change of every draw's write
mask is checked against the cases that passed before: the 139 that
passed in GZ31 pass, E2 passes on both devices, and all 165 of `blend`
pass. The four that fail are four `attachment_feedback_loop_layout`
stencil cases that failed in GZ31 too, on GZ9b's refusal of a fragment
shader that writes the stencil reference (C6). Case time on RADV 958.9 s,
the slowest case 8.1 s.

```
GZ28_DIR=/home/vmlab/src/stc/b2093 GZ28_NAMES=/home/vmlab/src/stc/b2093/api.names hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0
GZ28_DIR=/home/vmlab/src/stc/b2093 GZ28_NAMES=/home/vmlab/src/stc/b2093/pipeline.names hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 0
```

and the same with `GZ28_LAVAPIPE=1`. `api.names` holds the six cases of
`measure/gz31d/api.txt.gz` with C3's line and the six of
`measure/gz31/gz31c-api.txt.gz` with F1's refusal; `pipeline.names` the
cases of `measure/gz31/pipeline.monolithic.txt.gz` whose result is not
NotSupported.

## GZ31d: C4 and C5 fixed, and their cases rerun (card #2084)

Codes `E1` to `E4` belong to this section.

**What changed** (`vmlab-hv-devices`, `apple/agx`):

- **C4.** Every renderable format of a render target has a host colour
  attachment now (`vulkan::host_format`). The formats GZ31 found without
  one were three, in 214 cases: `R9G9B9E5` float (channels 39, 83
  cases), `R5G5B5A1` (channels 14) in both orders, and `R4G4B4A4`
  (channels 12) in both orders. Each takes the host format of its bits,
  channel 0 in the low bits: `E5B9G9R9_UFLOAT_PACK32`, `A1R5G5B5_UNORM_PACK16`,
  `A4B4G4R4_UNORM_PACK16` and `A4R4G4B4_UNORM_PACK16`. `R5G5B5A1` with red
  in the low bits (Vulkan's `A1B5G5R5`, not in Vulkan 1.3) is the host's
  `A1R5G5B5` with red and blue swapped at load and at store
  (`Format::swap_host`, in `Target::load`, `Target::store` and the solid
  tiles of `Target::load_meta`). Whether the device renders to the host
  format is asked at each job (`colour_attachments`): where it does not,
  the job is refused by name.
- **C5.** The swizzles were `[3, 0, 1, 2]` and `[3, 2, 1, 0]` on the 4-bit
  channels, 94 cases: Vulkan's `B4G4R4A4` and `R4G4B4A4`, alpha in the low
  bits, whose PBE names alpha in memory channel 0 (the PBE's swizzle is the
  component of each memory channel, GZ28n L5). They are formats of their
  own (`Format::alpha_first`), whose host formats are
  `B4G4R4A4_UNORM_PACK16` and `R4G4B4A4_UNORM_PACK16`. Other orders, and
  alpha first on channels of another width, are still refused by name.
- **Tests** (`target_tests.rs`):
  `every_renderable_format_has_a_host_colour_attachment`,
  `red_in_the_low_bits_of_r5g5b5a1_is_swapped_with_blue_at_store_and_load`,
  `the_4_bit_formats_with_alpha_in_the_low_bits_are_stored`, and the two
  formats with alpha first in GZ26's proof
  `every_attachment_format_is_loaded_exactly_as_it_was_stored` (58 formats).

**The rerun.** The 308 cases with a line of C4 or C5 anywhere among their
lines of vmlab-hv, not only as the first (269 of `api`, 39 of
`pipeline.monolithic`; hence 308 and not the card's 300), by
`GZ28_NAMES`, on helios in
`/home/vmlab/src/stc/b2084` on the code at `e6e8bb1a7`, on RADV
`renderD129` (RAPHAEL_MENDOCINO) and on lavapipe (Mesa 26.3.1) in its
container. The lines are in `measure/gz31d/`, as in GZ31.

| Run | Cause | Cases | Pass | Fail |
|---|---|---|---|---|
| RADV | C4 | 214 | 209 | 5 |
| RADV | C5 | 94 | 92 | 2 |
| lavapipe | C4 | 214 | 127 | 87 |
| lavapipe | C5 | 94 | 90 | 4 |

No case of either run has a line of C4 or C5. What is left:

- **E1.** Six of `api` on RADV (four C4, two C5) are blits from
  `a2b10g10r10` or `a2r10g10b10`: each fails on C3's line ("load: the format
  rgb10a2 converts, which only i8, i16 and i32 do not"), in the kernel
  that reads the source. The same six fail so on lavapipe.
- **E2.** One case of `pipeline.monolithic` fails with no line of the
  model on both devices:
  `blend.dual_source.format.a1r5g5b5_unorm_pack16.output_variable.states.color_1ms1c_ca_add_alpha_1msa_cc_max-color_s1a_z_sub_alpha_sa_sc_add-color_da_da_max_alpha_s1a_cc_rsub-color_da_1ms1a_max_alpha_da_o_max`
  ("Image mismatch"). The other 38 dual-source cases, `a1r5g5b5` ones among
  them, pass. Not looked into.
- **E3.** Lavapipe renders to no `E5B9G9R9_UFLOAT_PACK32` (its features are
  `SAMPLED_IMAGE | BLIT_SRC | SAMPLED_IMAGE_FILTER_LINEAR | TRANSFER_SRC |
  TRANSFER_DST`), so the 80 `R9G9B9E5` cases that fail there are
  refused by name ("which llvmpipe ... does not render to"). RADV renders
  to it and they pass.
- **E4.** Lavapipe has no colour framebuffer and no image of 2 samples
  (GZ26b2c's and GZ26b2d's refusals): four `clear_color_attachment` cases
  of `sample_count_2` (two C4, two C5).

Commands, as vmlab on helios from the checkout of the branch (the assets
were copied from `b2082/assets`, as `b2071` was no longer on helios; they
are the same pinned build):

```
GZ28_DIR=/home/vmlab/src/stc/b2084 GZ28_NAMES=/home/vmlab/src/stc/b2084/api.names hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0
GZ28_DIR=/home/vmlab/src/stc/b2084 GZ28_NAMES=/home/vmlab/src/stc/b2084/pipeline.names hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 0
```

and the same with `GZ28_LAVAPIPE=1`. The name lists are the cases of
`measure/gz31/` with any line that names C4 or C5.

## GZ31a: the rerun of C1 (card #2081)

Cause. Mesa's Vulkan driver views one level of a block-compressed image
in a format of its blocks (the copy kernels' view of an ASTC, BC or ETC2
image as `r32g32b32a32_uint` or `r32g32_uint`) through
`view_denominator` of `hk_image_view.c` (`pack_texture`, read for facts
under D3): the texture's address is that level's, its sides are that
level's in blocks, `Unk mipmapped` is the image's, and its levels are 0
to 1. Every line of C1 was "levels 0 to 1 of an image of 1": sides that
give one level, a last level of 1 by 1 blocks of a mipmapped image or an
image of one level. Such a view has one level, its level 0, so the model
refused a level 1 that nothing samples.

Fix. `texture::decode_texture` reads levels 0 to 1 of sides that give one
level as levels 0 to 0; any other view past the levels of its sides is
still refused by `Texture::miptree`. This serves draws and kernels alike,
as both decode their textures there. Tests:
`a_view_of_one_level_in_a_format_of_its_blocks_is_its_level_0` and the
changed `texture_refusals` (`texture_tests.rs`), and on the host
`a_view_of_one_level_named_as_levels_0_to_1_samples_its_level`
(`render_tests.rs`), which draws the `tex2d` frame from such a
descriptor of a linear one-level image and of a GPU-tiled mipmapped image
of 1 by 1. Every pixel is the texel. That test passed on lavapipe in the
container of MD15 (llvmpipe, LLVM 23.1.5, guest RAM by udmabuf, with
`VMLAB_HV_TEST_REQUIRE_VULKAN` set).

Rerun. The 775 cases of C1 in `api` (`measure/gz31/api.txt.gz`, each case
with a C1 line, all of them Fail there), on the code at `f37badfcf`, on
RADV `renderD129` under `win3d-gpu-AMD1.lock`, `timeout 1800` per run, in
the work folder `/home/vmlab/src/stc/b2081` (assets rebuilt there,
because b2071's were gone), on 2026-12-12:

| Cases | Pass | Fail | Other |
|---|---|---|---|
| 775 (623 `core`, 80 `dedicated_allocation`, 72 `copy_commands2`) | 775 | 0 | 0 |

No case logged a warning of vmlab-hv. No device was lost and no line
names one or an Xid. The two slices took 247 s and 606 s, 350 s of it
in the cases. The lines by case are in `measure/gz31/c1-rerun.txt.gz`.

```
GZ28_DIR=/home/vmlab/src/stc/b2081 GZ28_NAMES=/home/vmlab/src/stc/b2081/c1-names.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 400 1
GZ28_DIR=/home/vmlab/src/stc/b2081 GZ28_NAMES=/home/vmlab/src/stc/b2081/c1-names.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh api 400 400 1
```

`c1-names.txt` holds the cases of `api.txt.gz` with an `@H` line that
contains "a view of levels".

## GZ31e: the smaller causes of C6 (card #2085)

The causes of C6 in the order of their counts, each fixed with a test or
named with its cause, then the 74 cases of C6 rerun. Codes `E1` to `E8`
are new and belong to this section.

- **E1. A linear layered render target** (40 `blit_image` cases into a
  linear image). Mesa's Vulkan driver gives the PBE of a view of a linear
  image whose view type is an array the extended word of a linear 2D
  array (`pack_pbe` of `hk_image_view.c`, read for facts under D3): its
  layers, less 1, and its layer stride, less 128 and in 128 bytes, with no
  acceleration buffer, also for the 2D end-of-tile store of one layer. Fix:
  `target::decode_pbe` reads that word into the view's layers and its
  `View::linear_layer_stride`, which `Target::tree` lays out. Tests:
  `a_linear_layered_target_stores_each_layer_a_layer_stride_on` and the
  form "linear, 3 layers" of
  `every_attachment_format_is_loaded_exactly_as_it_was_stored`
  (`target_tests.rs`). Rerun: 38 pass; the other 2 (`a1b5g5r5_unorm_pack16`
  targets) now stop at C4.
- **E2. `image_to_image` copies wrong with no line** (21). Each copied into
  `b10g11r11_ufloat_pack32` (20) or from it into `e5b9g9r9_ufloat_pack32`
  (1). Mesa's copy kernel (`hk_cmd_meta.c`) unpacks the source's bits as
  R11G11B10 floats and stores them through the imageblock, and deqp-vk
  checks the copy bitwise. The model wrote that image as a host storage
  image of `B10G11R11_UFLOAT_PACK32`, whose conversion on RADV does not
  give the bits back. Fix: a written R11G11B10 image of a kernel is
  reached by address (`compute.rs`), and the `rg11b10f` encode of
  `translate/texel.rs` is integer steps on the float's bits, rounded once,
  a denormal and a NaN's payload kept. Tests:
  `every_value_of_the_packed_float_round_trips_bit_for_bit`
  (`texel_tests.rs`) and `a_store_of_rg11b10f_is_exact_on_nans_denormals_and_ties`
  (`kernel_tests.rs`, the module run by the executor). Rerun: the 20 into
  R11G11B10 pass. **Not found**: the copy of `b10g11r11` into `e5b9g9r9`
  (`core.image_to_image.all_formats.color.2d_to_2d`, `optimal_general`)
  still differs, with no line; copies from other formats into `e5b9g9r9`
  pass.
- **E3. A render of several layers whose end-of-tile program stores one
  layer** (6). All six are depth or stencil clears of several layers with
  no colour attachment, so the end-of-tile program stores no target. Fix:
  `vulkan::render_layers` gives a render of no render target the layers of
  its vertex job. Test:
  `a_render_of_no_render_target_draws_the_layers_of_its_vertex_job`
  (`tilebuffer_tests.rs`). Rerun: the six now stop at the refusal named
  next, so they still fail. **Cause**: a render of several layers with a
  depth or stencil buffer, which the renderer does not draw (GZ26b2b's
  refusal); that is a feature for a card of its own.
- **E4. A fragment shader that writes the stencil reference** (4,
  `attachment_feedback_loop_layout`). The translation already gives it
  `FragStencilRefEXT` (GH5); only the draw refused it (GZ9b). Fix: the
  draw takes it, and a host without `VK_EXT_shader_stencil_export` refuses
  it by name. Test:
  `a_fragment_shader_that_writes_the_stencil_reference_replaces_with_its_value`
  (`render_tests.rs`): Mesa's `zs_emit` of the stencil (`vary.jsonl`,
  `stencil`) ahead of the uniform colour, the stencil test replacing with
  the reference; the left half takes the value the shader writes, the
  right half keeps its pattern. Rerun: 4 pass.
- **E5. A solid tile whose colours differ** (2, `d32_sfloat_s8_uint`
  33 by 128). With `GZ28_LOG` at debug, the case's first compute job held
  the copy kernels that upload both planes and then `libagx_fast_clear`
  of their tiles. The copy wrote a host storage image, the fast clear
  stored by address, and a wait writes GD4's copies back before the
  images, so the image's stale texels landed over the clear inside the
  image and the copies past its edge kept it. Fix: in `compute::run` a
  launch that stores, after a launch that wrote a storage image since the
  job's host copies were last taken, waits first and forgets them. Rerun:
  2 pass. GZ31b (#2082) found the same cause from C2 and fixed it the
  same way, a superset of this rule, on `next` first; the merge of this
  card keeps GZ31b's rule and its test
  `a_launch_that_stores_follows_the_write_back_of_the_images_before_it`
  in place of this card's.
- **E6. One `pipeline.monolithic` case with no line**
  (`blend.dual_source...r16g16b16a16_unorm...color_1ms1c_ca_add_alpha_1msa_cc_max-...`).
  deqp-vk logs a difference of 1 in red and alpha, so some pixels are
  wrong, not imprecise. **Not found**; the other dual-source cases of the
  sample pass.
- **E7.** `api.external.memory.opaque_fd...send_over_socket` (no line,
  "Failed to create socket pair") is the guest's environment, not the
  model, and was not rerun.
- **E8. The cause of E5 is also C2's.** `hk_CmdClearColorImage` is the
  same fast clear (`hk_cmd_clear.c`). The 385 cases of C2 (373
  `clear_color_image` and 12 `clear_depth_stencil_image`) were run once on
  the same code, and all 385 pass (the table at the end of this section).
  Whether a card for C2 is still needed is the leader's call.

Rerun of the 74 cases of C6 (`c6-names.txt` on helios: the cases of
`api.txt.gz` and `pipeline.monolithic.txt.gz` whose first line names one of
these causes, the 21 `image_to_image` and the one `dual_source` case with
no line), on the code at `514ade510`, on RADV `renderD129` under
`win3d-gpu-AMD1.lock`, `timeout 1800` per run, in the work folder
`/home/vmlab/src/stc/b2085` (assets copied from `b2084/assets`, because
`b2071/assets` was gone), on 2026-12-12:

| Cause | Cases | Pass | Fail | Fail by |
|---|---|---|---|---|
| E1 linear layered target | 40 | 38 | 2 | C4 (`a1b5g5r5`) |
| E2 `image_to_image` | 21 | 20 | 1 | not found |
| E3 end-of-tile of one layer | 6 | 0 | 6 | GZ26b2b's layered depth refusal |
| E4 stencil reference | 4 | 4 | 0 | |
| E5 solid tile | 2 | 2 | 0 | |
| E6 `dual_source` | 1 | 0 | 1 | not found |
| **all** | 74 | 64 | 10 | |

The tests of `apple::agx` ran on lavapipe in the container of MD15
(llvmpipe, LLVM 23.1.5, guest RAM by udmabuf, `VMLAB_HV_TEST_REQUIRE_VULKAN`
set) on `9123e5663`: 419 passed, 0 failed, 1 ignored; the stencil
reference test drew there, and the four tests skipped are those of 2
samples, which llvmpipe does not render.

The case time was 72 s for the 74 cases. No device was lost and no line
names one or an Xid. The lines by case are in `measure/gz31/c6-rerun.txt.gz`
(the `@H` lines at INFO that are not channel errors left out).

```
GZ28_PRINT=1 GZ28_DIR=/home/vmlab/src/stc/b2085 GZ28_NAMES=/home/vmlab/src/stc/b2085/c6-names.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 400 1
GZ28_PRINT=1 GZ28_DIR=/home/vmlab/src/stc/b2085 GZ28_NAMES=/home/vmlab/src/stc/b2085/c6-names.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 0 400 1
```

The run of C2's 385 cases (`c2-names.txt` on helios: the cases of
`api.txt.gz` with no line of vmlab-hv in `clear_color_image` and
`clear_depth_stencil_image`), on the same code, GPU and lock, in one run of
731 s, 339 s of it in the cases:

| Group | Cases | Pass | Fail |
|---|---|---|---|
| api.image_clearing.core | 183 | 183 | 0 |
| api.image_clearing.dedicated_allocation | 202 | 202 | 0 |
| **all** | 385 | 385 | 0 |

No line of vmlab-hv names a warning or a device lost. The lines by case
are in `measure/gz31/c2-gz31e.txt.gz`.

```
GZ28_DIR=/home/vmlab/src/stc/b2085 GZ28_NAMES=/home/vmlab/src/stc/b2085/c2-names.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 400 1
```

## GZ31b: C2 fixed (card #2082)

Measured on helios on 2026-12-12 in the work folder
`/home/vmlab/src/stc/b2082`, on RADV `renderD129` with
`measure/gz28/run.sh api 0` and `GZ28_NAMES` naming the cases. The folder
`b2071/assets` was no longer on helios and no other `deqp-vk.img` was
found there, so `run.sh assets` built the assets again in `b2082/assets`,
as D4 did. No device was lost and no line of any run names one or an Xid.

**The cause.** The test records, in one command buffer, `vkCmdFillBuffer`
of its staging buffer with zero, `vkCmdCopyBufferToImage` of it into the
image, then `vkCmdClearColorImage` (or `vkCmdClearDepthStencilImage`), then
the read back. Mesa's Vulkan driver makes each of the first three a kernel
of one compute job (`hk_cmd_clear.c`): the copy writes the image through
its PBE slot, and the clear is `libagx_fill_uint4` for a level that is not
compressed and `libagx_fast_clear` for one that is, both of which store
the packed colour by address, whatever the format. The model held the
copied image as a host storage image of the job (GZ16) and wrote it back
to guest memory at the job's wait, the bytes that differ from guest
memory: so the zeros of the copy landed over the colour of the clear, and
every case read back zero (`Color:(0, 0, 0, 0)`, or alpha 1 for a format
without alpha; depth 0, stencil 0). That is the same for each format kind
(unorm, snorm, float, int, sRGB, packed, depth and stencil), as the clear
is a fill of bytes. The cases that passed before fit: a format the host
binds no storage image of (`a1r5g5b5`, `a1b5g5r5`) is written by address
(GZ16c), which waits around the copy, and the `clamp_input` cases expect
zero.

**The fix** (`compute.rs`, `run`): before a launch that stores by address,
the job waits and forgets the host storage images it holds, so they are
written back before the stores; and a launch with a storage image after a
launch that stored waits first, as its image is read from guest memory
when it is recorded. Two launches that store, with no image between them,
still run with no wait between them. The test
`a_launch_that_stores_follows_the_write_back_of_the_images_before_it`
(`cdm_tests.rs`) records a copy into an image, the driver's
`libagx_fill_uint4` and a copy again, and holds the waits and the forget
between them.

**The rerun** (`measure/gz31b/c2-rerun.txt.gz`): the 385 cases of C2,
373 `clear_color_image` and 12 `clear_depth_stencil_image`, all **Pass**,
341 s of case time, no line of vmlab-hv but the two INFO lines of the
start.

**No regression in `api.image_clearing`** (`measure/gz31b/image_clearing.txt.gz`,
every line of vmlab-hv kept): the 2,238 cases of the GZ31 sample of the
group again, 1,944 s in one run.

| Run | Pass | Fail | NotSupported |
|---|---|---|---|
| GZ31 | 384 | 470 | 1,384 |
| GZ31b | 771 | 83 | 1,384 |

No case went from Pass to Fail. 387 went from Fail to Pass: the 385 of
C2 and 2 more. The 83 that still fail each have a line of vmlab-hv, of
causes already carded: C3 (`rgb10a2` converts) 33 on loads and 14 on
stores, C4 (no host colour attachment) 22, C5 (a swizzle the renderer
does not store) 8, C6 (a render of several layers whose end-of-tile
program stores one layer) 6.

## GZ31c: the `rgb10a2` conversion of a kernel's load and store (C3, #2083)

Codes `E1` to `E4` are new and belong to this section.

- **E1. What `rgb10a2` is.** The ISA format 8 is `R10G10B10A2_UNORM` and
  nothing else (`AIL_ISA_FORMAT_RGB10A2` of Mesa's `layout.h`, read at
  `mesa-26.1.0` for facts, D3): three 10-bit unorm channels and a 2-bit
  unorm alpha, R in the low bits. The card's assumption of uint and snorm
  forms is wrong: the ISA names none. Mesa gives `R10G10B10A2_UINT` the
  ISA format `I16` and the sint forms none (`formats.c`), and its meta
  copy takes every format of 10, 10, 10 and 2 bits, the uint and sint
  ones too, through `R10G10B10A2_UNORM` (`hk_cmd_meta.c`,
  `canonical_format_pipe` and `load_store_formatted`). A unorm channel
  converted to a float and back gives its bits again, so the copy is a
  bit copy.
- **E2. The conversion.** `TexelFormat::isa_packed` (`texel.rs`, before
  GZ28r's `packed_float`) gives `rgb10a2` as a format of four unorm
  channels, and a `load` (`vertex.rs`) and a `store` (`kernel.rs`
  `store_packed`) convert it with the conversions images by address
  already had: a load divides each channel by its largest value, a store
  clamps to 0 to 1 and rounds to the nearest even. A 16-bit register
  takes the half float. Tests:
  `a_load_of_rgb10a2_converts_its_four_unorm_channels`
  (`vertex_tests.rs`),
  `a_store_of_rgb10a2_converts_four_components_into_one_word`
  (`kernel_tests.rs`), both against the model and the translated module,
  and `rgb10a2_gives_every_word_back_through_its_floats`
  (`texel_tests.rs`). Local memory's `lload` and `lstore` still take
  `i8`, `i16` and `i32` only; no case of GZ31 failed on them.
- **E3. The assets were built again.** `b2071/assets` was no longer on
  helios, and no other copy was found. `run.sh assets` built them in
  `b2083/assets`. GitHub answered the Asahi kernel's tarball with HTTP
  429, so that tarball was copied from `b2081/assets` (the script checks
  its pinned sha256).
- **E4. The rerun.** The 463 cases whose first line of vmlab-hv was C3's
  (443 of `api`, 20 of `pipeline.monolithic`, `GZ28_NAMES`) were rerun on
  helios on 2026-12-12 in the work folder `/home/vmlab/src/stc/b2083`, on
  RADV `renderD129` under `win3d-gpu-AMD1.lock`, at `e457ec228`. 341.6 s
  of case time, the slowest case 7.3 s. No Xid and no lost device. No
  case logs C3's line now. The lines are in
  `measure/gz31/gz31c-api.txt.gz` and
  `measure/gz31/gz31c-pipeline.monolithic.txt.gz`.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| api.copy_and_blit.copy_commands2.blit_image | 17 | 16 | 1 |
| api.copy_and_blit.copy_commands2.image_to_image | 15 | 15 | 0 |
| api.copy_and_blit.core.blit_image | 117 | 106 | 11 |
| api.copy_and_blit.core.image_to_image | 219 | 219 | 0 |
| api.copy_and_blit.dedicated_allocation.blit_image | 13 | 12 | 1 |
| api.copy_and_blit.dedicated_allocation.image_to_image | 15 | 15 | 0 |
| api.image_clearing.core.clear_color_attachment | 4 | 4 | 0 |
| api.image_clearing.core.clear_color_image | 13 | 0 | 13 |
| api.image_clearing.core.partial_clear_color_attachment | 3 | 3 | 0 |
| api.image_clearing.dedicated_allocation.clear_color_attachment | 4 | 4 | 0 |
| api.image_clearing.dedicated_allocation.clear_color_image | 20 | 0 | 20 |
| api.image_clearing.dedicated_allocation.partial_clear_color_attachment | 3 | 3 | 0 |
| pipeline.monolithic.blend.dual_source | 20 | 20 | 0 |
| **all** | 463 | 417 | 46 |

The 46 that still fail are other causes of GZ31, which the cases reached
once the conversion no longer stopped them:

| Cases | Result | First line of vmlab-hv in the case | Cause |
|---|---|---|---|
| 33 | `clear_color_image`: Color value mismatch, every value 0 | (no line of vmlab-hv) | C2 |
| 6 | `blit_image`: Result image is incorrect | the renderer: AMD Ryzen N 9950X N-Core Processor (RADV RAPHAEL_MENDOCINO) samples no image of A2B10G10R10_SINT_PACK32 | new: the host device does not sample this format |
| 4 | `blit_image`: Result image is incorrect | render target N: Format { ... }, which the renderer gives no host colour attachment | C4 |
| 2 | `blit_image`: Result image is incorrect | render target N: ... a swizzle the renderer does not store | C5 |
| 1 | `blit_image`: Result image is incorrect | render target N: a linear layered target | C6 |

The 33 clears read 0 in every channel, as 207 of the 373 clears of C2
did in GZ31.

```
GZ28_DIR=<work folder> GZ28_NAMES=<the 443 names> measure/gz28/run.sh api
GZ28_DIR=<work folder> GZ28_NAMES=<the 20 names> measure/gz28/run.sh pipeline.monolithic
python3 measure/gz28/table.py measure/gz31/gz31c-api.txt.gz 4
```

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

## GZ31g: the sample, part 3 (card #2087)

Codes `L1` to `L7` and `M1` to `M6` are new and belong to this section. No
model code changed. No Apple file is in the repo or in CI (C2).

- **L1. What ran.** `image`, `synchronization` and `spirv_assembly` at one
  case in 40, as the card asks, in that order: all of the sample of
  `image` (3,395 of 135,790 cases) and of `synchronization` (1,621 of
  64,823), and the first 196 cases of the 1,541 of `spirv_assembly`
  (the list's cases 0 to 7,800 of 61,631).
- **L2. Where.** On helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2087`, on the code at `caf8ab87f` (`next` at the
  start of the card), on RADV `renderD129` with RADV's ICD alone, under
  `win3d-gpu-AMD1.lock` and `timeout 1800` per run, by
  `measure/gz28/run.sh <list> <from> 300 40`, slice after slice, by the
  helper `b2087-run.sh` on helios (`b2086-run.sh` of GZ31f). No device was
  lost and no line of any run names one or an Xid.
- **L3. The assets were built, not copied.** No `b<n>/assets` of an earlier
  card was left on helios and no `deqp-vk.img` was under `/home/vmlab`, so
  `run.sh assets` built them in `b2087/assets` (about 15 minutes, from the
  pinned sources). They stay there for the next card.
- **L4. One case of `image` was run again.** In the first slice of
  `image` the kernel line `random: crng init done` was cut into the typed
  command of
  `image.extended_usage_bit_compatibility.image_format_properties.astc_10x5_unorm_block_linear_video_encode_src_bit_khr`,
  so deqp-vk printed its usage and the case gave no result. Its rerun (by
  `GZ28_NAMES`) gave NotSupported (Format not supported), and the tables
  count the rerun. The usage text names
  `--deqp-terminate-on-device-lost`, which the helper's grep for a lost
  device matched and stopped on; the helper now leaves that line out. It
  was no lost device.
- **L5. The lines** of each group are in
  `measure/gz31/gz31g-<group>.txt.gz` (the `@R`, `@T` and `@H` lines, the
  `@H` lines at the level INFO that are not channel errors left out, as
  GZ31 did).
- **L6. `spirv_assembly` is slow at every case.** Its cases take 16.7 to
  22.4 s each, 18.03 s on average, the NotSupported ones too, where `image`
  takes 1.86 s and `synchronization` 1.30 s. As a case that the driver
  refuses does no GPU work, the time is most likely the start of deqp-vk
  in the guest for this group, not the model (not measured further). At
  that rate the sample of 1,541 cases is about 7.7 hours of the GPU, past
  the card's 300 minutes, so the run stopped at a slice's end. Left: its
  cases 7,840 to 61,600 of the list, 1,345 cases of the sample (`b2087-run.sh 40 spirv_assembly` resumes at
  7,840 from `b2087/next-spirv_assembly`).
- **L7. No case was skipped.** The two slices of `spirv_assembly` ended at
  the timeout of 1,800 s, after 98 cases each. The helper resumed the
  first after its last recorded case, and the stop file ended the run
  after the second.

### The time per case

| Group | Cases | Pass | Fail | NotSupported | Time per case | Case time | Wall time |
|---|---|---|---|---|---|---|---|
| image | 3,395 | 1,219 | 159 | 2,017 | 1.86 s | 105 min | 113 min |
| synchronization | 1,621 | 300 | 61 | 1,260 | 1.30 s | 35 min | 38 min |
| spirv_assembly (part) | 196 | 127 | 2 | 67 | 18.03 s | 59 min | 60 min |

The time per case is the host time of `@T`. The wall time is that of the
runs (each also builds and boots once) without the wait for the lock. The
slowest case of `image` was 9.9 s
(`image.host_image_copy.large_images.memory_to_image_r10x6_unorm_pack16_4096_4096`),
of `synchronization` 4.7 s
(`synchronization.op.single_queue.barrier.write_blit_image_read_image_fragment.image_128x128_r16_uint`).

### `image`

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| image.2d_array_compatible | 1 | 0 | 0 | 1 |
| image.astc_decode_mode | 4 | 0 | 0 | 4 |
| image.atomic_operations | 155 | 13 | 0 | 142 |
| image.concurrent_copy | 6 | 4 | 0 | 2 |
| image.depth_stencil_descriptor | 1 | 1 | 0 | 0 |
| image.depth_stencil_separate_access | 2 | 0 | 0 | 2 |
| image.device_scope_access | 9 | 2 | 7 | 0 |
| image.extend_operands_spirv1p4 | 2 | 1 | 1 | 0 |
| image.extended_usage_bit | 5 | 0 | 0 | 5 |
| image.extended_usage_bit_compatibility | 332 | 37 | 0 | 295 |
| image.format_reinterpret | 149 | 26 | 107 | 16 |
| image.host_image_copy | 1833 | 670 | 0 | 1163 |
| image.image_size | 2 | 2 | 0 | 0 |
| image.load_store | 86 | 27 | 33 | 26 |
| image.load_store_lod | 18 | 0 | 0 | 18 |
| image.load_store_multisample | 6 | 0 | 0 | 6 |
| image.mismatched_formats | 8 | 4 | 0 | 4 |
| image.mismatched_write_op | 11 | 9 | 2 | 0 |
| image.mutable | 253 | 248 | 5 | 0 |
| image.nontemporal_operand | 1 | 1 | 0 | 0 |
| image.qualifiers | 1 | 0 | 1 | 0 |
| image.queue_transfer | 49 | 21 | 1 | 27 |
| image.sample_texture | 1 | 1 | 0 | 0 |
| image.store | 75 | 26 | 2 | 47 |
| image.subresource_layout | 88 | 2 | 0 | 86 |
| image.swapchain_mutable | 81 | 4 | 0 | 77 |
| image.texel_view_compatible | 216 | 120 | 0 | 96 |
| **all** | 3395 | 1219 | 159 | 2017 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 70 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the image at X (slot N): two descriptors in one job name it with two layouts or formats |
| model | Fail | 43 | (no line of vmlab-hv) |
| model | Fail | 19 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the image at X (slot N): no entry at level N |
| model | Fail | 18 | apple/agx@N: the renderer: the image at X (slot N): two descriptors in one job name it with two layouts or formats |
| model | Fail | 5 | apple/agx@N: the renderer: the image at X (slot N): no entry at level N |
| model | Fail | 3 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel |

By group, each line with and without the `channel error` prefix:

| First line of vmlab-hv | Cases | Groups |
|---|---|---|
| the image at X (slot N): two descriptors in one job name it with two layouts or formats | 88 | `format_reinterpret` 73 (all but `buffer`), `load_store` 9, `device_scope_access.comp_comp` 2, `mutable` 4 |
| (no line of vmlab-hv) | 43 | `format_reinterpret` 19, `load_store` 18, `mismatched_write_op` 2, `device_scope_access`, `extend_operands_spirv1p4`, `queue_transfer`, `mutable` 1 each |
| the image at X (slot N): no entry at level N | 24 | `format_reinterpret.buffer` 15, `load_store.with_format` 6, `store.with_format` 2, `qualifiers.restrict` 1 |
| draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel | 4 | `device_scope_access.comp_draw` 4 |

The 43 failures with no line, by the message of deqp-vk:

| Group | Message | Cases |
|---|---|---|
| image.format_reinterpret | Image comparison failed | 19 |
| image.load_store | Image comparison failed | 18 |
| image.mismatched_write_op | Pixel comparison failed | 2 |
| image.device_scope_access | Image comparison failed | 1 |
| image.extend_operands_spirv1p4 | Image comparison failed | 1 |
| image.mutable | Fail | 1 |
| image.queue_transfer | Transfer queue test | 1 |

### `synchronization`

The groups three levels deep, with the 49 cases of
`synchronization.win32_keyed_mutex` (all NotSupported, one case of each of
49 subgroups) in one line:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| synchronization.basic.binary_semaphore | 1 | 1 | 0 | 0 |
| synchronization.cross_instance.dedicated | 392 | 112 | 15 | 265 |
| synchronization.cross_instance.suballocated | 391 | 110 | 15 | 266 |
| synchronization.global_priority_transition.medium | 1 | 0 | 0 | 1 |
| synchronization.global_priority_transition.preemption | 7 | 0 | 0 | 7 |
| synchronization.global_priority_transition.realtime | 1 | 0 | 0 | 1 |
| synchronization.implicit.binary_semaphore | 6 | 1 | 0 | 5 |
| synchronization.implicit.timeline_semaphore | 6 | 2 | 0 | 4 |
| synchronization.op.multi_queue | 321 | 0 | 0 | 321 |
| synchronization.op.single_queue | 183 | 43 | 21 | 119 |
| synchronization.signal_order.binary_semaphore | 24 | 0 | 0 | 24 |
| synchronization.signal_order.shared_binary_semaphore | 71 | 6 | 3 | 62 |
| synchronization.signal_order.shared_timeline_semaphore | 72 | 1 | 5 | 66 |
| synchronization.signal_order.timeline_semaphore | 24 | 0 | 0 | 24 |
| synchronization.timeline_semaphore.device_host | 24 | 8 | 0 | 16 |
| synchronization.timeline_semaphore.one_to_n | 24 | 8 | 1 | 15 |
| synchronization.timeline_semaphore.wait_before_signal | 24 | 8 | 1 | 15 |
| synchronization.win32_keyed_mutex | 49 | 0 | 0 | 49 |
| **all** | 1621 | 300 | 61 | 1260 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 55 | (no line of vmlab-hv) |
| model | Fail | 4 | apple/agx@N: the renderer: the image at X (slot N): two descriptors in one job name it with two layouts or formats |
| model | Fail | 2 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the image at X (slot N): two descriptors in one job name it with two layouts or formats |

`synchronization` fails only where a compute shader writes or reads a
storage image: each of its 61 failures is a case named
`write_image_compute*` or `read_image_compute*`, and 61 of the 86 such
cases that pass or fail, fail. The 55 with no line all end in "Memory
contents don't match". Every other case that ran passes or is
NotSupported: 115 Pass on buffers and 156 Pass on images without a
compute shader's storage access.

### `spirv_assembly` (the first 196 cases of the sample)

The groups four levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| spirv_assembly.instruction.amd_trinary_minmax.max3 | 2 | 0 | 0 | 2 |
| spirv_assembly.instruction.amd_trinary_minmax.mid3 | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.amd_trinary_minmax.min3 | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.compute.16bit_storage | 13 | 13 | 0 | 0 |
| spirv_assembly.instruction.compute.64bit_compare | 2 | 1 | 0 | 1 |
| spirv_assembly.instruction.compute.8bit_storage | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.bool | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.compute.compute_shader_derivatives | 11 | 0 | 0 | 11 |
| spirv_assembly.instruction.compute.convertftos | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.compute.convertftou | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.convertstof | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.convertutof | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.compute.float16 | 11 | 11 | 0 | 0 |
| spirv_assembly.instruction.compute.float_controls | 64 | 30 | 0 | 34 |
| spirv_assembly.instruction.compute.float_controls2 | 49 | 36 | 0 | 13 |
| spirv_assembly.instruction.compute.float_controls_extensionless | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.image_sampler | 21 | 21 | 0 | 0 |
| spirv_assembly.instruction.compute.indexing | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.compute.ldexp | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.localsize_id | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.mul_extended | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opatomic_storage_buffer_volatile | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opcompositeinsert | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opconstantcomposite | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opfma | 5 | 1 | 2 | 2 |
| **all** | 196 | 127 | 2 | 67 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 2 | (no line of vmlab-hv) |

The two failures, with no line of vmlab-hv, are
`spirv_assembly.instruction.compute.opfma.fp16.vec3.rte.denorm_preserve.float_controls`
and `...opfma.fp32.vec3.undef.denorm_flush.float_controls`, each "Output
doesn't match with expected": a fused multiply-add under a float control
of denormals.

### The causes for the leader to card

By first line of vmlab-hv, all three groups together, each with and
without the `channel error` prefix:

- **M1. A storage image named by two descriptors of one job with two
  layouts or formats** ("the image at X (slot N): two descriptors in one
  job name it with two layouts or formats", `vulkan_kernels.rs`
  `host_image`): 94, 88 of `image` (73 of them `format_reinterpret`, the
  rest `load_store`, `mutable` and `device_scope_access`) and 6 of
  `synchronization`. New in GZ31: the kernel path keys a storage image by
  its address and level, so a second view of the same memory in another
  format is refused.
- **M2. Wrong results with no line where a storage image is involved**:
  98, 43 of `image` (`format_reinterpret` 19 and `load_store` 18, "Image
  comparison failed") and all 55 of `synchronization` (above). That both
  groups fail only in storage-image cases suggests one cause, not shown.
- **M3. An unmapped image address in a kernel** ("the image at X (slot
  N): no entry at level N", the UAT walk of `uat.rs`): 24 of `image`,
  15 of them `format_reinterpret.buffer` (texel buffers), 6
  `load_store.with_format`, 2 `store.with_format`, 1
  `qualifiers.restrict`.
- **M4. A memory barrier in a fragment shader** ("memory_barrier: a memory
  barrier outside a kernel", `translate/mod.rs`): 4 of `image`, all of
  `device_scope_access.comp_draw` in the sample.
- **M5. A fused multiply-add under a denormal float control**: 2 of
  `spirv_assembly` (`opfma`), with no line.
- **M6. The rest of `spirv_assembly`**: 1,345 cases of its sample, about
  6.7 hours of the GPU at 18 s a case, not run (L6).

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (`b2087/assets` is kept):

```
GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh image 0 300 40
GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 7840 300 40
python3 hv/docs/plans/phase-asahi/measure/gz28/table.py hv/docs/plans/phase-asahi/measure/gz31/gz31g-image.txt.gz 2
```

Each next slice starts at `<from>` plus 40 times the cases of the slice
before. `b2087-run.sh 40 <group>...` on helios runs the slices one after
the other and resumes from `b2087/next-<group>`.

## GZ31h: the sample, part 4 (card #2088)

Codes `P1` to `P6` and `S1` to `S8` are new and belong to this section. No
model code changed. No Apple file is in the repo or in CI (C2).

- **P1. What ran.** `binding_model`, `renderpasses` (without
  `dynamic_rendering`), `renderpasses.dynamic_rendering` and `robustness` at
  one case in 40, as the card asks, in that order: all of the sample of each,
  8,062 cases (3,662 of 146,471, 1,300 of 51,982, 686 of 27,425 and 2,414 of
  96,531).
- **P2. Where.** On helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2088`, on the code at `54bdf2bce` (`next` at the
  start of the card), on RADV `renderD129` with RADV's ICD alone, under
  `win3d-gpu-AMD1.lock` and `timeout 1800` per run, by
  `measure/gz28/run.sh <list> <from> 300 40`, slice after slice, by the
  helper `b2088-run.sh` on helios (`b2087-run.sh` of GZ31g). No device was
  lost and no line of any run names one or an Xid.
- **P3. The assets were built, not copied.** No `b<n>/assets` of an earlier
  card was left on helios (`b2087` was gone), so `run.sh assets` built them
  in `b2088/assets`. GitHub answered the Asahi kernel's tarball with HTTP 429
  (as in D4); it was fetched once more from `codeload.github.com`, and its
  sha256 is the pinned one. They stay in `b2088/assets` for the next card.
- **P4. The lines** of each group are in
  `measure/gz31/gz31h-<group>.txt.gz` (the `@R`, `@T` and `@H` lines, the
  `@H` lines at the level INFO that are not channel errors left out, as
  GZ31 did).
- **P5. No case was skipped and none was without a result.** No slice
  ended at the timeout, no case gave NoResult and no line of the console was
  cut by the kernel (no `@C` line, GZ31n).
- **P6. Every failure is a Fail.** No case gave a QualityWarning or another
  result.

### The time per case

| Group | Cases | Pass | Fail | NotSupported | Time per case | Case time | Wall time |
|---|---|---|---|---|---|---|---|
| binding_model | 3,662 | 1,918 | 282 | 1,462 | 1.38 s | 84 min | 101 min |
| renderpasses | 1,300 | 684 | 27 | 589 | 0.77 s | 17 min | 21 min |
| renderpasses.dynamic_rendering | 686 | 372 | 14 | 300 | 0.79 s | 9 min | 11 min |
| robustness | 2,414 | 160 | 38 | 2,216 | 0.50 s | 20 min | 30 min |

The time per case is the host time of `@T`. The wall time is that of the
runs (each also builds and boots once, and waits for the lock if another
card holds it). The slowest case of `binding_model` was 5.9 s
(`binding_model.buffer_device_address.set3.depth3.basessbo.convertchecku64.nostore.single.scalar.comp`),
of `renderpasses` 4.2 s
(`renderpasses.renderpass1.suballocation.formats.r16_snorm.input.clear.dont_care.clear_draw`),
of `renderpasses.dynamic_rendering` 4.1 s
(`renderpasses.dynamic_rendering.primary_cmd_buff.random.seed28_multiview`),
of `robustness` 4.0 s
(`robustness.robustness2.bind.template.r32f.dontunroll.volatile.storage_image.fmt_qual.null_descriptor.samples_1.1d.frag`).

### `binding_model`

The groups three levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| binding_model.buffer_device_address.capture_replay_stress | 1 | 1 | 0 | 0 |
| binding_model.buffer_device_address.set0 | 17 | 17 | 0 | 0 |
| binding_model.buffer_device_address.set15 | 16 | 0 | 0 | 16 |
| binding_model.buffer_device_address.set3 | 51 | 51 | 0 | 0 |
| binding_model.buffer_device_address.set31 | 17 | 0 | 0 | 17 |
| binding_model.buffer_device_address.set7 | 16 | 16 | 0 | 0 |
| binding_model.descriptor_buffer.sparse_binding_buffer | 46 | 0 | 0 | 46 |
| binding_model.descriptor_buffer.sparse_residency_buffer | 45 | 0 | 0 | 45 |
| binding_model.descriptor_buffer.traditional_buffer | 45 | 0 | 0 | 45 |
| binding_model.descriptor_copy.compute | 3 | 3 | 0 | 0 |
| binding_model.descriptor_copy.graphics | 2 | 0 | 2 | 0 |
| binding_model.descriptor_copy.graphics_uab | 2 | 1 | 1 | 0 |
| binding_model.descriptor_update.acceleration_structure | 2 | 0 | 0 | 2 |
| binding_model.descriptor_update.samplerless | 2 | 2 | 0 | 0 |
| binding_model.descriptorset_random.sets16 | 175 | 0 | 0 | 175 |
| binding_model.descriptorset_random.sets32 | 175 | 0 | 0 | 175 |
| binding_model.descriptorset_random.sets4 | 353 | 13 | 94 | 246 |
| binding_model.descriptorset_random.sets8 | 175 | 6 | 39 | 130 |
| binding_model.dynamic_offset.two_pipelines_separate_offsets_pc_first_different_sets | 1 | 1 | 0 | 0 |
| binding_model.mutable_descriptor.multiple | 1 | 0 | 1 | 0 |
| binding_model.mutable_descriptor.multiple_arrays | 5 | 0 | 5 | 0 |
| binding_model.mutable_descriptor.multiple_arrays_mixed | 5 | 0 | 5 | 0 |
| binding_model.mutable_descriptor.one_array | 5 | 0 | 5 | 0 |
| binding_model.mutable_descriptor.single | 307 | 60 | 39 | 208 |
| binding_model.mutable_descriptor.single_and_array | 7 | 0 | 5 | 2 |
| binding_model.mutable_descriptor.single_nonmutable | 28 | 22 | 3 | 3 |
| binding_model.shader_access.primary_cmd_buf | 1147 | 928 | 44 | 175 |
| binding_model.shader_access.secondary_cmd_buf | 1013 | 797 | 39 | 177 |
| **all** | 3662 | 1918 | 282 | 1462 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 82 | apple/agx@N: the renderer: draw N: the fragment shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 47 | apple/agx@N: the renderer: draw N: the fragment shader at X: preamble offset X: smpi: rw outside a fetch of a kernel |
| model | Fail | 32 | apple/agx@N: the renderer: the kernel of the launch at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 22 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 18 | apple/agx@N: the renderer: draw N: the vertex shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 16 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: smpi: rw outside a fetch of a kernel |
| model | Fail | 14 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 13 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: preamble offset X: smpi: rw outside a fetch of a kernel |
| model | Fail | 11 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: preamble offset X: smpf: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 8 | apple/agx@N: the renderer: draw N: the fragment shader at X: a storage image of state slot N, which no state store fills |
| model | Fail | 5 | apple/agx@N: the renderer: the image at X (slot N): no entry at level N |
| model | Fail | 4 | apple/agx@N: the renderer: draw N: the descriptor of a texture at a computed offset at X: no entry at level N |
| model | Fail | 4 | apple/agx@N: the renderer: the kernel of the launch at X: preamble offset X: smpf: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 3 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the image at X (slot N): no entry at level N |
| model | Fail | 1 | apple/agx@N: the renderer: the kernel of the launch at X: the descriptor of a texture at a computed offset at X: no entry at level N |
| model | Fail | 1 | apple/agx: GX16: draw N took N sample(s) of textures at computed offsets its probe did not see (rung N of GD18): they gave zero |
| model | Fail | 1 | apple/agx@N: the renderer: the kernel of the launch at X: no texture word and no state store names state slot N |

By group, each line with and without the `channel error` prefix:

| First line of vmlab-hv | Cases | Groups |
|---|---|---|
| draw N: the fragment shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet | 96 | `descriptorset_random.sets4` 49, `sets8` 25, `mutable_descriptor.single` 9, `shader_access` 10, `mutable_descriptor.single_nonmutable` 3 |
| draw N: the fragment shader at X: preamble offset X: smpi: rw outside a fetch of a kernel | 60 | `shader_access` 48 (24 each of `primary_cmd_buf` and `secondary_cmd_buf`), `descriptorset_random` 9, `descriptor_copy.graphics` 2, `descriptor_copy.graphics_uab` 1 |
| the kernel of the launch at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet | 54 | `mutable_descriptor` 30, `descriptorset_random` 17, `shader_access` 7 |
| draw N: the vertex shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet | 18 | `shader_access` 18 |
| draw N: the fragment shader at X: main offset X: smpi: rw outside a fetch of a kernel | 16 | `descriptorset_random` 16 |
| the kernel of the launch at X: preamble offset X: smpf: a descriptor offset that the preamble computes, which no rung of GD18 takes yet | 15 | `mutable_descriptor.multiple_arrays`, `multiple_arrays_mixed` and `one_array` 5 each |
| the image at X (slot N): no entry at level N | 8 | `mutable_descriptor.single` 6, `descriptorset_random.sets4` 2 |
| draw N: the fragment shader at X: a storage image of state slot N, which no state store fills | 8 | `descriptorset_random` 8 |
| draw N: the descriptor of a texture at a computed offset at X: no entry at level N | 4 | `descriptorset_random` 4 |
| the kernel of the launch at X: the descriptor of a texture at a computed offset at X: no entry at level N | 1 | `descriptorset_random.sets4` |
| GX16: draw N took N sample(s) of textures at computed offsets its probe did not see (rung N of GD18): they gave zero | 1 | `descriptorset_random.sets4` |
| the kernel of the launch at X: no texture word and no state store names state slot N | 1 | `descriptorset_random.sets4` |

Every failure of `binding_model` has a line of vmlab-hv.
`descriptorset_random.sets16` and `sets32`, `descriptor_buffer` and
`buffer_device_address.set15` and `set31` are all NotSupported.

### `renderpasses` (without `dynamic_rendering`)

The groups three levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| renderpasses.renderpass1.custom_resolve | 7 | 0 | 0 | 7 |
| renderpasses.renderpass1.dedicated_allocation | 194 | 169 | 4 | 21 |
| renderpasses.renderpass1.depth_stencil_write_conditions | 2 | 1 | 0 | 1 |
| renderpasses.renderpass1.dithering | 2 | 0 | 0 | 2 |
| renderpasses.renderpass1.fragment_density_map | 8 | 0 | 0 | 8 |
| renderpasses.renderpass1.suballocation | 279 | 208 | 12 | 59 |
| renderpasses.renderpass2.custom_resolve | 1 | 0 | 0 | 1 |
| renderpasses.renderpass2.dedicated_allocation | 121 | 99 | 4 | 18 |
| renderpasses.renderpass2.depth_stencil_resolve | 450 | 58 | 0 | 392 |
| renderpasses.renderpass2.dithering | 2 | 0 | 0 | 2 |
| renderpasses.renderpass2.fragment_density_map | 25 | 0 | 0 | 25 |
| renderpasses.renderpass2.multiview_per_view | 3 | 0 | 0 | 3 |
| renderpasses.renderpass2.nested_command_buffers | 1 | 1 | 0 | 0 |
| renderpasses.renderpass2.suballocation | 205 | 148 | 7 | 50 |
| **all** | 1300 | 684 | 27 | 589 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 13 | (no line of vmlab-hv) |
| model | Fail | 7 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the background program: texture slot N is not the load of a stored render target |
| model | Fail | 7 | apple/agx@N: the renderer: the background program: texture slot N is not the load of a stored render target |

The 14 failures with a line are all `attachment` (8) and
`attachment_allocation` (6) cases ("Result verification failed"), in both
`renderpass1` and `renderpass2`; 71 such cases of the sample pass. The 13
with no line are all `multisample_resolve` cases, "Empty sample mask didn't
produce correct pixels" (or "pixel values"), 13 of the 84 that pass or
fail; 12 of the 13 resolve into a mip level above 0.

### `renderpasses.dynamic_rendering`

The groups three levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| renderpasses.dynamic_rendering.complete_secondary_cmd_buff | 84 | 22 | 1 | 61 |
| renderpasses.dynamic_rendering.graphics_pipeline_library | 150 | 109 | 4 | 37 |
| renderpasses.dynamic_rendering.partial_secondary_cmd_buff | 102 | 42 | 1 | 59 |
| renderpasses.dynamic_rendering.primary_cmd_buff | 350 | 199 | 8 | 143 |
| **all** | 686 | 372 | 14 | 300 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 5 | (no line of vmlab-hv) |
| model | Fail | 5 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the background program: texture slot N is not the load of a stored render target |
| model | Fail | 3 | apple/agx@N: the renderer: the background program: texture slot N is not the load of a stored render target |
| model | Fail | 1 | apple/agx@N: the renderer: a render of N layers with a depth or stencil buffer, which the renderer does not draw yet (GZ26b2b) |

The same two causes as in `renderpasses`: the 8 of the background program
are `attachment_allocation.grow` and `grow_shrink` cases ("Result
verification failed"), the 5 with no line `multisample_resolve` ("Empty
sample mask didn't produce correct pixels"). The one of GZ26b2b is
`primary_cmd_buff.unused_attachments.comb.depth_stencil.pipe_1_frag_1_layers_4_mask_0x05_formats_0xffffffff_handles_0xffffffff_depth_yes_def_valid_stencil_yes_def_valid`.

### `robustness`

The groups three levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| robustness.bind_index_buffer2.offset_0 | 1 | 1 | 0 | 0 |
| robustness.buffer_access.compute | 5 | 3 | 1 | 1 |
| robustness.buffer_access.fragment | 5 | 3 | 1 | 1 |
| robustness.buffer_access.through_pointers | 15 | 11 | 0 | 4 |
| robustness.buffer_access.vertex | 6 | 0 | 0 | 6 |
| robustness.image_robustness.bind | 148 | 51 | 12 | 85 |
| robustness.image_robustness.push | 149 | 51 | 12 | 86 |
| robustness.pipeline_robustness.image_robustness | 3 | 0 | 0 | 3 |
| robustness.pipeline_robustness.robustness2 | 20 | 1 | 2 | 17 |
| robustness.pipeline_robustness_buffer_access.compute | 2 | 1 | 0 | 1 |
| robustness.pipeline_robustness_buffer_access.fragment | 2 | 1 | 0 | 1 |
| robustness.pipeline_robustness_buffer_access.vertex | 2 | 0 | 0 | 2 |
| robustness.robustness2.64b_indexing | 9 | 0 | 0 | 9 |
| robustness.robustness2.bind | 1167 | 37 | 10 | 1120 |
| robustness.robustness2.push | 878 | 0 | 0 | 878 |
| robustness.vertex_access.r32g32_uint | 1 | 0 | 0 | 1 |
| robustness.vertex_access.r64_sint | 1 | 0 | 0 | 1 |
| **all** | 2414 | 160 | 38 | 2216 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 22 | (no line of vmlab-hv) |
| model | Fail | 5 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel |
| model | Fail | 3 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel |
| model | Fail | 2 | apple/agx@N: the renderer: draw N: the fragment shader at X, texture N: a texture of dimension D1 sampled as SPIR-V Dim N |
| model | Fail | 2 | apple/agx@N: the renderer: the kernel of the launch at X, texture N: a texture of dimension D1 sampled as SPIR-V Dim N |
| model | Fail | 1 | apple/agx@N: the renderer: the image at X (slot N): no entry at level N |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 1 | apple/agx@N: the renderer: the kernel of the launch at X, texture N: a texture of one sample fetched as a multisampled texture |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X, texture N: a texture of dimension D1 sampled as SPIR-V Dim N arrayed |

By group, each line with and without the `channel error` prefix:

| First line of vmlab-hv | Cases | Groups |
|---|---|---|
| (no line of vmlab-hv) | 22 | `image_robustness` 18 (9 each of `bind` and `push`), `pipeline_robustness.robustness2.bind` 2, `robustness2.bind.template` 2 |
| draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel | 8 | `image_robustness` 6 (storage images of `r32i` and `r32ui` with a format qualifier), `robustness2.bind.template` 2 |
| a texture of dimension D1 sampled as SPIR-V Dim N (2 or 3), arrayed or not | 5 | `robustness2.bind.template`, each a `null_descriptor` case of a sampled image |
| the image at X (slot N): no entry at level N | 1 | `buffer_access.compute.texel_copy` |
| draw N: the fragment shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet | 1 | `buffer_access.fragment.texel_copy` |
| the kernel of the launch at X, texture N: a texture of one sample fetched as a multisampled texture | 1 | `robustness2.bind.template`, a `null_descriptor` case of `samples_4` |

The 22 failures with no line all end in "Fail". 18 are the compute cases of
`image_robustness` of two image types: every `1d` storage image and every
`cube_array` sampled image of the sample, 9 each, and no other compute case
of that group fails. The other 4 are compute cases of storage and uniform
buffers. `robustness2.push` (878 cases) is all NotSupported, and
`robustness2.bind` is 1,120 NotSupported of 1,167.

### The causes for the leader to card

By first line of vmlab-hv, all four groups together, each with and without
the `channel error` prefix:

- **S1. A descriptor offset that the preamble computes** ("a descriptor
  offset that the preamble computes, which no rung of GD18 takes yet",
  `translate/bindless.rs`, `smpi` and `smpf`): 184, 183 of `binding_model`
  (`descriptorset_random` 91, `mutable_descriptor` 57, `shader_access` 35)
  and 1 of `robustness`. The largest cause of the sample; in fragment,
  vertex and compute shaders.
- **S2. A read-write image access outside a kernel** ("smpi: rw outside a
  fetch of a kernel", `translate/sample.rs`): 76 of `binding_model`, 48 of
  them `shader_access`, all in fragment shaders.
- **S3. The background program loads a texture slot that is no stored
  render target** ("the background program: texture slot N is not the load
  of a stored render target", `background.rs`): 22, 14 of `renderpasses`
  and 8 of `renderpasses.dynamic_rendering`, all `attachment` and
  `attachment_allocation` cases.
- **S4. Wrong results with no line in a multisample resolve**: 18, 13 of
  `renderpasses` and 5 of `renderpasses.dynamic_rendering`, all
  `multisample_resolve`, "Empty sample mask didn't produce correct pixels".
- **S5. Wrong results with no line in compute robustness**: 22 of
  `robustness`, 18 of them the `1d` storage images and `cube_array` sampled
  images of `image_robustness` (S5 is not shown to be one cause).
- **S6. Smaller lines of `binding_model`'s random descriptor sets and
  mutable descriptors**: an unmapped image address or texture descriptor
  ("no entry at level N", 13, with 1 of `robustness`, M3 of GZ31g), a
  storage image of a state slot no state store fills (8, `draw.rs`), GX16's
  unseen computed sample (1) and a state slot no texture word names (1,
  `compute.rs`).
- **S7. A memory barrier in a fragment shader** ("memory_barrier: a memory
  barrier outside a kernel", `translate/mod.rs`, M4 of GZ31g): 8 of
  `robustness`.
- **S8. A null descriptor in robustness**: 6 of `robustness2`, the null
  descriptor of a sampled image read as another dimension (5,
  `sampling.rs`) or as a multisampled texture (1). One more of
  `renderpasses.dynamic_rendering` is the layered depth/stencil render of
  GZ26b2b.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (`b2088/assets` is kept):

```
GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 300 40
python3 hv/docs/plans/phase-asahi/measure/gz28/table.py hv/docs/plans/phase-asahi/measure/gz31/gz31h-binding_model.txt.gz 3
```

Each next slice starts at `<from>` plus 40 times the cases of the slice
before. `b2088-run.sh 40 <group>...` on helios runs the slices one after
the other and resumes from `b2088/next-<group>`.

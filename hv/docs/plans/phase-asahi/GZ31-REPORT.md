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
  job's host copies were last taken, waits first and forgets them. Test:
  `a_store_after_a_written_storage_image_waits_for_its_write_back`
  (`cdm_tests.rs`). Rerun: 2 pass.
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

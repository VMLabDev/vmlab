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

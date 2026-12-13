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

## GZ32v (design row GZ32o): a render that stores nothing starts again in smaller parts when a part is refused (card #2195)

Codes `I1` to `I7` belong to this section. Its sources are GD33, GD34,
GR26 and GU29 of the subsection "The time of a job that runs in parts,
and a part the count refuses" of `GS1-GPU.md`, and P4, P5 and P12 of
GZ32l. The design calls the row GZ32o; the board used GZ32o for #2175, so
it calls this card GZ32v. No Apple file is in the repo or in CI (C2).
Lavapipe ran in the archlinux container of MD15 (`vulkan-swrast` and
`mesa` 26.3.1-3, `vulkan-icd-loader` 1.4.363.0-1). On helios on
2026-12-13, work folder `/home/vmlab/src/stc/b2195`. No case ran on the
host GPU.

- **I1. What changed.**
  - `cdm.rs`: `MAX_RENDER_STARTS` = 4, `render_divisor` (2, 4, 8 and
    16 for the starts 0 to 3), `first_render_part_of` (the first start's
    first part as `first_render_part` sizes it, each later start's at the
    budget over the most steps of one thread so far times its divisor) and
    `next_render_part_of` (`next_render_part` at a start's divisor).
    `next_render_part` is the first start's, unchanged.
  - `vulkan.rs`: a part refused by the render's count before the last no
    longer ends the job inside `record_and_wait`. It returns the refusal
    with its part number (`Rendered::refused`), the budget sized from the
    refused part as any refused render's is. The render loop counts its
    runs and its starts in parts. A render that stores nothing
    (`AfterRefusal`) starts again after a refused whole render (GD30, as
    before) and after a refused part, until it has made
    `MAX_RENDER_STARTS` starts in parts: the targets, the depth and
    stencil and the host images are loaded again and the host's queries
    made again, as the first new start did, and the parts are sized from
    the most steps of one thread so far, read from the status word that
    no part clears (`steps_most`). Past the fourth start the refusal
    names it: "at the last of its 4 starts in parts (MAX_RENDER_STARTS,
    GD33)". The deadline of GD32 is checked before each start, so it runs
    over all of them. A render that stores (`FromTheStart`) keeps the
    refusal, and its line gains the parts that ran and stored before the
    refused one (GD34, `stored_parts`): "; parts 0 to 4 of the render ran
    before it, and their stores are in guest RAM (GD34)".
- **I2. The tests.** `cdm_tests`:
  `each_start_in_parts_after_a_refused_part_sizes_its_parts_smaller` (the
  divisors, the first start equal to GZ32l's, each later start half the
  parts of the one before, and at the fourth start a part of sixteen
  layers of the most steps under the budget, at four budgets and three
  most steps), and the cover test of P4 now at each of the four starts.
  On a device (`render_tests.rs`), the two tests of overdraw of P4
  turned:
  `a_draw_of_few_fragments_past_the_old_share_is_drawn_and_one_past_the_count_is_drawn_in_smaller_parts`
  (sixteen layers of the looping triangle under 3.5 million steps: 3
  runs, the whole render, a start refused in a part and a start of 9
  parts, with the bytes of the linear target equal to the sixteen layers
  drawn whole under 2^32 steps) and
  `overdraw_of_a_looping_draw_starts_again_in_smaller_parts_up_to_its_last_start`
  (sixteen layers under 7 million steps drawn with the bytes of the whole
  render; sixty-four layers past even the fourth start's parts, refused
  by the count by name after 5 runs). New:
  `a_storing_fragment_loop_refused_in_a_part_keeps_the_refusal_and_names_the_parts_that_stored`
  (I3). On lavapipe in the container the device sets `overdraw`,
  `past_the_old_share`, `storing_fragment_loop` and `in_parts` (12
  tests) and `agx::cdm_tests` (46) pass on `4203f04d9`.
- **I3. The storing test is not under sixteen layers**, as the design's
  row asks. The spilled-target scene holds two draws: a third draw's
  words (`FS_WORDS` + 0x40 a draw) would reach the vertex shader's code
  at `VS_CODE`. It uses the two overlapping storing loops of GZ32l under
  200,000 steps, which that test's doc names as refused in a part: the
  render ran once, was refused in part 5, and the line names parts 0 to
  4.
- **I4. The 37 cases of R1 on lavapipe: all 37 pass, at the full budget
  and at a tenth of it, with no change.** The budget pinned
  (`VMLAB_HV_AGX_RENDER_STEPS`) at 4,294,967,296 and at 429,496,729
  steps, one start of `deqp-vk` a case, the code of `4203f04d9`. Every
  case runs in the same parts and counts the same steps as in the table
  of GZ32l, at both budgets (compared row by row: 0 rows differ). No line
  names GD33, GD34, a refusal by the count (`#1908`) or by a thread
  (`#1889`), `Timeout` or the deadline. Each of the 37 stores (P6 of
  GZ32l), so GD33 cannot apply to them. The runs took 773 s and 867 s.
  The lines are in `measure/gz32v/lavapipe-full-budget.txt.gz` and
  `lavapipe-tenth-budget.txt.gz`; `measure/gz32l/table.py` makes the
  table below from them.
- **I5. GU29 for the lists this card ran:** no case of the 37 was
  refused in a part, at either budget. No other list was run.
- **I6. What is left of GR26:** a render that stores and whose part is
  refused keeps the refusal (GD34), now with the parts that stored named;
  a render that stores nothing and is past sixteen layers of overdraw is
  refused after its fourth start, by name. B3 and B4 of GS1 are not
  built.
- **I7. Not measured:** the host time of a render that starts again.
  Each start runs the render from the first part, so a job of four starts
  may take up to about five times one run; the deadline of GD32 bounds it.

The 37 on lavapipe: the steps the count took over all the parts, the
result and the parts, the device time of all the parts and of the
longest in ms.

| Case (`type.`) | Steps | Full: result, parts | Full: device ms, longest | Tenth: result, parts | Tenth: device ms, longest |
|---|---|---|---|---|---|
| `vec2.i16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | Pass, 5 | 429.8, 292.6 | Pass, 31 | 439.1, 266.1 |
| `vec2.i32.bit_field_s_extract_offset64_count64_frag` | 744,488,960 | Pass, 5 | 111.0, 56.1 | Pass, 31 | 150.9, 61.5 |
| `vec2.i64.bit_field_insert_offset8_count16_frag` | 1,199,570,944 | Pass, 7 | 209.1, 107.6 | Pass, 53 | 247.1, 105.8 |
| `vec2.i64.clamp_frag` | 2,648,702,976 | Pass, 12 | 397.8, 107.4 | Pass, 130 | 605.9, 97.6 |
| `vec2.i8.bit_field_insert_offset16_count16_frag` | 1,042,284,544 | Pass, 6 | 174.1, 69.9 | Pass, 45 | 225.6, 70.2 |
| `vec2.i8.bit_field_u_extract_offset64_count16_frag` | 811,597,824 | Pass, 5 | 164.8, 61.3 | Pass, 35 | 191.1, 62.2 |
| `vec2.u16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | Pass, 5 | 150.2, 73.9 | Pass, 31 | 181.9, 20.4 |
| `vec2.u32.bit_field_u_extract_offset32_count64_frag` | 738,197,504 | Pass, 5 | 111.4, 57.3 | Pass, 31 | 134.6, 61.5 |
| `vec2.u64.bit_field_u_extract_offset16_count16_frag` | 979,369,984 | Pass, 6 | 169.5, 84.7 | Pass, 39 | 205.6, 91.9 |
| `vec2.u8.bit_field_s_extract_offset64_count8_frag` | 859,832,320 | Pass, 6 | 153.2, 58.1 | Pass, 39 | 173.8, 61.6 |
| `vec3.i16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | Pass, 9 | 507.2, 167.9 | Pass, 87 | 565.5, 72.8 |
| `vec3.i16.div_frag` | 304,087,040 | Pass, 4 | 172.7, 82.5 | Pass, 15 | 184.6, 80.9 |
| `vec3.i16.shift_right_logical_shift32_frag` | 268,435,456 | Pass, 4 | 169.2, 79.9 | Pass, 13 | 163.0, 71.0 |
| `vec3.i32.bit_field_s_extract_offset16_count32_frag` | 1,709,178,880 | Pass, 8 | 203.6, 69.5 | Pass, 66 | 289.0, 68.6 |
| `vec3.i64.bit_field_insert_offset16_count8_frag` | 6,316,621,824 | Pass, 27 | 511.5, 136.2 | Pass, 257 | 912.7, 139.9 |
| `vec3.i64.bit_field_u_extract_offset64_count8_frag` | 3,349,151,744 | Pass, 14 | 319.5, 97.6 | Pass, 130 | 547.5, 113.0 |
| `vec3.i64.sub_frag` | 553,648,128 | Pass, 4 | 142.3, 97.6 | Pass, 24 | 190.3, 121.0 |
| `vec3.i8.bit_field_s_extract_offset8_count8_frag` | 1,956,642,816 | Pass, 9 | 512.0, 150.9 | Pass, 87 | 619.8, 86.7 |
| `vec3.i8.shift_right_arithmetic_shift16_frag` | 306,184,192 | Pass, 4 | 168.6, 79.6 | Pass, 15 | 172.5, 78.1 |
| `vec3.u16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | Pass, 9 | 437.5, 167.2 | Pass, 87 | 489.0, 20.7 |
| `vec3.u32.bit_field_s_extract_offset8_count32_frag` | 1,721,761,792 | Pass, 9 | 232.3, 83.6 | Pass, 87 | 267.4, 64.0 |
| `vec3.u64.bit_field_s_extract_offset32_count8_frag` | 3,384,803,328 | Pass, 14 | 360.0, 116.6 | Pass, 130 | 524.8, 101.3 |
| `vec3.u64.sgreaterthanequal_frag` | 559,939,584 | Pass, 4 | 151.1, 106.0 | Pass, 24 | 157.8, 98.0 |
| `vec3.u8.bit_field_s_extract_offset16_count64_frag` | 2,004,877,312 | Pass, 9 | 569.2, 185.5 | Pass, 87 | 602.0, 77.5 |
| `vec3.u8.mod_frag` | 360,710,144 | Pass, 4 | 228.7, 120.2 | Pass, 17 | 212.7, 97.8 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | 8,011,120,640 | Pass, 33 | 2372.5, 249.8 | Pass, 512 | 2986.3, 120.9 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | 7,969,177,600 | Pass, 33 | 788.8, 113.6 | Pass, 512 | 1278.7, 90.4 |
| `vec4.i32.ulessthan_frag` | 343,932,928 | Pass, 4 | 107.6, 70.7 | Pass, 17 | 114.1, 70.6 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | 6,354,370,560 | Pass, 27 | 554.5, 126.8 | Pass, 257 | 914.6, 117.3 |
| `vec4.i64.shift_right_arithmetic_shift8_frag` | 899,678,208 | Pass, 6 | 209.7, 126.0 | Pass, 39 | 201.1, 114.4 |
| `vec4.i8.bit_field_s_extract_offset32_count64_frag` | 3,753,902,080 | Pass, 16 | 1072.7, 217.1 | Pass, 257 | 1588.1, 105.0 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | 8,011,120,640 | Pass, 33 | 2130.1, 236.6 | Pass, 512 | 2993.6, 32.4 |
| `vec4.u32.bit_field_s_extract_offset32_count16_frag` | 3,103,784,960 | Pass, 13 | 385.5, 88.8 | Pass, 130 | 589.1, 76.2 |
| `vec4.u32.min_frag` | 343,932,928 | Pass, 4 | 127.5, 86.3 | Pass, 17 | 115.5, 71.7 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | 15,644,753,920 | Pass, 65 | 1218.9, 190.0 | Pass, 768 | 2031.7, 155.1 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | 8,724,152,320 | Pass, 38 | 2455.7, 229.4 | Pass, 514 | 3084.9, 123.7 |
| `vec4.u8.bitwise_and_frag` | 356,515,840 | Pass, 4 | 279.8, 134.0 | Pass, 17 | 251.5, 90.1 |

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (hard links of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_BATCH=1 VMLAB_HV_AGX_RENDER_STEPS=<steps> GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32a/names-37.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
hv/docs/plans/phase-asahi/measure/gz32l/table.py <work folder>/results/lavapipe-<run>.txt
```

On helios `b2195/bin/cases.sh <label> <steps>` runs the first,
`devbuild.sh` builds the device tests and `sets.sh <filter>=<tag>...`
runs them on lavapipe in the container (`devlvp.sh`).

## GZ32w (design row GZ32n): a job deadline in host time, checked before each submission (card #2196)

Codes `W1` to `W7` belong to this section. Its sources are GD32, GQ17,
GQ18, GR28 and GR29 of the subsection "The time of a job that runs in
parts, and a part the count refuses" of `GS1-GPU.md`, and P7 and P11 of
GZ32l. GQ17 was answered by the operator (O2, 10 s) and GQ18 by the board
lead (O1, 4,096 stays); both answers are recorded in `GS1-GPU.md`. The
design calls the row GZ32n; the board used GZ32n for #2174, so it calls
this card GZ32w. No Apple file is in the repo or in CI (C2). Lavapipe ran
in the archlinux container of MD15 (`vulkan-swrast` and `mesa` 26.3.1-3,
`vulkan-icd-loader` 1.4.363.0-1). On helios on 2026-12-13, work folder
`/home/vmlab/src/stc/b2196`. No case ran on the host GPU.

- **W1. What changed.**
  - `queue.rs`: `JOB_DEADLINE_NS` = 10 s replaces `JOB_TIMEOUT_NS` (2 s).
    A new `RenderError::Late`, answered `Timeout` as `RenderError::Lost`
    is. The check after the job is gone: a job whose renderer returns
    `Ok` is answered `Ok` whatever it took, with one warning line when it
    ran past the deadline, and one debug line a job with its host time.
  - `vulkan.rs`: the renderer notes the start of each job (`run`), and
    `Gpu::deadline_checked` compares it with the deadline before each
    part of a render after the first and before the run in parts that
    follows a refused whole render (GD30). Past it the job ends with
    `Late` and no write-back. A test setter, `set_job_deadline`, pins the
    deadline as `set_step_budget` pins a budget.
  - `vulkan_kernels.rs`: the same check before each submission of a
    compute job after its first, over all its launches and waits: the
    parts of a launch (#1882), its resumes (#1912) and the last wait.
    `resumes` is counted once the resumed submission ran, not when it
    was recorded.
  - `cdm.rs`: `MAX_RENDER_PARTS` and `MAX_RESUMES` stay 4,096 (GQ18);
    their comments call them the second bound under the deadline, not
    "about seven minutes" (GF61).
  - `measure/gz32w/table.py`: the table of W3 from the lines of a run.
- **W2. The tests.** At the engine (`tests.rs`):
  `a_job_that_returns_ok_after_three_seconds_retires_with_no_timeout`
  (the test that expected `Timeout` before, turned: 3 s and 10 s plus
  1 ns of the test's clock, each retires `Ok` with its stamp and no
  halt) and
  `a_job_that_the_renderer_stops_late_gives_timeout_and_retires_after_resume`.
  On a device (`render_tests.rs`), the deadline pinned to zero:
  `a_render_in_parts_past_its_deadline_stops_after_its_first_part` (a
  wide line in parts of 37 pixels: the note names part 1, "6963 of its
  7000 pixels not drawn", and the bytes of the scene's pages are those
  before the job) and
  `a_launch_that_resumes_past_its_deadline_stops_after_its_first_submission`
  (Mesa's `loop` under a budget of 9 steps, with guest RAM imported and
  with GD4's copies: `Late` before submission 1, no submission resumed,
  and with the copies no word of `OUT` written). On lavapipe in the
  container: the 2 device tests pass; the tests of the parts (filter
  `in_parts`, 8), of the resumes (`goes_on_in_the_next_submission`, 1)
  and the engine's (`agx::tests::`, 33) pass on the last commit.
- **W3. The 7 heavy cases of GZ32l on lavapipe: 14 runs pass, and every
  job is answered `Ok`.** The budget pinned at 4,294,967,296 and at
  429,496,729 steps, one start of `deqp-vk` a case, the debug lines of
  `vmlab_hv_devices::apple::agx` on. Each case has 3 jobs; 42 jobs in
  all, none `Late`, none past the deadline, and no line names `Timeout`.
  The longest job took 6.03 s on the host. Under the old check after the
  job 4 of the 7 at the full budget and 4 at a tenth passed 2 s and
  would have been answered `Timeout` with their bytes in guest RAM. The
  lines are in `measure/gz32w/lavapipe-7-full-budget.txt.gz` and
  `lavapipe-7-tenth-budget.txt.gz`.
- **W4. The host times are longer than in GZ32l**, up to 6.03 s against
  3.29 s there (P7) for the same parts. The merge bar of this card ran
  on helios during both runs; the load is the likely cause and was not
  measured apart. At 10 s the margin of the slowest case is 4 s.
- **W5. What `Late` leaves** (GR28) is as GD32 says and the two device
  tests show: no write-back, so a render that stores nothing and a
  launch on GD4's copies leave guest RAM as it was. A launch on imported
  guest RAM may have stored in the submissions before.
- **W6. Not done on this card:** GU30 (the guest's other vCPUs during a
  job, and when the guest warns of a stalled CPU) and GU31 (the host
  time of the five jobs of F5). The card asked for the 7 of GZ32l only.
- **W7. For the leader:** GZ32o (GD33, GD34) is unchanged by this card,
  and the deadline of GD32 now runs over its starts.

The 7 on lavapipe: the result, the parts of the render, the device time
of all its parts in ms, the answers of the case's jobs, the longest job
on the host in ms, the jobs past the deadline and the lines naming
`Timeout`.

| Case (`type.`) | Full: result | Parts | Device ms | Answers | Longest job ms | Past 10 s | Timeout |
|---|---|---|---|---|---|---|---|
| `vec3.i64.bit_field_insert_offset16_count8_frag` | Pass | 27 | 864.1 | Ok 3 | 1763.7 | 0 | 0 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | Pass | 33 | 2262.9 | Ok 3 | 2283.7 | 0 | 0 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | Pass | 33 | 943.5 | Ok 3 | 1356.1 | 0 | 0 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | Pass | 27 | 556.9 | Ok 3 | 575.9 | 0 | 0 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | Pass | 33 | 2144.8 | Ok 3 | 3368.5 | 0 | 0 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | Pass | 65 | 1197.8 | Ok 3 | 2000.3 | 0 | 0 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | Pass | 38 | 2278.6 | Ok 3 | 2294.8 | 0 | 0 |

| Case (`type.`) | Tenth: result | Parts | Device ms | Answers | Longest job ms | Past 10 s | Timeout |
|---|---|---|---|---|---|---|---|
| `vec3.i64.bit_field_insert_offset16_count8_frag` | Pass | 257 | 1033.2 | Ok 3 | 1848.1 | 0 | 0 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | Pass | 512 | 3031.8 | Ok 3 | 3088.4 | 0 | 0 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | Pass | 512 | 1342.7 | Ok 3 | 1379.1 | 0 | 0 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | Pass | 257 | 928.6 | Ok 3 | 960.7 | 0 | 0 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | Pass | 512 | 5232.6 | Ok 3 | 5516.9 | 0 | 0 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | Pass | 768 | 2740.7 | Ok 3 | 2856.6 | 0 | 0 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | Pass | 514 | 5721.3 | Ok 3 | 6032.0 | 0 | 0 |

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (hard links of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_BATCH=1 VMLAB_HV_AGX_RENDER_STEPS=<steps> GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32l/names-7.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
hv/docs/plans/phase-asahi/measure/gz32w/table.py <work folder>/results/lavapipe-<run>.txt
```

On helios `b2196/bin/cases.sh <label> <steps>` runs the first,
`devbuild.sh` builds the device tests and `devsets.sh <filter>=<tag>...`
runs them on lavapipe in the container.

## GZ32p: the cases only RADV can judge after the GZ32n and GZ32o reruns (B1, B5, B7, Q1, card #2189)

Codes `P1` to `P6` and `E1` to `E3` belong to this section. No model code
changed. No Apple file is in the repo or in CI (C2).

**Went back from Pass on RADV: no case.** All 216 cases pass on RADV: the
7 copies of B1, the 112 cases back from Pass by the host's refusals of
B5 and B7 (GZ32n), and the 97 of Q1 (GZ32o). 6 of Q1 that failed in their
last RADV record (GZ31h) pass now. B1 is a fault of the host, not of the model (P5).

| Cases | Count | lavapipe, run / alone | Last RADV | RADV now |
|---|---|---|---|---|
| B1: `api.copy_and_blit.*.image_to_image` into `b10g11r11_ufloat_pack32` | 7 | 7 Fail / 7 Fail | 7 Pass (GZ31e, `gz31/c6-rerun.txt.gz`) | 7 Pass |
| B5, B7: `api`, `R8_SRGB` and `R8G8_SRGB` targets and images, render passes of 2 samples | 112 | 112 Fail / 112 Fail | 112 Pass (73 GZ31, 34 GZ31b, 5 GZ31e) | 112 Pass |
| Q1: `renderpasses` | 38 | 38 Fail / 10 Fail, 1 Pass, 27 not run | 36 Pass, 2 Fail (GZ31h) | 38 Pass |
| Q1: `renderpasses.dynamic_rendering` | 58 | 58 Fail / 5 Fail, 1 Pass, 52 not run | 54 Pass, 4 Fail (GZ31h) | 58 Pass |
| Q1: `rasterization` | 1 | 1 Fail / 1 Pass | 1 Pass (GZ31f) | 1 Pass |
| **all** | 216 | 216 Fail | 210 Pass, 6 Fail | 216 Pass |

"lavapipe, run" is the result in GZ32n's or GZ32o's run of the slice,
"alone" the result in a start of `deqp-vk` of its own (GZ32n's N5, GZ32o's
T6), where the case had one. Each case's row is in
`measure/gz32p/table-<list>.md`.

The 6 of Q1 that last failed on RADV and pass now, all 2-sample
`multisample_resolve` cases of 4-component 32-bit formats, which GZ31h
counted under S4 (GZ31u fixed S4):

- `renderpasses.renderpass1.suballocation.multisample_resolve.r32g32b32a32_sint.samples_2_resolve_level_4`
- `renderpasses.renderpass1.suballocation.multisample_resolve.layers_3.r32g32b32a32_uint.samples_2_resolve_level_2`
- `renderpasses.dynamic_rendering.complete_secondary_cmd_buff.suballocation.multisample_resolve.layers_3.r32g32b32a32_uint.samples_2_baseLayer1`
- `renderpasses.dynamic_rendering.partial_secondary_cmd_buff.suballocation.multisample_resolve.r32g32b32a32_sfloat.samples_2_resolve_level_2`
- `renderpasses.dynamic_rendering.primary_cmd_buff.suballocation.multisample_resolve.r32g32b32a32_sint.samples_2_resolve_level_2`
- `renderpasses.dynamic_rendering.primary_cmd_buff.suballocation.multisample_resolve.layers_6.r32g32b32a32_sint.samples_2_resolve_level_3`

- **P1. What ran.** The case lists `measure/gz32p/names-b1-api.txt` (7),
  `names-b5-api.txt` (the 112 of `measure/gz32n/back-from-pass.txt` that
  fail alone with a refusal of llvmpipe), and `names-q1-<list>.txt` (the
  failures of GZ32o's runs of `renderpasses` 38,
  `renderpasses.dynamic_rendering` 58 and `rasterization` 1; the one case
  of Q4, a layered render with a depth or stencil buffer, left out). Each
  list ran in one start of `deqp-vk` (`GZ28_BATCH=0`, the batch mode of
  GZ31x), and B1 also one start a case with `GZ28_PRINT=1`.
- **P2. Where.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2189`, on the code at `49115ecdd` (`next` at
  `52edde54e` and this card's case lists), RADV `renderD129`
  (RAPHAEL_MENDOCINO) under `win3d-gpu-AMD1.lock`, `timeout 1800` a run.
  Six holds of the lock, each 25 to 114 s with the boot. The assets are a
  copy of `/home/vmlab/src/stc/gpu-assets`. No line names a lost device
  or an Xid, no case gave NoResult, and no `@N` or `@C` line was written;
  the `@K` lines are the guest's boot lines only. No line of vmlab-hv at
  the level WARN or as a channel error came in any case.
- **P3. Time.** Case time (`@T`): B1 2.6 s in the batch and 6.2 s one
  start a case, B5 41.4 s, Q1 36.0 s.
- **P4. The lines** are in `measure/gz32p/radv-<list>.txt.gz` (`@R`, `@T`,
  `@K` and `@H`, the `@H` lines at the level INFO that are not channel
  errors left out), and the logs of the runs with `GZ28_PRINT=1` in
  `radv-b1-api-print.log.gz` and `lavapipe-b1-api-print.log.gz`.
- **P5. B1 is the host's.** On RADV the 7 copies pass in a batch and one
  start a case, with no line of vmlab-hv. The same code on lavapipe in the
  container (MD15, `vulkan-swrast` and `mesa` 26.3.1-3, at `49115ecdd` and
  again at `0a656219d` with the images, one start a case) fails all 7 with
  no line. `GZ28_PRINT=1` shows only "Image comparison failed: Pixels with
  different values were found when bitwise precision is expected", because
  the runner turns off dEQP's images. So this card passes
  `VMLAB_HV_TEST_APPLE_GZ28_IMAGES` into the lavapipe container too
  (`measure/gz28/run.sh`). `measure/gz32p/masks.py` decodes the
  logged images (`lavapipe-b1-api-images.txt.gz`). 4 to 18 texels of 4,096
  differ per case. In the 8-bit normalised images, which dEQP logs, the result and
  the reference of each differing texel are equal, and every differing
  texel has a channel at 255, the top of the normalisation. Of the other
  texels 3 to 27 % have one. The difference is in the low bits of large or
  non-finite values of the 11- and 10-bit floats, which the 8-bit images
  cannot show.
- **P6. Why lavapipe differs, a first guess.** Mesa copies the format
  through floats (`hk_cmd_meta.c`, the minifloat exception of R3 of
  GZ31r). The model's kernel encodes `rg11b10f` bit for bit with integer
  operations (`TexelFormat::encode`, GZ31e). It decodes the source through
  the host's `UnpackHalf2x16` (`texel.rs`, `unhalf`). Vulkan does not fix
  what that instruction does to a NaN's bits. llvmpipe can quiet a
  signalling NaN (its top mantissa bit set on the way), and RADV keeps it.
  The texels that differ all hold a saturated channel, which agrees with
  this but does not prove it: the bits of the differing texels were not
  read.

### The causes for the leader to card

- **E1. B1: the decode of `rg11b10f` in a kernel goes through the host's
  half conversion** (P5, P6). It is a fault of the host and not a regression of
  the model: RADV passes all 7, and the guest's commands are the same on
  both hosts. A result that is bit for bit on every host needs the decode
  done in integer operations, as the encode is. That is a small card for
  the model, of low priority, and it first needs a read of the differing
  texels' bits (a dump of the destination image in the guest) to confirm
  P6.
- **E2. B5, B7 and Q1 need no card.** Every one of the 209 cases passes on
  RADV. The refusals of GZ32n's B5 and GZ32o's Q1 are of llvmpipe only, as
  those sections said.
- **E3. S4's 2-sample resolves of 4-component 32-bit formats pass on
  RADV** (the 6 above), which GZ31u could check on lavapipe only for 4
  samples. S4 needs no more work.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets`:

```
GZ28_BATCH=0 GZ28_DIR=<work folder> GZ28_NAMES=<absolute path of measure/gz32p/names-b5-api.txt> hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 '' 1
GZ28_BATCH=1 GZ28_PRINT=1 GZ28_DIR=<work folder> GZ28_NAMES=<absolute path of measure/gz32p/names-b1-api.txt> hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 '' 1
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_PRINT=1 VMLAB_HV_TEST_APPLE_GZ28_IMAGES=1 GZ28_TIMEOUT=3600 GZ28_DIR=<work folder> GZ28_NAMES=<absolute path of measure/gz32p/names-b1-api.txt> hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 '' 1
python3 hv/docs/plans/phase-asahi/measure/gz32p/compare.py hv/docs/plans/phase-asahi/measure hv/docs/plans/phase-asahi/measure/gz32p/names-b5-api.txt hv/docs/plans/phase-asahi/measure/gz32p/radv-b5-api.txt.gz
python3 hv/docs/plans/phase-asahi/measure/gz32p/masks.py hv/docs/plans/phase-asahi/measure/gz32p/lavapipe-b1-api-images.txt.gz
```

On helios `b2189/b2189-run.sh <list> <names file> [<batch>] [<print>]`
runs one list on RADV, `b2189/b2189-all.sh` the six runs of P1 one after
the other, and `b2189/b2189-lvp.sh <list> <names file>` one start a case on
lavapipe with `GZ28_PRINT=1`.

## GZ32o: the rerun of the GZ31 sample on `next`, part 2, on lavapipe (card #2175)

Codes `T1` to `T8` and `Q1` to `Q5` belong to this section. No model code
changed. No Apple file is in the repo or in CI (C2).

**Went back from Pass: no case, once lavapipe's sample counts are taken
out.** 18 cases of the sample fail now whose last recorded result was
Pass. All 18 are cases of 2 samples, and their first line is llvmpipe's
limit, not a change of the model (T5, T6):

- Last recorded Pass on lavapipe, and Pass again in a start of their own
  (T6), so not a regression: the batch reads memory that a refused render
  did not write (GZ31x's X6 and X7):
  - `rasterization.interpolation_multisample_2_bit.non_strict_lines`
    (GZ31k): "the renderer: a render pass of N samples, which llvmpipe
    ... does not give every colour framebuffer (GZ26b2c)".
  - `renderpasses.renderpass1.suballocation.multisample_resolve.r16_uint.max_attachments_8_samples_2`
    (GZ31u): the same line as a channel error.
  - `renderpasses.dynamic_rendering.primary_cmd_buff.suballocation.multisample_resolve.r16_unorm.max_attachments_4_samples_2`
    (GZ31u): the same line as a channel error.
- Last recorded Pass on RADV (GZ31h), and Fail on lavapipe in a start of
  their own too, each with the line of GZ26b2c (as a channel error but one):
  - `renderpasses.renderpass2.depth_stencil_resolve.`, all
    `samples_2.d32_sfloat_s8_uint`: `image_2d_17_1` with
    `depth_average_stencil_min_testing_stencil`,
    `depth_min_stencil_zero_testing_stencil` and (`_separate_layouts`)
    `depth_average_stencil_max_testing_stencil`; `image_2d_32_32`
    (`_separate_layouts`) with
    `compatibility_depth_average_stencil_zero_testing_stencil` and
    `depth_max_stencil_zero_testing_stencil`; `image_2d_49_13` with
    `depth_min_stencil_max_testing_stencil` and (`_separate_layouts`)
    `depth_max_stencil_zero_testing_stencil`; `image_2d_5_1` with
    `depth_min_stencil_max_testing_stencil`; `image_2d_8_32` with
    `depth_min_stencil_max_testing_stencil` and (`_separate_layouts`)
    `depth_max_stencil_zero_testing_stencil`. In the batch four of them
    had no line (T5).
  - `renderpasses.dynamic_rendering.graphics_pipeline_library.suballocation.multisample.b8g8r8a8_srgb.samples_2`
    and `.r8g8_unorm.samples_2` ("Compare failed for sample 0").
  - `renderpasses.dynamic_rendering.partial_secondary_cmd_buff.depth_stencil_resolve.samples_2.d32_sfloat_s8_uint.depth_max_stencil_min_testing_stencil`,
    and of `primary_cmd_buff.depth_stencil_resolve.samples_2.d32_sfloat_s8_uint`
    `depth_min_stencil_max_testing_depth` and (`_separate_layouts`)
    `depth_min_stencil_min_testing_depth`.

- **T1. What ran.** The sample of GZ31f (`rasterization`,
  `fragment_operations` and `clipping`, one case in 20) and of GZ31h
  (`binding_model`, `renderpasses`, `renderpasses.dynamic_rendering` and
  `robustness`, one case in 40): the same cases, 8,840, each group's set
  of case names equal to its baseline's. Each was run by
  `measure/gz28/run.sh <list> <from> 300 <every>` with
  `GZ28_LAVAPIPE=1 GZ28_BATCH=0` (one start of `deqp-vk` a slice of 300,
  GZ31x), slice after slice. `binding_model` ran as two streams of one in
  80, from 0 and from 40, which together are its one in 40.
- **T2. Where.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2175`, on the code at `52a0474b4` (`next` at the
  start of the card), on lavapipe in the throwaway archlinux container
  (MD15: `vulkan-swrast` and `mesa` 1:26.3.1-3, `vulkan-icd-loader`
  1.4.363.0-1), no host GPU and no lock. The assets are a copy of
  `/home/vmlab/src/stc/gpu-assets`; `run.sh assets` checked them (it
  built the Mesa userland and the Asahi kernel image again into
  `b2175/assets`).
- **T3. The baseline is RADV, the rerun lavapipe.** GZ31f and GZ31h ran on
  RADV. The last recorded result of a case is that of the baseline, or of
  the last card that reran it (GZ31k, GZ31t, GZ31u, GZ31v, GZ31z, GZ32a to
  GZ32c, GZ32e, GZ32g to GZ32i; their `before` runs and GZ31k's runs at
  `next` left out). Every NotSupported of the baseline is NotSupported
  again and no other case is (the guest's driver decides it, not the
  host).
- **T4. The lines** of each group are in
  `measure/gz32o/gz32o-<group>.txt.gz` (the `@R`, `@T`, `@S`, `@K` and
  `@H` lines, the `@H` lines at the level INFO that are not channel
  errors left out). `measure/gz32o/changes-<group>.txt` lists each case
  whose result word differs from its last recorded one: the two words,
  the file of the last record, the result and the first line now.
- **T5. A line can miss its case in a batch.** Four of the 2-sample
  `depth_stencil_resolve` cases of `renderpasses` gave Fail with no line
  in the batch (`@T` 0.0 s) and the line of GZ26b2c in a start of their
  own. In a start of many cases the lines of vmlab-hv go with the case
  whose `Test case` line came last (GZ31x's X3).
- **T6. The 18 cases back from Pass, again one start a case**
  (`GZ28_BATCH=1`, `GZ28_NAMES=measure/gz32o/cases-rerun-<group>.txt`):
  the three last recorded on lavapipe pass, the 15 last recorded on RADV
  fail with the line of GZ26b2c. The lines are in
  `measure/gz32o/gz32o-rerun-one-a-start.txt.gz`.
- **T7. Every case gave a result.** No case gave NoResult, no line of the
  console was cut (no `@C`), and no start was ended by a case (no `@N`).
- **T8. One slice exited 101 with all its results.** `binding_model` from
  24,000 (one in 80) recorded its 300 cases, then the runner failed on
  the guest kernel's call traces (`serial.rs:34`): an RCU stall with an
  NMI backtrace (Q5). The stream was resumed from the next slice.

### The results per group

| Group | Cases | Pass | Fail | NotSupported | Baseline Pass / Fail | Back from Pass | Fail to Pass | Fail as last recorded |
|---|---|---|---|---|---|---|---|---|
| rasterization | 754 | 157 | 1 | 596 | 155 / 3 | 1 | 0 | 0 |
| fragment_operations | 8 | 5 | 0 | 3 | 5 / 0 | 0 | 0 | 0 |
| clipping | 16 | 16 | 0 | 0 | 2 / 14 | 0 | 0 | 0 |
| binding_model | 3,662 | 2,130 | 70 | 1,462 | 1,918 / 282 | 0 | 126 | 70 |
| renderpasses | 1,300 | 673 | 38 | 589 | 684 / 27 | 11 | 0 | 27 |
| renderpasses.dynamic_rendering | 686 | 327 | 59 | 300 | 372 / 14 | 6 | 0 | 53 |
| robustness | 2,414 | 198 | 0 | 2,216 | 160 / 38 | 0 | 1 | 0 |

"Baseline" is GZ31f or GZ31h on RADV. The last three columns compare with
the last recorded result (T3): "Fail to Pass" are cases no card had rerun
since the baseline that pass now, "Fail as last recorded" are failures
that were failures at their last record too.

Against the baseline alone: `clipping`'s 14 failures pass (GZ31k),
`rasterization`'s 3 pass (GZ31k), `robustness`'s 38 pass (S5, S7 and S8 of GZ31h:
GZ31v and GZ32c), `binding_model`'s 212 of 282 pass (S1, S2 and S6 of
GZ31h: GZ31s, GZ31t, GZ31v and the cards of computed tables after them), and in `renderpasses` and
`renderpasses.dynamic_rendering` the 22 of the background program (S3,
GZ31u) and the 4-sample multisample resolves (S4) pass. What fails there
now is of 2 samples (Q1).

| Group | Starts | Case time (`@T`) | Mean `@T` | Wall time | Slowest case |
|---|---|---|---|---|---|
| rasterization | 3 | 32 s | 0.04 s | 361 s | 4.9 s |
| fragment_operations | 1 | 5 s | 0.60 s | 112 s | 3.5 s |
| clipping | 1 | 18 s | 1.11 s | 178 s | 7.0 s |
| binding_model | 14 | 993 s | 0.27 s | 2,713 s | 31.7 s |
| renderpasses | 5 | 229 s | 0.18 s | 754 s | 5.4 s |
| renderpasses.dynamic_rendering | 3 | 125 s | 0.18 s | 380 s | 5.9 s |
| robustness | 9 | 121 s | 0.05 s | 870 s | 4.9 s |

The wall time is the sum of the slices' `run.sh` (each builds, boots and
reads the case list). Eight streams ran at once, and their first slices
shared one build. All seven groups took about 50 minutes of wall time, against
the hours of GZ31f and GZ31h. The slowest case is
`binding_model.descriptorset_random.sets8.unifindexed.noubo.nosbo.nosampledimg.storageimghigh.iublimithigh.uab.frag.noia.0`.

### The failures by first line of vmlab-hv

`binding_model` (all `descriptorset_random` but two):

| Cases | First line of vmlab-hv in the case | Groups |
|---|---|---|
| 53 | the descriptor of a texture at a computed offset at X: no entry at level N (draw 49, kernel 4) | `sets4` 31, `sets8` 22 |
| 6 | the PBE descriptor at a computed offset at X: no entry at level N (draw 3, kernel 3) | `sets4` |
| 3 | computed texture N: a Texture whose Channels is X, which has no name in Channels (draw 2, kernel 1) | `sets4` |
| 2 | draw N: the vertex shader at X, computed texture N: a key of tag X, which no sample of the program has | `shader_access.primary_cmd_buf` 1, `secondary_cmd_buf` 1 |
| 2 | draw N: the fragment shader at X: the PBE descriptor at a computed offset at X: a written image: a linear image with mipmaps | `sets4` |
| 2 | GX16: draw N took N sample(s) of textures at computed offsets its probe did not see (rung N of GD18): they gave zero | `sets4` |
| 1 | smpi: a sample at a computed offset at byte N of its part, past the N a key's tag holds | `sets8` |
| 1 | the kernel of the launch at X, computed texture N: a Texture with bits X of byte N set, which no field has | `sets4` |

Each of the 70 failed in GZ31h too. 39 of them had S1's line there, 23
S2's, 2 the state slot of S6, and the other 6 already the line of now or
of GX16.

`renderpasses`, `renderpasses.dynamic_rendering` and `rasterization`:

| Cases | First line of vmlab-hv in the case |
|---|---|
| 91 | a render pass of N samples, which llvmpipe (LLVM N.N.N, N bits) does not give every colour framebuffer (GZ26b2c), 86 of them as a channel error (`renderpasses` 33, `dynamic_rendering` 57, `rasterization` 1) |
| 4 | (no line of vmlab-hv) in the batch, the line above in a start of their own (T5) |
| 2 | a texture of `R16G16B16A16_SINT` or `_SNORM` of N samples, which llvmpipe has no host image of (GZ26b2d) |
| 1 | a render of N layers with a depth or stencil buffer, which the renderer does not draw yet (GZ26b2b), as in GZ31h |

`fragment_operations`, `clipping` and `robustness` failed no case.

### The causes for the leader to card

- **Q1. llvmpipe has no colour framebuffer and no image of 2 samples**
  (GZ26b2c, GZ26b2d; `vulkan.rs`): 97 cases, every failure of
  `renderpasses` (38), of `renderpasses.dynamic_rendering` but one (58) and
  of `rasterization` (1), the 4 with no line of T5 among them. A limit of the
  host, not of the model: these cases can be judged only on a GPU with
  2-sample images (RADV). It covers the 15 cases back from Pass on RADV.
- **Q2. A computed descriptor at an address that is not mapped** ("the
  descriptor of a texture at a computed offset at X: no entry at level
  N", and the PBE descriptor's): 59 of `binding_model`, all
  `descriptorset_random` (`sets4` 37, `sets8` 22), in fragment shaders and
  kernels. First look: `draw::read_table` (`draw.rs`) reads the descriptor
  at each key the probe found, and one key whose address has no entry
  (all at `0x30ffe…` to `0x30fff…`, level 1) refuses the whole draw. The
  key's address (`translate::key_address`) is outside every mapping: a
  key the probe computed from an index past the array the set binds, or
  a wrong address from the key. Before, these cases stopped earlier, at
  S1 and S2, which are fixed.
- **Q3. The smaller lines of computed textures**: 11 of `binding_model`
  (the rows of 3, 2, 2, 2, 1 and 1 above): a texture word with an unnamed
  Channels value or with bits no field has (`cmdbuf.rs`), a key whose tag
  no sample of the vertex program has (`draw.rs`), a written image that is
  linear with mipmaps (`image.rs`), GX16's unseen samples (`vulkan.rs`) and
  a computed sample past its key's tag (`translate/sample.rs`). Most
  likely garbage descriptors of the same wrong keys as Q2; the two of
  `shader_access` are vertex shaders and not of `descriptorset_random`.
- **Q4. A layered render with a depth or stencil buffer** (GZ26b2b): 1 of
  `renderpasses.dynamic_rendering`, the same case as in GZ31h.
- **Q5. A long render on lavapipe stops a vCPU.** The renderer runs on the
  thread of the vCPU that rang the doorbell (the lines name `vcpu-N`), so
  a render of tens of seconds (`binding_model`'s slowest cases, 17 to 32
  s) holds that vCPU. The guest's kernel logged 63 GPU timeouts (56 in
  `binding_model`) and once an RCU stall with an NMI backtrace ("these
  CPUS still haven't responded to the NMI: 4"), which the runner fails on
  (T8). Each case still gave its result, but the stall alone fails the
  run. Not seen on RADV in GZ31h, where no case took more than 5.9 s.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets`:

```
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh rasterization 0 300 20
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 300 80
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 40 300 80
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh robustness 0 300 40
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32o/cases-rerun-renderpasses.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh renderpasses 0 '' 1
python3 hv/docs/plans/phase-asahi/measure/gz28/table.py hv/docs/plans/phase-asahi/measure/gz32o/gz32o-binding_model.txt.gz 3
```

Each next slice starts at `<from>` plus `<every>` times the cases of the
slice before. On helios `b2175-go.sh <every> <from> 300 <list> <cases of
the list>` runs a stream of slices detached, `b2175-pack.sh <list>` makes
the file of T4, and `b2175-compare.py <measure dir> <file> <prefix>`
compares it with the last recorded results.

## GZ32n: the rerun of the GZ31 sample on next, part 1, on lavapipe (card #2174)

Codes `N1` to `N8` and `B1` to `B7` are new and belong to this section.
No model code changed. No Apple file is in the repo or in CI (C2).

### The cases that went back from Pass

128 cases of `api` passed in their last record and fail now. Each fails
again in a start of `deqp-vk` of its own (N5) except 9. All 128 are in
`measure/gz32n/back-from-pass.txt` with their first line of vmlab-hv in the
run and alone. Every one of their last records is a RADV run (GZ31's
`api.txt.gz`, GZ31b's `image_clearing.txt.gz`, GZ31e's `c6-rerun.txt.gz`
and `c2-gz31e.txt.gz`). No case of the other seven groups went back from
Pass.

| Cases | Alone | First line of vmlab-hv, alone |
|---|---|---|
| 49 | Fail | the renderer: render target N: R8_SRGB, which llvmpipe (LLVM N.N.N, N bits) does not render to () |
| 29 | Fail | the renderer: render target N: R8G8_SRGB, which llvmpipe ... does not render to () |
| 26 | Fail | the renderer: a render pass of N samples, which llvmpipe ... does not give every colour framebuffer (TYPE_1 / TYPE_4 / TYPE_8) (GZ26b2c) |
| 5 | Fail | the renderer: llvmpipe ... samples no image of R8_SRGB |
| 3 | Fail | the renderer: llvmpipe ... samples no image of R8G8_SRGB |
| 7 | Fail | (no line of vmlab-hv), "CopiesAndBlitting test" |
| 9 | Pass | (5 with the line of 2 samples above, 1 with the line of R8G8_SRGB, 3 with none) |

The 112 cases of the first five rows are the host's: vmlab-hv refuses the
render or the sampled image by name because llvmpipe has no such
attachment or image, as GZ26b2c and GZ31i describe, and RADV has them.
They are no regression of the model. The 16 others, by name:

- The 7 copies into `b10g11r11_ufloat_pack32`, no line of vmlab-hv, Fail
  alone too (B1):
  `api.copy_and_blit.copy_commands2.image_to_image.all_formats.color.2d_to_2d.r32_sfloat.b10g11r11_ufloat_pack32.general_general`,
  `api.copy_and_blit.core.image_to_image.all_formats.color.2d_to_2d.r16g16_sfloat.b10g11r11_ufloat_pack32.optimal_general`,
  `...r16g16_snorm.b10g11r11_ufloat_pack32.optimal_general`,
  `...r16g16_unorm.b10g11r11_ufloat_pack32.optimal_general`,
  `...r8g8b8a8_srgb.b10g11r11_ufloat_pack32.optimal_general`,
  `...r8g8b8a8_unorm.b10g11r11_ufloat_pack32.optimal_general` (these five
  of `core`) and
  `api.copy_and_blit.dedicated_allocation.image_to_image.all_formats.color.2d_to_2d.r32_sfloat.b10g11r11_ufloat_pack32.general_optimal`.
- The 9 that pass alone (N6):
  `api.copy_and_blit.core.depth_stencil_msaa_copy.array_to_array.s8_uint_S_2_bit`,
  `...core.depth_stencil_msaa_copy.partial.d32_sfloat_D_2_bit`,
  `...core.depth_stencil_msaa_copy.whole.d32_sfloat_optimal_general_D_2_bit`,
  `...core.depth_stencil_msaa_copy.whole.s8_uint_optimal_optimal_S_2_bit`,
  `...dedicated_allocation.depth_stencil_msaa_copy.array_to_array.s8_uint_S_2_bit`
  (each refused as a render pass of 2 samples in the run, "Result image is
  incorrect" or "Color value mismatch"),
  `api.copy_and_blit.dedicated_allocation.blit_image.simple_tests.mirror_xy.linear`
  (GD6's solid tile in the run),
  `api.image_clearing.core.clear_color_attachment.single_layer.r8g8_srgb_64x11_clamp_input`,
  `api.image_clearing.dedicated_allocation.clear_color_image.2d.optimal.multiple_layers.r16g16_sfloat_33x128`
  and `...multiple_layers.r16g16_uint_33x128` (no line, "Color value
  mismatch! Ref:(0, 0, 0, 0)").

- **N1. What ran.** The sample of GZ31 for each group of the card, with
  the same rate and start as its baseline: `api` at one case in 20 from 0
  (GZ31, 16,112 cases), `memory`, `ssbo` and `ubo` at one in 20 (GZ31f,
  314, 612 and 662), `pipeline.monolithic` at one in 200 (GZ31f, 1,491),
  `image` and `synchronization` at one in 40 (GZ31g, 3,395 and 1,621) and
  `spirv_assembly` at one in 80 (GZ31q, 771): 24,978 cases. A group was
  split into streams at a multiple of its rate (`api` at one in 80 from
  0, 20, 40 and 60, `image` at one in 80 from 0 and 40,
  `pipeline.monolithic` at one in 400 from 0 and 200), which is the same
  set of cases, in slices of 400 to 1,000, each slice in one start of
  `deqp-vk` (`GZ28_BATCH=0`, GZ31x), thirteen streams side by side.
- **N2. Where.** On helios on 2026-12-13, 13:36 to 14:17, in the work
  folder `/home/vmlab/src/stc/b2174`, on the code at `52a0474b4` (`next`
  at the start of the card; the commits after it change only this
  report and `measure/gz32n/`), on lavapipe in the throwaway archlinux
  container (`GZ28_LAVAPIPE=1`: `vulkan-swrast` and `mesa` 26.3.1-3,
  `vulkan-icd-loader` 1.4.363.0-1, LLVM 23.1.5), with no host GPU, no
  render node and no lock (MD15). The assets are a copy of
  `/home/vmlab/src/stc/gpu-assets`. Every slice exited 0; no case was
  without a result, none was run again after a start ended (`@N`) and
  no kernel line cut a line of the console (`@C`).
- **N3. The last recorded result** of a case is that of the last file
  that has it in the list `RECORDS` of `measure/gz32n/compare.py`: the
  baseline files first (GZ31, GZ31f, GZ31g, GZ31q, on RADV but GZ31q),
  then the files of each card that ran it again since, in card order, on
  RADV or on lavapipe. Runs of the code before a fix (`before`) and runs
  with a pinned budget of a render's steps are left out. Most of `api`
  was last recorded on RADV, so a comparison there is also one of the
  host (N4).
- **N4. The host differs for `api`.** Of the 16,112 cases of `api`,
  15,622 have a record, most from GZ31 on RADV. The other 490 are of
  `api.copy_and_blit.core.blit_image`: 500 cases of GZ31's sample there
  are not at a multiple of 20 of the list (a slice of GZ31 resumed after
  a timeout at another offset), so the two samples differ in 500 names
  each, and 10 of the 490 have a record of another card. Every group but
  `api` was compared to a sample of the same cases.
- **N5. The failures were run again alone.** The 226 failures of `api`
  and the 24 of `pipeline.monolithic` ran again by name, one start of
  `deqp-vk` a case (`GZ28_BATCH=1`), on the same code and container. The
  lines are in `measure/gz32n/rerun-<group>.txt.gz`. In `api` 216 failed
  again and 10 passed (the 9 above and
  `image_clearing.dedicated_allocation.clear_color_attachment.single_layer.a2r10g10b10_unorm_pack32_64x11_clamp_input_sample_count_2`,
  X6 of GZ31x); every failure of `pipeline.monolithic` failed again.
- **N6. A start of many cases is not one of one case.** Two effects of
  the batch mode, X6 and X7 of GZ31x and X3's attribution:
  - 10 cases of `api` pass alone and fail in a start of many. In 7 of
    them a render of 2 samples or of an `R8G8_SRGB` target is refused
    alone too, so the case reads memory that the refused render never
    wrote, which in a start of many holds what an earlier case left (X6
    and X7). The other 3 (`mirror_xy.linear` and the two
    `clear_color_image` cases of `r16g16`) have no line alone; why they
    fail in a start of many was not looked into.
  - Lines of vmlab-hv can land on another case of the same start. 6 of
    the 24 failures of `pipeline.monolithic` have no line in the run and
    a refusal of llvmpipe alone; of the 67 of `api` with no line in the
    run, 56 have one alone (52 a refusal of llvmpipe, 4 GZ26b2b's). 4
    passing cases of `pipeline.monolithic` carry a refusal of llvmpipe,
    a case of `r8_snorm` that of `R8G8_SRGB`. The tables below of the
    first line are taken from the runs alone (N5) where they differ.
- **N7. The lines** of each group are in `measure/gz32n/<group>.txt.gz`
  (the `@R`, `@T`, `@S` and `@H` lines, the `@H` lines at the level INFO
  that are not channel errors left out, as GZ31 did).
  `measure/gz32n/compare.py <measure dir> <depth> <lines>...` gives the
  tables, and `measure/gz32n/times.py <lines>...` the times.
- **N8. Time.** The thirteen streams took 41 minutes of wall time, most of
  it the builds of each slice and the reading of `api`'s list of 322,237
  names; the cases took 42 minutes of case time in all.

### The results per group

| Group | Cases | Pass | Fail | NotSupported | Back from Pass | Fail to Pass | Last recorded (Pass / Fail / NotSupported) |
|---|---|---|---|---|---|---|---|
| api | 16,112 | 5,109 | 226 | 10,777 | 128 | 36 | 5,103 / 132 / 10,387 of 15,622 |
| memory | 314 | 247 | 0 | 67 | 0 | 0 | 247 / 0 / 67 |
| ssbo | 612 | 609 | 0 | 3 | 0 | 0 | 609 / 0 / 3 |
| ubo | 662 | 501 | 0 | 161 | 0 | 0 | 501 / 0 / 161 |
| image | 3,395 | 1,377 | 1 | 2,017 | 0 | 0 | 1,377 / 1 / 2,017 |
| synchronization | 1,621 | 361 | 0 | 1,260 | 0 | 0 | 361 / 0 / 1,260 |
| spirv_assembly | 771 | 356 | 0 | 415 | 0 | 20 | 336 / 20 / 415 |
| pipeline.monolithic | 1,491 | 624 | 24 | 843 | 0 | 14 | 610 / 38 / 843 |
| **all** | 24,978 | 9,184 | 251 | 15,543 | 128 | 70 | 9,144 / 191 / 15,153 of 24,488 |

No case gave another result than Pass, Fail and NotSupported, and no
case changed from or to NotSupported. Against the first baseline of each
group (before every fix since): `memory` was 246 / 1 / 67, `image`
1,219 / 159 / 2,017, `synchronization` 300 / 61 / 1,260,
`spirv_assembly` 316 / 40 / 415, `pipeline.monolithic` 614 / 34 / 843
and `api` 3,397 / 1,934 / 10,781 (on RADV).

- The 20 of `spirv_assembly` that pass now are `type.vec3` and
  `type.vec4` cases of `_frag` (R1 of GZ31q) that last failed in GZ31y's
  run: GZ32l's render in parts runs them.
- The 14 of `pipeline.monolithic` are `vertex_input` cases that last
  failed in GZ31k's run.
- The 36 of `api` are 33 of `image_clearing` and 3 of `copy_and_blit`.

`api` one level deeper:

| Group | Cases | Pass | Fail | NotSupported | Back from Pass | Fail to Pass |
|---|---|---|---|---|---|---|
| api.copy_and_blit.copy_commands2 | 1,939 | 456 | 63 | 1,420 | 29 | 0 |
| api.copy_and_blit.core | 9,374 | 2,730 | 59 | 6,585 | 31 | 3 |
| api.copy_and_blit.dedicated_allocation | 1,568 | 479 | 54 | 1,035 | 31 | 0 |
| api.copy_and_blit (the other five) | 117 | 3 | 0 | 114 | 0 | 0 |
| api.image_clearing.core | 1,119 | 410 | 20 | 689 | 14 | 13 |
| api.image_clearing.dedicated_allocation | 1,119 | 395 | 29 | 695 | 23 | 20 |
| api.external | 28 | 11 | 1 | 16 | 0 | 0 |
| api (the other 18 groups) | 848 | 625 | 0 | 223 | 0 | 0 |

### The failures by first line of vmlab-hv

The 251 failures of the run, the first line taken from the runs alone
(N5) for `api` and `pipeline.monolithic`; `image` has the one failure of
the last record. The rows with llvmpipe in them are the host's.

| Group | Result alone | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| api | Fail | 83 | the renderer: render target N: E5B9G9R9_UFLOAT_PACK32, which llvmpipe ... does not render to (...) |
| api | Fail | 51 | the renderer: render target N: R8_SRGB, which llvmpipe ... does not render to () |
| api | Fail | 29 | the renderer: render target N: R8G8_SRGB, which llvmpipe ... does not render to () |
| api | Fail | 30 | the renderer: a render pass of N samples, which llvmpipe ... does not give every colour framebuffer (...) (GZ26b2c) |
| api | Fail | 5 | the renderer: llvmpipe ... samples no image of R8_SRGB |
| api | Fail | 3 | the renderer: llvmpipe ... samples no image of R8G8_SRGB |
| api | Fail | 6 | the renderer: a render of N layers with a depth or stencil buffer, which the renderer does not draw yet (GZ26b2b) |
| api | Fail | 8 | (no line of vmlab-hv): 7 copies into `b10g11r11_ufloat_pack32` and `core.image_to_image...b10g11r11_ufloat_pack32.e5b9g9r9_ufloat_pack32.optimal_general` |
| api | Fail | 1 | (no line of vmlab-hv): `external.memory.opaque_fd...send_over_socket`, "Failed to create socket pair" |
| api | Pass | 10 | (N6) |
| pipeline.monolithic | Fail | 7 | the renderer: llvmpipe ... samples no image of R8G8_SRGB |
| pipeline.monolithic | Fail | 6 | the renderer: llvmpipe ... samples no image of R8_SRGB |
| pipeline.monolithic | Fail | 5 | the renderer: a render pass of N samples, which llvmpipe ... (GZ26b2c) |
| pipeline.monolithic | Fail | 3 | the renderer: render target N: R8G8_SRGB, which llvmpipe ... does not render to () |
| pipeline.monolithic | Fail | 1 | the renderer: render target N: R8_SRGB, which llvmpipe ... does not render to () |
| pipeline.monolithic | Fail | 1 | the renderer: draw N: the fragment shader at X: the loaded image of slot N: a loaded image: compressed |
| pipeline.monolithic | Fail | 1 | the renderer: sample locations X at N sample(s), set by the program: the renderer draws only the standard locations, with no VK_EXT_sample_locations on the host (GH16, GX18) |
| image | Fail | 1 | (no line of vmlab-hv): `queue_transfer.2d.16x15x16.e5b9g9r9_ufloat_pack32`, R3 of GZ31r |

Each line is shown without the prefix `apple/agx@N:` and, where it has
one, `a channel error on pipe N (slot N, value X):`, which the tables of
`compare.py` keep apart.

### The causes for the leader to card

- **B1. Copies into `b10g11r11_ufloat_pack32` on lavapipe, no line**: 7
  cases of `api.copy_and_blit.*.image_to_image` that passed on RADV in
  GZ31e and fail on lavapipe alone ("CopiesAndBlitting test"), the only
  cases back from Pass with no named cause. Like the `e5b9g9r9` copies of
  R3 of GZ31r the format is a small float that Mesa copies through
  floats; that the host's conversion of the copy's random bytes differs
  between llvmpipe and RADV is a first guess. A run of the 7 on RADV, and
  one with `GZ28_PRINT=1` for the differing texels, decides between the
  host and the model.
- **B2. A compressed texture in a fragment shader's read-write load**
  ("a loaded image: compressed", `WrittenImage::from_texture` in
  `image.rs`): 1 case,
  `pipeline.monolithic.multisample.misc.multi_subpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r32g32b32a32_uint_d16_unorm.random_52`.
  It failed in GZ31k on an earlier refusal (`smpi` of a multisampled
  dimension), so the fixes since moved it to this one; the model refuses
  a texture with an acceleration buffer as a storage image of the host.
- **B3. A layered render with a depth or stencil buffer** (GZ26b2b): 6
  cases of `api.image_clearing` (`partial_clear_depth_stencil_attachment`
  and `clear_depth_stencil_attachment` of `multiple_layers` and
  `cube_layers`), the model's; each failed in its last record too
  (GZ31e on RADV, GZ31x).
- **B4. The batch mode's attribution of lines and order** (N6): 10 cases
  of `api` that pass alone, and lines on the wrong case in a start of
  many. It is of the runner (`s1_apple.rs`), not of the model; a rerun
  alone of the failures, as N5, gives the true first line.
- **B5. The host's formats and samples on lavapipe**: `R8_SRGB`,
  `R8G8_SRGB` and `E5B9G9R9_UFLOAT_PACK32` attachments, `R8_SRGB` and
  `R8G8_SRGB` sampled images and render passes of 2 samples: 201 of
  `api`, 22 of `pipeline.monolithic`. vmlab-hv refuses them by name, as
  it should on this host; they run on RADV.
- **B6. Known and left**: the `e5b9g9r9` copy of `image.queue_transfer`
  and `b10g11r11` to `e5b9g9r9` of `api` (R3 of GZ31r, Mesa's own
  expected failures), sample locations of the program (GH16, GX18) and
  the socket pair of `external.memory.opaque_fd` in the guest, each as
  in its last record.
- **B7. Not run on this card**: RADV. The 112 cases back from Pass by
  the host's refusals (B5) and B1 need a RADV run to say that the model
  still passes them there; this card may not use the host GPU.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 1000 80
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_NAMES=<absolute path of measure/gz32n/names-fail-api.txt> hv/docs/plans/phase-asahi/measure/gz28/run.sh api
python3 hv/docs/plans/phase-asahi/measure/gz32n/compare.py hv/docs/plans/phase-asahi/measure 2 hv/docs/plans/phase-asahi/measure/gz32n/api.txt.gz
```

Each next slice of a stream starts at `<from>` plus `<every>` times the
cases of the slice before. On helios `b2174/b2174-run.sh <every> <start>
<slice> <list>` runs the slices of one stream and resumes from
`b2174/next-<list>-<start>`, `b2174/b2174-go.sh` starts one detached,
`b2174/b2174-names.sh <list> <names> <label>` runs the second command and
`b2174/b2174-pack.sh <list> [<files>]` makes the `.txt.gz` of N7.

## GZ32l (design row GZ31t): a render past its step budget runs in parts by screen regions (card #2165)

Codes `P1` to `P12` belong to this section. Its sources are GD29 to GD31,
GF55, GU26 to GU28, GQ14 and GQ16 of `GS1-GPU.md`, and Y5 of GZ31y, A3
of GZ32a, K4 of GZ32i and L2 of GZ32j. GQ14 was answered by the operator
(O1, `MAX_RENDER_PARTS` = 4,096) and GQ16 by the board lead (O1); both
answers are recorded in `GS1-GPU.md`. No Apple file is in the repo or in
CI (C2). Lavapipe ran in the archlinux container of MD15 (`vulkan-swrast`
and `mesa` 26.3.1-3). On helios on 2026-12-13, work folder
`/home/vmlab/src/stc/b2165`. The renderer's code of every measured run is
that of `254253ef0`; the commits after it change tests and documents only.

- **P1. What changed.**
  - `cdm.rs`: the parts as values before the submission.
    `Region` (a rectangle of the render area, `clip` cuts a scissor to
    it), `render_part` (whole rows when a part starts a row and one fits,
    else a run within one row, as `part` cuts a launch),
    `first_render_part` (the budget at `MAX_THREAD_STEPS` a pixel, 512 at
    2^32), `thread_most_steps` and `next_render_part` (the budget at twice
    the most steps of one thread so far, at most eight times the part
    before), and `MAX_RENDER_PARTS` = 4,096.
  - The translator (`translate/kernel.rs`): a new word of the status
    buffer, `DRAW_STATUS_MOST` at byte 16, which each thread raises to its
    own count of chunks by an atomic maximum beside its add to the count,
    once a chunk. The buffer is `DRAW_STATUS_BYTES` (32).
  - `draw.rs`: `Plan::render_parts`, the two cases of GD30 and GD31 as a
    value: `FromTheStart` when a fragment program stores, `AfterRefusal`
    when none does, and `Never` with its reason.
  - `vulkan.rs`: `record_and_wait` runs the renderings once a region,
    each part one submission, the render area, the background program's
    scissor and every draw's scissor cut to the region, the host images
    kept between the parts, the write-back's read once after the last.
    After each part the status words are read and cleared (the most of a
    thread is kept), the part's device time sizes the next budget as any
    render's does (`next_budget`, not when the budget is pinned), the
    limit of the count is written again, and the host's occlusion queries
    of the part are added. A render that no fragment program of which
    stores runs whole first; when the count refuses it, its targets, its
    depth and stencil and the host images are loaded again and it runs in
    parts. A render past `MAX_RENDER_PARTS` parts is refused by name.
  - `MAX_RENDER_STEPS`, `MAX_THREAD_STEPS`, `SUBMISSION_BOUND_NS` and
    `next_budget` do not change.
  - `measure/gz28/run.sh` passes `VMLAB_HV_AGX_RENDER_STEPS` into the
    lavapipe container, which it did not before.
- **P2. GF55 checked.** Vulkan promises the order of primitives for the
  framebuffer operations of one pixel and sample (rasterization order)
  and no order between the fragments of different pixels; the stores of
  a fragment shader have no order of their own, which the model already
  makes by drawing a storing draw a primitive at a time (GZ26b4). A part
  keeps the order of the draws and of the primitives inside it. The order
  of the M1's tiles is not measured on hardware: what this repo models is
  Mesa's form of a render, the background program, the draws and the
  end-of-tile program for each tile (GF13).
- **P3. GU26 on lavapipe: a render in parts gives the bytes of the whole
  render.** Test
  `render_tests::a_render_in_parts_gives_the_bytes_of_the_whole_render`
  runs each scene whole and then in parts of 37 pixels (runs within a
  row), of one row (100) and of three rows and 11 pixels, and compares
  every byte of the scene's pages past the USC page: a 2-by-2 quad whose
  level of detail comes from derivatives (`lod_scene`, cut in two by
  every size of part), a 4-sample colour target (`spill_ms_scene`), a
  4-sample depth and stencil target (`ms_zs_scene`) and a line 4 pixels
  wide (`raster_scene`). 12 renders in 4 to 210 parts each: 0 bytes
  differ. RADV: P9.
- **P4. The tests of the parts.** `cdm_tests`:
  `the_parts_of_a_render_cover_each_pixel_once_at_every_size_and_budget`
  (7 sizes of the area from 1 by 1 to 1000 by 3, 6 budgets from 1 step to
  2^32, 4 values of the most of a thread, and two large areas),
  `a_render_part_is_sized_from_the_most_steps_of_a_thread`,
  `a_scissor_is_cut_to_the_region_of_a_part` and
  `a_render_runs_in_parts_after_a_refusal_from_the_start_or_never`.
  `kernel_tests::the_most_chunks_of_one_thread_are_the_word_beside_the_renders_count`
  for the translator. On a device:
  `a_storing_fragment_loop_past_its_budget_stores_each_element_once_in_parts`
  (two overlapping storing loops under a pinned budget of 2 million
  steps: the render runs once, in parts, and each element of the
  spilled target holds the colour of the last draw that covers it, the
  same bytes as under the whole budget), and
  `a_looping_draw_past_its_renders_budget_is_drawn_in_parts_after_the_refusal`
  (the looping triangle, which stores nothing, under 400,000 steps: whole,
  refused, then drawn in 73 parts). Two older tests of overdraw now pin
  their budget and expect the refusal in a part: sixteen layers over the
  same pixels pass the steps a part is sized for (GR26).
- **P5. The 37 cases of R1 on lavapipe: all 37 pass, at the full budget
  and at a tenth of it.** The budget pinned (`VMLAB_HV_AGX_RENDER_STEPS`)
  at 4,294,967,296 and at 429,496,729 steps, one start of `deqp-vk` a
  case. At the full budget the 7 that the count refused before (A3 of
  GZ32a) pass in 27 to 65 parts; at a tenth in 257 to 768. Every case
  counts the same steps under both budgets. No render was refused. The runs took 792 s and 761 s. The lines are
  in `measure/gz32l/lavapipe-full-budget.txt.gz` and
  `lavapipe-tenth-budget.txt.gz`; `measure/gz32l/table.py` makes the
  table below from them.
- **P6. Every one of the 37 now runs in parts, from the start**, because
  each fragment program stores (GF50): at least 4 parts at the full
  budget (512 pixels, then 4,096, then the rest) where a case ran in one
  submission before. The device time of the parts of the 30 that passed
  before is about what their one render took on lavapipe in GZ31y.
- **P7. GU27: the guest's driver waits 100 s for a job, and the model
  answers `Timeout` after 2 s.** The Asahi kernel driver
  (`drivers/gpu/drm/asahi/queue/mod.rs` of AsahiLinux/linux, branch
  `asahi` at `201be96df565`, read for facts under D3) makes each queue's
  DRM scheduler with a timeout of 100,000 ms and a hang limit of 0;
  `timed_out` logs that "things will probably break" and gives
  `NoDevice`. 4,096 parts of up to 100 ms are 409.6 s, which does not
  fit: the number that does is 1,000 parts (100 s), less the guest's own
  time. But the model halts sooner: `queue.rs` answers the guest with
  `Timeout` for a job past `JOB_TIMEOUT_NS` (2 s of host time), which is
  about 20 parts of 100 ms. On lavapipe 3 of the 37 jobs at the full
  budget (2.08 s to 2.43 s) and 4 at a tenth (2.37 s to 3.29 s) passed
  2 s; the model halted with `Timeout`, and each case still passed, as
  four of F5 of `GZ27-REPORT.md` did. **`MAX_RENDER_PARTS` stays 4,096**:
  the operator's reason for it, the bound of the host GPU that one job
  may hold, as `MAX_RESUMES` for a kernel, holds, and a lower bound would
  change no case, because the 2 s of `JOB_TIMEOUT_NS` end a job first.
  Nothing else changed for this; P11.
- **P8. GU28: what a part repeats and what it cannot.** Each part repeats
  the draws issued one primitive at a time (`MAX_SPLIT_PRIMITIVES`,
  GZ26b4), the barriers of a draw that reads the tile, and the
  background program for its region. Left refused by name, as
  `Plan::render_parts` gives `Never`: a render with a vertex program
  that stores, whose vertex stage would store once a part, which also
  covers the renderings that resume (GZ30a, `Plan::resumes_before`); a
  render whose only counting programs are vertex programs; the probe of
  a computed texture (GZ24), whose sets are one render's (the real pass
  after it may run in parts); and a thread past `MAX_THREAD_STEPS`
  (GD31). The occlusion query of a storing draw was already refused
  (GZ26b4); the queries of a render that stores nothing are added over
  its parts.
- **P9. RADV.** **RADV (`renderD129`, `RAPHAEL_MENDOCINO`, Mesa and
  `vulkan-radeon` 26.2.6-1, `vulkan-icd-loader` 1.4.363.0-1.1, kernel
  7.3.1), the 7 at the full budget, under `flock win3d-gpu-AMD1.lock`
  with `timeout 1800` (`run.sh`'s own path, RADV's ICD alone), one hold
  of 162 s: all 7 pass**, in the same parts as on lavapipe (27 to 65)
  and counting the same steps to the step. No line names a lost device,
  a ring timeout or an Xid. The longest part took 56.1 ms on the device,
  under `SUBMISSION_BOUND_NS`; the parts of a case took 305 ms to
  1,820 ms in all, and no job passed `JOB_TIMEOUT_NS`, the heaviest
  (`vec4.u64.bit_field_insert_offset8_count64`) at 1.87 s on the host,
  close to it. That is about 4 to 8 times what a render of the same steps
  took whole in GZ32a (A4: 2^32 steps in 54.5 ms to 75.3 ms): 9 ms to
  28 ms a part on average. Each part runs the vertex stage, the
  background program and the four renderings of the corner triangles
  again (GF52), and parts at the top and bottom hold few fragments; the
  share of each is not measured. The lines are in
  `measure/gz32l/radv-7-full-budget.txt.gz`. The parts tests ran on the
  same device under the lock too (filters `in_parts`,
  `overdraw_of_a_looping`, `past_the_old_share`): 9 passed, 0 failed.
  The bytes test gave 0 bytes that differ in each of the 12 renders,
  with the same counts of parts as on lavapipe (210, 70, 24 for the cut
  quad and the wide line, 32, 11, 4 for the two multisampled targets).
  The looping triangle drew in 73 parts with no zero pixel, so L5 of
  #2164 did not show here, and the storing loop ran in 12 parts.
- **P10. The 7 are heavier than GF53 estimated.** Their counts over
  all the parts, over the 8,192 fragments of A4 of GZ32a, are 0.77 to
  1.91 million steps a fragment (`vec4.u64.bit_field_insert_offset8_count64`
  the most, 15.6 thousand million steps in all, 3.6 times the budget),
  where GF53 estimated at most 1,024,000. A part is sized at twice the
  most of one thread, so the heaviest render takes about 1,100 pixels a
  part and 65 parts, where GD30 estimated about 33 for the heaviest.
  `cdm_tests::a_render_part_is_sized_from_the_most_steps_of_a_thread`
  gives 16 parts for a thread of 458,240 steps (Y5).
- **P11. For the leader to card:** `JOB_TIMEOUT_NS` (2 s) against a
  render in parts. The model answers `Timeout` to a job that the host
  rendered whole, and on a host whose renders are slow (lavapipe, P7) a
  render in parts passes it. Raising it to the guest's 100 s, or
  counting device time only, is a design question that this card does
  not answer.
  Card #2172 (GZ32m) answers it: GD32 and GQ17 of the subsection "The
  time of a job that runs in parts, and a part the count refuses" of
  `GS1-GPU.md`.
- **P12. Left open.** GR26 stands: a part grown on empty or light
  pixels can reach heavy or overdrawn ones and be refused by the count;
  the tests of overdraw show it.
  Card #2172 (GZ32m): GD33 and GD34 of the same subsection.

The 37 on lavapipe: the result, the parts, the steps the count took over
all the parts, the device time of all the parts and of the longest in
ms, and whether the job passed `JOB_TIMEOUT_NS`.

| Case (`type.`) | Steps | Full: result, parts | Full: device ms, longest | Full: past 2 s | Tenth: result, parts | Tenth: device ms, longest | Tenth: past 2 s |
|---|---|---|---|---|---|---|---|
| `vec2.i16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | Pass, 5 | 398.6, 256.8 | no | Pass, 31 | 391.6, 235.4 | no |
| `vec2.i32.bit_field_s_extract_offset64_count64_frag` | 744,488,960 | Pass, 5 | 130.0, 68.7 | no | Pass, 31 | 125.7, 56.4 | no |
| `vec2.i64.bit_field_insert_offset8_count16_frag` | 1,199,570,944 | Pass, 7 | 439.7, 334.9 | no | Pass, 53 | 436.0, 264.6 | no |
| `vec2.i64.clamp_frag` | 2,648,702,976 | Pass, 12 | 372.1, 104.1 | no | Pass, 130 | 792.1, 93.2 | no |
| `vec2.i8.bit_field_insert_offset16_count16_frag` | 1,042,284,544 | Pass, 6 | 179.2, 66.4 | no | Pass, 45 | 185.4, 59.1 | no |
| `vec2.i8.bit_field_u_extract_offset64_count16_frag` | 811,597,824 | Pass, 5 | 150.9, 55.5 | no | Pass, 35 | 157.0, 51.6 | no |
| `vec2.u16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | Pass, 5 | 161.7, 74.7 | no | Pass, 31 | 151.2, 16.8 | no |
| `vec2.u32.bit_field_u_extract_offset32_count64_frag` | 738,197,504 | Pass, 5 | 114.2, 59.7 | no | Pass, 31 | 137.3, 62.0 | no |
| `vec2.u64.bit_field_u_extract_offset16_count16_frag` | 979,369,984 | Pass, 6 | 196.3, 99.1 | no | Pass, 39 | 243.2, 114.0 | no |
| `vec2.u8.bit_field_s_extract_offset64_count8_frag` | 859,832,320 | Pass, 6 | 156.6, 62.8 | no | Pass, 39 | 189.1, 79.5 | no |
| `vec3.i16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | Pass, 9 | 513.3, 167.9 | no | Pass, 87 | 576.6, 82.4 | no |
| `vec3.i16.div_frag` | 304,087,040 | Pass, 4 | 273.3, 110.4 | no | Pass, 15 | 167.3, 71.6 | no |
| `vec3.i16.shift_right_logical_shift32_frag` | 268,435,456 | Pass, 4 | 157.7, 73.3 | no | Pass, 13 | 168.3, 70.4 | no |
| `vec3.i32.bit_field_s_extract_offset16_count32_frag` | 1,709,178,880 | Pass, 8 | 208.2, 69.7 | no | Pass, 66 | 288.3, 69.4 | no |
| `vec3.i64.bit_field_insert_offset16_count8_frag` (one of the 7) | 6,316,621,824 | Pass, 27 | 509.3, 132.4 | no | Pass, 257 | 871.6, 126.1 | no |
| `vec3.i64.bit_field_u_extract_offset64_count8_frag` | 3,349,151,744 | Pass, 14 | 355.6, 115.0 | no | Pass, 130 | 542.8, 100.9 | no |
| `vec3.i64.sub_frag` | 553,648,128 | Pass, 4 | 143.3, 98.7 | no | Pass, 24 | 172.1, 110.0 | no |
| `vec3.i8.bit_field_s_extract_offset8_count8_frag` | 1,956,642,816 | Pass, 9 | 525.1, 149.9 | no | Pass, 87 | 613.1, 78.3 | no |
| `vec3.i8.shift_right_arithmetic_shift16_frag` | 306,184,192 | Pass, 4 | 163.5, 74.1 | no | Pass, 15 | 215.0, 97.2 | no |
| `vec3.u16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | Pass, 9 | 444.2, 169.2 | no | Pass, 87 | 502.8, 22.0 | no |
| `vec3.u32.bit_field_s_extract_offset8_count32_frag` | 1,721,761,792 | Pass, 9 | 224.0, 73.6 | no | Pass, 87 | 273.5, 66.8 | no |
| `vec3.u64.bit_field_s_extract_offset32_count8_frag` | 3,384,803,328 | Pass, 14 | 348.1, 110.6 | no | Pass, 130 | 532.4, 96.6 | no |
| `vec3.u64.sgreaterthanequal_frag` | 559,939,584 | Pass, 4 | 144.2, 98.0 | no | Pass, 24 | 168.8, 103.8 | no |
| `vec3.u8.bit_field_s_extract_offset16_count64_frag` | 2,004,877,312 | Pass, 9 | 519.9, 173.3 | no | Pass, 87 | 622.7, 80.4 | no |
| `vec3.u8.mod_frag` | 360,710,144 | Pass, 4 | 208.0, 106.0 | no | Pass, 17 | 242.8, 119.4 | no |
| `vec4.i16.bit_field_insert_offset8_count16_frag` (one of the 7) | 8,011,120,640 | Pass, 33 | 2206.9, 233.6 | yes | Pass, 512 | 3231.4, 137.9 | yes |
| `vec4.i32.bit_field_insert_offset64_count16_frag` (one of the 7) | 7,969,177,600 | Pass, 33 | 792.5, 117.8 | no | Pass, 512 | 1482.6, 102.6 | no |
| `vec4.i32.ulessthan_frag` | 343,932,928 | Pass, 4 | 109.7, 71.5 | no | Pass, 17 | 127.6, 77.7 | no |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` (one of the 7) | 6,354,370,560 | Pass, 27 | 559.9, 125.3 | no | Pass, 257 | 978.8, 129.1 | no |
| `vec4.i64.shift_right_arithmetic_shift8_frag` | 899,678,208 | Pass, 6 | 190.4, 120.7 | no | Pass, 39 | 223.4, 126.1 | no |
| `vec4.i8.bit_field_s_extract_offset32_count64_frag` | 3,753,902,080 | Pass, 16 | 1055.3, 215.3 | no | Pass, 257 | 1504.1, 97.4 | no |
| `vec4.u16.bit_field_insert_offset8_count16_frag` (one of the 7) | 8,011,120,640 | Pass, 33 | 2076.9, 236.4 | yes | Pass, 512 | 2924.3, 33.1 | yes |
| `vec4.u32.bit_field_s_extract_offset32_count16_frag` | 3,103,784,960 | Pass, 13 | 350.4, 77.0 | no | Pass, 130 | 664.5, 82.9 | no |
| `vec4.u32.min_frag` | 343,932,928 | Pass, 4 | 111.4, 73.2 | no | Pass, 17 | 133.7, 83.3 | no |
| `vec4.u64.bit_field_insert_offset8_count64_frag` (one of the 7) | 15,644,753,920 | Pass, 65 | 1244.1, 199.6 | no | Pass, 768 | 2292.6, 162.6 | yes |
| `vec4.u8.bit_field_insert_offset64_count32_frag` (one of the 7) | 8,724,152,320 | Pass, 38 | 2331.2, 239.1 | yes | Pass, 514 | 3093.6, 152.1 | yes |
| `vec4.u8.bitwise_and_frag` | 356,515,840 | Pass, 4 | 239.4, 91.1 | no | Pass, 17 | 242.1, 84.0 | no |

The 7 on RADV at the full budget: the parts, the device time of all the
parts and of the longest, and the render pass on the host, in ms.

| Case (`type.`) | Result | Parts | Device, all | Device, longest | Render pass, host |
|---|---|---|---|---|---|
| `vec3.i64.bit_field_insert_offset16_count8_frag` | Pass | 27 | 308.0 | 22.3 | 1528.1 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | Pass | 33 | 640.0 | 36.7 | 662.0 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | Pass | 33 | 626.4 | 36.0 | 646.7 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | Pass | 27 | 305.0 | 22.3 | 329.5 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | Pass | 33 | 640.0 | 36.8 | 647.4 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | Pass | 65 | 1819.9 | 56.1 | 1871.7 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | Pass | 38 | 722.8 | 37.1 | 748.9 |

The render pass of the first case on the host holds RADV's start-up of
the device (A5 of GZ32a).

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_BATCH=1 VMLAB_HV_AGX_RENDER_STEPS=<steps> GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32a/names-37.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
GZ28_BATCH=1 VMLAB_HV_AGX_RENDER_STEPS=4294967296 GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32l/names-7.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
hv/docs/plans/phase-asahi/measure/gz32l/table.py <work folder>/results/<run>.txt
```

On helios `b2165-37.sh <label> <steps> [<names>] [radv]` runs the first
two, `b2165-dev.sh` builds the device tests and `b2165-lvp-set.sh` and
`b2165-radv-set.sh <tag> <filter>...` run them on lavapipe and on RADV.

## GZ32g: a load at a computed offset of an image the same program writes, by address (B8 of GZ32b, N1 of GZ31t, card #2152)

Codes `G1` to `G6` belong to this section. `B7` and `B8` are those of
GZ32b, `Z5` and `Z8` those of GZ31z. No Apple file is in the repo or in CI
(C2). The card ran on lavapipe only, in the container of MD15: no host
GPU and no lock.

- **G1. The cases.** The 2 of B7 that stop at N1 of GZ31t and the 2 of
  Z5 (`measure/gz32g/cases-binding_model.txt`). The rung-3 cases (U1 of
  GZ31t, GX16) are left as they are.
- **G2. Before.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2152`, on lavapipe in the archlinux container
  (`GZ28_LAVAPIPE=1`, `vulkan-swrast 1:26.3.1-3`, `mesa 1:26.3.1-3`,
  `vulkan-icd-loader 1.4.363.0-1`), at `78290f9c1` (the `next` the card
  started from, `0bd8bee1b`, and the case list), with the assets of
  `/home/vmlab/src/stc/gpu-assets` copied: all 4 fail with the refusal of
  Z5, "a load at a computed offset of the image at X, which the program
  also writes" (`measure/gz32g/lavapipe-before-binding_model.txt.gz`).
- **G3. The fix.** A texture of a draw's table whose image holds an
  address the fragment program writes by address (`draw::written_images`)
  is now also an image by address, at a slot from
  `translate::COMPUTED_LOAD_SLOT` (`draw::computed_loads`), and the key of
  that texture goes to the translation with its slot
  (`Bindings::computed_loads`). The table keeps the key of each texture
  (`Table::keys`). In the real draw a load (`rw`) at a computed offset
  fetches the table's element as before, and then, a selection on the key
  for each key of its tag that is named by address, reads the texel from
  guest memory (`Tx::load_computed_by_address`, through the read of
  GZ28e, `Tx::texel_by_address`), so it sees what the program wrote
  before it. A sample of such an image still reads the table's copy.
  `draw::table_parts` refuses by name, as before, a load of a written
  image whose key has no image by address: a texture that is no image by
  address (`WrittenImage::from_texture` or `address_image` refuses it), or
  one past `translate::MAX_COMPUTED_LOADS` (64). A kernel keeps T5 of
  GZ31t. Tests:
  `computed::tests::a_computed_load_of_an_image_the_program_writes_reads_the_written_texel`
  (a fragment program writes 7 by an `imgw` at a computed offset, loads
  the texel at a computed offset and writes it again: the table's copy,
  0x55, without the key by address, and 7 with it; a key of the table
  that is not named reads the copy) and
  `probe_set_tests::a_computed_load_of_an_image_the_program_writes_reads_it_by_address`
  (the slot and the key of the written texture only, no refusal with it,
  the refusal without it, and the limit of 64).
- **G4. After.** At `5f8f0be20`, in the same container: 3 of the 4 pass
  (`measure/gz32g/lavapipe-binding_model.txt.gz`). The fourth,
  `sets4.runtimesize.ubolimitlow.sbolimitlow.nosampledimg.lowimgsingletex.noiub.nouab.frag.ialimitlow.5`,
  now passes the load and stops later, at "computed texture 2: a Texture
  whose Channels is 0x30": a `runtimesize` case whose descriptor offsets
  come from what the program loads, the line Z9 of GZ31z takes to be rung
  3. In the run of G5 the same case stops at "a Texture whose Swizzle G
  is 0x6" of the same computed texture 2: the bytes at that key differ
  from run to run, as those of a key that names no descriptor do. 22.7 s of case time; the slowest case 17.4 s,
  `sets8.unifindexed.noubo.nosbo.nosampledimg.storageimghigh.*`, one job
  of 16.8 s on the host (it failed at once before), with helios under a
  load average of about 30.

| Case (`descriptorset_random.`) | Before | After |
|---|---|---|
| `sets4.runtimesize.ubolimitlow.sbolimitlow.nosampledimg.lowimgsingletex.noiub.nouab.frag.ialimitlow.5` (Z5) | Fail: Z5 | Fail: "a Texture whose Channels is 0x30" (rung 3) |
| `sets8.unifindexed.ubolimitlow.sbolimitlow.nosampledimg.outimgtexlow.noiub.uab.frag.ialimithigh.0` (Z5) | Fail: Z5 | Pass |
| `sets8.unifindexed.noubo.nosbo.nosampledimg.storageimghigh.iublimithigh.uab.frag.noia.0` (B7) | Fail: Z5 | Pass |
| `sets8.unifindexed.ubolimitlow.sbolimithigh.nosampledimg.outimgtexlow.iublimithigh.nouab.frag.ialimitlow.0` (B7) | Fail: Z5 | Pass |

- **G5. The 50 cases of Z8**, at `5f8f0be20`, in the same container, in
  one start of `deqp-vk`: 22 pass and 28 fail, where Z8 had 21 and 29
  (`measure/gz32g/lavapipe-gz31z-binding_model.txt.gz`). The one change
  is the Z5 case of G4 that passes; no case that passed fails. 37.1 s of
  case time, the slowest case 3.1 s (U4's). No case was without a result
  and no line was cut by the kernel.

| First line of vmlab-hv of a failure | Z8 | G5 |
|---|---|---|
| draw N: the descriptor of a texture at a computed offset at X: no entry at level N (U1 of GZ31t) | 18 | 18 |
| the kernel or draw N: the PBE descriptor at a computed offset at X: no entry at level N | 4 | 4 |
| the kernel or draw N, computed texture N: a Texture whose Channels or Swizzle is X, or with bits of byte 8 that no field has | 3 | 4 |
| draw N, computed texture N: a load at a computed offset of the image at X, which the program also writes (Z5) | 2 | 0 |
| draw N: the PBE descriptor at a computed offset at X: a written image: a linear image with mipmaps | 1 | 1 |
| GX16: draw N took 64 sample(s) of textures at computed offsets its probe did not see | 1 | 1 |
| **all** | 29 | 28 |

- **G6. What is left.** No case of the 54 stops at Z5 now. The 28
  failures are all rung 3 (GX16, U1 of GZ31t, Z9 of GZ31z), which the card
  leaves as they are.

### Commands

On helios, as vmlab, with the assets at `/home/vmlab/src/stc/b2152/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2152 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz32g/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

and the same with `GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31z/cases-binding_model.txt`
for G5. `b2152-run.sh <log filter>` on helios brings `b2152/src` to the
newest `card-2152` and runs the 4 cases, `b2152-lvp.sh <cases> <list>`
runs a case list, and `b2152-sum.py` gives the first line of each case.

## GZ32k: the early end of a fragment loop with a live load on RADV (L5 of GZ32j, card #2164)

Codes `M1` to `M7` belong to this section. Its source is L5 to L8 of
GZ32j and N1 and N2 of #2161's review. No Apple file is in the repo or
in CI (C2). The host GPU was `renderD129` (RADV `RAPHAEL_MENDOCINO`,
Mesa and `vulkan-radeon` 26.2.6-1, `vulkan-icd-loader` 1.4.363.0-1.1,
kernel 7.3.1), one `flock win3d-gpu-AMD1.lock` hold a run of the test,
each under 30 s. Lavapipe ran in the archlinux container of MD15
(`vulkan-swrast` and `mesa` 26.3.1-3). On helios on 2026-12-13, work
folder `/home/vmlab/src/stc/b2164`, the code before at `b802e0b52`
(`next`) and after at `6c9b69f7c`. No line of any run names a lost
device, a ring timeout or an Xid.

- **M1. The cause: the translation read `r0l` before anything wrote
  it.** The register file of a translated module is a `Private` array
  with no initializer, and SPIR-V leaves each of its elements undefined
  until a store. The translation starts a part with control flow with
  its execution flag set (`structured` in `translate/flow.rs`) but did
  not set `r0l`, the counter that the flow instructions compute the
  flag from. Mesa's compiler writes `mov r0l, 0` before a program's
  first control flow (`begin_cf`, `emit_first_cf` of `agx_compile.c`,
  read for the fact under D3), so a program from Mesa never showed it.
  The loops of the device tests (`LOOP_101` and the loops built on it,
  `endless_loop` and `chain_loop`) start at `ldimm r1, 0` without that
  `mov`, so their `while` read an undefined `r0l`.
- **M2. Why it looked like L5.** Where the undefined `r0l` was not 0,
  `while r2, 0, 1, ine` left the thread inactive (a counter at or past
  the nest keeps its value), the loop ended at its first pass, and,
  where the value was past 1, the loop's closing `pop_exec 1` left it
  inactive too, so the thread ran nothing more: no colour (the `mov r4, u8` and on of the
  uniform colour run only while the flag is set), no step past a budget,
  so no status word and no note. The pixel kept the colour output's
  start value, 0. Which value RADV's compiler left in the undefined
  register depended on the code around the loop: with no load, or with
  a load that nothing reads, it was 0 in every render measured; with a
  live load in the loop it was mostly not 0, also in a loop of one pass
  whose load never runs, as L6 found. Lavapipe read 0. Neither the page
  that a load keeps (`device_address`, #1882) nor the address table
  played a part.
- **M3. The fix:** `structured` stores 0 to `r0l` where it sets the
  flag, so the two start in agreement whatever the register file holds.
  A program that writes `r0l` itself, as Mesa's do, writes it after
  this store, so no program from Mesa translates to another result.
- **M4. The test on the executor:**
  `translate::kernel::tests::a_loop_runs_whole_whatever_r0l_starts_at`
  gives the translated module of `LOOP_101` and its store a register
  file whose `r0l` starts at 1, `0x0101`, `0x8000` and `0xffff` (an
  initializer that stands for what RADV left there; the other halves
  start at 0, because the store reads `r0h`, which the program does not
  write either), and asserts
  that the loop runs its 101 passes and stores its count, and that a
  budget a step short still sets the status word. Without M3's store,
  by the flow rules of `flow.rs`, the module would store nothing and set
  no status at the three values past 1 (the symptom of L5), and store 0
  in place of 101 at 1; this was not run on the old code. The
  executor alone cannot show the defect: it reads an element of the
  register file that nothing stored as 0, as lavapipe does.
- **M5. The proof on RADV:** the test of #2161,
  `one_thread_of_a_draw_whose_steps_load_through_the_address_table_is_stopped_by_its_own_budget`,
  failed in 5 of 5 runs at `b802e0b52`, each at its first render ("the
  fragment job is refused: []": the loop ended with no note), and passed
  in 20 of 20 runs in a row at `6c9b69f7c`, every render refused by its
  thread's budget by name and none by the render's count
  (`measure/gz32k/radv-before-5-runs.txt.gz`,
  `measure/gz32k/radv-thread-budget-20-runs.txt.gz`). On lavapipe it and
  the test of GZ32i pass at `6c9b69f7c`
  (`measure/gz32k/lavapipe-thread-budget.txt.gz`).
- **M6. GZ32j's table again, with no early end:** one thread of a draw
  at 2^23 steps of loads through the address table took 85.95 ms on
  RADV's device in a draw of one fragment and 91.58 ms in a draw of 64,
  9 % and 8 % under `SUBMISSION_BOUND_NS` (100 ms). The draw of 64 now
  runs every thread to its budget; L2's 85.69 ms for it came from renders
  in which some threads may have ended early. The host's time reached
  109.4 ms in one render of 64 fragments at 2^23; `next_budget` takes the
  device's (#1928). The device's time over the 20 runs varied by under
  0.1 ms at each budget. No budget changed.
- **M7. Left open:** none of L5. N1 and N2 of #2161's review asked for
  the cause of L5 and the test of #2161 passing on RADV, which M1 and M5
  give.

The thread at each budget on RADV over the 20 runs at `6c9b69f7c`: the
render's time on the device (the mean, and the least and the most) and
on the host (the mean and the most), in ms. No render ended early.

| A thread's budget | Steps | 1 fragment, device | 1 fragment, host | 64 fragments, device | 64 fragments, host |
|---|---|---|---|---|---|
| 1/10 | 838,860 | 8.61 (8.61 to 8.62) | 17.2, at most 26.0 | 9.17 (9.17 to 9.18) | 20.9, at most 26.6 |
| 2/10 | 1,677,721 | 17.20 (17.20 to 17.21) | 28.0, at most 36.9 | 18.33 (18.32 to 18.34) | 26.5, at most 33.6 |
| 4/10 | 3,355,443 | 34.40 (34.39 to 34.42) | 42.3, at most 51.5 | 36.65 (36.63 to 36.67) | 46.6, at most 55.6 |
| 6/10 | 5,033,164 | 51.59 (51.57 to 51.62) | 62.4, at most 70.7 | 54.96 (54.94 to 54.99) | 64.6, at most 73.8 |
| 8/10 | 6,710,886 | 68.77 (68.75 to 68.81) | 80.0, at most 86.5 | 73.28 (73.26 to 73.32) | 82.2, at most 91.3 |
| 2^23 | 8,388,608 | 85.95 (85.94 to 86.02) | 93.4, at most 97.1 | 91.58 (91.56 to 91.63) | 100.0, at most 109.4 |
| Lavapipe, 2^23 | 8,388,608 | 9.4 | 9.4 | 72.3 | 72.4 |

How to run it again: `b2164-setup.sh [<commit>]` makes the work folder
and a clone of `card-2164`, `b2164-devbuild.sh x [<suffix>]` builds the
test binary of `vmlab-hv-devices` as `dev/devices-tests<suffix>`,
`b2164-repeat.sh <filter> <runs> <suffix>` runs it on `renderD129` under
the lock once a run, `b2164-devlvp.sh <filter> <name>` on lavapipe in the
container, and `b2164-pack.sh` gathers the lines of the logs above.

## GZ32j: one thread of a draw at 2^23 steps of loads through the address table, on RADV (the open point of GZ32i, card #2161)

Codes `L1` to `L8` belong to this section. Its source is K4 and K7 of
GZ32i. No Apple file is in the repo or in CI (C2). The host GPU was
`renderD129` (RADV `RAPHAEL_MENDOCINO`, Mesa and `vulkan-radeon`
26.2.6-1, `vulkan-icd-loader` 1.4.363.0-1.1, kernel 7.3.1), each run
under `flock win3d-gpu-AMD1.lock` with `timeout 1800`, RADV's ICD alone;
every hold took under 2 minutes. Lavapipe ran in the archlinux container
of MD15 (`vulkan-swrast` and `mesa` 26.3.1-3). On helios on 2026-12-13,
work folder `/home/vmlab/src/stc/b2161`, code at `9a27531ff`. No line of
any run names a lost device, a ring timeout or an Xid. The account
`vmlab` cannot read the kernel log, so a page fault of the GPU could not
be looked for.

- **L1. What changed.** A device test,
  `render_tests::one_thread_of_a_draw_whose_steps_load_through_the_address_table_is_stopped_by_its_own_budget`,
  beside the test of GZ32i, which now shares its loop over the budgets
  and the two scissors (`one_thread_of_a_draw_at_its_budgets`). Its
  fragment shader is `chain_loop`: `r2` the index of a word, `dr4` the
  USC page, and a loop whose head is GZ32i's `iadd r1, r1.sx, 0`, whose
  `while r2, 0, 1, ine` holds while the word loaded last is not 0, and
  whose body is three `load r2, dr4, r2, i32, x`. Two words, one in the
  USC page and one in the eighth page, each hold the index of the other,
  so each load's address is the word the load before it read, and each
  load reads the other page than in the pass before. Three loads, an odd
  count under `KEPT_PAGES` (four), keep a place each, so every load walks
  the two levels of the table, and none starts before the one before it
  ends. A pass counts 98 steps: 32 a load (`MEMORY_STEPS`) and one each
  for the `iadd` and the `while`. The words never read 0, so only the
  thread's budget ends the loop; a chain that broke would end it and the
  job would not be refused, which the test asserts. A test with no device,
  `the_chain_loop_decodes_as_its_doc_says`, decodes the loop. No time is
  asserted. `MAX_THREAD_STEPS`, `MEMORY_STEPS`, `SUBMISSION_BOUND_NS` and
  `next_budget` do not change.
- **L2. The answer: one thread of a draw at 2^23 steps of such loads took
  85.7 ms on RADV's device, in a draw of one fragment and of 64.** That is
  14 % under `SUBMISSION_BOUND_NS` (100 ms). The host's time was 96.6 ms
  and 99.6 ms; `next_budget` takes the device's (#1928). The time grows in
  proportion to the steps, 10.2 ns a step, the rate of GZ32i's integer
  loop (10.3 ns, 86.2 ms at 2^23). A load costs about 330 ns (a pass
  about 1.0 us), the 300 ns of an access that walks the table in a
  kernel (G2 of `GZ27-REPORT.md`), and `MEMORY_STEPS` counts it as 32
  steps of about 10 ns, so the weight already holds the cost. The table
  below; the lines are in `measure/gz32j/radv-thread-budget-retried.txt.gz`.
- **L3. No budget changed.** The bound holds for both kinds of loop
  measured. The 37 cases of R1 were not run again, because no budget
  changed.
- **L4. On lavapipe** the test passes: one thread at 2^23 steps took
  10.5 ms in a draw of one fragment and 72.1 ms in a draw of 64
  (`measure/gz32j/lavapipe-thread-budget.txt.gz`, with GZ32i's test in
  the same run).
- **L5. A defect on RADV: a fragment shader with a live load in a loop
  ends at once in most renders, and its pixel is 0.** The test failed on
  RADV at 2 tenths, after a render at a tenth that took 8.6 ms
  (`radv-thread-budget-test.txt.gz`). The table of L2 comes from a debug
  copy of the test that runs a budget again, at most 8 times, until a
  thread's budget refuses it (`debug-tests.rs.txt`). Of 46 renders, 34
  ended early: 12 to 14 us on the device, no note, the pixel inside the
  scissor `[0, 0, 0, 0]` and every pixel outside the clear colour. The
  shader's colour comes from uniforms (`mov r4, u8` and on), so these
  read 0 too, not only the loads. Lavapipe never ended early.
- **L6. What the defect is not.** With the loop's body an `iadd`, or a
  load into `r3` that nothing reads, 0 of 8 renders ended early; with one
  live load a pass 8 of 8 did, also when the word names itself and no
  load changes page (`radv-variants.txt.gz`). A load of the word 0.5
  into the blue of the colour gave `[255, 0, 128, 255]` in 8 of 8
  renders when it stood before the loop, and `[0, 0, 0, 0]` in 1 to 3 of
  4 when it stood inside, on a loop of 1, 3 or 40 passes (in the loop of
  1 pass the load never runs); lavapipe drew
  every one right (`radv-probe-uniform.txt.gz`,
  `lavapipe-probe-uniform.txt.gz`). A `clflush` of the words before the
  job changed nothing, nor did keeping every scene's guest RAM alive
  (`radv-clflush.txt.gz`, `radv-no-clflush.txt.gz`). A word in the fourth
  or the sixth page first looked like a word the GPU could not read; the
  repeats show the same early end in any page.
- **L7. Left open: L5.** Its cause is not known. The kept page of an
  access in a loop (`device_address`, #1882) is the one thing that a load
  in a loop translates to and a load before it does not. Until L5 is
  fixed, the test of L1 fails on RADV; it passes on lavapipe, and in CI,
  where no device makes it return early.
- **L8. For the leader to card:** L5, on `renderD129` under the lock,
  with the probe of L6.

The thread at each budget on RADV: the render's time on the device and on
the host in ms, and the renders before it that ended early (L5).

| A thread's budget | Steps | 1 fragment, device | 1 fragment, host | early ends | 64 fragments, device | 64 fragments, host | early ends |
|---|---|---|---|---|---|---|---|
| 1/10 | 838,860 | 8.58 | 10.5 | 4 | 8.58 | 11.7 | 0 |
| 2/10 | 1,677,721 | 17.15 | 21.0 | 7 | 17.15 | 30.8 | 4 |
| 4/10 | 3,355,443 | 34.29 | 36.2 | 0 | 34.28 | 45.7 | 5 |
| 6/10 | 5,033,164 | 51.42 | 59.9 | 2 | 51.42 | 68.3 | 4 |
| 8/10 | 6,710,886 | 68.55 | 76.1 | 1 | 68.56 | 71.5 | 2 |
| 2^23 | 8,388,608 | 85.69 | 96.6 | 4 | 85.69 | 99.6 | 1 |
| Lavapipe, 2^23 | 8,388,608 | 10.5 | 10.6 | 0 | 72.1 | 72.1 | 0 |

How to run it again: `b2161-setup.sh` makes the work folder and a clone
of `card-2161`, `b2161-devbuild.sh` builds the test binary of
`vmlab-hv-devices`, `b2161-devradv.sh <filter> <name>` runs it on
`renderD129` under the lock, and `b2161-devlvp.sh <filter> <name>` on
lavapipe in the container.

## GZ32i: one thread of a draw at 2^23 steps on RADV (GU25's second half), and the null-descriptor cases of GZ32c on RADV (card #2157)

Codes `K1` to `K7` belong to this section. Its sources are A7 of GZ32a,
W7 of GZ32c (V13 of GZ31v), and GU25 of `GS1-GPU.md`. No Apple file is in
the repo or in CI (C2). The host GPU was `renderD129` (RADV
`RAPHAEL_MENDOCINO`, Mesa and `vulkan-radeon` 26.2.6-1,
`vulkan-icd-loader` 1.4.363.0-1.1, kernel 7.3.1), each run under
`flock win3d-gpu-AMD1.lock` with `timeout 1800`, RADV's ICD alone; the
longest hold took 84 s. Lavapipe ran in the archlinux container of MD15
(`vulkan-swrast` and `mesa` 26.3.1-3). On helios on 2026-12-13, work
folder `/home/vmlab/src/stc/b2157`, code at `86c9b6328`. No device was
lost: no line of any run names a lost device, a ring timeout or an Xid,
and every case and every render gave a result.

- **K1. What changed.** A device test,
  `render_tests::one_thread_of_a_draw_at_up_to_a_threads_most_steps_is_stopped_by_its_own_budget`,
  and a test-only reader of the last render's time on the host and on the
  device (`VulkanRenderer::last_render_time`). The test draws the looping
  triangle of GZ31y (#2135) with its loop made endless (`endless_loop`:
  `LOOP_101` with its `iadd r1, r1.sx, 1` made `iadd r1, r1.sx, 0`), under
  a scissor of one pixel and then of 8 by 8 pixels inside the triangle.
  Each thread runs until a thread's budget stops it, so the render's time
  is the time of one thread at that budget. The budget is a tenth of 2^23
  and then 2, 4, 6, 8 and 10 tenths (`set_draw_thread_steps`), the
  render's budget the whole `MAX_RENDER_STEPS`, so the count of the few
  fragments never refuses first. Each job is refused by one thread's
  budget, by name ("a thread of draw 0 ran past its N steps", #1889), and
  never by the render's count (#1908). The raising stops after a render
  past `SUBMISSION_BOUND_NS`. The test asserts no time; it prints a
  `GZ32i` line a render. On a host with no Vulkan device it returns early.
  `MAX_RENDER_STEPS`, `MAX_THREAD_STEPS`, `SUBMISSION_BOUND_NS` and
  `next_budget` do not change.
- **K2. GU25's second half on RADV: one thread of a draw at 2^23 steps
  took 86.2 ms on the device in a draw of one fragment, and 88.9 ms in a
  draw of 64.** Three runs gave 86.1 to 86.2 ms and 88.9 to 89.0 ms. The
  time grows in proportion to the steps, about 10.3 ns a step for a
  thread of a draw, from 8.6 ms at a tenth. The host's time was the
  device's and 2 to 22 ms more; the first run's last render of 64
  fragments took 107.1 ms on the host. `next_budget` takes the device's
  time (#1928). The lines are in `measure/gz32i/radv-thread-budget.txt.gz`
  (the first run) and `radv-thread-budget-again.txt.gz` (the third; the
  second's log was overwritten by it, its two lines at 2^23 are in the
  table).
- **K3. On lavapipe** one thread at 2^23 steps took 18.3 ms in a draw of
  one fragment. In a draw of 64 the render passed `SUBMISSION_BOUND_NS`
  at 8 tenths (130.9 ms), so the raising stopped there and 2^23 did not
  run (`measure/gz32i/lavapipe-thread-budget.txt.gz`). The first render
  of a start of the test, at a tenth, took 45.3 ms with lavapipe's
  start-up (G16).
- **K4. The thread budget fits in a submission on this GPU, by 11 %.**
  `MAX_THREAD_STEPS` (2^23) of a thread of a draw took at most 89.0 ms of
  the 100 ms of `SUBMISSION_BOUND_NS` on RADV's device. The steps of this
  loop are integer arithmetic. A thread of a kernel took 4.2 ns a step at
  2^23 (G16 of GZ27i, 35 ms), so a step of a draw's thread is about 2.5
  times as slow on this GPU. The doc of `MAX_THREAD_STEPS` bounds a thread
  whose every step walks the address table at about 9 ns a step (79 ms),
  measured on a kernel (G2 of `GZ27-REPORT.md`). Such an access in a
  draw's thread was not measured; if it is as much slower as an
  arithmetic step is, a thread of such accesses would pass the bound.
  No bound in the code changed.
- **K5. W7 and V13 on RADV: the 4 cases of W1 pass**
  (`measure/gz32c/cases-robustness.txt`, one start of `deqp-vk` a case, in
  39 s, `measure/gz32i/radv-gz32c-robustness.txt.gz`).
- **K6. The 37 cases of `measure/gz31v/cases-robustness.txt` all pass on
  RADV, and all pass on lavapipe** at the same code, one start of
  `deqp-vk` a case each (RADV in 84 s,
  `measure/gz32i/radv-gz31v-robustness.txt.gz`; lavapipe in 110 s,
  `measure/gz32i/lavapipe-gz31v-robustness.txt.gz`). RADV gives no other
  result than lavapipe for any of them. With A8 of GZ32a, V13 of GZ31v
  is answered for these cases.
- **K7. Left open.** The time on RADV of a draw's thread whose steps are
  accesses through the address table (K4).

The thread at each budget on RADV, from the first run: the render's time
on the device and on the host in ms.

| A thread's budget | Steps | 1 fragment, device | 1 fragment, host | 64 fragments, device | 64 fragments, host |
|---|---|---|---|---|---|
| 1/10 | 838,860 | 8.6 | 10.7 | 8.9 | 12.5 |
| 2/10 | 1,677,721 | 17.2 | 24.3 | 17.8 | 26.0 |
| 4/10 | 3,355,443 | 34.5 | 46.3 | 35.6 | 57.3 |
| 6/10 | 5,033,164 | 51.7 | 56.7 | 53.3 | 65.3 |
| 8/10 | 6,710,886 | 68.9 | 88.7 | 71.1 | 86.5 |
| 2^23 | 8,388,608 | 86.2 | 97.9 | 88.9 | 107.1 |
| 2^23, second run | 8,388,608 | 86.2 | 89.4 | 88.9 | 90.4 |
| 2^23, third run | 8,388,608 | 86.1 | 89.9 | 89.0 | 90.5 |
| Lavapipe, 2^23 | 8,388,608 | 18.3 | 18.3 | not run (130.9 at 8/10) | – |

The 37 cases (`dEQP-VK.robustness.` left out of each name): the result
and the case's time in s. *W1*: one of the 4 cases of GZ32c, which also
ran alone on RADV (K5) and passed.

| Case | Lavapipe | RADV |
|---|---|---|
| `buffer_access.compute.texel_copy.r32g32b32a32_uint.oob_storage_read.range_3_texels` | Pass, 3.6 | Pass, 3.5 |
| `image_robustness.bind.notemplate.r32f.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 2.1 | Pass, 1.8 |
| `image_robustness.bind.notemplate.r32i.dontunroll.nonvolatile.storage_image.fmt_qual.img.samples_1.1d.frag` | Pass, 1.8 | Pass, 1.5 |
| `image_robustness.bind.notemplate.r32i.dontunroll.volatile.storage_image.fmt_qual.img.samples_1.2d.frag` | Pass, 1.5 | Pass, 1.6 |
| `image_robustness.bind.notemplate.r32i.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.9 |
| `image_robustness.bind.notemplate.r32ui.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.1 | Pass, 1.8 |
| `image_robustness.bind.notemplate.r32ui.unroll.nonvolatile.storage_image.fmt_qual.img.samples_1.cube.frag` | Pass, 2.3 | Pass, 2.0 |
| `image_robustness.bind.notemplate.rg32f.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.8 |
| `image_robustness.bind.notemplate.rg32i.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 2.1 | Pass, 1.0 |
| `image_robustness.bind.notemplate.rg32ui.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.9 |
| `image_robustness.bind.notemplate.rgba32f.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.2 | Pass, 1.1 |
| `image_robustness.bind.notemplate.rgba32i.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.9 |
| `image_robustness.bind.notemplate.rgba32ui.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.1 | Pass, 1.0 |
| `image_robustness.push.notemplate.r32f.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.0 | Pass, 0.8 |
| `image_robustness.push.notemplate.r32i.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.1 | Pass, 0.9 |
| `image_robustness.push.notemplate.r32i.unroll.nonvolatile.storage_image.fmt_qual.img.samples_1.cube.frag` | Pass, 2.5 | Pass, 2.0 |
| `image_robustness.push.notemplate.r32ui.dontunroll.nonvolatile.storage_image.fmt_qual.img.samples_1.1d.frag` | Pass, 1.7 | Pass, 1.4 |
| `image_robustness.push.notemplate.r32ui.dontunroll.volatile.storage_image.fmt_qual.img.samples_1.2d.frag` | Pass, 1.7 | Pass, 1.4 |
| `image_robustness.push.notemplate.r32ui.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 1.0 |
| `image_robustness.push.notemplate.rg32f.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.2 | Pass, 0.8 |
| `image_robustness.push.notemplate.rg32i.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.9 |
| `image_robustness.push.notemplate.rg32ui.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.1 | Pass, 0.8 |
| `image_robustness.push.notemplate.rgba32f.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.8 |
| `image_robustness.push.notemplate.rgba32i.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.1 | Pass, 0.8 |
| `image_robustness.push.notemplate.rgba32ui.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.0 | Pass, 0.9 |
| `pipeline_robustness.robustness2.bind.notemplate.rgba32f.dontunroll.nonvolatile.storage_buffer.readwrite.no_fmt_qual.len_32.samples_1.1d.comp` | Pass, 1.2 | Pass, 0.8 |
| `pipeline_robustness.robustness2.bind.notemplate.rgba32f.dontunroll.nonvolatile.uniform_buffer.no_fmt_qual.len_32.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.8 |
| `robustness2.bind.template.r32f.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_4.2d.comp` (W1) | Pass, 1.4 | Pass, 1.2 |
| `robustness2.bind.template.r32i.unroll.nonvolatile.storage_image.fmt_qual.null_descriptor.samples_1.1d.frag` | Pass, 1.8 | Pass, 1.7 |
| `robustness2.bind.template.r32ui.dontunroll.volatile.storage_image.fmt_qual.null_descriptor.samples_1.cube_array.frag` | Pass, 1.7 | Pass, 1.6 |
| `robustness2.bind.template.r32ui.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_1.cube_array.frag` (W1) | Pass, 2.4 | Pass, 2.1 |
| `robustness2.bind.template.rg32f.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_1.cube.frag` (W1) | Pass, 2.9 | Pass, 2.0 |
| `robustness2.bind.template.rg32i.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_1.cube.comp` | Pass, 1.7 | Pass, 1.5 |
| `robustness2.bind.template.rg32ui.dontunroll.volatile.storage_buffer_dynamic.readonly.no_fmt_qual.null_descriptor.samples_1.1d.comp` | Pass, 1.2 | Pass, 1.1 |
| `robustness2.bind.template.rgba32f.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_1.3d.frag` (W1) | Pass, 3.6 | Pass, 2.2 |
| `robustness2.bind.template.rgba32i.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_1.3d.comp` | Pass, 2.3 | Pass, 1.5 |
| `robustness2.bind.template.rgba32ui.dontunroll.volatile.storage_buffer.readwrite.no_fmt_qual.null_descriptor.samples_1.1d.comp` | Pass, 1.3 | Pass, 1.2 |

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_BATCH=1 GZ28_DIR=<work folder> GZ28_CASES=<absolute path of a case file> hv/docs/plans/phase-asahi/measure/gz28/run.sh robustness 0 100000 1
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_DIR=<work folder> GZ28_CASES=<absolute path of a case file> hv/docs/plans/phase-asahi/measure/gz28/run.sh robustness 0 100000 1
VMLAB_HV_TEST_REQUIRE_VULKAN=1 VMLAB_HV_TEST_AGX_RENDER_NODE=/dev/dri/renderD129 VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
  flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 <vmlab-hv-devices test binary> one_thread_of_a_draw --nocapture
```

On helios `b2157-cases.sh <case file> [lvp]` runs the first or the
second, `b2157-devbuild.sh` builds the test binary of `vmlab-hv-devices`,
`b2157-devradv.sh <filter> <label>` runs its tests on `renderD129` and
`b2157-devlvp.sh <filter> <label>` on lavapipe in the container.

## GZ32h: the review notes of #2143 and #2144 (N1, N2 of #2143, F1 of #2144, card #2153)

Codes `J1` to `J5` belong to this section. No Apple file is in the repo
or in CI (C2). The card ran on lavapipe only, in the container of MD15:
no host GPU and no lock.

- **J1. N1 of #2143.** An `imgw` of the preamble through a state slot
  that a state store fills at a computed offset (GZ32b) was taken
  without a word, where a sample in the same position is refused
  (`translate/sample.rs`). It is now refused by name: "an imgw in the
  preamble of a slot filled at a computed offset" (`translate/image.rs`,
  `imgw`). Test:
  `computed_tests::an_imgw_or_a_sample_in_the_preamble_through_a_slot_filled_at_a_computed_offset_is_refused`
  (the `imgw` and the `smpi` of GZ32b's tests in the preamble, as a
  kernel and as a fragment program, each refused by its line).
- **J2. N2 of #2143.** `compute::image_slots` took an error of
  `translate::computed_state_slots` as no computed slot
  (`unwrap_or_default`). It now returns the error, and
  `compute::translate_kernel`, `draw::storage_images` and
  `draw::written_images` pass it on with the name of the program. Test:
  `spill_tests::image_slots_passes_on_an_error_of_the_computed_slots` (a
  state store in the main part, which `bindless::find` refuses, is
  refused by name by all three).
- **J3. F1 of #2144.** The sentence of W4 of GZ32c that said the
  bindings key the translation is corrected: a draw's shaders are kept
  per plan by stage, USC word list and link (`known` in `draw.rs`), and
  the null slots come from the descriptors of that word list, so one key
  cannot have two sets of null slots within a plan.
- **J4. The rerun.** The 9 cases of `measure/gz32b/cases-binding_model.txt`
  on lavapipe (`vulkan-swrast 1:26.3.1-3`, `mesa 1:26.3.1-3`, llvmpipe on
  LLVM 23.1.5) in its container, on helios on 2026-12-13, in
  `/home/vmlab/src/stc/b2153`, at `da20f8913` (J1 and J2; the next commit
  changes only the formatting), with the assets of `gpu-assets` copied:
  5 pass and 4 fail, the same cases with the same lines as B6 of GZ32b.
  No new failure. The lines are in `measure/gz32h/lavapipe-binding_model.txt.gz`.
- **J5. Commands.** `b2153-run.sh ''` on helios (the scripts of GZ32b
  with `b2153` for `b2143`), which is:

```
GZ28_DIR=/home/vmlab/src/stc/b2153 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz32b/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

## GZ32e: a computed `imgw` in a vertex shader, a stale load that overlaps from below, and the doc of `computed_key` (N1 to N3 of the review of #2136, card #2146)

Codes `I1` to `I6` belong to this section. `N1` to `N3` are the notes of
the review of #2136 (GZ31z). No Apple file is in the repo or in CI (C2).
The card ran on lavapipe only, in the container of MD15: no host GPU and
no lock.

- **I1. N2: a vertex shader's `imgw` at a computed offset.** The draw
  gave the images by address of the table's PBE descriptors, and their
  keys (`Bindings::computed_pbes`), to a fragment shader only. A vertex
  shader's `imgw` at a computed offset put its key in the probe, and in
  the real draw `imgw_computed` found no key of its tag and wrote
  nothing, with no line. The draw now gives them to a shader of either
  stage through one function, `draw::bind_computed_pbes`, after the
  stage's storage images. The key's tag still picks the stage's own
  `imgw`s (`TAG_VERTEX`), so a fragment shader's keys do not match a
  vertex shader's writes. Test:
  `probe_set_tests::a_shader_of_either_stage_takes_the_images_of_the_computed_pbes`
  (a vertex shader's key and an 8 by 8 PBE give the key at
  `COMPUTED_PBE_SLOT` and the image by address at its base).
- **I2. N3: a stale load that overlaps from below.** The stale-load check
  of Z5 (`draw::table_parts`) asked only whether the base of a written
  image fell in the loaded texture's range, so a write that starts before
  the texture and reaches into it passed. `draw::written_images` now
  gives each written image as a range, `draw::written_span`: from its
  base to the end of its last layer, the last row of a linear level and
  the last row of tiles of a tiled one (the tiles' padding is in the
  range, which only widens the check). The check is an overlap of the two
  ranges, and its line names the written range ("which the program also
  writes (at X to Y)"). Tests:
  `a_computed_load_of_an_image_the_program_writes_is_refused` (now also a
  write from 0x100 below the texture into it is refused, and one that
  ends at the texture's base is not) and
  `the_span_of_a_written_image_covers_its_last_row_and_layer` (a linear
  level of two layers and a tiled multisampled one), both in
  `probe_set_tests.rs`.
- **I3. N1.** The doc line of `computed_key` (`translate/computed.rs`)
  sat above `sample_tag`. It is back on `computed_key`. No test: no code
  changed.
- **I4. The rerun.** The 50 `binding_model` cases of Z8
  (`measure/gz31z/cases-binding_model.txt`), on helios on 2026-12-13, in
  `/home/vmlab/src/stc/b2146` (assets copied from `gpu-assets`), on
  lavapipe in its container (`vulkan-swrast 1:26.3.1-3`, `mesa
  1:26.3.1-3`, `vulkan-icd-loader 1.4.363.0-1`), in one start of
  `deqp-vk`, at `1cbfddf9c` (I1 and I2; the later commits of the card
  change only the format of the code and the tests): 21 pass and 29 fail,
  as in Z8. The same cases pass, and each failure has the same first line
  of vmlab-hv as in Z8 but for its addresses; the 2 lines of Z5 now give
  the written range. 34.0 s of case time, the slowest case 2.8 s. No case
  was without a result and no line was cut by the kernel. The lines are in
  `measure/gz32e/lavapipe-binding_model.txt.gz` (the `@H` lines at INFO
  that are not channel errors left out).
- **I5. No new failure.** I1 and I2 change no result of the 50 cases.
  Which of them, if any, has a vertex shader with an `imgw` at a computed
  offset was not read from the logs. The tests of I1 and I2 are the
  evidence of the fixes.
- **I6. Not run.** RADV and any other driver.

### Commands

On helios, as vmlab, with the assets at `/home/vmlab/src/stc/b2146/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2146 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 \
  GZ28_CASES=<checkout>/hv/docs/plans/phase-asahi/measure/gz31z/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

`b2146-setup.sh` brings `b2146/src` to the newest `card-2146` and copies
the assets, and `b2146-lvp.sh <tag>` runs the command above from it.

## GZ32d: `SignedZeroInfNanPreserve` only on a host that has `shaderSignedZeroInfNanPreserveFloat32` (N1 and N2 of #2130, card #2145)

Codes `H1` to `H6` belong to this section; `W6` and `W7` are those of
GZ31w. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **H1. The fault.** GZ31w (W7) put the execution mode
  `SignedZeroInfNanPreserve` of 32 bits on every translated module, and
  the device only logged a warning on a host without
  `shaderSignedZeroInfNanPreserveFloat32`. Vulkan does not allow the mode
  on such a host.
- **H2. The fix.** The device reads the property with Vulkan 1.2's other
  float-control properties (`Features::float_preserve`). On a host that
  has it, a module goes to the host as the translator wrote it. On a host
  without it, `vulkan::host_module` takes the mode, its capability and
  `SPV_KHR_float_controls` out of the module (the extension stays where
  another capability of it is left), before the `Fma` rewrite of W3
  (`spirv::without_float_preserve`). The translator still writes the mode,
  so the translation and the cache of translated kernels do not depend on
  the host.
- **H3. The refusal.** The plain path does not give the same bytes in
  general: W6 is a program whose result changed without the mode. So on a
  host without the property a module is refused, by name and position
  ("a translated module needs SignedZeroInfNanPreserve, which the host
  lacks (shaderSignedZeroInfNanPreserveFloat32): an OpIsNan, instruction
  N (result %id) (GZ32d)"), where it has an operation that a compiler folds
  under the rule that no value is a NaN, an infinity or -0: `OpIsNan` and
  `OpIsInf`, a float comparison of a value with itself, a multiply or an
  `Fma` with a constant zero factor (W6's `0 * x`), an add of the constant
  +0 or an `Fma` with the addend +0, a subtract from +0 or of -0, a
  subtract of a value from itself or an add of a value and its negation,
  and a divide of the constant zero or of a value by itself. The zeros
  whose fold is exact under IEEE (`x + -0`, `x - +0`, `-0 - x`, the addend
  -0) are not refused, so Mesa's `fadd` of -0.0 after an `fcmpsel` passes.
  The translator writes `OpIsNan` for the condition of a minimum or a
  maximum, a float to integer conversion and the half `fma`, so on such a
  host most programs with those are refused. A fold over several
  instructions, after the host's compiler has propagated constants, is not
  found by this check. RADV and lavapipe have the property, so no host of
  this phase takes the plain path.
- **H4. Tests.** `spirv::tests`:
  `a_module_for_a_host_without_the_float_control_has_no_preserve_mode`
  and `a_module_whose_result_depends_on_the_preserve_mode_is_refused_by_name`
  (each refused operation, and the exact zeros and an integer zero kept).
  `tests/alu.rs`:
  `a_module_for_a_host_without_the_preserve_feature_has_no_preserve_mode`
  (Mesa's `fmul` goes without the mode and gives the same result on the
  executor, Mesa's `fmax` is refused for its `OpIsNan`).
  `render_tests::a_module_has_the_preserve_mode_only_on_a_host_with_the_feature`
  (`vulkan::host_module` with and without the property, with and without
  the fused `Fma`).
- **H5. N2, the numbers.** Checked on helios on 2026-12-13 against
  `spirv-headers 1:1.4.363.0-1` and `vulkan-headers 1:1.4.363.0-1`:
  `SpvOpFmaKHR = 4427`, `SpvCapabilityFMAKHR = 6030`,
  `SpvCapabilitySignedZeroInfNanPreserve = 4466`,
  `SpvExecutionModeSignedZeroInfNanPreserve = 4461` and
  `VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FMA_FEATURES_KHR = 1000579000`,
  with `VkPhysicalDeviceShaderFmaFeaturesKHR` an `sType`, a `pNext` and
  `shaderFmaFloat16`, `shaderFmaFloat32`, `shaderFmaFloat64`, as
  `ShaderFmaFeatures` declares it. All match `spirv.rs` and `vulkan.rs`.
- **H6. The rerun.** The five cases of `measure/gz31w/cases.txt` on
  lavapipe (`vulkan-swrast 1:26.3.1-3`, `mesa 1:26.3.1-3`, llvmpipe on
  LLVM 23.1.5) in its container, on helios on 2026-12-13, in
  `/home/vmlab/src/stc/b2145`, at `3619ed987` (the fix), with the assets
  of `gpu-assets` copied: 5 of 5 pass, the same as GZ31w's lavapipe after.
  The device logged no warning of the property. The lines are in
  `measure/gz32d/lavapipe-after.txt.gz`. The command is the first one of
  GZ31w with `GZ28_DIR=/home/vmlab/src/stc/b2145`.

| Case | GZ31w lavapipe after | GZ32d lavapipe |
|---|---|---|
| `compute.opfma.fp16.vec3.rte.denorm_preserve.float_controls` | Pass | Pass |
| `compute.opfma.fp32.vec3.undef.denorm_flush.float_controls` | Pass | Pass |
| `graphics.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero_vert` | Pass | Pass |
| `graphics.float_controls2.fp32.input_args.refract_testedWithout_NotNaN_OR_NotInf_arg1_inf_arg2_unused_res_nan_deco_vert` | Pass | Pass |
| `compute.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero` | Pass | Pass |

## GZ32a: the device time of a render at its whole budget on RADV (GU25, GR25), and S5 on RADV (V13, card #2142)

Codes `A1` to `A8` belong to this section. Its sources are Y7 to Y9 of
GZ31y, V13 of GZ31v, and GU25, GR25 and GQ16 of `GS1-GPU.md`. No Apple
file is in the repo or in CI (C2). The cases ran on the host GPU,
`renderD129` (RADV `RAPHAEL_MENDOCINO`, Mesa and `vulkan-radeon`
26.2.6-1, `vulkan-icd-loader` 1.4.363.0-1.1, kernel 7.3.1), each run
under `flock win3d-gpu-AMD1.lock` with `timeout 1800`, through
`measure/gz28/run.sh` with RADV's ICD alone. No device was lost: no line
of any run names a lost device, a ring timeout or an Xid, and every case
gave a result.

- **A1. What changed.** `VMLAB_HV_AGX_RENDER_STEPS`
  (`cdm::RENDER_STEPS_ENV`, `cdm::pinned_render_steps`), read by
  vmlab-hv when the renderer opens its device, pins the budget of a
  render's steps for a measurement: every render runs under that many
  steps (held to 1 and `MAX_RENDER_STEPS`) and `next_budget` does not
  size it. Unset, as in every machine vmlab starts, nothing changes. A
  value that is not a count is warned about and pins nothing. The card
  named `set_step_budget`, but that setter is a kernel thread's, and it
  and `set_render_steps` exist in unit tests only, which do not run
  dEQP. Test:
  `cdm_tests::a_pinned_render_budget_is_a_count_of_steps_within_the_renders_most`.
  `MAX_RENDER_STEPS`, `MAX_THREAD_STEPS`, `SUBMISSION_BOUND_NS` and
  `next_budget` do not change.
- **A2. What ran (GU25).** The 37 `type.*_frag` cases of R1 of GZ31y by
  name (`measure/gz32a/names-37.txt`), on helios on 2026-12-13, work
  folder `/home/vmlab/src/stc/b2142`, code at `9e843877a`, the debug
  lines of `apple::agx::vulkan` on. One run a budget, one machine a run,
  and one start of `deqp-vk` a case (`GZ28_BATCH=1`), with the budget
  pinned at 1, 2, 4, 6 and 8 tenths of 2^32 steps and then at the whole
  2^32. A case went on to the next budget while its render was refused
  and no render of it had passed `SUBMISSION_BOUND_NS` (100 ms) on the
  device. A case whose render passed was not raised further, because a
  render that passes takes the same steps under any larger budget. The
  run at the whole budget took all 37 again. The six runs took 729 s at
  most, each under one hold of the lock. The lines are in
  `measure/gz32a/radv-budget-<n>-tenths.txt.gz`. A first run of the 37
  in one start of `deqp-vk` gave the same steps, but there the host's
  lines of a render reach the `.txt` one case late, so its lines are
  not used.
- **A3. 30 of the 37 pass at the whole budget on RADV, and 7 are still
  past it**: the same 30 and 7 as on lavapipe (Y5), each of the 7
  refused by the render's count. Every case that passes counts the same
  steps as on lavapipe, to the step. RADV gives no other result than
  lavapipe for any of the 37: each case that passes there passes here.
- **A4. No render passed `SUBMISSION_BOUND_NS` on RADV**, at any budget,
  so the rule that stops the raising never stopped a case. The renders
  that pass at the whole budget took 5.9 ms to 57.5 ms on the device
  (`vec2.i64.clamp_frag`, 2,648,702,976 steps). A render refused at its
  whole budget of 2^32 steps took 54.5 ms to 75.3 ms (the `vec4` insert
  cases of 16 bits): about 57 to 79 million steps a millisecond in
  8,192 fragments. A render refused at a budget took close to the time
  in proportion to that budget, from 3.9 to 7.4 ms at a tenth. This is
  GU25's first half on RADV. Lavapipe took 6 to 62 times as long for
  the same renders (Y7: 108 ms to 1,432 ms).
- **A5. The host's time of a render** is its device's time and under
  1.5 ms more, except the first render of a start of `deqp-vk`, which
  took 440 ms to 677 ms on the host for under 58 ms on the device:
  RADV's start-up of the device (G16 of GZ27i). `next_budget` takes the
  device's time (#1928), so the start-up sizes no budget.
- **A6. GR25 and Y9: `next_budget` need not size the budget down after a
  slow render that passes on RADV.** It leaves the budget after a render
  that passes in more than half the bound, and doubles it after one in
  less. On RADV no render that passes can take longer than a render that
  takes the whole budget, and the longest of those was 75.3 ms, under
  the bound. The 12 times the bound of Y9 is lavapipe's alone. And a
  refusal at the whole budget sizes the next budget to 2^32 × 100 ms
  over 54.5 to 75.3 ms, more than 2^32, so it stays at 2^32: in one
  machine on RADV the budget does not fall from case to case as it did
  on lavapipe (Y6). Nothing in the code changed for this. The answer
  holds for these 37 renders of 8,192 fragments, whose steps are mostly
  arithmetic. A render whose steps are mostly accesses through the
  address table (about 9 ns a step, G2 of `GZ27-REPORT.md`) is slower a
  step and was not measured.
- **A7. For GQ16** (no card made): on RADV the 7 that need a render in
  parts are the 7 of lavapipe. Their whole budget took at most 75 ms, so
  on this GPU a render of 2^32 steps is bounded by `MAX_RENDER_STEPS`,
  not by the time of a submission. GU25's second half, one thread of a
  draw at 2^23 steps, is still not measured: no fragment of the 37
  reaches it (the most is 458,240 steps, Y5).
- **A8. V13: S5 on RADV.** The 22 cases of S5 (V1, the 18 `1d` storage
  and `cube_array` sampled images of `image_robustness`, the 2 of
  `pipeline_robustness.robustness2` and the 2 buffer cases of
  `robustness2`, `measure/gz32a/cases-s5.txt`) at `9e843877a`, which has
  V5's fix, on `renderD129`, one start of `deqp-vk` a case, the budget
  not pinned: **all 22 pass**, in 65 s. The lines are in
  `measure/gz32a/radv-s5-robustness.txt.gz`. The RADV failure of the 4
  buffer cases that V5 names did not occur.

The table of the 37. Each budget's cell is the render's result and its
time on RADV's device in ms; *–* is a budget not run, because the case
had passed under a smaller one. The budgets are 429,496,729,
858,993,459, 1,717,986,918, 2,576,980,377, 3,435,973,836 and
4,294,967,296 steps; the limit of the count is the budget in whole
chunks of 256 steps. *Steps at the full budget*: the render's count,
"past" where the count refused it. *Lavapipe*: the result and the device
time in ms at the full budget, from GZ31y's table.

| Case (`type.`) | 1/10 | 2/10 | 4/10 | 6/10 | 8/10 | Full budget | Steps at the full budget | Lavapipe (GZ31y) |
|---|---|---|---|---|---|---|---|---|
| `vec2.i16.bit_field_s_extract_offset8_count64_frag` | refused, 5.4 | pass, 9.7 | – | – | – | pass, 9.7 | 754,974,720 | Pass, 361.5 |
| `vec2.i32.bit_field_s_extract_offset64_count64_frag` | refused, 5.8 | pass, 10.0 | – | – | – | pass, 9.7 | 744,488,960 | Pass, 110.3 |
| `vec2.i64.bit_field_insert_offset8_count16_frag` | refused, 7.0 | refused, 14.4 | pass, 20.6 | – | – | pass, 20.7 | 1,199,570,944 | Pass, 183.7 |
| `vec2.i64.clamp_frag` | refused, 7.4 | refused, 17.5 | refused, 35.5 | refused, 53.1 | pass, 56.9 | pass, 57.5 | 2,648,702,976 | Pass, 363.4 |
| `vec2.i8.bit_field_insert_offset16_count16_frag` | refused, 3.9 | refused, 8.4 | pass, 9.6 | – | – | pass, 10.1 | 1,042,284,544 | Pass, 149.5 |
| `vec2.i8.bit_field_u_extract_offset64_count16_frag` | refused, 3.9 | pass, 7.3 | – | – | – | pass, 7.2 | 811,597,824 | Pass, 130.7 |
| `vec2.u16.bit_field_s_extract_offset8_count64_frag` | refused, 5.5 | pass, 10.2 | – | – | – | pass, 9.9 | 754,974,720 | Pass, 131.3 |
| `vec2.u32.bit_field_u_extract_offset32_count64_frag` | refused, 5.7 | pass, 9.7 | – | – | – | pass, 9.7 | 738,197,504 | Pass, 108.5 |
| `vec2.u64.bit_field_u_extract_offset16_count16_frag` | refused, 6.6 | refused, 13.9 | pass, 16.0 | – | – | pass, 16.2 | 979,369,984 | Pass, 161.9 |
| `vec2.u8.bit_field_s_extract_offset64_count8_frag` | refused, 4.0 | refused, 7.8 | pass, 7.7 | – | – | pass, 7.9 | 859,832,320 | Pass, 135.6 |
| `vec3.i16.bit_field_s_extract_offset32_count32_frag` | refused, 6.7 | refused, 12.8 | refused, 25.4 | pass, 26.0 | – | pass, 26.0 | 1,721,761,792 | Pass, 510.0 |
| `vec3.i16.div_frag` | pass, 5.8 | – | – | – | – | pass, 6.1 | 304,087,040 | Pass, 169.4 |
| `vec3.i16.shift_right_logical_shift32_frag` | pass, 5.9 | – | – | – | – | pass, 5.9 | 268,435,456 | Pass, 154.4 |
| `vec3.i32.bit_field_s_extract_offset16_count32_frag` | refused, 6.5 | refused, 12.9 | pass, 24.9 | – | – | pass, 24.6 | 1,709,178,880 | Pass, 197.0 |
| `vec3.i64.bit_field_insert_offset16_count8_frag` | refused, 4.8 | refused, 9.1 | refused, 22.2 | refused, 30.9 | refused, 45.3 | refused, 54.5 | 4,295,987,712 (past) | Fail, 344.6 |
| `vec3.i64.bit_field_u_extract_offset64_count8_frag` | refused, 4.7 | refused, 11.1 | refused, 22.0 | refused, 33.3 | pass, 43.2 | pass, 42.9 | 3,349,151,744 | Pass, 519.0 |
| `vec3.i64.sub_frag` | refused, 6.7 | pass, 8.1 | – | – | – | pass, 8.4 | 553,648,128 | Pass, 357.5 |
| `vec3.i8.bit_field_s_extract_offset8_count8_frag` | refused, 5.2 | refused, 10.7 | refused, 23.2 | pass, 27.0 | – | pass, 27.0 | 1,956,642,816 | Pass, 705.3 |
| `vec3.i8.shift_right_arithmetic_shift16_frag` | pass, 5.9 | – | – | – | – | pass, 6.2 | 306,184,192 | Pass, 379.2 |
| `vec3.u16.bit_field_s_extract_offset32_count32_frag` | refused, 6.7 | refused, 12.6 | refused, 25.5 | pass, 26.0 | – | pass, 25.8 | 1,721,761,792 | Pass, 660.3 |
| `vec3.u32.bit_field_s_extract_offset8_count32_frag` | refused, 6.5 | refused, 12.4 | refused, 24.5 | pass, 24.9 | – | pass, 24.8 | 1,721,761,792 | Pass, 363.8 |
| `vec3.u64.bit_field_s_extract_offset32_count8_frag` | refused, 4.7 | refused, 10.9 | refused, 22.3 | refused, 33.5 | pass, 43.4 | pass, 43.6 | 3,384,803,328 | Pass, 504.0 |
| `vec3.u64.sgreaterthanequal_frag` | refused, 6.5 | pass, 8.3 | – | – | – | pass, 8.3 | 559,939,584 | Pass, 347.0 |
| `vec3.u8.bit_field_s_extract_offset16_count64_frag` | refused, 4.8 | refused, 10.5 | refused, 23.0 | pass, 27.3 | – | pass, 27.4 | 2,004,877,312 | Pass, 702.8 |
| `vec3.u8.mod_frag` | pass, 9.7 | – | – | – | – | pass, 9.6 | 360,710,144 | Pass, 506.6 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | refused, 6.3 | refused, 12.1 | refused, 24.2 | refused, 42.5 | refused, 54.0 | refused, 75.3 | 4,296,015,872 (past) | Fail, 1390.5 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | refused, 6.1 | refused, 11.6 | refused, 23.3 | refused, 40.5 | refused, 51.8 | refused, 71.9 | 4,296,015,872 (past) | Fail, 576.3 |
| `vec4.i32.ulessthan_frag` | pass, 8.0 | – | – | – | – | pass, 8.2 | 343,932,928 | Pass, 306.4 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | refused, 5.0 | refused, 9.3 | refused, 22.6 | refused, 31.3 | refused, 45.7 | refused, 54.9 | 4,295,946,752 (past) | Fail, 523.3 |
| `vec4.i64.shift_right_arithmetic_shift8_frag` | refused, 5.8 | refused, 11.6 | pass, 12.2 | – | – | pass, 12.2 | 899,678,208 | Pass, 387.1 |
| `vec4.i8.bit_field_s_extract_offset32_count64_frag` | refused, 5.4 | refused, 10.9 | refused, 22.9 | refused, 36.2 | refused, 49.4 | pass, 55.9 | 3,753,902,080 | Pass, 1161.9 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | refused, 6.0 | refused, 12.1 | refused, 24.3 | refused, 42.3 | refused, 54.1 | refused, 75.3 | 4,296,015,872 (past) | Fail, 1431.6 |
| `vec4.u32.bit_field_s_extract_offset32_count16_frag` | refused, 5.7 | refused, 13.4 | refused, 27.1 | refused, 41.2 | pass, 50.0 | pass, 50.0 | 3,103,784,960 | Pass, 501.3 |
| `vec4.u32.min_frag` | pass, 8.1 | – | – | – | – | pass, 8.3 | 343,932,928 | Pass, 316.2 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | refused, 5.0 | refused, 9.8 | refused, 19.3 | refused, 28.7 | refused, 41.2 | refused, 60.5 | 4,296,770,048 (past) | Fail, 557.9 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | refused, 6.0 | refused, 10.9 | refused, 22.2 | refused, 40.8 | refused, 51.2 | refused, 66.6 | 4,296,125,440 (past) | Fail, 1340.5 |
| `vec4.u8.bitwise_and_frag` | pass, 8.8 | – | – | – | – | pass, 8.8 | 356,515,840 | Pass, 407.1 |

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_BATCH=1 VMLAB_HV_AGX_RENDER_STEPS=<steps> GZ28_DIR=<work folder> GZ28_NAMES=<names> GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
GZ28_BATCH=1 GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32a/cases-s5.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh robustness
```

On helios `b2142/b2142-level.sh <label> <steps> [<names>]` runs the
first for the names in `b2142/level-<label>.txt`, and `b2142-s5.sh` the
second.

## GZ32b: an image write and an image load through a state slot that a state store fills at a computed offset (V10 of GZ31v, card #2143)

Codes `B1` to `B8` belong to this section. `V9` and `V10` are those of
GZ31v. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **B1. The cases.** The 9 cases of V9 whose line was "a storage image of
  state slot N, which no state store fills" (8 fragment shaders) or "no
  texture word and no state store names state slot N" (1 kernel), in
  `measure/gz32b/cases-binding_model.txt`.
- **B2. Before.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2143`, on lavapipe in the archlinux container
  (`GZ28_LAVAPIPE=1`, `vulkan-swrast 1:26.3.1-3`), at `20eba270c` (the
  `next` the card started from, `4c5c91f7e`, and the case list), with the
  assets of `/home/vmlab/src/stc/gpu-assets` copied: all 9 fail, each with
  its line of V9 (`measure/gz32b/lavapipe-before-binding_model.txt.gz`).
- **B3. The cause, from the debug log of the kernel.** The preamble of
  `sets4.unifindexed...comp.noia.8` loads an index (`load r0, du0, 61`),
  computes an offset from it (`imul r0, r0, 48`, `iadd r1, r0, 120`) and
  copies the PBE descriptor there into a state slot (`load ts0, du2, r1`);
  the next state store does the same at `r0 + 24` into `ts1`. The main
  part writes both slots by `imgw`, beside two slots at constant offsets.
  `bindless::find` took such a store as GZ28v's (the slot keeps its key),
  but only a sample of the slot read that key. The device then looked for
  the slot's descriptor among those read before the draw
  (`compute::image_slots`, `draw::storage_images`), where it is not.
- **B4. The fix.** An `imgw` through such a slot takes the path of an
  `imgw` whose PBE descriptor is at a computed offset (GZ31z):
  `imgw_computed` takes the key from `KeyFrom::Slot`, the key the store
  kept, so the probe puts it with the tag of the `imgw` and the PBE bit,
  and the real draw or launch writes the image by address of that key,
  counting a miss where no key is the thread's (GX16). The probe form
  keeps such an `imgw` (`Found::imgw_computed`), and a fragment program
  takes it as it takes a spilled render target. An image load (`rw`)
  through such a slot in a fragment program fetches the table's host copy
  of its key, as a load in the memory form at a computed offset does
  (GZ31t). `translate::computed_state_slots` names the slots, and
  `compute::image_slots` leaves them out, so neither a kernel nor
  `draw::storage_images` looks for their descriptors. Tests:
  `computed_tests::an_imgw_through_a_slot_filled_at_a_computed_offset_takes_the_probe_and_its_image`,
  `computed_tests::an_image_load_through_a_slot_filled_at_a_computed_offset_fetches_from_the_table`
  and
  `spill_tests::a_storage_image_through_a_slot_filled_at_a_computed_offset_is_the_probes`.
- **B5. The tag of a key.** After B4 one case stopped at "a sample at a
  computed offset at byte 8208 of its part, past the 8192 a key's tag
  holds". A key's tag now starts at bit 40, not 48, with 13 bits of the
  offset in half words: a part of 16 KiB. A GPU address of the guest's
  user space has 39 bits (`uat::VA_BITS`). The tests of `computed_tests`
  that build tagged keys take the new place.
- **B6. After.** At `c85497dea`, in
  `measure/gz32b/lavapipe-binding_model.txt.gz`: 5 pass and 4 fail. The
  device tests of `apple::agx` on lavapipe (`b2143-unit.sh apple::agx::`)
  at `c85497dea`: 449 passed, 0 failed, 1 ignored; the tests of
  `vmlab-hv-agx`: every binary passed.

| Case (`descriptorset_random.`) | Before | After |
|---|---|---|
| `sets4.unifindexed.noubo.nosbo.nosampledimg.outimgtexlow.noiub.uab.frag.noia.0` | Fail | Pass |
| `sets4.unifindexed.noubo.nosbo.nosampledimg.lowimgnotex.noiub.nouab.comp.noia.8` | Fail | Pass |
| `sets4.unifindexed.ubolimitlow.sbolimitlow.nosampledimg.lowimgnotex.noiub.uab.frag.ialimitlow.2` | Fail | Pass |
| `sets4.unifindexed.ubolimitlow.sbolimithigh.nosampledimg.lowimgnotex.iublimithigh.nouab.frag.ialimitlow.0` | Fail | Pass |
| `sets4.runtimesize.noubo.nosbo.nosampledimg.lowimgnotex.iublimitlow.nouab.frag.noia.0` | Fail | Pass |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.storageimghigh.iublimithigh.nouab.frag.ialimitlow.0` | Fail | Fail: "the descriptor of a texture at a computed offset at 0x30ff691490: no entry at level 1" |
| `sets8.dynindexed.noubo.nosbo.nosampledimg.storageimghigh.iublimithigh.uab.frag.noia.0` | Fail | Fail: "the descriptor of a texture at a computed offset at 0x30ffb21700: no entry at level 1" |
| `sets8.unifindexed.noubo.nosbo.nosampledimg.storageimghigh.iublimithigh.uab.frag.noia.0` | Fail | Fail: "computed texture 0: a load at a computed offset of the image at 0x2fff390040, which the program also writes (at 0x2fff390080)" |
| `sets8.unifindexed.ubolimitlow.sbolimithigh.nosampledimg.outimgtexlow.iublimithigh.nouab.frag.ialimitlow.0` | Fail | Fail: "computed texture 0: a load at a computed offset of the image at 0x2fff42c900, which the program also writes (at 0x2fff435300)" |

- **B7. The 4 that fail.** Two stop at "no entry at level 1": a computed
  offset that comes from what the program loads, rung 3 of GD18 (U1 of
  GZ31t, GX16), left by design. Two stop at N1 of GZ31t: an image load at
  a computed offset of an image that the same program writes, which the
  table's host copy, made before the draw, cannot serve. A count of the
  bytes the loaded image's elements take, in place of its padded size
  (`c38370d89`, reverted in `c85497dea`), did not change either line: the
  written address is inside the elements of the loaded image, not in the
  padding before a neighbour in the set's memory.
- **B8. The cause for the leader to card.** An image load (`rw`) at a
  computed offset of an image the program also writes (N1 of GZ31t, the 2
  cases of B7): the load by address of each key, as GZ28e loads a slot
  the draw names, in place of the table's host copy.

### Commands

On helios, as vmlab, with the assets at `/home/vmlab/src/stc/b2143/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2143 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz32b/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

`b2143-run.sh <log filter>` on helios brings `b2143/src` to the newest
`card-2143` and runs the list; `b2143-unit.sh apple::agx::` runs the
tests of `vmlab-hv-agx` and the device tests of that filter on lavapipe.

## GZ32c: a level query of a null descriptor, and a null multisampled texture in a kernel (V11, V12 of GZ31v, card #2144)

Codes `W1` to `W7` belong to this section; `V8`, `V11` and `V12` are those
of GZ31v. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **W1. The cases.** The 4 `robustness2` null descriptor cases that
  still failed after GZ31v (V8): `samples_1.3d.frag` (`rgba32f`),
  `samples_1.cube.frag` (`rg32f`), `samples_1.cube_array.frag` (`r32ui`)
  and `samples_4.2d.comp` (`r32f`), in `measure/gz32c/cases-robustness.txt`.
- **W2. Before.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2144`, on lavapipe in the archlinux container
  (`GZ28_LAVAPIPE=1`, `vulkan-swrast 1:26.3.1-3`), at `c01fb7ae5` (the
  `next` the card started from and the case list), with the assets of
  `/home/vmlab/src/stc/gpu-assets` copied: all 4 fail. `samples_4.2d.comp`
  stops at "the texture at 0x100000000: a multisampled texture in a
  kernel". The three `.frag` cases fail with no line. In this run the
  `3d` case also met a guest GPU timeout (one render of 2.4 s on the
  host); a second run of it alone with the debug log had no timeout and
  still failed, so the timeout was the load of the host, not the cause.
  The lines are in `measure/gz32c/lavapipe-before-robustness.txt.gz`.
- **W3. The cause of V11.** The fragment cases check, once per
  invocation, that `textureQueryLod(texture0_1, gl_FragCoord.xyz)` of
  the null descriptor reads 0 in both components (`vktRobustnessExtsTests.cpp`,
  "textureQueryLod returns 0 when texture0_1 is null"). The `query_lod`
  of the slot named in V8 is that query. GZ28t made it `OpImageQueryLod`
  on the host image of the slot, which for a null descriptor is GZ31v's
  one-texel image (V7). The host computes a level from the derivatives
  of the coordinate. For a cube that coordinate is a direction, and the
  face coordinate of `gl_FragCoord.xyz` changes by far less than one
  texel a pixel, so the unclamped level (the second component) is
  negative and the check reads it. The `1d` and `2d` cases pass because
  their coordinate is in pixels, one texel of the one-texel image a
  pixel, so the level is 0. The `3d` case ran in the same program form
  and passes with the fix; its host level was not read on its own.
- **W4. The fix of V11.** `Bindings::null_textures` names the texture
  state slots whose descriptor is a null descriptor
  (`sampling::null_slots`, from `sampling::is_null`: the zero page, not
  sparse, every channel the constant 0), and the draw fills it. A level
  query of such a slot is the constant `(0, 0)` and asks the host
  nothing (`translate/sample.rs`, `query_lod`). The bindings do not key
  the translation: a draw's shaders are kept per plan by their stage,
  USC word list and link (`known` in `draw.rs`, `shader`), and the null
  slots are read from the descriptors of that same word list, so within
  one plan the null slots of one key cannot differ (GZ32h, F1 of the
  review of #2144). Test: `a_level_query_of_a_null_descriptor_reads_zero`
  (`vmlab-hv-agx/tests/sample.rs`: the 2D, 2D array, 3D and cube
  queries and the biased one, as 2D and as cube, at every pixel and
  uniform of the test of GZ28t, read `(0, 0, 0, 0)`, ask the host
  nothing, and pass `spirv-val`).
- **W5. V12, fixed.** A kernel's job records no pass that fills a
  multisampled texture (GZ26b2d), so the renderer refused one. A null
  descriptor needs no texel: its view reads the constant 0 in every
  channel (V7). A kernel now takes a multisampled texture that is a null
  descriptor as an image of four samples whose texels are not written,
  moved to the layout the compute stage reads (`Dispatches::blank` in
  `vulkan_kernels.rs`), and reads no guest memory for it. Any other
  multisampled texture in a kernel is refused with the same line as
  before, now before its bytes are read. Test:
  `render_tests::a_kernel_takes_a_null_descriptor_of_a_multisampled_texture_and_refuses_another`
  (on the device: the null descriptor shaped as a multisampled binding
  of each class is made and submitted with no error, and the same image
  at another address with its channels is refused by name).
- **W6. After.** The same list at `a3593f906` (the two fixes), in
  `measure/gz32c/lavapipe-robustness.txt.gz`: all 4 pass. The device
  tests of `apple::agx` on lavapipe (`b2144-devlvp.sh apple::agx::`) at
  `a3593f906`: 449 passed, 0 failed, 1 ignored.

| Case | Before | After |
|---|---|---|
| `rgba32f ... samples_1.3d.frag` | Fail, no line | Pass |
| `rg32f ... samples_1.cube.frag` | Fail, no line | Pass |
| `r32ui ... samples_1.cube_array.frag` | Fail, no line | Pass |
| `r32f ... samples_4.2d.comp` | Fail, "a multisampled texture in a kernel" | Pass |

- **W7. No case of GZ31v went back.** At `a3593f906` the null sweep of
  GZ31v (`measure/gz31v/cases-null-sweep.txt`) gives 14 passes and the 7
  `vert` cases NotSupported, as before, with the 3 `.frag` cases of `3d`,
  `cube` and `cube_array` that failed in V8 now passing
  (`measure/gz32c/lavapipe-null-sweep-robustness.txt.gz`). The 37 cases
  of `measure/gz31v/cases-robustness.txt` all pass
  (`measure/gz32c/lavapipe-gz31v-robustness.txt.gz`); in V8 4 of them
  failed, the 4 of W1. Not run: RADV, and any other driver (V13 of GZ31v
  stays open).

### Commands

On helios, as vmlab, with the assets at `/home/vmlab/src/stc/b2144/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2144 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz32c/cases-robustness.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh robustness 0 100000 1
```

`b2144-setup.sh` brings `b2144/src` to the newest `card-2144`,
`b2144-lvp.sh <case file> robustness [<log filter>]` runs a case list as
above, and `b2144-devlvp.sh apple::agx::` runs the device tests on
lavapipe.

## GZ31y (design row GZ31s): the count of a render alone bounds the steps of its draws (card #2135)

Codes `Y1` to `Y9` belong to this section. Its source is the subsection
"The step budget of a draw that loops in every fragment" of `GS1-GPU.md`
(O6, GD28, GF53, GF54, GU24, GU25). The design calls the row GZ31s; the
board had used that name for #2125. No Apple file is in the repo or in CI
(C2). The cases ran on lavapipe only, in the container of MD15.

- **Y1. What changed (GD28).** `cdm::render_thread_budget`, the share of
  the render's budget by pixels, is gone with `Plan::counted_invocations`.
  Each thread of a draw that counts its steps takes
  `cdm::MAX_THREAD_STEPS` (2^23), and the render's count bounds the
  render (#1908). The two refusals keep their words: the count's ("the
  threads of draw N ran past the N steps of their render", #1908) and one
  thread's ("a thread of draw N ran past its N steps", #1889).
  `MAX_RENDER_STEPS`, `MAX_THREAD_STEPS`, `SUBMISSION_BOUND_NS` and
  `next_budget` do not change. The debug line of a render whose draws
  count their steps gains "N counted steps of a limit of N", and
  ", refused" when it was (GU24). A test may lower a thread's budget
  (`set_draw_thread_steps`).
- **Y2. Tests.** On the executor,
  `a_draw_of_few_fragments_is_bounded_by_its_render_not_by_a_share`
  (`translate/kernel_tests.rs`): the loop of 909 steps, refused at the old
  share of 500 steps, runs whole under 2^23 in 651 invocations and the
  652nd is stopped by the render's count. On a device,
  `a_draw_of_few_fragments_past_the_old_share_is_drawn_and_one_past_the_count_is_refused`
  (`render_tests.rs`): under a render budget of 500 steps a pixel the
  looping triangle is drawn, and sixteen layers of it are refused by the
  count, by name, with no refusal of one thread.
  `a_draw_whose_fragment_shader_loops_past_its_budget_is_refused_by_name`
  now lowers the budget of a thread, not of the render. In `cdm_tests.rs`,
  `a_thread_of_a_draw_takes_a_kernel_threads_most_and_the_count_bounds_the_render`
  and the rewritten
  `a_render_at_a_high_resolution_takes_no_more_steps_than_its_budget`.
  The device tests ran on llvmpipe (LLVM 23.1.5) in the container: the
  filter `loop` 9 passed, `few_fragments` 1 passed. The CI host has no
  Vulkan device, so there they return early.
- **Y3. What ran.** The 37 `type.*_frag` cases of R1 of GZ31q by name
  (`GZ28_NAMES`), on helios on 2026-12-12, work folder
  `/home/vmlab/src/stc/b2135`, code at `442ded88b`, lavapipe in the
  archlinux container (`vulkan-swrast` and `mesa` 26.3.1-3,
  `vulkan-icd-loader` 1.4.363.0-1), the debug lines of
  `apple::agx::vulkan` on. First all 37 in one machine, in 843 s. Then
  the 22 that the first run gave a budget below the full one, each alone
  in a machine of its own (three streams side by side), so that each ran
  at the full budget. The lines are in
  `measure/gz31/gz31y-lavapipe-one-machine.txt.gz` and
  `measure/gz31/gz31y-lavapipe-full-budget.txt.gz`. No case gave no
  result.
- **Y4. The fragments (GU24)** are 8,192 in each case, four triangles of
  2,048 (GF51): the counted steps of the 30 renders that passed all
  divide by 8,192 chunks of 256 steps (their greatest common divisor in
  chunks is 8,192), and every fragment of a case runs the same loop. The
  steps of a fragment below are the counted ones; each fragment also
  takes fewer than 256 steps that are not counted.
- **Y5. 30 of the 37 pass at the full budget**, against the 31 or 32 of
  GF53. The 7 others are refused by the render's count, none by a
  thread's budget, and no fragment came near 2^23 steps (the most is
  458,240). The 5 `vec4` insert cases are refused, as GF53 has it, and
  `vec2.i64.clamp_frag` passes at 323,328 steps a fragment. Two more are
  refused than GF53 estimated: `vec3.i64.bit_field_insert_offset16_count8`
  and `vec4.i64.bit_field_u_extract_offset16_count64`, each past 524,288
  steps a fragment, the full budget's share of 8,192 fragments.
- **Y6. In one machine the budget falls from case to case** (GF54). In
  the first run 14 of the first 15 cases passed at the full budget. The
  15th, `vec3.i64` insert, was refused by the count at 345 ms on the
  device, which sized the next budget to 1,246,395,476 steps. Each later
  refusal sized the next budget down again, to 68,781,824 steps at the
  lowest, and only 3 of the 22 cases after the first refusal passed. A refusal by the count has now taken the
  whole budget, as `next_budget` assumes, so the first cause of GF54 is
  gone. The second is not: lavapipe's device time includes its start-up
  (G16), for example 18.7 ms for 70.9 million steps and 145.2 ms for
  125.3 million in the same run.
- **Y7. No render stayed under `SUBMISSION_BOUND_NS` at the full budget
  on lavapipe.** The renders of the 37 at the full budget took 108 ms to
  1,432 ms on the device. A render that passes in more than half the
  bound leaves the budget as it is (`next_budget`), so the renders that
  passed, in 108 ms to 1,162 ms, did not size the budget down; only a
  refusal does. A render refused at its whole budget took 345 ms to
  1,432 ms (GU25, the first half, on lavapipe).
- **Y8. GQ15 and the device.** The board lead decided O1 (recorded in
  `GS1-GPU.md`). The card allows the check on `renderD129` only once
  every render stays under `SUBMISSION_BOUND_NS` on lavapipe, and by Y7
  none of the 37 did. So no case and no test ran on the host GPU, no lock
  was taken, and GU25 on RADV stays open: the device time of a render at
  its whole budget in 8,192 threads, and of one thread of a draw at 2^23
  steps, which none of the 37 reaches (Y5).
- **Y9. For the leader** (no card made). First, GZ31t (GQ16): 7 of the
  37 need a render in parts, 2 more than GF53 says. Second, GR25 seen on
  lavapipe: a render that passes in up to 12 times the bound leaves the
  budget. Whether that holds on RADV, and so whether `next_budget` should
  size the budget down after a slow render that passes, needs the check
  of Y8 under rules that allow it.

The table of the 37. *Steps*: the render's count, in steps. *A fragment*:
those steps over the 8,192 fragments. *Device*: the render's time on
lavapipe's device. The result and the device time are at the full budget
of 4,294,967,296 steps: from the first run for its first 15 cases, from
the runs of one case a machine for the other 22. *One machine*: the
result and the budget of that case in the first run.

| Case (`type.`) | Steps | A fragment | Device (ms) | Full budget | One machine |
|---|---|---|---|---|---|
| `vec2.i16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | 92,160 | 361.5 | Pass | Pass under 4,294,967,296 |
| `vec2.i32.bit_field_s_extract_offset64_count64_frag` | 744,488,960 | 90,880 | 110.3 | Pass | Pass under 4,294,967,296 |
| `vec2.i64.bit_field_insert_offset8_count16_frag` | 1,199,570,944 | 146,432 | 183.7 | Pass | Pass under 4,294,967,296 |
| `vec2.i64.clamp_frag` | 2,648,702,976 | 323,328 | 363.4 | Pass | Pass under 4,294,967,296 |
| `vec2.i8.bit_field_insert_offset16_count16_frag` | 1,042,284,544 | 127,232 | 149.5 | Pass | Pass under 4,294,967,296 |
| `vec2.i8.bit_field_u_extract_offset64_count16_frag` | 811,597,824 | 99,072 | 130.7 | Pass | Pass under 4,294,967,296 |
| `vec2.u16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | 92,160 | 131.3 | Pass | Pass under 4,294,967,296 |
| `vec2.u32.bit_field_u_extract_offset32_count64_frag` | 738,197,504 | 90,112 | 108.5 | Pass | Pass under 4,294,967,296 |
| `vec2.u64.bit_field_u_extract_offset16_count16_frag` | 979,369,984 | 119,552 | 161.9 | Pass | Pass under 4,294,967,296 |
| `vec2.u8.bit_field_s_extract_offset64_count8_frag` | 859,832,320 | 104,960 | 135.6 | Pass | Pass under 4,294,967,296 |
| `vec3.i16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | 210,176 | 510.0 | Pass | Pass under 4,294,967,296 |
| `vec3.i16.div_frag` | 304,087,040 | 37,120 | 169.4 | Pass | Pass under 4,294,967,296 |
| `vec3.i16.shift_right_logical_shift32_frag` | 268,435,456 | 32,768 | 154.4 | Pass | Pass under 4,294,967,296 |
| `vec3.i32.bit_field_s_extract_offset16_count32_frag` | 1,709,178,880 | 208,640 | 197.0 | Pass | Pass under 4,294,967,296 |
| `vec3.i64.bit_field_insert_offset16_count8_frag` | 4,295,639,040 | past 524,288 | 344.6 | Fail, refused by the count | Fail under 4,294,967,296 |
| `vec3.i64.bit_field_u_extract_offset64_count8_frag` | 3,349,151,744 | 408,832 | 519.0 | Pass | Fail under 1,246,395,392 |
| `vec3.i64.sub_frag` | 553,648,128 | 67,584 | 357.5 | Pass | Pass under 754,720,768 |
| `vec3.i8.bit_field_s_extract_offset8_count8_frag` | 1,956,642,816 | 238,848 | 705.3 | Pass | Fail under 754,720,768 |
| `vec3.i8.shift_right_arithmetic_shift16_frag` | 306,184,192 | 37,376 | 379.2 | Pass | Pass under 327,153,152 |
| `vec3.u16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | 210,176 | 660.3 | Pass | Fail under 327,153,152 |
| `vec3.u32.bit_field_s_extract_offset8_count32_frag` | 1,721,761,792 | 210,176 | 363.8 | Pass | Fail under 387,906,304 |
| `vec3.u64.bit_field_s_extract_offset32_count8_frag` | 3,384,803,328 | 413,184 | 504.0 | Pass | Fail under 420,896,000 |
| `vec3.u64.sgreaterthanequal_frag` | 559,939,584 | 68,352 | 347.0 | Pass | Fail under 352,923,904 |
| `vec3.u8.bit_field_s_extract_offset16_count64_frag` | 2,004,877,312 | 244,736 | 702.8 | Pass | Fail under 277,533,184 |
| `vec3.u8.mod_frag` | 360,710,144 | 44,032 | 506.6 | Pass | Fail under 209,567,488 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | 4,295,942,144 | past 524,288 | 1390.5 | Fail, refused by the count | Fail under 123,269,376 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | 4,295,936,000 | past 524,288 | 576.3 | Fail, refused by the count | Fail under 84,921,344 |
| `vec4.i32.ulessthan_frag` | 343,932,928 | 41,984 | 306.4 | Pass | Fail under 88,117,248 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | 4,295,649,280 | past 524,288 | 523.3 | Fail, refused by the count | Fail under 107,495,168 |
| `vec4.i64.shift_right_arithmetic_shift8_frag` | 899,678,208 | 109,824 | 387.1 | Pass | Fail under 94,251,264 |
| `vec4.i8.bit_field_s_extract_offset32_count64_frag` | 3,753,902,080 | 458,240 | 1161.9 | Pass | Fail under 76,993,024 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | 4,295,942,144 | past 524,288 | 1431.6 | Fail, refused by the count | Fail under 68,781,824 |
| `vec4.u32.bit_field_s_extract_offset32_count16_frag` | 3,103,784,960 | 378,880 | 501.3 | Pass | Fail under 368,605,696 |
| `vec4.u32.min_frag` | 343,932,928 | 41,984 | 316.2 | Pass | Pass under 383,365,632 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | 4,296,489,984 | past 524,288 | 557.9 | Fail, refused by the count | Fail under 383,365,632 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | 4,296,032,256 | past 524,288 | 1340.5 | Fail, refused by the count | Fail under 235,968,768 |
| `vec4.u8.bitwise_and_frag` | 356,515,840 | 43,520 | 407.1 | Pass | Fail under 158,262,528 |

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 37 names> GZ28_TIMEOUT=3600 GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<one name> GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
```

The 37 names are the `type.*_frag` cases of
`gz31q-spirv_assembly-rerun-lavapipe.txt.gz`. On helios `b2135-lvp.sh`
runs the first, `b2135-each.sh <stream> 3` the second for each case of
`b2135/full-names.txt`, `b2135-table.py` reads a `.txt` into the rows,
and `b2135-devlvp.sh <filter>` runs the device tests on lavapipe.

## GZ31w: fma under a denormal float control (R2, M5), and the two float-control vertex cases (R3, card #2130)

Codes `W1` to `W9` belong to this section; `R2` and `R3` are those of
GZ31q, `M5` that of GZ31g and `P6` that of GZ31p. No Apple file is in the
repo or in CI (C2). The card ran the cases on lavapipe in the container
first (MD15) and then on RADV `renderD129` under `win3d-gpu-AMD1.lock`
(three runs of 124 to 146 s each, the lock taken at once).

- **W1. R2 was fixed by GZ31p.** `opfma.fp16.vec3.rte.denorm_preserve.float_controls`
  passes on `next` at `efcbc5755` on lavapipe and on RADV. GZ31q's run
  was on `54bdf2bce`, before GZ31p's `half_fma` (#2113) merged. No change
  was needed for it.
- **W2. M5's fp32 case is RADV's split of `Fma`, which the model asked
  for.** On RADV the case printed
  `fma(0x1.fffffep+127, 0x1.fffffep+127, -inf) got: -nan, expected: -inf`
  and 15 more like it: a product past the largest float with an infinite
  addend of the other sign. The translator wrote the AGX's `ffma` as
  GLSL.std.450 `Fma`, which Mesa's SPIR-V front end makes `ffma_weak`
  (Vulkan gives `Fma` the precision of an `OpFMul` and an `OpFAdd`), and
  RADV splits it on a chip with `v_mad_f32`
  (`nir_float_muladd_support_prefers_split`, `ac_nir.c`): RAPHAEL_MENDOCINO
  is one. The rounded product is an infinity, and the sum a NaN. Neither
  candidate of P6 was the cause. Lavapipe fuses `Fma`, so the case passed
  there.
- **W3. The fix of M5.** The AGX's `ffma` is fused. Where the host has
  `VK_KHR_shader_fma` with `shaderFmaFloat32` (RADV, ANV and NVK do,
  lavapipe does not), the device enables it, and every translated module
  goes to the host with each GLSL `Fma` replaced by the `OpFmaKHR` of
  `SPV_KHR_fma` (`spirv::fuse_fma`, `Gpu::host_module`), which is fused.
  Ids and operands do not change. The capability `FMAKHR` and the
  extension come first in the module. A host without the feature takes
  the module as before. A first try, a guard that computed again where
  the host's `Fma` of two finite sources was not finite, fixed the
  infinities but not the rounding: on RADV the case then failed on
  `fma(0x1.fffffep+127, 0x1.fffffep-1, -0x1.fffffep+127)` (`-0x1p+104`
  for `-0x1.fffffep+103`), the rounding of a split product. So the guard
  was taken out for `OpFmaKHR`.
- **W4. The cause of the denormal vertex case.** The AGX's float
  instructions flush 32-bit denormal results ("AGX generally flushes FP32
  denorms", `agx_nir_lower_fminmax.c`). Mesa's `fmax` is an `fcmpsel`,
  which does not flush, and then an `fadd` of -0.0, which does. The
  translation kept the host's denormal, so `max` of two denormals gave
  `0x000003f0` for 0. The compute case of the same name
  (`compute.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero`)
  failed the same way on both hosts. It was added to the run. So the
  cause is the model's, not lavapipe's (GX5).
- **W5. The fix of W4.** `flush_denormal` (`translate/alu.rs`) turns a
  denormal result of each float operation with a 32-bit destination into
  the zero of its sign. Its sources are left as they are: Vulkan lets
  `DenormFlushToZero` keep a denormal source. A 16-bit result keeps a
  subnormal half. P6's flush had broken `vk_sample`'s two sparse tests:
  Mesa's border emulation mixes the residency code with `fadd` and
  `ffma`, and the code 1 is a denormal as a float, which the flush made
  0, resident. The code of a tile that is not resident is now
  `NOT_RESIDENT` (`0x3f800001`, bit 0 set in a normal float,
  `translate/residency.rs`). Mesa's driver only tests bit 0 (`iand` 1) and
  combines codes with `ior`.
- **W6. The cause of the `refract` case.** With an argument of infinity,
  Mesa's program computes `0.0 * inf` in an `ffma` and has an `fmul` by
  0.0. The SPIR-V of the translation had no float control, so the host's
  compiler took `0 * x` as 0. The NaN of the dot product was lost, and the
  result was `inf` where dEQP wants a NaN. The compute case of the same
  name failed the same way on lavapipe. The program came from a
  diagnostic run that logged every translated program, with a patch that
  is not committed.
- **W7. The fix of W6.** Every module declares `SignedZeroInfNanPreserve`
  of 32 bits (`SPV_KHR_float_controls`, core in Vulkan 1.2), as the AGX
  keeps them (`hk` names them preserved). The module's halves are 32-bit
  floats, so 32 bits covers them. The device logs a warning on a host
  without `shaderSignedZeroInfNanPreserveFloat32`. RADV and lavapipe have
  it.
- **W8. Tests.** `tests/alu.rs`:
  `a_32_bit_float_result_flushes_its_denormals` (Mesa's `fmax` of two
  denormals, a denormal and a negative denormal times 1, the least normal
  float, and a subnormal half), `a_module_takes_the_fused_fma_of_spv_khr_fma`
  (the rewrite of Mesa's `ffma` program and its results on the overflow
  triples of W2, where the same module split by hand gives a NaN), and
  `a_module_preserves_signed_zeros_infinities_and_nans`. The executor
  runs `OpFmaKHR`. `vk_sample`'s sparse tests now pass with the flush.
  The tests of `vmlab-hv-agx` on helios: all pass, `cargo fmt --check`
  and `cargo clippy -D warnings` of `vmlab-hv-agx` and `vmlab-hv-devices`
  are clean.
  On lavapipe in the container the tests of `apple::agx` found one
  reference that kept a denormal:
  `image_address_tests::a_load_by_address_reads_each_format_from_its_miptree_offset`
  runs Mesa's `read_write` kernel, which doubles an rgba32f texel of
  random words, against the GLSL on the executor, which does not flush.
  Its reference now holds the zero of its sign where the GLSL wrote a
  denormal into a 32-bit float channel. After that, on `bf8cde713`
  (`b2130-devlvp.sh apple::agx`): 441 passed, 0 failed, 1 ignored. The gate's sample of GZ28
  (`run.sh sample`) on lavapipe on `6ccb370e9`: 61 cases, all pass.
- **W9. R3 is not lavapipe's.** Both vertex cases fail on RADV as on
  lavapipe before the fixes, and pass on both after.

**The rerun.** Before: on `1076ac3e8` (`efcbc5755` of `next` plus the case
list). After: on `6ccb370e9`. All ran on helios on 2026-12-12 in
`/home/vmlab/src/stc/b2130`, with assets copied from `gpu-assets`, on
lavapipe (Mesa 26.3.1, `vulkan-swrast 1:26.3.1-3`) in its container and
on RADV (Mesa 26.2.6, `vulkan-radeon 3:26.2.6-1`, AMD Ryzen 9 9950X
graphics, RAPHAEL_MENDOCINO). The cases are the five of
`measure/gz31w/cases.txt`. A case took 18 to 24 s on either host. No
case lost the device, and no Xid appeared. The lines are in
`measure/gz31w/<host>-before.txt.gz`, `<host>-first.txt.gz` (`6647cb306`,
with the guard of W3) and `<host>-after.txt.gz`.

| Case | lavapipe before | RADV before | lavapipe after | RADV after |
|---|---|---|---|---|
| `compute.opfma.fp16.vec3.rte.denorm_preserve.float_controls` (R2) | Pass | Pass | Pass | Pass |
| `compute.opfma.fp32.vec3.undef.denorm_flush.float_controls` (M5) | Pass | Fail | Pass | Pass |
| `graphics.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero_vert` (R3) | Fail | Fail | Pass | Pass |
| `graphics.float_controls2.fp32.input_args.refract_testedWithout_NotNaN_OR_NotInf_arg1_inf_arg2_unused_res_nan_deco_vert` (R3) | Fail | Fail | Pass | Pass |
| `compute.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero` (W4) | Fail | Fail | Pass | Pass |

On `6647cb306` all five passed on lavapipe, and on RADV all except M5's
fp32 case (W3).

```
GZ28_DIR=/home/vmlab/src/stc/b2130 GZ28_LAVAPIPE=1 GZ28_PRINT=1 \
  GZ28_CASES=$PWD/hv/docs/plans/phase-asahi/measure/gz31w/cases.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2130 GZ28_PRINT=1 \
  GZ28_CASES=$PWD/hv/docs/plans/phase-asahi/measure/gz31w/cases.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 100000 1
```

The second command is the RADV run: `run.sh` takes the lock for at most
30 minutes. `GZ28_CASES` needs an absolute path, because `run.sh` changes
to `hv` first.

## GZ31v: compute robustness with no line (S5), null descriptors (S8), the memory barrier of S7 and the smaller lines of `binding_model` (S6, card #2128)

Codes `V1` to `V13` belong to this section; `S1` to `S8` are those of
GZ31h. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **V1. The cases.** The 37 cases of `robustness` whose first line in
  GZ31h was not S1's (S5's 22, S7's 8, S8's 6 and the one "no entry at
  level N" of `buffer_access.compute.texel_copy`), the 23 of S6 in
  `binding_model`, and the one of GZ26b2b in
  `renderpasses.dynamic_rendering`, in `measure/gz31v/cases-<group>.txt`.
- **V2. Before.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2128`, on lavapipe in the archlinux container
  (`GZ28_LAVAPIPE=1`, `vulkan-swrast 1:26.3.1-3`), at `c01de25fb` (the
  `next` the card started from and the case lists), with the assets of
  `/home/vmlab/src/stc/gpu-assets` copied. `robustness`: 31 pass and 6
  fail. Every case of S5 and of S7 passes, and so does the `texel_copy`
  case. The 6 that fail are S8's, each with its line. `binding_model`: 8
  pass and 15 fail. `renderpasses.dynamic_rendering`: the one case fails
  with GZ26b2b's line. The lines are in
  `measure/gz31v/lavapipe-before-<group>.txt.gz`.
- **V3. S7 is fixed in `next`.** GZ31p (#2113, P3) made Mesa's memory
  barrier sequence in a fragment shader the host's `OpMemoryBarrier`. No
  case of the 8 logs the line now, and all 8 pass on lavapipe. Nothing was
  left to fix.
- **V4. The cause of S5, by reading.** All 22 pass on lavapipe before any
  change, so the cause is not in the translation alone and could not be
  shown on this card, which used no GPU. Mesa's Vulkan driver leaves the
  bounds of an image access to the hardware, which reads zero and writes
  nothing outside the image: a texel fetch or image load at a layer or
  level outside the view, and any access of a texel buffer or a
  multisampled store outside its image, is sent to the coordinate 0xFFF0
  (`agx_nir_lower_texture.c`, `lower_image_load_robustness`,
  `lower_robustness`, and `libagx_lower_txf_robustness` in
  `libagx/texture.cl`, "hardware-level robustness2 behaviour"). The
  translation keeps that coordinate, and the host device was created with
  no robustness feature, so the host's result there was undefined.
  Lavapipe reads zero. A GPU that clamps an array layer (a cube array's
  layers) or reads past the one row of a 1D image's 2D host image gives
  other texels: the 18 cases of `image_robustness` are the `1d` storage
  images and `cube_array` sampled images, which are exactly these
  accesses.
- **V5. The fix of S5.** The host device is created with
  `robustImageAccess2` (`VK_EXT_robustness2`) where it has it, else with
  `robustImageAccess` (Vulkan 1.3), and with neither only where it has
  neither (`vulkan::robust_images`, `Features::robust_images`). Test:
  `render_tests::the_host_device_bounds_image_accesses_with_the_strongest_robustness_it_has`.
  The 4 compute cases of storage and uniform buffers (`pipeline_robustness`
  2, `robustness2` 2) read buffers by address, which no host feature
  bounds. They pass on lavapipe, and their RADV failure is not traced.
- **V6. The cause of S8.** Mesa writes a null descriptor of a sampled
  image as one R8 texel at the zero page (`AGX_ZERO_PAGE_ADDRESS`, `1 <<
  32`) with every channel the constant 0, of dimension 1D whatever the
  binding declares (`agx_set_null_texture`). The model compared that
  dimension with the SPIR-V declaration and refused a 3D, cube or cube
  array binding, and a multisampled one.
- **V7. The fix of S8.** `sampling::null_texture` takes a texture at the
  zero page whose channels are all the constant 0 as a null descriptor and
  shapes it as the binding declares: one texel a layer in the GPU tiling
  (six layers for a cube, so the layers stay in the zero page), four
  samples for a multisampled binding, of the class the binding samples.
  `draw::sampled` and the table of computed textures take it so, and
  write its descriptor again in that shape, so the texture cache, which
  keys a conversion by the descriptor, keeps one host image per shape.
  Test:
  `sampling_tests::a_null_descriptor_reads_zero_in_any_dimension_and_as_a_multisampled_texture`
  (every dimension, arrayed or not, multisampled, and each class: the
  host image and its view, every channel `ZERO`, the texels in the zero
  page, and the descriptor written again decodes to the same texture).
- **V8. After.** The same three lists at `d84dbbd86` (the two fixes), in
  `measure/gz31v/lavapipe-<group>.txt.gz`. The device tests of
  `apple::agx` on lavapipe (`b2128-devlvp.sh apple::agx::`) at
  `d84dbbd86`: 443 passed, 0 failed, 1 ignored.

| Cases | Before: pass | Before: fail | After: pass | After: fail |
|---|---|---|---|---|
| S5 (`robustness`, no line) | 22 | 0 | 22 | 0 |
| S7 (`robustness`, a memory barrier) | 8 | 0 | 8 | 0 |
| S8 (`robustness2`, a null descriptor) | 0 | 6 | 2 | 4 |
| `buffer_access.compute.texel_copy` (no entry at level 0) | 1 | 0 | 1 | 0 |
| S6 (`binding_model`) | 8 | 15 | 8 | 15 |
| GZ26b2b (`renderpasses.dynamic_rendering`) | 0 | 1 | 0 | 1 |

  The 4 of S8 that still fail: `samples_4.2d.comp` stops at the next
  refusal, "the texture at 0x100000000: a multisampled texture in a
  kernel". The `3d`, `cube` and `cube_array` `.frag` cases fail with no
  line. A sweep of the `r32f` null sampled images of every dimension
  (`measure/gz31v/cases-null-sweep.txt`, at `3e7a6edde`, which differs
  from `d84dbbd86` only in the class of a null texture that a binding
  samples as an integer) passes every `comp` case and the `1d`, `1d_array`,
  `2d` and `2d_array` `.frag` cases, and fails the `3d`, `cube` and
  `cube_array` `.frag` cases (`lavapipe-null-sweep-robustness.txt.gz`; the
  `vert` cases are NotSupported). The fragment program of the `3d` case
  has a `query_lod` of the slot. That is the first candidate, not shown.
- **V9. S6 and GZ26b2b, by count.** The 23 cases at `c01de25fb`: 8 pass
  at the start already: the 6 of `mutable_descriptor` and the 2 of
  `descriptorset_random` whose image had no entry at level 0, fixed by M3
  of GZ31p. Of the 15 that fail, both before and after:
  - 8 `descriptorset_random` fragment shaders, "a storage image of state
    slot N, which no state store fills" (`draw::storage_images`), and 1
    kernel, "no texture word and no state store names state slot N"
    (`compute::descriptor`), are one cause, from the debug log of one of
    each (`GZ28_LOG=warn,vmlab_hv_devices::apple::agx=debug`). The
    preamble loads an index from a buffer, computes the offset of an
    element of an array of storage images from it (`load r0, du0, 61`;
    `imul r0, r0, 48`; `iadd r1, r0, 120`) and copies the PBE descriptor
    at that offset into a state slot (`load ts0, du2, r1`), which an
    `imgw` then writes. A state store at an offset the preamble computes
    is taken by the probe and the table (GZ28v) only for a sample. An
    image write or a load through such a slot is not: the probe puts no
    key for it, and the real draw has no descriptor for the slot. Not
    fixed. A fix gives the probe a key of an image slot and takes the
    slot's one descriptor from it.
  - 5 draws and 1 kernel, "the descriptor of a texture at a computed
    offset at X: no entry at level N", or GX16's line in one of them
    after: U1 of GZ31t, a computed load whose offset is a texel of a
    computed load (rung 3 of GD18). GX16's case of GZ31h is one of these
    6.
  - 1, GZ26b2b's "a render of 4 layers with a depth or stencil buffer,
    which the renderer does not draw yet": the renderer still draws no
    layered depth or stencil buffer. Not changed.

### The causes for the leader to card

- **V10. An image write through a state slot that a state store fills at
  an offset the preamble computes** (V9, 9 cases of
  `descriptorset_random`): the probe and the table of GZ28v for `imgw` and
  `rw` loads.
- **V11. A null descriptor of a 3D or cube sampled image in a fragment
  shader** (V8, 3 of `robustness2`): wrong results with no line. The
  first candidate is the `query_lod` of the slot.
- **V12. A multisampled texture in a kernel** (V8, 1 of `robustness2`,
  a null descriptor of `samples_4`).
- **V13. S5 on a GPU.** V5's fix is in the model for every driver, and
  the 22 cases pass on lavapipe before and after it. They were not rerun
  on RADV.

### Commands

On helios, as vmlab, with the assets at `/home/vmlab/src/stc/b2128/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2128 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31v/cases-<group>.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh <group> 0 100000 1
```

`b2128-after.sh apple::agx::` on helios brings `b2128/src` to the newest
`card-2128`, runs the device tests of that filter on lavapipe and then
the three lists.

## GZ31z: computed tables of two classes, one table per module, `imgw` by address in a fragment shader, a 3D base-mip storage view, and a stale load (card #2136)

Codes `Z1` to `Z10` belong to this section. Its sources are U2 to U4 of
GZ31t and the review notes N1 and N2 of #2125 and of #2126. U1 of GZ31t is
rung 3 of GD18 (GX16) by design and is left. No Apple file is in the repo
or in CI (C2). The card ran on lavapipe only, in the container of MD15:
no host GPU and no lock.

- **Z1. U2 of GZ31t and N2 of #2125 are one limit.** Rung 2 (GZ24) gave a
  draw one table of one SPIR-V image type and one class, so the computed
  samples of one module had to read textures of one class
  (`draw::table_class`) and one type (`computed.rs`'s "sampled as two
  kinds of image"). `descriptorset_random` indexes an array of float
  images and one of integer images, or of two types, in one shader. The 5
  cases of N2 of #2125 (3 of two classes, 2 of two types) and the 5 of U2
  (4 and 1) are 10 distinct cases.
- **Z2. The fix of Z1: a tag a key, and one array a type.** Each computed
  sample puts its key with a **tag** in bits 48 to 62
  (`translate::key_tag`): the stage, the part and the offset of the
  sample. The renderer reads the class of each tag's textures from their
  descriptors (`draw::table_classes`, `Bindings::table_classes`), and the
  sample takes its elements as an image of that class. The module declares
  one array of each image type it samples, all at `TABLE_BINDING` and of
  one length (aliased descriptors of `VK_EXT_descriptor_indexing`), and
  names the type of each tag (`Interface::table_tags`), so element `i` is
  a view of the type of the tag of key `i` (`draw::table_parts`). So one
  table holds textures of several classes and types, and the limit of one
  table per module is gone with it. A descriptor that two samples of two
  types read is two keys and two elements. One sample whose keys are of
  two classes is still refused by name, and so is a sample past byte 8,191
  of its part, whose offset the tag does not hold
  (`translate::TAG_PART_BYTES`). The samplers of a table take the class of
  its textures when they have one, else float.
- **Z3. U3 of GZ31t: an `imgw` at a PBE descriptor offset the program
  computes.** The debug log of `sets8.unifindexed.*` shows the preamble
  computing the offset into a uniform (`mov r1, u26`, then `imgw
  r8_r9_r10_r11, du22, r1, r6, 0, 2d`), so the trace knows no offset and
  GZ16e's heap image had none. The rerun showed the same line in 12 of the
  50 cases, kernels among them. The fix (`bindless.rs`,
  `computed.rs::imgw_computed`, `draw::computed_pbes`) takes it as rung 2:
  the probe puts the key of the PBE descriptor with a tag that marks it a
  PBE's (`translate::key_is_pbe`), the renderer reads the 32 bytes at each
  such key and makes an image by address of each at a slot from
  `COMPUTED_PBE_SLOT` (`Bindings::computed_pbes`), and the real draw or
  launch writes the image of its key, one selection a key, and counts a
  miss where none is its key (GX16). PBE keys are not in the sorted keys
  of the table. A kernel with one reaches all its images by address, as a
  kernel with a heap PBE does (GZ16e).
- **Z4. U4 of GZ31t: a storage view of level 1 of a mipmapped 3D image.**
  `WrittenImage::from_texture` refused it, as `decode_pbe` refuses a PBE
  descriptor of such a view, whose depth is the level's. A texture
  descriptor names the image's base width, height and depth with the
  view's first level (`hk_image_view.c`'s `pack_texture`: `depth` is the
  layout's depth for a 3D view, read for facts under D3), so the level of
  the miptree is the view's, and the refusal is lifted.
- **Z5. N1 of #2126: a load that would read a stale copy.** A fragment
  shader's load (`rw`) at a computed offset reads the table's host copy,
  made before the draw. `draw::table_parts` refuses, by name, such a load
  of an image that the shader also writes by address (its storage images,
  its spilled render targets, its heap PBEs and the computed PBEs of Z3,
  `draw::written_images`): "a load at a computed offset of the image at X,
  which the program also writes". A kernel keeps the old behaviour (GZ31t
  T5): its written images are host storage images, and the card asked for
  the fragment shader's load.
- **Z6. N2 of #2126.** A slot of the memory form with no descriptor now
  says "a storage image loaded in the memory form (slot N), whose
  descriptor no trace read", not "state slot N, which no state store
  fills" (`draw::storage_images`).
- **Z7. Tests.** `computed::tests::one_table_holds_textures_of_two_classes_and_two_image_types`
  (two samples of one descriptor put two tagged keys; the real draw
  declares an array of float 2D images and one of sint 2D arrays at one binding and samples
  element 0 and 1), `a_sample_past_the_bytes_a_tag_holds_is_refused_by_name`,
  `an_imgw_at_an_offset_the_program_computes_takes_the_probe_and_its_image`
  (Z3 in a kernel: the refusal without a probe, the key with its PBE tag,
  the write of the key's texel through the address table and a miss for
  another key), `probe_set_tests::a_table_takes_a_class_per_tag_and_refuses_one_tag_of_two`,
  `each_element_of_a_table_is_a_view_of_the_type_of_its_tag` (a 2D view
  and a 2D array view in one table),
  `a_computed_load_of_an_image_the_program_writes_is_refused` (Z5),
  `image_tests::a_loaded_view_of_a_later_level_of_a_mipmapped_3d_image_is_its_level`
  (Z4), and the refusal text of Z6 in
  `spill_tests::a_fragment_shaders_preamble_loads_storage_images_in_the_memory_form_by_address`.
  The tests of rung 2 that build keys by hand take the tag
  (`computed_tests.rs`'s `tagged`, `vk_sample.rs`'s pick harness, whose
  sample and border twin are two tags now).
- **Z8. The rerun (N1 of #2125).** 50 cases of `binding_model`, all
  `descriptorset_random` but U4's: the 35 whose first line in GZ31s was
  S2's, the 10 of Z1, the 4 with the `imgw` line in GZ31s and GZ31t, and
  U4's (`measure/gz31z/cases-<set>.txt`, all in
  `cases-binding_model.txt`). On helios on 2026-12-12, in
  `/home/vmlab/src/stc/b2136` (assets copied from `gpu-assets`), on
  lavapipe in its container (`vulkan-swrast 1:26.3.1-3`, `mesa
  1:26.3.1-3`, `vulkan-icd-loader 1.4.363.0-1`), in one start of `deqp-vk`
  (GZ31x), on `acbae3a62` and again on `ba1f29e29` (merged with `next`),
  with the same result and the same first line in each case: 21 pass and
  29 fail. The second run took 32.6 s of case time, the slowest case 2.8 s
  (U4's). No case was without a result and no line was cut by the kernel.
  The lines of the second run are in
  `measure/gz31z/lavapipe-binding_model.txt.gz` (the `@H` lines at INFO
  that are not channel errors left out). Before, all 50 failed.

| Set | Cases | Pass | Fail |
|---|---|---|---|
| S2 of GZ31s (N1 of #2125) | 35 | 15 | 20 |
| Z1 (U2 of GZ31t, N2 of #2125) | 10 | 2 | 8 |
| U3 of GZ31t and GZ31s's `imgw` | 4 | 3 | 1 |
| U4 of GZ31t | 1 | 1 | 0 |
| **all** | 50 | 21 | 29 |

| First line of vmlab-hv of a failure | Cases |
|---|---|
| draw N: the descriptor of a texture at a computed offset at X: no entry at level N (U1 of GZ31t) | 18 |
| the kernel or draw N: the PBE descriptor at a computed offset at X: no entry at level N | 4 |
| the kernel or draw N, computed texture N: a Texture whose Channels is X, or with bits of byte 8 that no field has | 3 |
| draw N, computed texture N: a load at a computed offset of the image at X, which the program also writes (Z5) | 2 |
| draw N: the PBE descriptor at a computed offset at X: a written image: a linear image with mipmaps | 1 |
| GX16: draw N took 64 sample(s) of textures at computed offsets its probe did not see | 1 |

- **Z9. What the 29 failures stop at.** None has the line of Z1, of U3,
  of U4 or of S2 now. 2 are the refusal of Z5 by name, which is the
  card's fix. The other 27 are in `dynindexed` and `runtimesize` cases,
  whose descriptor offsets come from what the program loads, and are rung
  3 (GX16, U1 of GZ31t): the probe gives zero for a load at a computed
  offset, so it puts keys the real draw does not take. Each of the 4 PBE
  keys that do not map is 2^32 past an address of the job's memory
  (`0x30ff5dff28`, where the job's descriptors are at `0x2fff...`): a
  32-bit offset below zero, as an index computed from a loaded zero less a
  constant gives. The 4 keys that read no
  texture or PBE descriptor (a channels field or a bit that no descriptor
  has, a linear PBE with mipmaps) are of the same cases and taken to be of
  the same cause, which the logs do not show as directly.
- **Z10. Limits.** A key's tag holds a sample's offset up to byte 8,191
  of its part. The model's SPIR-V executor names an image by its binding
  and element only (`exec.rs`), so it does not tell two aliased arrays
  apart; the test of Z2 checks each array's type in `table_tags` instead.

```
GZ28_DIR=/home/vmlab/src/stc/b2136 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 \
  GZ28_CASES=<checkout>/hv/docs/plans/phase-asahi/measure/gz31z/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

The helper `b2136-lvp.sh <tag> [cases]` on helios runs that command from
a work checkout of the branch, `b2136-sum.py` gives the first line of each
case, and `b2136-prog.py` the messages of one case (the debug log of Z3
took `GZ28_LOG=warn,vmlab_hv_devices::apple::agx::draw=debug`).

## GZ32f: incremental serial reads in the batch runner (card #2147)

On helios at `1b8ce6080`, `GZ28_LAVAPIPE=1 GZ28_BATCH=0 measure/gz28/run.sh api 0 300 1000`
ran in the Arch Linux container with lavapipe and no host GPU. The 300
sorted `@R` lines matched GZ31x's `measure/gz31/gz31x-api-one-start.txt.gz`
exactly (91 Pass, 205 NotSupported, 4 Fail). X6's
`api.image_clearing.dedicated_allocation.clear_color_attachment.single_layer.a2r10g10b10_unorm_pack32_64x11_clamp_input_sample_count_2`
again failed with a colour mismatch. One start produced one `@S`, 300
`@T` and no `@N` lines. The unit test
`watched_deqp_output_survives_split_lines_and_a_restart` passed with a
split `DeviceLost` line and one case left for the next start.

## GZ31x: a slice of cases in one start of `deqp-vk` (R4 of GZ31q, card #2131)

Codes `X1` to `X8` are new and belong to this section. No model code
changed. No Apple file is in the repo or in CI (C2).

- **X1. What changed.** The runner of GZ28
  (`deqp_vk_cases_each_give_a_result` in `s1_apple.rs`) runs the cases of
  a slice in one start of `deqp-vk`, from a case file
  (`--deqp-caselist-file`) that it writes in the guest, and still gives
  one `@R` and one `@T` line a case. `VMLAB_HV_TEST_APPLE_<row>_BATCH`
  is the count of cases a start: 1, or unset, is the old mode of one start
  a case, and 0 runs the whole slice in one start. `measure/gz28/run.sh`
  passes `GZ28_BATCH`, 0 by default; `GZ28_BATCH=1` gives the old mode.
  `@T` of a case is now the host time from its `Test case` line to the
  next; a new line `@S <first case> <seconds>` is the start of `deqp-vk`
  before its first case. `table.py` reads `@R` and `@H` only and is
  unchanged.
- **X2. A case that ends its start.** `deqp-vk` ends its session after a
  `DeviceLost` result (`--deqp-terminate-on-device-lost` is on by
  default, `tcuTestSessionExecutor.cpp`) and after a `ResourceError`. The
  runner (`settle_start`) records the cases of a start up to the first one
  with no result (a crash) or with `DeviceLost`, `ResourceError`, `Crash`
  or `Timeout`; that case is named on stderr, each case of the start that
  did not run, or ran after it, gets a line `@N <case> <the case that
  ended the start>`, and a new start runs them. A start that ran fewer
  cases than it was given with none of these was ended by its last case.
  A start that ran no case records its first case with no result, so each
  start moves on. The runner did not know the result word `DeviceLost`
  before (a lost device gave `NoResult`); it does now. Unit tests:
  `a_start_of_deqp_vk_is_settled_case_by_case`,
  `the_cases_of_a_start_of_deqp_vk_are_read_in_order` and
  `a_case_file_is_written_in_short_lines`. No case of the four runs of X4
  lost the device or crashed `deqp-vk`, so the restart ran in the unit
  tests only.
- **X3. What a case of a start keeps.** The lines of vmlab-hv (`@H`) go
  with the case whose `Test case` line came last before them, and the
  kernel's ring (`dmesg -c`, `@K`), read after the start, with the case
  that ended it, or the last. `VMLAB_HV_TEST_APPLE_<row>_IMAGES` needs the
  old mode and says so. `_PRINT` prints each start's output and the end of
  its `.qpa` log.
- **X4. What ran.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2131`, on the code at `ee7306963`, on lavapipe in
  the throwaway archlinux container (`GZ28_LAVAPIPE=1`: `vulkan-swrast`
  and `mesa` 26.3.1-3, `vulkan-icd-loader` 1.4.363.0-1), no host GPU, no
  render node and no lock (MD15). The assets are a copy of
  `/home/vmlab/src/stc/gpu-assets`. `spirv_assembly 0 100 80` (100 cases,
  the first 100 of GZ31q's sample) and `api 0 300 1000` (300 cases, one in
  1,000 of 322,237), each with `GZ28_BATCH=1` and with `GZ28_BATCH=0`,
  the four runs side by side. The lines (`@R`, `@T`, `@S`, `@N`) are in
  `measure/gz31/gz31x-<group>-one-a-start.txt.gz` and
  `measure/gz31/gz31x-<group>-one-start.txt.gz`.

### The times

| Cases | Mode | Starts | Wall time of the run | Case time (`@T`) | Start (`@S`) | Mean `@T` |
|---|---|---|---|---|---|---|
| 100 of `spirv_assembly` | one start a case | 100 | 1,967 s | 1,919.5 s | (in `@T`) | 19.20 s |
| 100 of `spirv_assembly` | one start | 1 | 68 s | 7.9 s | 19.0 s | 0.08 s |
| 300 of `api` | one start a case | 300 | 295 s | 161.8 s | (in `@T`) | 0.54 s |
| 300 of `api` | one start | 1 | 144 s | 27.5 s | 0.8 s | 0.09 s |

The wall time is that of `run.sh` (the build, the boot, the case list read
from the image, and for one start the case file written, a line of names
at a time). R4 holds: a case of `spirv_assembly` took 17.1 to 24.7 s
alone, and the start that takes it is 19.0 s once; the 100 cases ran in
68 s of wall time instead of 1,967 s, 29 times faster. The start of
`deqp-vk` for `api` is short (0.8 s), and its cases ran in 144 s instead
of 295 s; the rest of the 144 s is the boot and the case list of 322,237
names.

### The results

- **X5. `spirv_assembly`: the same.** The 100 cases give the same result
  both ways: 65 Pass and 35 NotSupported. `opfma.fp16.vec3.rte.denorm_preserve.float_controls`,
  the one Fail of these cases in GZ31q, passes both ways: GZ31p (#2113)
  fixed it after GZ31q ran.
- **X6. `api`: one case differs, and not by the mode.** 299 of the 300
  give the same result both ways (91 Pass, 205 NotSupported and 3 Fail).
  `api.image_clearing.dedicated_allocation.clear_color_attachment.single_layer.a2r10g10b10_unorm_pack32_64x11_clamp_input_sample_count_2`
  passes in a start of its own and fails in the start of 300 ("Color value
  mismatch! Ref:(0, 0, 0, 0) ... Color:(0.599218, 0.608993, 0.14565,
  1)"). In both runs vmlab-hv refused the render with a channel error:
  llvmpipe has no colour framebuffer and no image of 2 samples (GZ26b2c,
  GZ26b2d). So the case reads memory that the refused render never wrote,
  whose content depends on what ran before in the process. Run alone in
  one start (`GZ28_NAMES`, `GZ28_BATCH=0`) it passes again. It is
  lavapipe's sample count, not the mode: on a host with 2 samples the
  render runs.
- **X7. Cases that read memory no render wrote** can differ between the
  two modes in the same way: in one start a case's memory can hold what
  an earlier case wrote, where a fresh process has zeroes. X6 is the only
  such case in these 400.
- **X8. The order.** In one start `deqp-vk` runs the cases in the order
  of its test tree, not of the case file; the runner records them in the
  order they ran, and the `@R` lines are the same set.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets`:

```
GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_BATCH=1 hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 100 80
GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_BATCH=0 hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 100 80
GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_BATCH=1 hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 300 1000
GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_BATCH=0 hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 300 1000
```

The helper `b2131-measure.sh <list> <from> <count> <every>` on helios ran
the two modes of one group side by side, and `b2131-compare.py <old>
<new>` compared their `@R` lines.

## GZ31u: the background program's load of an attachment that is not stored (S3), and the empty sample mask of a multisample resolve (S4, card #2127)

Codes `V1` to `V7` belong to this section. Its sources are S3 and S4 of
GZ31h. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **V1. The cause of S3.** Mesa's `hk_build_bg_eot` loads every colour
  attachment of load op `LOAD` from texture slot `2 * rt`, whether the
  render pass stores it or not, and its end-of-tile program stores only
  the attachments of store op `STORE` (or with a resolve). Since F3 of
  GZ26b, the load of an attachment that is not stored is bound to an image
  of no contents and its write is discarded. That image took one class for
  all such loads, the class of the discarded writes, and when the
  discarded writes had more than one class (an `r32_uint` attachment and
  an `r8g8b8a8_unorm` one, both loaded and neither stored) the class was
  none, and the program was refused with "texture slot N is not the load
  of a stored render target". The `attachment` and `attachment_allocation`
  cases have random formats and load and store ops, so it was those.
- **V2. The fix of S3** (`background.rs`). Each load of an attachment that
  is not stored takes the class the discarded number already has (the
  number `discard_map` gave its write), else the class of the first
  discarded write, else float, and the host makes that image of that
  class. What the load samples is never seen, as its write is discarded,
  so only the class of the image and of the sample must agree.
- **V3. The cause of S4.** The cases write four colour attachments of one
  format. Every failing case of 4 samples is of a format of 8 or more tile
  bytes a sample (`r16g16b16a16`, `r32g32`, `r32g32b32a32`, and
  `a2b10g10r10_uint`, which the tile keeps as four `i16`). Mesa's
  tilebuffer layout (`agx_build_tilebuffer_layout`) spills an attachment
  that would make a tile of 16 by 16 pixels larger than
  `MAX_BYTES_PER_TILE` (32,767 bytes): of 8-byte samples at 4 samples the
  fourth (32 bytes times 256 pixels times 4 samples), of 16-byte samples
  more. The fragment program writes a spilled target by address with
  `imgw`, one sample at a time, only where
  `internal_coverage_mask` has the sample (`store_memory` of
  `agx_nir_lower_tilebuffer.c`). The deqp shader writes `gl_SampleMask`
  from a push constant, which the program applies with `sample_mask` at
  its start. The translator gave `internal_coverage_mask` as the
  invocation's sample bit, without the samples `sample_mask` killed, so a
  mask of 0 still wrote the spilled target, and so did every mask without
  sample 0 into sample 0. The cases of 4-byte formats spill nothing and
  passed. A debug log of one failing and one passing case showed the
  difference: the failing case's draws "store" through a PBE descriptor,
  and the program of the test's draw (`r16g16b16a16_uint`) stores three
  tile offsets with `st_tile` and the fourth target with `imgw`, after a
  read of `internal_coverage_mask` that follows `sample_mask r0l, r0h`.
- **V4. The fix of S4** (`translate/frag.rs`, `coverage`). In a fragment
  program `internal_coverage_mask` is the invocation's sample bit less the
  killed mask of `sample_mask` (GH5). `input_sample_mask`, the
  rasteriser's coverage, stays the sample's bit.
- **V5. Tests.** `render_tests::loads_of_two_unstored_attachments_of_different_classes_are_discarded`
  loads an `r32_uint` attachment from slot 0 into tile offset 0 and an
  `r8g8b8a8_unorm` one from slot 2 into offset 4, with render target 2 the
  only one stored, and checks that each load is bound to the number of its
  discarded write, of its class; before, it was refused.
  `translate::kernel::tests::the_coverage_mask_drops_the_samples_sample_mask_killed`
  runs `sample_mask 255, 0` and `sample_mask 4, 0` before a read of
  `internal_coverage_mask` and of `input_sample_mask` in the executor:
  the first gives 0 for a killed sample and the sample's bit for a live
  one, the second the sample's bit. The tests of `apple::agx` on lavapipe
  (`b2127-devlvp.sh apple::agx`) on `7b96286a5`: 441 passed, 0 failed, 1
  ignored.
- **V6. The cases of 2 samples are not shown.** llvmpipe has no image of 2
  samples ("a texture of ... of 2 samples, which llvmpipe ... has no host
  image of", GZ26b2c), so every 2-sample case of the lists fails on
  lavapipe before and after, the 6 of S4 among them (S4's 18 of GZ31h are
  12 of 4 samples and 6 of 2). The 2-sample cases of S4 are of 16-byte
  formats, which spill at 2 samples too, so they are of the same cause;
  they need a GPU with 2-sample images, and this card used none.
- **V7. The fix is in the model for every driver.** Neither fix depends on
  the host.

**The rerun.** Before: on `de0f66f15` (the `next` the card started from,
with the case lists). After: on `7b96286a5`. Both ran on helios on
2026-12-12, in `/home/vmlab/src/stc/b2127` (assets copied from
`gpu-assets`), on lavapipe (Mesa 26.3.1, `vulkan-swrast 1:26.3.1-3`) in its
container. The cases are the 28 of GZ31h with S3's line (22 failures and 6
that passed with it), the 18 of S4, and the 125 `multisample_resolve`
cases of GZ31h that passed, as a check (`measure/gz31u/cases-<group>.txt`,
by set in `cases-s3-`, `cases-s4-` and `cases-s4-pass-<group>.txt`). The
lines are in `measure/gz31u/lavapipe-before-<group>.txt.gz` and
`measure/gz31u/lavapipe-<group>.txt.gz`. The after runs took 256 s and
165 s.

| Cases | Before: pass | Before: fail | After: pass | After: fail |
|---|---|---|---|---|
| S3 | 6 | 22 | 28 | 0 |
| S4 of 4 samples | 0 | 12 | 12 | 0 |
| S4 of 2 samples (V6) | 0 | 6 | 0 | 6 |
| passing `multisample_resolve` of GZ31h, 4 samples | 49 | 0 | 49 | 0 |
| passing `multisample_resolve` of GZ31h, 2 samples (V6) | 3 | 73 | 3 | 73 |

After, no line of vmlab-hv names the background program, and no case
changed from pass to fail. The only lines at WARN are the 2-sample limits
of llvmpipe and one slow job.

```
GZ28_DIR=/home/vmlab/src/stc/b2127 GZ28_LAVAPIPE=1 GZ28_PRINT=1 \
  GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31u/cases-renderpasses.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh renderpasses 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2127 GZ28_LAVAPIPE=1 GZ28_PRINT=1 \
  GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31u/cases-renderpasses.dynamic_rendering.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh renderpasses.dynamic_rendering 0 100000 1
```

The debug log of V3 is `GZ28_LOG=info,vmlab_hv_devices::apple::agx=debug`
with `GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31u/diag-s4.txt`.

## GZ31s: a descriptor offset that the preamble computes in `smpi` and `smpf` (S1 of GZ31h, card #2125)

Codes `U1` to `U5` belong to this section; `S1` to `S8` are those of
GZ31h. No Apple file is in the repo or in CI (C2).

- **U1. The cause.** Mesa's Vulkan driver hoists a sample whose descriptor
  index is uniform into the preamble: the preamble computes the offset into
  the descriptor set from a uniform and samples in the memory form there
  (`smpi` of a texel buffer, `smpf` of a texture), with the base in a
  uniform pair. `bindless::find` took a computed offset of the memory form
  in the main part only (rung 2, GZ24) and a computed state store (GZ28v),
  and refused a sample of the preamble by the line of S1.
- **U2. The fix.** The translated preamble runs in each thread of the
  module, as GZ28v's state stores do, so such a sample takes rung 2 as one
  of the main part does. `Found::computed` is keyed by the part and the
  offset and keeps the instruction; `sample.rs` takes the key of a sample
  of either part from the base and the offset register, the probe puts it
  into its set, and the real draw or launch samples or fetches the element
  of the table that holds it. A refusal without a probe names the
  instruction and its part ("a texture at an offset that the preamble
  computes, and the draw ran no probe"). Vertex and fragment shaders and
  kernels take the same path.
- **U3. The tests** (`computed_tests.rs`):
  `a_sample_of_the_preamble_at_an_offset_the_preamble_computes_takes_the_probe`
  (`smpf` and `smpi`, the refusal in all three stages and the keys of the
  probe), `the_real_draw_takes_the_texture_of_a_preamble_sample_from_its_table`
  (a sample and a fetch take their table element, a key the probe did not
  see counts a miss) and
  `a_kernel_takes_a_preamble_sample_at_an_offset_the_preamble_computes`.
  `bindless_tests.rs`'s refusal of such a sample became
  `a_sample_in_memory_at_an_offset_the_preamble_computes_takes_the_probe`.
- **U4. The rerun.** The 184 cases whose first line in GZ31h was S1's
  (183 of `binding_model`, 1 of `robustness`) were rerun on lavapipe in the
  container (MD15) on helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2125`, on the code at `79c3f4519` (the fix; the
  later commits only format and rename tests), with the assets of
  `/home/vmlab/src/stc/gpu-assets` copied, by
  `GZ28_LAVAPIPE=1 GZ28_NAMES=<the names> measure/gz28/run.sh <group>`
  (lavapipe of `vulkan-swrast 1:26.3.1-3`). 91 Pass and 93 Fail; no case
  logs S1's line now, none was without a result and no line was cut by
  the kernel. Case time 346 s, the slowest case 5.8 s
  (`shader_access.primary_cmd_buf.bind.uniform_texel_buffer.tess_eval.multiple_descriptor_sets.multiple_contiguous_descriptors.offset_zero`).
  The lines are in `measure/gz31/gz31s-lavapipe.txt.gz` (the `@H` lines
  at the level INFO that are not channel errors left out, as GZ31 did).
- **U5. What the 93 failures stop at now.** Each is a later cause that S1
  hid, all of them causes GZ31h named already or limits of rung 2's one
  table (below). None is a wrong result without a line.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| binding_model.descriptorset_random | 91 | 13 | 78 |
| binding_model.mutable_descriptor | 57 | 42 | 15 |
| binding_model.shader_access | 35 | 35 | 0 |
| robustness.buffer_access | 1 | 1 | 0 |
| **all** | 184 | 91 | 93 |

| First line of vmlab-hv (with or without the `channel error` prefix) | Cases | Groups |
|---|---|---|
| draw N: the fragment shader at X: preamble offset X: smpi: rw outside a fetch of a kernel (S2) | 29 | `descriptorset_random` 29 |
| draw N: the fragment shader at X: a storage image of state slot N, which no state store fills (S6) | 22 | `descriptorset_random` 22 |
| the kernel of the launch at X: no texture word and no state store names state slot N (S6) | 19 | `mutable_descriptor` 15, `descriptorset_random` 4 |
| draw N: the fragment shader at X: main offset X: smpi: rw outside a fetch of a kernel (S2) | 6 | `descriptorset_random` 6 |
| draw N or the kernel of the launch at X: the descriptor of a texture at a computed offset at X: no entry at level N (S6) | 9 | `descriptorset_random` 9 |
| the kernel of the launch at X: textures at computed offsets of two classes, Sint and Float (or Float and Sint), which one table of one image type does not hold | 3 | `descriptorset_random` 3 |
| draw N: the fragment shader at X: main offset X: smpi: the table of computed textures sampled as two kinds of image | 2 | `descriptorset_random` 2 |
| draw N or the kernel of the launch at X: main offset X: imgw: a PBE descriptor from the heap with no image by address | 3 | `descriptorset_random` 3 |

The last three are new to the sample: rung 2 keeps one table of one image
type and one class per module (GZ24), and a `descriptorset_random` shader
that indexes sampled images of two classes or two types by computed
offsets is refused by name. A PBE descriptor from the heap at an offset no
trace knows (GZ16e) is refused by the `imgw`.

```
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 183 names> measure/gz28/run.sh binding_model
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 1 name> measure/gz28/run.sh robustness
```

The names are the cases of `gz31h-binding_model.txt.gz` and
`gz31h-robustness.txt.gz` whose first `@H` line holds "a descriptor
offset that the preamble computes".

## GZ31t: a read-write image access in a fragment shader (S2, card #2126)

Codes `T1` to `T7` belong to this section. No Apple file is in the repo or
in CI (C2). The card ran on lavapipe only, in the container of MD15: no
host GPU and no lock.

- **T1. The cases.** The 76 cases of S2 of GZ31h are 48 of
  `shader_access`, 25 of `descriptorset_random` and 3 of
  `descriptor_copy` (`measure/gz31t/cases-binding_model.txt`). 63 have
  the line at the level WARN; 13 of `shader_access` have it only with the
  `channel error` prefix.
- **T2. The cause of the preamble's line** (60 cases). The debug log of
  six of the cases (`GZ28_LOG=warn,vmlab_hv_devices::apple::agx::draw=debug`,
  each of the six failed with its line of S2) shows Mesa's Vulkan driver
  loading a storage image or a storage texel buffer in the fragment
  shader's preamble in the memory form: `smpi ..., du8, r1, ss0, r2, r0l,
  rw, 2d, ..., lod_min`, the descriptor at the descriptor set's base in a
  uniform pair plus an offset the preamble puts in a register, at one
  texel for every pixel. GZ28e named a fragment shader's storage images by
  address for state slots only (`draw::storage_images`, through
  `compute::image_slots`), so the load of a slot of the memory form
  (`MEMORY_SLOT`) had no image by address and was refused.
- **T3. The fix of T2.** `translate::memory_image_loads` gives the slots of
  the memory form that a program loads with `rw`, at a base and an offset
  the trace knows. `draw::storage_images` names each of those by address
  too, from the descriptor that `slot_descriptors` already read at that
  slot. The translation then reads the texel from guest memory as it does
  for a state slot (GZ28e, GZ31j). Test:
  `spill_tests::a_fragment_shaders_preamble_loads_storage_images_in_the_memory_form_by_address`,
  the preamble of `shader_access.*.storage_image.fragment.*` as Mesa
  wrote it (two loads of `du8` and `du10`, their sum passed to the main
  part in uniforms) with one texel instead of four: the slots
  `memory_image_loads` gives, the refusal without images by address, and
  with them the pixel's colour, the sum of the two texels at (6, 0) in
  guest memory, at three pixels.
- **T4. The cause of the main part's line** (16 cases, all
  `descriptorset_random`). The load is in the main part, in the memory
  form at an offset that the thread computes (rung 2 of GD18, GZ24): an
  element of an array of storage images. A kernel takes such a load as a
  fetch of the table's host copy. A fragment shader refused it before the
  probe could run.
- **T5. The fix of T4.** In a fragment shader, a load (`rw`) in the
  memory form at a computed offset takes the probe and the table as a
  sample does (`sample.rs`): the probe puts its key and loads nothing, and
  the real draw fetches the texel from the table's element of its key.
  It reads the host copy, as a kernel's does, so a store of the same draw
  into that image before the load is not seen. A vertex shader's stays
  refused. Test:
  `computed::tests::a_fragment_shaders_image_load_at_a_computed_offset_fetches_from_the_table`,
  the load as Mesa wrote it in `descriptorset_random`: the refusal without
  a probe, the three keys of four runs of the probe, and the fetch of the
  element of each key at the coordinate and level 0, with no miss.
- **T6. The assets** were copied from `/home/vmlab/src/stc/gpu-assets`.
- **T7. The rerun.** The 76 cases were rerun on helios on 2026-12-12 in
  the work folder `/home/vmlab/src/stc/b2126`, on lavapipe in the
  archlinux container (`GZ28_LAVAPIPE=1`), at `d04d7b2e8`. 51 pass and 25
  fail. No case has the line of S2, and no case that passes logs a line
  of vmlab-hv at the level WARN or INFO. 131 s of case time, the slowest
  case 5.4 s. The lines are in
  `measure/gz31t/lavapipe-binding_model.txt.gz`. Two earlier reruns of
  the 63 cases with the WARN line, at `1901b2b89` (the fix of T3 alone)
  and `505c9bae1` (both fixes, the code of `d04d7b2e8`), passed the same
  38 of them; at `1901b2b89` 21 of `descriptorset_random` still had the
  main part's line, and at `505c9bae1` none had a line of S2.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| binding_model.descriptor_copy | 3 | 3 | 0 |
| binding_model.descriptorset_random | 25 | 1 | 24 |
| binding_model.shader_access | 48 | 47 | 1 |
| **all** | 76 | 51 | 25 |

The first line of vmlab-hv of the 25 failures after the fix:

| First line of vmlab-hv | Cases |
|---|---|
| draw N: the descriptor of a texture at a computed offset at X: no entry at level N | 18 |
| draw N: the fragment shader at X: textures at computed offsets of two classes, Float and Sint (or Sint and Float), which one table of one image type does not hold | 4 |
| draw N: the fragment shader at X: main offset X: smpi: the table of computed textures sampled as two kinds of image | 1 |
| draw N: the fragment shader at X: main offset X: imgw: a PBE descriptor from the heap with no image by address (a multisampled store, GZ16e, or a spilled render target, GZ26b3) | 1 |
| draw N: the fragment shader at X: the loaded image of slot N: a loaded image: level N of a mipmapped 3D image | 1 |

### The causes for the leader to card

- **U1. A computed load whose offset is a texel of a computed load** (18,
  `descriptorset_random`). The program of
  `sets4.dynindexed.noubo.nosbo.nosampledimg.storageimghigh.*` (the debug
  log of T2) chains its loads: the offset of each storage image load is
  the texel of the load before it times 48 plus a uniform (`imadd $r6,
  $r8.sx, 48, 48`). The probe gives zero for a load at a computed offset,
  so it puts keys that the real draw does not take, and the descriptor at
  such a key does not map (`draw::read_table`). This is rung 3 of GD18
  (GX16): the probe cannot follow a texture choice that depends on what
  the program itself loads.
- **U2. A table of two classes** (5, `descriptorset_random`). The
  computed loads of one draw read images of the float class and the sint
  class, or two image types, which one table of one image type does not
  hold (`draw::table_class`, `computed.rs`).
- **U3. An `imgw` in the memory form in a fragment shader** (1,
  `descriptorset_random.sets8.unifindexed.*`): a PBE descriptor from the
  descriptor set at a known offset, which a fragment shader takes by
  address only for a spilled render target (`draw::spilled_images`).
- **U4. A storage image view of level 1 of a mipmapped 3D image** (1,
  `shader_access.secondary_cmd_buf.bind.storage_image.fragment.multiple_descriptor_sets.multiple_contiguous_descriptors.3d_base_mip`),
  refused by `WrittenImage::from_texture`.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`/home/vmlab/src/stc/b2126/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2126 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31t/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

The helper `b2126-lvp.sh` on helios runs that command, and
`b2126-sum.py` gives the first line of each failure.

## GZ31r: the sign of a texel buffer, the span of an unreadable view, and the `e5b9g9r9` copies (card #2120)

Codes `R1` to `R6` belong to this section. Its sources are the review note
F3 of #2113 and the review note of #2112. No Apple file is in the repo or
in CI (C2). The card ran on lavapipe only, in the container of MD15: no
host GPU and no lock.

- **R1. The texel buffer is known by its count, not by its width.** GZ31p
  took any linear 2D image of 16,384 elements a row as a texel buffer
  (`WrittenImage::texel_buffer`) and read its unmapped pages as zero, so a
  real image of that width with a page that did not map read zero where
  the fault should be named. Mesa's Vulkan driver keeps a storage
  descriptor as a texture and then a PBE (`hk_storage_image_descriptor`),
  and a buffer view's texture names its count of elements in
  `Buffer size (sw)` (`hk_buffer_view.c`). An image view's texture leaves
  that word zero when it is not extended (`hk_image_view.c`). The PBE of a
  texel buffer and the PBE of a real image of that width are the same
  fields. So `draw::slot_descriptors` now keeps the address that each
  slot's descriptor was read from. For a written image,
  `WrittenImage::buffer_elements` reads the texture descriptor 24 bytes
  before the PBE and takes its count when that texture is a texel buffer's
  (`texture::buffer_elements`, the test of GZ28r's `read_span`) of the same
  address, format, width and height. A loaded image takes its count from
  its own texture. `ImageUse::elements` carries the count, and
  `image_span` reads and writes back that many elements. Every other image
  is read whole, and an unmapped page of it fails the job by name.
  `vulkan::mapped_prefix` is gone.
- **R2. An unreadable view spans to the end of memory.** In
  `WrittenImage::aliases` a view whose layout cannot be read had a span of
  one byte, so it missed a view of the same level that starts later in its
  memory. It now spans from its address to the end of the address space.
  The cost of an alias found by mistake is a wait and a new read. The cost
  of an alias that is missed is a lost write. `from_texture` and
  `decode_written` refuse such a layout first, so no case reaches it.
- **R3. The cause of `image.queue_transfer.2d.16x15x16.e5b9g9r9_ufloat_pack32`.**
  All 15 `queue_transfer` cases of `e5b9g9r9` fail on lavapipe. The
  `b10g11r11` and `r32_uint` cases of each extent pass. dEQP fills the
  buffer with random bytes (`fillRandomNoNaN` has no case for the format),
  copies it into the image and back, and compares the bytes. Mesa copies
  the format through floats (`hk_cmd_meta.c`: `canonical_format_pipe`
  keeps `R9G9B9E5_FLOAT`, "minifloat formats are the unfortunate
  exception"). A word whose largest mantissa lacks its top bit holds values
  that a smaller exponent also holds, and the store writes the smaller
  exponent. The values come back, but the bits do not. Mesa's own CI lists
  all 15 cases as expected failures on the chip
  (`src/asahi/ci/asahi-agx2-fails.txt` at Mesa `fec8830e9`). The model
  does what the chip does, so this is not a fault and has no fix.
- **R4. Tests.** `image_tests::a_texel_buffers_count_is_read_from_the_texture_beside_its_pbe`
  covers the count, a real image of the same width (no count), a count
  that the height does not hold, and the texture of another image.
  `image_tests::a_view_whose_layout_cannot_be_read_aliases_each_view_after_it`
  covers R2. On a device, `render_tests::a_kernel_reads_and_writes_a_texel_buffer_whose_last_row_does_not_map`
  now writes the count in the texture beside the PBE, as Mesa does.
  `render_tests::a_real_image_as_wide_as_a_texel_buffer_is_read_whole` runs
  the same kernel on the same image with no count. The job fails and names
  the image, and no byte of guest memory changes. `vmlab-hv-agx`'s
  `texel_tests::a_shared_exponent_word_comes_back_in_its_canonical_form`
  shows R3's re-encoding. The tests of `apple::agx` on lavapipe in the
  container (`b2120-devlvp.sh apple::agx`, on `12bde221d`): 440 passed, 0
  failed, 1 ignored.
- **R5. The rerun.** On `0070ec27b` (R1, R2 and the test of R3 on
  `next` at `27cef2db6`), on helios on 2026-12-12, in
  `/home/vmlab/src/stc/b2120` (the assets copied from `b2114/assets`), on
  lavapipe (Mesa 26.3.1) in its container. GZ31o's 192 cases
  (`measure/gz31o/cases.txt`): 130 of 131 `image` cases pass, and all 61
  `synchronization` cases pass. The one failure is R3's case, as after
  GZ31o. GZ31p's cases (`measure/gz31p/cases-image.txt` and
  `cases-spirv_assembly.txt`): 29 of 29 and 2 of 2 pass, and no line names
  a refusal. The only warning is the 2.3 s job of the fp16 `opfma` case,
  as in GZ31p. The runs took 337 s, 168 s, 157 s and 79 s. The lines are
  in `measure/gz31r/lavapipe-gz31o-<group>.txt.gz` and
  `lavapipe-gz31p-<group>.txt.gz`.

  ```
  GZ28_DIR=/home/vmlab/src/stc/b2120 GZ28_LAVAPIPE=1 GZ28_NAMES=$PWD/hv/docs/plans/phase-asahi/measure/gz31o/cases.txt \
    hv/docs/plans/phase-asahi/measure/gz28/run.sh image 0
  GZ28_DIR=/home/vmlab/src/stc/b2120 GZ28_LAVAPIPE=1 GZ28_CASES=$PWD/hv/docs/plans/phase-asahi/measure/gz31p/cases-image.txt \
    hv/docs/plans/phase-asahi/measure/gz28/run.sh image 0 100000 1
  ```

  The run of the 45 `queue_transfer` cases of `e5b9g9r9`, `b10g11r11` and
  `r32_uint` in each class and extent (R3) is on `12bde221d`: all 15 of
  `e5b9g9r9` fail, and the 30 others pass.
- **R6. Nothing was measured on a GPU.** This card did not use the host
  GPU.

## GZ31o: two views of one storage image in one job (M1), and the write-back after a launch that saves itself (M2, card #2112)

Codes `P1` to `P7` belong to this section, and `M1` and `M2` are those of
GZ31g. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **P1. The cause of M1.** A compute job holds one host storage image for
  each image its launches name, found by the address of the view and its
  level (`vulkan_kernels.rs`, `host_image`). Mesa copies into an image
  through a view in a format of its own (a `D2Array` view of `uint` kind,
  as the debug lines of the rerun showed: `R8G8B8A8_UINT` for an
  `r8g8b8a8_unorm` image), and the next launch of the same job, deqp-vk's
  load or store, names the image in the test's format. A second view with
  other channels was refused by name ("two descriptors in one job ...").
- **P2. The same cause behind most of M2's image cases.** The check
  compared the layout and the channels only. A second view with the same
  channels and another kind (`r16g16_uint` read as `r16g16_snorm`), or
  another dimension, took the host image of the first view and its
  format, and the kernel read or wrote the texels in the wrong format:
  "Image comparison failed" with no line of vmlab-hv.
- **P3. The fix of M1.** `WrittenImage::aliases` says that two
  descriptors view the same texels in two forms: the same level, spans of
  guest memory that meet, and any field that differs. `compute::run`
  keeps the descriptors of the images the job holds. Before a launch that
  names another view of one of them, it waits for the launches before it
  and forgets the images, so the first view is written back to guest
  memory and the second is read from there. A write through one view is
  then seen through the other. The same view again, and a view of another
  level, need neither. In `host_image` any field that differs is now
  refused by name ("two descriptors of one launch ..."), which only two
  views in one launch can reach. That was not seen in the rerun.
- **P4. The cause of M2's `synchronization` cases.** deqp-vk's
  synchronization kernels run one thread that loops over the whole
  storage image. Such a kernel's threads save themselves (#1912), so its
  launch is submitted as it is recorded and leaves no command buffer. The
  wait after it returned at once when no command buffer was left, so the
  images the launch wrote were never copied out and written back, and
  neither were GD4's copies. The copy or the launch after it, or the next
  job, read the image as it was before. The debug lines of
  `op.single_queue.barrier.write_image_compute_read_copy_image_to_buffer`
  showed the image written by the launch and no write-back of it before
  the copy.
- **P5. The fix of M2.** `Dispatches` notes a submission of a part since
  the last wait. The wait then begins an empty command buffer, copies the
  written images out, and writes them and the copies back as usual.
- **P6. Tests.**
  `cdm_tests::a_launch_with_another_view_of_a_held_image_follows_its_write_back`
  runs five launches of one image: the same view twice, a view of another
  kind, one of other channels, and one of level 1. It checks
  `WrittenImage::aliases` and the waits and forgets of `compute::run`
  between them (no device). Two tests on a device now cover P5.
  `render_tests::a_kernel_writes_an_image_back_in_its_layout` also runs
  each case with a save area for every launch (a test switch, so that each
  launch is submitted as it is recorded). `render_tests::a_loop_past_its_budget_of_steps_goes_on_in_the_next_submission`
  also runs with `OUT` in GD4's copies. On lavapipe in the container, both
  fail without P5 and pass with it (`b2112-unit.sh`, on `93269ed00`).
  The tests of `apple::agx` on lavapipe in the container, with
  `VMLAB_HV_TEST_REQUIRE_VULKAN` set, on `93269ed00`: 436 passed, 0
  failed, 1 ignored.
- **P7. Left.** `image.queue_transfer.2d.16x15x16.e5b9g9r9_ufloat_pack32`
  of M2 still fails ("Transfer queue test") with no line. It failed the
  same way before, and it is not a storage-image case. Nine `format_reinterpret`
  cases of M1 passed on lavapipe before the fix, where they failed on
  RADV; the format of each is packed (`e5b9g9r9`, `r4g4b4a4`,
  `b5g6r5`). This was not traced. The fixes change no rule of the model
  for a GPU, and nothing was measured on one: this card did not use the
  host GPU.

**The rerun.** The 192 cases of M1 and M2 as GZ31g found them on RADV
(`measure/gz31o/cases.txt`; 88 and 43 of `image`, 6 and 55 of
`synchronization`). Before: on `54bdf2bce` (the `next` the card started
from). With P3 alone: on `befb65224`. After: on `93269ed00`. All ran on
helios on 2026-12-12, in `/home/vmlab/src/stc/b2112` (assets built there,
the kernel copied from `b2088/assets` after a download was refused with
HTTP 429), on lavapipe (Mesa 26.3.1, `vulkan-swrast 1:26.3.1-3`) in its
container. The lines are in `measure/gz31o/lavapipe-before-<group>.txt.gz`,
`lavapipe-m1-<group>.txt.gz` and `lavapipe-<group>.txt.gz`. The after
runs took 351 s for the 131 cases of `image` and 178 s for the 61 of
`synchronization`, each with a build and a boot. No case was left without
a result.

| Cases | Before: pass | Before: fail | P3 alone: pass | P3 alone: fail | After: pass | After: fail |
|---|---|---|---|---|---|---|
| M1, `image` | 9 | 79 | 88 | 0 | 88 | 0 |
| M1, `synchronization` | 0 | 6 | 0 | 6 | 6 | 0 |
| M2, `image` | 0 | 43 | 42 | 1 | 42 | 1 |
| M2, `synchronization` | 0 | 55 | 0 | 55 | 55 | 0 |
| all | 9 | 183 | 130 | 62 | 191 | 1 |

Before, the 79 and the 6 failed on the refusal of M1, and the 43 and the
55 with no line. With P3 alone the 6 of M1's `synchronization` lost the
refusal and failed with no line, as the 55 did.

```
GZ28_DIR=/home/vmlab/src/stc/b2112 GZ28_LAVAPIPE=1 GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz31o/cases.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh image 0
GZ28_DIR=/home/vmlab/src/stc/b2112 GZ28_LAVAPIPE=1 GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz31o/cases.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh synchronization 0
```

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

## GZ31p: a texel buffer in a kernel (M3), a memory barrier in a fragment shader (M4), and a half fma (M5, card #2113)

Codes `P1` to `P8` belong to this section. No Apple file is in the repo or
in CI (C2). The card ran on lavapipe only, in the container of MD15: no
host GPU and no lock.

- **P1. The cause of M3.** All 24 cases (and
  `format_reinterpret.buffer.r32g32b32a32_uint_r32g32b32a32_sfloat`, which
  had the line and passed on RADV) use a storage texel buffer. Mesa's
  Vulkan driver makes a texel buffer a linear 2D image of
  `TEXTURE_BUFFER_WIDTH` (16,384) elements a row and the rows its elements
  fill (`hk_buffer_view.c`), so the last row runs past the buffer. GZ28r
  reads a sampled texel buffer up to its last element (`read_span`), but a
  kernel's storage image (`vulkan_kernels.rs`, `host_image`) read the
  whole layout, up to 256 KiB past the buffer's address, and failed on the
  first page that did not map. A PBE descriptor has no count of elements
  (only a texture descriptor has `Buffer size (sw)`).
- **P2. The fix of M3.** `WrittenImage::texel_buffer` names that shape
  (2D, linear, 16,384 wide, one layer, one level, one sample, no block
  format). A host storage image of such an image is read and written back
  up to the first page that does not map (`vulkan::mapped_prefix`,
  `image_span`). The rest reads zero and is never written. Mesa's shader
  writes no element at or past the count, so no byte past the buffer
  changes. An image that maps no byte is read whole as before, which names
  the fault.
- **P3. The fix of M4.** The four `device_scope_access.comp_draw` cases
  have Mesa's device-wide memory barrier sequence (GX13) in a fragment
  shader, which the translator refused. In a fragment shader each of
  these instructions is now the host's `OpMemoryBarrier` of the device's
  scope with `AcquireRelease | UniformMemory | ImageMemory`
  (`translate/memory.rs`, `memory_barrier`). In a kernel they stay
  nothing, and in a vertex shader they are refused by name ("a memory
  barrier outside a kernel or a fragment shader").
- **P4. The cause of the fp16 case of M5.** The before run printed
  `fma(0x5c01, 0x4200, 0x807f) got 0x6202, expected 0x6201`, and 15 more
  like it (dEQP stops at 16): 256.25 times 3, less a subnormal half, is just below 768.75,
  the midpoint between the halves 768.5 and 769. The translator computed
  `hfma` as a float fma and then rounded to a half. The float rounded the
  sum onto the midpoint, and the half rounded that to even, 769. The
  product of two halves is exact in a float, so the second rounding was
  the error.
- **P5. The fix of the fp16 case.** `half_fma` (`translate/alu.rs`) takes
  `hfma` of half sources as the float sum with its error by Knuth's
  two-sum, rounded to odd: the float moves one place toward the exact
  value where it is inexact and even. A float has 13 bits more than a
  half, so the rounding to the half after it is the correct one. Each of
  its operations is `NoContraction`, so the host neither fuses nor
  reorders the two-sum. A 32-bit `ffma` and an `hfma` of a 32-bit source
  are as before.
- **P6. The fp32 case of M5 is not a fault of the model on lavapipe.**
  `opfma.fp32.vec3.undef.denorm_flush.float_controls` passes on lavapipe
  before and after. It failed on RADV in GZ31g, which this card could not
  use. The AGX flushes 32-bit denormals ("Floating-point instructions
  flush denormals", `agx_nir_lower_fminmax.c`; `hk` names 32-bit
  denormals flushed, not preserved). The translator keeps them, and so the
  float rules of the host decide. A flush of every 32-bit denormal result
  was tried. It broke `vk_sample`'s two sparse tests: Mesa's `lod_min`
  path takes the residency code through `fadd` and `ffma`, and the model
  gives that code as a small integer, which is a denormal as a float
  (GZ27b). So the flush was taken out. Flushing as the AGX does needs a
  residency code that is not a denormal first. The RADV failure is still
  not traced: its signed zeros, infinities and NaNs under
  `SignedZeroInfNanPreserve` are one candidate, and the denormals are
  another.
- **P7. Tests.**
  `render_tests::a_kernel_reads_and_writes_a_texel_buffer_whose_last_row_does_not_map`
  runs Mesa's `read_write` kernel on a device over the first 16 elements
  of an rgba32f texel buffer whose row runs 256 KiB past `OUT`'s two
  mapped pages. It checks each element and checks that no other byte of
  the two pages changes. `memory_tests::a_fragment_shaders_memory_barrier_is_the_hosts`
  checks that Mesa's sequence of seven gives seven `OpMemoryBarrier` in a
  fragment shader and none in a kernel. `tests/alu.rs`'s
  `a_half_fma_rounds_the_exact_value_once` runs Mesa's 16-bit `ffma`
  program on a triple that a float fma rounds wrongly, and on 20,000
  triples of a fixed generator, against a reference rounded once. The
  tests of `apple::agx` on lavapipe (`b2113-devlvp.sh apple::agx`) on
  `73f989a1e`: 436 passed, 0 failed, 1 ignored. The tests of
  `vmlab-hv-agx`: all pass.
- **P8. The fixes are in the model for every driver.** Nothing was
  measured on a GPU, because this card did not use the host GPU.

**The rerun.** Before: on `54bdf2bce` (the `next` the card started from).
After: on `73f989a1e`. Both ran on helios on 2026-12-12, in
`/home/vmlab/src/stc/b2113` (the assets built there by `run.sh assets`,
the kernel's tarball copied from `b2088/assets` after its download got
HTTP 429), on lavapipe (Mesa 26.3.1, `vulkan-swrast 1:26.3.1-3`) in its
container. The cases are the 29 of GZ31g whose first line was M3's or M4's
(`measure/gz31p/cases-image.txt`) and the two of M5
(`measure/gz31p/cases-spirv_assembly.txt`). The lines are in
`measure/gz31p/lavapipe-before-<group>.txt.gz` and
`measure/gz31p/lavapipe-<group>.txt.gz`. The after runs took 109 s and
80 s.

| Cases | Before: pass | Before: fail | After: pass | After: fail |
|---|---|---|---|---|
| M3: `format_reinterpret.buffer` | 1 | 15 | 16 | 0 |
| M3: `load_store.with_format`, `store.with_format`, `qualifiers.restrict` | 0 | 9 | 9 | 0 |
| M4: `device_scope_access.comp_draw` | 0 | 4 | 4 | 0 |
| M5: `opfma.fp16.vec3.rte.denorm_preserve.float_controls` | 0 | 1 | 1 | 0 |
| M5: `opfma.fp32.vec3.undef.denorm_flush.float_controls` | 1 | 0 | 1 | 0 |

Before, each of the 29 image cases had the line of its cause, the one
that passed too: "no entry at level N" in 25 cases and "a memory barrier
outside a kernel" in 4. After, neither line appears. The only warning
after is in the fp16 case, before and after alike: one compute job took
2.1 s on llvmpipe, the guest's firmware timeout fired, the driver
recovered, and the case still ran to its result.

```
GZ28_DIR=/home/vmlab/src/stc/b2113 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31p/cases-image.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh image 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2113 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31p/cases-spirv_assembly.txt GZ28_PRINT=1 \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 100000 1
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

## GZ31q: the rest of the sample of `spirv_assembly`, on lavapipe (card #2114)

Codes `Q1` to `Q8` and `R1` to `R4` are new and belong to this section.
No model code changed. No Apple file is in the repo or in CI (C2). The
card does M6 of GZ31g.

- **Q1. What ran.** All of `spirv_assembly` at one case in 80: 771 cases
  of its 61,631 (the list's cases 0, 80, ..., 61,600), as three streams
  of `measure/gz28/run.sh spirv_assembly <from> 250 240` at the starts 0,
  80 and 160, each resumed after its last case by the helper
  `b2114-run.sh` on helios. Each stream took two slices; no slice reached
  its timeout of 5,400 s, no case gave no result, no case was skipped and
  no kernel line cut a line of the console (`@C`).
- **Q2. Where.** On helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2114`, on the code at `54bdf2bce` (`next` at the
  start of the card), on lavapipe in the throwaway archlinux container
  (`GZ28_LAVAPIPE=1`: `vulkan-swrast` and `mesa` 26.3.1-3,
  `vulkan-icd-loader` 1.4.363.0-1), with no host GPU, no render node and
  no lock (MD15). The assets are a copy of `b2088/assets`.
- **Q3. The lines** are in
  `measure/gz31/gz31q-spirv_assembly-lavapipe.txt.gz` (the `@R`, `@T` and
  `@H` lines, the `@H` lines at the level INFO that are not channel errors
  left out, as GZ31g did), and those of the rerun of Q6 in
  `measure/gz31/gz31q-spirv_assembly-rerun-lavapipe.txt.gz`.
- **Q4. Lavapipe agrees with RADV where both ran.** 98 of the 771 cases
  are also in the RADV part of GZ31g (its one in 40 of the cases 0 to
  7,800). Each of the 98 has the same result on both: 64 Pass, 33
  NotSupported and 1 Fail (`opfma.fp16.vec3.rte.denorm_preserve`, M5).
- **Q5. NotSupported is the guest driver's, not the host's.** 415 cases,
  54 %, by deqp-vk's reason: `vertexPipelineStoresAndAtomics` 215 (all
  of `type`'s `vert`, `tessc`, `tesse` and `geom` cases and most of
  `instruction.graphics`), `VK_NV_raw_access_chains` 77, `shaderFloat64`
  60, float controls properties 27, `storageInputOutput16` 14,
  `shader64BitIndexing` 7, `VK_KHR_compute_shader_derivatives` 6,
  `VK_KHR_cooperative_matrix` 6, `VK_AMD_shader_trinary_minmax` 2, 64-bit
  floats 1. The 33 shared NotSupported cases of Q4 are NotSupported on
  RADV too. GZ31g's part had fewer (34 %) because its cases are the
  compute groups at the start of the list.
- **Q6. The failures were run again** on lavapipe, the 40 by name
  (`GZ28_NAMES`), with the debug lines of `apple::agx::vulkan` (the
  budget of a render's steps): 39 failed again, and
  `type.vec4.u32.min_frag` passed (R1).
- **Q7. The time per case (L6) is the start of deqp-vk, in the guest's
  CPU.** A case took 17.5 to 25.2 s, 19.10 s on average, NotSupported
  ones too, as on RADV (18.03 s). While the cases ran, one vCPU thread of
  each machine was busy 35 to 40 s of 40 s, and no other thread of
  vmlab-hv took more than 9 s of 40 s (`display-frames`). The model's
  jobs are a small part of a case: in the rerun of Q6 the renders and
  kernels of a case took 0.02 to 0.18 s on the host (3.7 s in the first
  case of the machine, whose first job took 2.2 s), of 17.4 to 21.3 s. In
  deqp-vk's source, `TestHierarchyIterator` leaves out a root group whose
  name `--deqp-case` does not match before it builds it, but
  `SpirVAssembly::createTests` then builds the whole group, its
  instruction and type tests with their data, 61,631 cases, whatever case
  is named. That runs at every start of deqp-vk, one start a case, on one
  emulated CPU. It is not the model: no GPU work, no translation and no
  wait is in it. R4 names what would remove it.
- **Q8. Time.** 771 cases of 19.10 s are 245 minutes of case time; the
  three streams ran side by side in 87 minutes of wall time, plus 13
  minutes for the rerun of Q6.

### The results

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| spirv_assembly.instruction.amd_trinary_minmax.max3 | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.amd_trinary_minmax.mid3 | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.compute.16bit_storage | 7 | 7 | 0 | 0 |
| spirv_assembly.instruction.compute.64bit_compare | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.bool | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.compute_shader_derivatives | 6 | 0 | 0 | 6 |
| spirv_assembly.instruction.compute.convertftos | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.convertstof | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.float16 | 6 | 6 | 0 | 0 |
| spirv_assembly.instruction.compute.float_controls | 32 | 15 | 0 | 17 |
| spirv_assembly.instruction.compute.float_controls2 | 24 | 18 | 0 | 6 |
| spirv_assembly.instruction.compute.float_controls_extensionless | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.image_sampler | 10 | 10 | 0 | 0 |
| spirv_assembly.instruction.compute.indexing | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.compute.localsize_id | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opatomic_storage_buffer_volatile | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opconstantcomposite | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opfma | 4 | 0 | 1 | 3 |
| spirv_assembly.instruction.compute.opinboundsaccesschain | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opname | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opsdotaccsatkhr | 5 | 5 | 0 | 0 |
| spirv_assembly.instruction.compute.opsdotkhr | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opsource | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opsudotaccsatkhr | 5 | 5 | 0 | 0 |
| spirv_assembly.instruction.compute.opsudotkhr | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opudotaccsatkhr | 4 | 4 | 0 | 0 |
| spirv_assembly.instruction.compute.opudotkhr | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.compute.physical_pointers | 4 | 2 | 0 | 2 |
| spirv_assembly.instruction.compute.raw_access_chain | 77 | 0 | 0 | 77 |
| spirv_assembly.instruction.compute.sconvert | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.untyped_pointers | 42 | 31 | 0 | 11 |
| spirv_assembly.instruction.compute.variable_pointers | 4 | 2 | 0 | 2 |
| spirv_assembly.instruction.graphics.16bit_storage | 31 | 0 | 0 | 31 |
| spirv_assembly.instruction.graphics.64bit_compare | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.graphics.8bit_storage | 6 | 0 | 0 | 6 |
| spirv_assembly.instruction.graphics.composite_insert | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.graphics.convertftos | 4 | 0 | 0 | 4 |
| spirv_assembly.instruction.graphics.convertftou | 3 | 0 | 0 | 3 |
| spirv_assembly.instruction.graphics.convertstof | 2 | 0 | 0 | 2 |
| spirv_assembly.instruction.graphics.convertutof | 2 | 0 | 0 | 2 |
| spirv_assembly.instruction.graphics.fconvert | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.float16 | 27 | 1 | 0 | 26 |
| spirv_assembly.instruction.graphics.float_controls | 63 | 27 | 1 | 35 |
| spirv_assembly.instruction.graphics.float_controls2 | 49 | 35 | 1 | 13 |
| spirv_assembly.instruction.graphics.image_sampler | 27 | 27 | 0 | 0 |
| spirv_assembly.instruction.graphics.indexing | 2 | 0 | 0 | 2 |
| spirv_assembly.instruction.graphics.maintenance8 | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.opconstantcomposite | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.opmembername_abuse | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.graphics.opname | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.opname_abuse | 3 | 3 | 0 | 0 |
| spirv_assembly.instruction.graphics.opquantize | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.graphics.opsource | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.opspecconstantop | 4 | 3 | 0 | 1 |
| spirv_assembly.instruction.graphics.opundef | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.sconvert | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.graphics.spirv_version | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.uconvert | 2 | 0 | 0 | 2 |
| spirv_assembly.instruction.graphics.variable_pointers | 10 | 9 | 0 | 1 |
| spirv_assembly.instruction.maint9_vectorization.bit_count | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.maint9_vectorization.bit_field_insert | 13 | 13 | 0 | 0 |
| spirv_assembly.instruction.maint9_vectorization.bit_field_s_extract | 13 | 13 | 0 | 0 |
| spirv_assembly.instruction.maint9_vectorization.bit_field_u_extract | 12 | 12 | 0 | 0 |
| spirv_assembly.instruction.maint9_vectorization.bit_reverse | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.spirv1p4.opptrnotequal | 1 | 1 | 0 | 0 |
| spirv_assembly.type.scalar | 58 | 21 | 0 | 37 |
| spirv_assembly.type.vec2 | 58 | 6 | 10 | 42 |
| spirv_assembly.type.vec3 | 57 | 6 | 15 | 36 |
| spirv_assembly.type.vec4 | 58 | 3 | 12 | 43 |
| **all** | 771 | 316 | 40 | 415 |

`type` is shown three levels deep: of its 231 cases only the 70 `frag`
and 3 `comp` cases ran, and every `vert`, `tessc`, `tesse` and `geom`
case (158) is NotSupported for `vertexPipelineStoresAndAtomics`.

The failures, by the first line of vmlab-hv in the case:

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 35 | apple/agx@N: the renderer: a thread of draw N ran past its N steps of one submission (#N): a draw cannot be split into parts, and the host would run it past its time of a submission |
| model | Fail | 3 | (no line of vmlab-hv) |
| model | Fail | 2 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: a thread of draw N ran past its N steps of one submission (#N): a draw cannot be split into parts, and the host would run it past its time of a submission |

The three failures with no line of vmlab-hv:

| Case | Message of deqp-vk | On RADV (GZ31g) |
|---|---|---|
| `instruction.compute.opfma.fp16.vec3.rte.denorm_preserve.float_controls` | Output doesn't match with expected | Fail |
| `instruction.graphics.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero_vert` | Resource returned doesn't match with expected | not run |
| `instruction.graphics.float_controls2.fp32.input_args.refract_testedWithout_NotNaN_OR_NotInf_arg1_inf_arg2_unused_res_nan_deco_vert` | Resource returned doesn't match with expected | not run |

### The causes for the leader to card

- **R1. The step budget of a draw (#1889) refuses the fragment threads
  of `type`**: 37 cases, all `type.vec2`, `vec3` and `vec4` cases named
  `*_frag` ("Upper left corner mismatch"), 37 of the 70 `frag` cases that
  ran. The fragment shader of these cases loops over the whole input
  array of the test in every fragment (`vktSpvAsmTypeTests.cpp`, the
  `%loop` of its test function), and a draw cannot be split, so each
  thread gets the budget of the render shared by the 65,536 fragments of
  the 256 by 256 target (`cdm::render_thread_budget`). Three cases
  (`vec2.i16.bit_field_s_extract_offset8_count64_frag`,
  `vec2.u32.bit_field_u_extract_offset32_count64_frag` and
  `vec2.u64.bit_field_u_extract_offset16_count16_frag`) were refused at
  65,536 steps a thread in both runs, which is the full budget
  (`MAX_RENDER_STEPS` / 65,536): they fail on any host. Of the other 34,
  `vec4.u32.bit_field_s_extract_offset32_count16_frag` was refused at
  65,536 steps in the run and at 47,373 in the rerun, and 33 were refused
  in the run at 5,766 to 56,572 steps, a budget that earlier refusals had
  sized to lavapipe's rate (`cdm::next_budget`, 100 ms a submission):
  they depend on the host's speed, and
  `type.vec4.u32.min_frag` failed in the run and passed in the rerun of
  Q6. They are the model's rule, not lavapipe's results, but on RADV,
  which is faster, fewer of them may fail; how many is not measured,
  because this card may not use the GPU.
- **R2. A fused multiply-add under a denormal float control** (M5 of
  GZ31g): `opfma.fp16.vec3.rte.denorm_preserve.float_controls` fails on
  lavapipe as on RADV, so it is not lavapipe's (GX5). It is the only
  failure of `opfma` in this sample.
- **R3. Two vertex cases of the float controls, with no line**: a
  denormal flushed to zero (`denorm_max_denorm_flush_to_zero_vert`) and
  a NaN from `refract` of an infinity
  (`refract_testedWithout_NotNaN_OR_NotInf_..._res_nan_deco_vert`). The
  denormal and NaN behaviour of the host's arithmetic is the host
  driver's (GX5), these two did not run on RADV, and the other 62
  `graphics.float_controls` and 48 `graphics.float_controls2` cases that
  ran pass or are NotSupported on lavapipe. So they may be lavapipe's
  own; a run of the two on RADV decides it.
- **R4. The 17 s of each case (Q7)** is deqp-vk building the whole
  `spirv_assembly` group at each of its starts, on one emulated CPU of
  the guest, not the model. It would go if a slice ran its cases in one
  start of deqp-vk (`--deqp-caselist-file`), which is a change of the
  test harness (`deqp_vk_cases_each_give_a_result` of `s1_apple.rs`), not
  of the model; a case that loses the device would then end the cases
  after it in its slice.

No failure of this sample is lavapipe's for certain. R1 is the model's
(three on any host, 34 that depend on the host's speed), R2 the model's,
R3 possibly lavapipe's (GX5).

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy is at `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 250 240
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<file of the failures> GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
python3 hv/docs/plans/phase-asahi/measure/gz28/table.py hv/docs/plans/phase-asahi/measure/gz31/gz31q-spirv_assembly-lavapipe.txt.gz 4
```

The other two streams start at 80 and 160; each next slice of a stream
starts at `<from>` plus 240 times the cases of the slice before.
`b2114-run.sh 240 <start> spirv_assembly` on helios runs the slices of
one stream and resumes from `b2114/next-spirv_assembly-<start>`.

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

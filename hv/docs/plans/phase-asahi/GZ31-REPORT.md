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
| RADV, `api` | `b001e32a4` | 12 | 12 | 0 |
| lavapipe, `api` | `08b9d0557` | 12 | 9 | 3 |
| RADV, `pipeline.monolithic` | `08b9d0557` | 203 | 199 | 4 |
| lavapipe, `pipeline.monolithic` | `08b9d0557` | 203 | 199 | 4 |

The 12 of `api` are the six blits of E1 of GZ31d (no line of C3 now) and
the six of F1. All pass on RADV. On lavapipe the three of them that blit
into `E5B9G9R9_UFLOAT_PACK32` are E3 of GZ31d, refused by name. F3 does
not change a kernel, so the RADV run of `api` before it stands.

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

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


## GZ33c: colour attachment 1 of a multisampled multi-subpass render (R6 of GZ32r), and the layered depth and stencil cases on RADV (L4 of GZ32q) (card #2216)

Codes `C1` to `C9` belong to this section. No Apple file is in the repo or
in CI (C2). Mesa (`agx_nir_lower_sample_mask.c`, `agx_nir_lower_tilebuffer.c`,
`libagx` image addressing) was read for facts only (D3). Nothing of it is
copied. Software Vulkan ran only in the lavapipe container (MD15). The host
GPU runs were on `renderD129` through RADV, each under
`win3d-gpu-AMD1.lock` for less than 30 minutes, with no Xid and no device
lost.

### R6: the cause

The case is
`pipeline.monolithic.multisample.misc.multi_subpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r32g32b32a32_uint_d16_unorm.random_52`.
Before this card it failed with "Incorrect multisampled rendering for color
attachment 1", on lavapipe (`GZ28_PRINT=1`, 2410 wrong pixels, attachment 1
only) and on RADV (`renderD129`) alike, so it is the model and not the host.

- C1. Attachment 1 (`r16g16b16a16_sfloat`, 4 samples) is a spilled render
  target: Mesa stores it by address with an `imgw` after the fragment
  shader's `zs_emit`, and gates that store with the coverage mask
  (`internal_coverage_mask`). On the AGX, `zs_emit` runs the depth and
  stencil tests in the shader and takes the failed samples out of that
  mask (the comment of `agx_nir_lower_sample_mask.c`). The model's coverage
  ignored the tests: the host tests depth after the shader, which cannot
  stop a store to guest memory. So a fragment that failed its depth test
  still wrote attachment 1.
- C2. The evidence. The case's parameters were made again with dEQP's
  `de::Random` (the 74x51 frame, 4 samples, the regions split at x 24 and
  y 17). Passes 0, 1 and 2 draw into attachment 1. A least-squares fit of
  the logged image over each region equals the expected sum plus the
  contribution of subpass 0's second draw, the one the depth test rejects:
  region 0 red 0.314 against 0.240 + 0.073, region 3 0.291 against 0.289,
  and region 2, where every draw passes the test, 0.399 exactly as
  expected. Subpass 2, whose attachment stays in the tile buffer, was
  right. The addressing of the spilled store matched Mesa's
  `libagx_image_texel_address` and was not the cause.

### R6: the fix

- C3. The translation (`translate/frag.rs`). When the bindings carry the
  draw's tests (`Bindings::zs_tests`, a `ZsTests` of the depth compare
  function, whether the guest depth is unorm16, and the two faces' stencil
  compare, read mask and reference) and the program has a `zs_emit` and an
  `imgw`, the program reads the old depth and stencil through two input
  attachments (`DEPTH_INPUT_BINDING` 104, `STENCIL_INPUT_BINDING` 105),
  runs the tests at the `zs_emit` (the exported depth clamped to 0..1 and
  rounded to unorm16 when the buffer is, the stencil reference of the
  fragment's face), and keeps the result. The coverage mask then drops a
  failed sample, and every store by address (`texel.rs`) is gated on it.
  The interface says which inputs it reads (`depth_input`,
  `stencil_input`). Without tests in the bindings nothing changes.
- C4. The host (`draw.rs`, `vulkan.rs`). `draw::zs_tests` gives the tests
  of a draw from its depth and stencil state, and they are part of the
  shader key. The depth and stencil attachment gets
  `INPUT_ATTACHMENT` usage and a view for each aspect, and is read in the
  same rendering through `VK_KHR_dynamic_rendering_local_read` (layout
  `RENDERING_LOCAL_READ_KHR`, a barrier before each draw that reads it, and
  the rendering restarted before such a draw so the read sees the earlier
  draws). A host without the extension refuses such a draw by name.
- C5. The test is
  `a_store_by_address_after_a_zs_emit_waits_for_the_depth_test`
  (`vmlab-hv-devices`, `spill_tests.rs`): Mesa's program of GZ28e with a
  `zs_emit` in front, run in the SPIR-V executor. Without tests it reads no
  depth and stores whatever the depth. With a `GREATER` depth test it reads
  the depth input, stores when the old depth is 0.0 and does not store when
  it is 0.5. The executor (`exec.rs`) learned `FOrdNotEqual` and `FClamp`
  for it. The test has no wall-clock limit.

After the fix the case passes on lavapipe (11.7 s) and on RADV
(`renderD129`, 8.9 s).

### L4: the 7 layered depth and stencil cases on RADV

Each case ran in a start of its own (`GZ28_BATCH=1`), on `renderD129`
through RADV, at `b20a3dae8` (before this card) and at `4d879e491` (with
the fix of C3 and C4), beside the lavapipe run at `b20a3dae8`. Times are
in seconds.

| Case | Lavapipe | RADV before | RADV with the fix |
| --- | --- | --- | --- |
| `api.image_clearing.core.clear_depth_stencil_attachment.multiple_layers.d16_unorm_200x180` | Pass 2.7 | Pass 3.8 | Pass 3.0 |
| `api.image_clearing.core.clear_depth_stencil_attachment.multiple_layers.d32_sfloat_s8_uint_200x180` | Pass 1.7 | Pass 1.5 | Pass 2.0 |
| `api.image_clearing.core.partial_clear_depth_stencil_attachment.cube_layers.d16_unorm` | Pass 1.0 | Pass 1.4 | Pass 1.0 |
| `api.image_clearing.core.partial_clear_depth_stencil_attachment.multiple_layers.s8_uint_64x11` | Pass 0.9 | Pass 0.9 | Pass 0.9 |
| `api.image_clearing.dedicated_allocation.clear_depth_stencil_attachment.multiple_layers.d32_sfloat_s8_uint_separate_layouts_depth` | Pass 1.2 | Pass 1.3 | Pass 1.2 |
| `api.image_clearing.dedicated_allocation.partial_clear_depth_stencil_attachment.multiple_layers.d32_sfloat_33x128` | Pass 0.9 | Pass 0.7 | Pass 1.1 |
| `renderpasses.dynamic_rendering.primary_cmd_buff.unused_attachments.comb.depth_stencil.pipe_1_frag_1_layers_4_mask_0x05_formats_0xffffffff_handles_0xffffffff_depth_yes_def_valid_stencil_yes_def_valid` | Pass 4.7 | Pass 3.3 | Pass 3.5 |

- C6. The 7 cases pass on RADV as on lavapipe, before and after the fix.
  L4 of GZ32q is closed.

RADV was `vulkan-radeon 3:26.2.6-1` (`mesa 3:26.2.6-1`,
`vulkan-icd-loader 1.4.363.0-1.1`, kernel `7.3.1-1-cachyos`). Lavapipe was
`vulkan-swrast 1:26.3.1-3` (`mesa 1:26.3.1-3`, `vulkan-icd-loader
1.4.363.0-1`). The commands were those of GZ32q, with
`measure/gz28/run.sh` and `GZ28_LAVAPIPE=0` for RADV.

### The regression run

The 564 cases of `multisample.misc.multi_subpass`, `multi_renderpass` and
`dynamic_rendering.multi_renderpass` that `names-ms.txt` of the work
folder names (`random_0` to `random_249`, the d24 formats left out) ran on
lavapipe in one start of deqp-vk each time (`GZ28_BATCH=0`).

| Code | Pass | Fail | NotSupported |
| --- | --- | --- | --- |
| `b20a3dae8` (before) | 173 | 179 | 212 |
| `4d879e491` (the fix), first run | 211 | 141 | 212 |
| `84fd792a7` (the fix), second run | 213 | 139 | 212 |

- C7. 40 cases go from Fail to Pass in the first run of the fix and 41
  in the second, R6 among them. Each is of the format set
  `r8g8b8a8_unorm_r16g16b16a16_sfloat_r32g32b32a32_uint_d16_unorm`, in
  each of the three groups. Two cases go
  from Pass to Fail in a batch:
  `dynamic_rendering.multi_renderpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r16g16b16a16_sint_s8_uint.random_53`
  failed in the first run of the fix only, and passed alone and in the
  second run, so it is counted as flaky.
  `multi_subpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r16g16b16a16_sint_d32_sfloat_s8_uint.random_175`
  failed in both batches of the fix. It passes alone and in the batch of
  the base. Bisection of the batch gives a pair: `random_147` and then
  `random_175` fails, and `random_175` alone passes. `random_147` fails
  before and after the fix. In the failing order a fragment job of
  `random_175` is refused: "the depth buffer: the solid tile (0, 0) of
  layer 0 holds copies that differ" in the pair, "render target 3: the
  solid tile (0, 4) of layer 0 holds copies that differ" in the full
  batch. The base batch logs no warning for the case. So the guest memory
  that `random_175` loads holds a compressed tile that its metadata calls
  solid but whose copies differ. A probable cause, not verified: a store
  by address that is now skipped for a failed test leaves part of a tile
  that the metadata still calls solid, where before every pixel was
  written with one value. The cause is open.

The runs used `measure/gz28/run.sh` through helper scripts in the work
folder `b2216` on helios (`GZ28_LAVAPIPE=1`, `GZ28_BATCH=0` or `1`). The
lines of each run are in its `results/` there, not in the repo.

### What is open

- C8. The tests run in the program only where a `zs_emit` precedes a store
  by address. A program that changes coverage with `sample_mask` alone, or
  stores by address with no `zs_emit` while the host tests depth late, is
  still not gated by the test.
- C9. A draw that reads the depth input restarts the host rendering before
  it, and strips and fans are not split per primitive, so a draw whose own
  primitives overlap reads the depth from before the draw, not from its
  earlier primitives.

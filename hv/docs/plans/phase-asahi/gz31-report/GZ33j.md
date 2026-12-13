## GZ33j: the in-shader depth and stencil test of GZ33c: strips and fans, `sample_mask` alone, unorm16 depth, and a solid tile after `random_147` (card #2231)

Codes `J1` to `J9` belong to this section. The open points are C7, C8
and C9 of GZ33c and the review notes N1, N2 and N3 of #2216. No Apple file
is in the repo or in CI (C2). Mesa's `agx_nir_lower_sample_mask.c` was
read for facts only (D3). Nothing of it is copied. Software Vulkan ran
only in the lavapipe container (MD15). This card did not use the host
GPU.

### C9 and N1: strips and fans

- J1. The cause. A draw whose fragment shader reads the depth and
  stencil attachment for its tests (`Plan::reads_zs_of`) restarts the host
  rendering before each primitive (`vulkan.rs`), and the primitives are
  counted by `draw::primitive_vertices`, which is `None` for a strip or a
  fan. Only a draw that `Plan::split` names is made a list
  (`draw::as_list`, GZ11e L9), and `split` named a draw that reads the
  tile or stores by address, not one that reads the depth. Such a strip
  or fan was issued whole and read the depth from before the draw.
- J2. The fix (`draw.rs`). `Plan::split` also names a draw that reads the
  depth and stencil attachment, so its strip or fan is made the list of
  its primitives and each primitive runs in a rendering of its own. The
  loop that makes the lists is now `draw::split_draws`.
- J3. The test is
  `a_strip_or_a_fan_that_reads_the_depth_for_its_tests_is_drawn_as_a_list`
  (`vmlab-hv-devices`, `spill_tests.rs`): a triangle strip and a fan of
  5 vertices whose shader reads the depth, and a line strip of 4 whose
  shader reads the stencil, become lists of 9, 9 and 6 indices in the
  order of `as_list`. A strip whose shader reads neither stays a strip.

### N2: a 16-bit unorm depth with a stencil

- J4. The cause. The host attachment of a 16-bit unorm depth with a
  stencil is `D32_SFLOAT_S8_UINT` (`ZsHost::of`). Its test compares the
  depth unrounded. The program rounded its depth to 16 bits whenever the
  guest buffer was unorm16, so at the edge of a 16-bit step the program
  and the host disagreed.
- J5. The fix (`draw.rs`). The program compares the same value as the
  host. `ZsTests::depth_unorm16` is set only when the host attachment is
  `D16_UNORM` (`draw::host_depth_unorm16`): the guest depth is unorm16 and
  no buffer or draw of the job has a stencil. `plan` decides this from
  every draw of the job before it translates one. A job whose host format
  turns out otherwise (only a skipped draw with a stencil test can cause
  this) is refused by name.
- J6. The test is
  `the_depth_test_of_a_program_rounds_to_16_bits_only_where_the_host_does`:
  the old depth is `32768 / 65535`, and the new depth is a fifth of a step
  above it. The `GREATER` test passes unrounded and fails rounded. With a
  stencil in the job the program stores, as the `D32_SFLOAT_S8_UINT` host
  passes it. Without a stencil it does not store, as `D16_UNORM` fails it.

### C8: `sample_mask` alone, and no `zs_emit`

- J7. Where the AGX runs the tests (the comment of
  `agx_nir_lower_sample_mask.c`): at the `zs_emit`, else at a
  `sample_mask` for the samples in both its `TARGET` and its `LIVE`, and
  in a program with neither, before the program. The translation
  (`translate/frag.rs`) now tests every program that stores by address
  (`imgw`) and has tests in its bindings: at a `sample_mask` for the
  invocation's sample when it is in `TARGET & LIVE`, and, in a program
  with neither instruction, in the prologue ahead of any store. Its
  `zs_emit` keeps the tests of GZ33c. The test is
  `a_store_by_address_without_a_zs_emit_waits_for_the_tests_where_the_agx_runs_them`:
  `sample_mask 255, 255` and an empty head each store at a depth of 0.25
  over 0.0 and do not store over 0.5 under a `GREATER` test. Without
  tests they store and read no depth.

### C7 and N3: the solid tile after `random_147`

- J8. The cause. The changes of this card were not involved in the
  failure. In the batch at `6d0dc7a4f` (`next`, before this card),
  `multi_subpass...d32_sfloat_s8_uint.random_175` failed with the same
  refusal as in GZ33c: "the depth buffer: the solid tile (0, 4) of layer
  0 holds copies that differ", then "the texture at 0x2fffb3c000: a solid
  tile (0, 4) ... whose 32 colours differ". Every fragment job of
  `random_147` is refused on lavapipe (render passes and textures of 2
  samples, GZ26b2c and GZ26b2d). So nothing marks its compressed images
  uncompressed, and their metadata keeps the solid words of Mesa's
  clears. `random_175` then gets the same memory from the guest's
  allocator and loads a buffer that it has not written. The old metadata
  marks the tile solid, but the data beneath it was written later. Mesa's
  clear (`libagx_fast_clear`) writes equal copies, and the model writes
  only plain tiles, so a solid tile whose copies differ is memory the
  image never wrote. Vulkan leaves those values undefined. GZ28y saw the
  same reuse of a buffer for a level that is not compressed. The model's
  check was wrong to refuse the job.
- J9. The fix (`target.rs`, `miptree.rs`, `image.rs`). A solid tile whose
  copies differ follows F10's rule for a word that is neither plain nor
  solid: it is read as a plain tile, counted as undefined, and marked
  uncompressed where the path marks tiles. This applies to the render
  target and depth and stencil loads, a sampled texture, and the
  decompression before a compute or fragment job. The tests are the six
  that refused such a tile before:
  `a_solid_tile_of_a_compressed_stencil_buffer_is_its_value` (`zs.rs`),
  the load test of `target_tests.rs`,
  `a_solid_tile_of_a_compressed_texture_is_its_colour_in_every_texel`,
  `a_solid_tile_of_a_multisampled_texture_is_its_colour_in_every_sample`,
  `a_tile_neither_plain_nor_solid_is_undefined_texels_and_a_solid_one_is_checked`
  and the compute job of `cdm_tests.rs`. Each now reads such a tile as
  plain. In the compute test the job runs.

### The reruns on lavapipe

The 564 cases of `names-ms.txt` of GZ33c (`multisample.misc.multi_subpass`,
`multi_renderpass` and `dynamic_rendering.multi_renderpass`, `random_0` to
`random_249`, the d24 formats left out) ran in one start of deqp-vk
each time (`GZ28_BATCH=0`).

| Code | Pass | Fail | NotSupported |
| --- | --- | --- | --- |
| `6d0dc7a4f` (`next`, before) | 199 | 153 | 212 |
| `a449bf4c1` (this card) | 221 | 131 | 212 |

22 cases go from Fail to Pass, and none from Pass to Fail.
`multi_subpass...d32_sfloat_s8_uint.random_175` is among the 22, and the
batch with the fix logs no warning for it. The 22:

- `multi_subpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r16g16b16a16_sint_d32_sfloat_s8_uint`:
  `random_23`, `random_31`, `random_39`, `random_55`, `random_75`,
  `random_175`, `random_183`, `random_191`, `random_215`, `random_231`,
  `random_243`;
- `multi_subpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r16g16b16a16_sint_s8_uint.random_237`;
- `multi_renderpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r16g16b16a16_sint_d32_sfloat_s8_uint.random_59`,
  `multi_renderpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r16g16b16a16_sint_s8_uint.random_53`;
- `dynamic_rendering.multi_renderpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r16g16b16a16_sint_d32_sfloat_s8_uint.random_59`;
- `dynamic_rendering.multi_renderpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r16g16b16a16_sint_s8_uint`:
  `random_49`, `random_53`, `random_61`, `random_89`, `random_101`,
  `random_133`;
- `dynamic_rendering.multi_renderpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r32g32b32a32_uint_d16_unorm.random_144`.

The pair of GZ33c (`random_147`, then `random_175`, in one start) at
`a449bf4c1`: `random_147` fails, as it did before GZ33c, and `random_175`
passes (1.0 s).

The 7 layered cases of L4 of GZ32q ran on lavapipe at `a449bf4c1`, each
in a start of its own (`GZ28_BATCH=1`). All 7 pass, as in GZ33c. Times are
in seconds.

| Case | Lavapipe |
| --- | --- |
| `api.image_clearing.core.clear_depth_stencil_attachment.multiple_layers.d16_unorm_200x180` | Pass 3.0 |
| `api.image_clearing.core.clear_depth_stencil_attachment.multiple_layers.d32_sfloat_s8_uint_200x180` | Pass 1.4 |
| `api.image_clearing.core.partial_clear_depth_stencil_attachment.cube_layers.d16_unorm` | Pass 1.0 |
| `api.image_clearing.core.partial_clear_depth_stencil_attachment.multiple_layers.s8_uint_64x11` | Pass 1.1 |
| `api.image_clearing.dedicated_allocation.clear_depth_stencil_attachment.multiple_layers.d32_sfloat_s8_uint_separate_layouts_depth` | Pass 1.1 |
| `api.image_clearing.dedicated_allocation.partial_clear_depth_stencil_attachment.multiple_layers.d32_sfloat_33x128` | Pass 0.7 |
| `renderpasses.dynamic_rendering.primary_cmd_buff.unused_attachments.comb.depth_stencil.pipe_1_frag_1_layers_4_mask_0x05_formats_0xffffffff_handles_0xffffffff_depth_yes_def_valid_stencil_yes_def_valid` | Pass 3.7 |

Lavapipe was `vulkan-swrast 1:26.3.1-3` (`mesa 1:26.3.1-3`,
`vulkan-icd-loader 1.4.363.0-1`). The runs used
`measure/gz28/run.sh` with `GZ28_LAVAPIPE=1`, through the helper scripts of
the work folder `b2231` on helios. The lines of each run are in its
`results/` there, not in the repo.

### What is open

- The model does not gate a fragment program's plain `store` to global
  memory (not an `imgw`) with the tests. GZ33c and this card gate only
  stores by address of an image.

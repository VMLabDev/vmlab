## GZ33i: an occlusion query of a draw drawn a primitive at a time, and the linear filter of a 3-plane 4:2:0 image (C9 and C10 of GZ33d, card #2228)

Codes `I1` to `I7` belong to this section. Its source is C9 and C10 of
GZ33d (#2217). No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

**Result.** Both cases pass on lavapipe, one start of `deqp-vk` a case:
`query_pool.concurrent_queries.primary_command_buffer` (C9) and
`ycbcr.conversion.g8_b8_r8_3plane_420_unorm.chroma_reconstruction.linear.default_linear_midpoint_cosited_tiling_linear`
(C10). In GZ33d both failed, in one start and alone. The GZ33d samples of
`ycbcr` and `query_pool`, run again in one start each, have no failure.

- **I1. The cause of C9.** The renderer draws a draw whose fragment
  shader writes a spilled render target by address a primitive at a time,
  and ends the rendering and begins a new one between two primitives
  (GZ26b4). A draw whose fragment shader reads the depth and stencil
  attachment is drawn the same way (GZ33c). A Vulkan query that begins in
  a rendering must end in the same rendering, so one host query cannot
  count such a draw. The renderer refused an occlusion query of the first
  kind by name ("an occlusion query of a draw that writes a spilled
  render target by address, which the renderer draws a primitive at a
  time in renderings of their own (GZ26b4)"). The dEQP case failed on
  that refusal as a channel error. A draw of the second kind with an
  occlusion query had no refusal and was recorded with a query across the
  renderings.
- **I2. The fix of C9.** A draw drawn in renderings of their own
  (`Plan::renders_apart`: a list topology, and a fragment shader that
  stores or reads the depth and stencil attachment) gets one host query
  for each primitive of each instance, at least one
  (`Plan::host_queries`). Each query ends before its rendering ends, and
  the next begins after the next rendering begins. A query of no
  primitive is begun and ended empty, so every query of the pool has a
  result. The guest's slot gets the sum of the draw's host queries, which
  `Occlusion::apply` adds (counting) or turns into 1 (boolean). A render
  in parts (GD29) adds each part's queries as before. Every other draw
  keeps its one host query. The refusal is gone.
- **I3. The cause of C10.** One texel failed (the
  `.qpa` lines are in `measure/gz33i/c10-before-qpa.txt`): red, the Cr
  plane, came back as 0.0196078 (5/255), and its bound was 0.015625 to
  0.0195312 (4/256 to 5/256). Every channel of the result was a multiple
  of 1/255. Mesa samples the planes of an 8-bit Y'CbCr image as `R8`
  textures, and the renderer gave them `R8_UNORM` host images. llvmpipe
  filters an 8-bit unorm image in 8-bit fixed point and rounds the
  filtered value to 8 bits. dEQP's bound takes the 8 bits of sub-texel
  precision that the guest driver states (`subTexelPrecisionBits`,
  `hk_physical_device.c`) and no rounding of the result. The same case of
  `g10x6_b10x6_r10x6_3plane_420_unorm_3pack16`, whose planes are `R16`
  host images that llvmpipe filters in float, passed in GZ33d. The
  coordinates are not the cause: Mesa's implicit reconstruction
  (`vk_nir_convert_ycbcr.c`) is the same shader for both formats.
- **I4. The fix of C10.** On the software Vulkan (`Node::Software`), a
  sampled texture of one sample whose host format is `R8_UNORM` or
  `R8G8_UNORM` is a host image of `R16_UNORM` or `R16G16_UNORM`
  (`sampling::widened_unorm8`), each byte `v` written as `v * 257`,
  which is the same value (`v / 255 = v * 257 / 65535`). The draws' plan
  is widened before its textures are converted (`Plan::widen_unorm8`), and
  a kernel's texture when it is uploaded (`vulkan_kernels.rs`). The
  widened form is a decoded form (`Decoded::Unorm8`), so the texture
  cache, the copies and the sparse path take it as they take ETC2's.
  sRGB, snorm, integer, four-channel and multisampled textures and a
  depth comparison's image are not changed. On a render node nothing
  changes.
- **I5. Tests.**
  `render_tests::an_occlusion_query_of_a_draw_into_a_spilled_render_target_sums_its_primitives`
  draws a quad of two triangles on the left half of the frame with a
  counting query, and a triangle on the right with a boolean one, both
  with the fragment program of GZ26b4 that writes only spilled attachment
  7. The counting slot adds exactly the 3,500 samples of the half to its
  1,000, the boolean slot is 1, the slot after them is not written, and
  both colours reach the spilled target. Before I2 the job was refused.
  `render_tests::a_draw_drawn_a_primitive_at_a_time_has_a_host_query_for_each_primitive`
  checks `host_queries` and `renders_apart` for both kinds of draw, a
  draw that is not split, a strip, instances, a count that is not a
  multiple of the primitive, and a draw of no primitive.
  `sampling_tests::an_8_bit_unorm_texture_of_one_or_two_channels_widens_to_16_bits_of_the_same_values`
  checks the value of every byte, the formats, that the copies of a
  mipmapped texture are at twice their offsets, and the textures that
  stay as they were. The 485 device tests of `apple::agx` pass on
  lavapipe in the container (`measure/gz33i/devlvp.sh`, 0 failed, 1
  ignored). No test reproduces I3 on the device: the renderer's test
  scenes write an RGBA8 target, which rounds any result to 8 bits. The
  rerun of I6 is the check of I4.
- **I6. The reruns.** On helios on 2026-12-14 (AEST), in
  `/home/vmlab/src/stc/b2228`, on lavapipe in its container
  (`vulkan-swrast` and `mesa` 1:26.3.1-3, `vulkan-icd-loader`
  1.4.363.0-1), the code at `1f9f4de46`. The assets are a copy of
  `gpu-assets`, with the image of `deqp-vk` built again for the case
  lists of GZ33d. C9 and C10 ran one start a case
  (`measure/gz33i/runs.sh`, `c10.sh`). C10 also ran before I4, at
  `f8de91b8a`, and failed as in GZ33d. The samples are GZ33d's D2:
  `ycbcr` one case in 208 and `query_pool` one in 61, from case 0, one
  start for each. The only WARN line of vmlab-hv in these runs is the
  first pipeline build of a start (A1 of GZ33a). No case lost its result
  and no line was cut.

| Run | GZ33d | GZ33i |
|---|---|---|
| C9 alone | Fail (refused, channel error) | Pass |
| C10 alone | Fail (Result comparison failed) | Pass |
| `ycbcr` sample (300) | 241 Pass, 1 Fail, 58 NotSupported | 242 Pass, 58 NotSupported |
| `query_pool` sample (300) | 297 Pass, 1 Fail, 2 NotSupported | 298 Pass, 2 NotSupported |

- **I7. What stays.** C1 to C8 of GZ33d and the `info` case of C10 (a
  fact of the guest driver) are not changed by this card. I4 is for
  llvmpipe. RADV was not run (the card does not use the host GPU), and
  it gets no widened image. Other 8-bit unorm formats (four channels,
  sRGB) are still filtered by llvmpipe in 8-bit fixed point: no case of
  these samples failed on them.

### Commands

On helios, as vmlab. `b2228-setup.sh` and `b2228-devbuild.sh` are the
GZ33h scripts with the card number changed.

```
b2228-setup.sh                       # the branch in b2228/src, the assets, the image of deqp-vk
b2228-devbuild.sh && b2228-devlvp.sh apple::agx:: agx    # measure/gz33i/devlvp.sh
b2228-c10.sh after                   # measure/gz33i/c10.sh, C10 alone with its .qpa lines
b2228-runs.sh                        # measure/gz33i/runs.sh, C9 alone and the two samples
```

The lines by case are in `measure/gz33i/c9-after.txt.gz`,
`c10-before.txt.gz`, `c10-after.txt.gz`, `sample-ycbcr.txt.gz` and
`sample-query_pool.txt.gz`.

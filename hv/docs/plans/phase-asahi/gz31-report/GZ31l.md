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


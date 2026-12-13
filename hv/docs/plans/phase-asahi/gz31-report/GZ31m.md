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


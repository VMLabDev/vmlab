---
slug: phase-asahi-gz28n
kind: verification
created: 2026-12-10
card: 1972
---

# GZ28n of phase asahi GS3: the blit kernel's `imgwblk` into an image by address, and the GLES 3 `texture_functions` failures

The report of card #1972: K5 of `GZ28k-REPORT.md`. Every case of
`dEQP-GLES3.functional.texture.vertex` stopped on "imgwblk: no image
binding for ts2", and `shaders.texture_functions` failed 41 of 267
`_vertex` and 55 of 319 `_fragment` cases. Codes `L1` to `L6` are new and
belong to this report. Mesa's `agx_blit.c`, `agx_state.c`,
`hk_image_view.c`, `agx_compile.c` and `agx_pack.c` (the pin of the
guest's Mesa 26.3.1) were read for facts (D3), nothing copied. No Apple
file is in the repo or in CI (C1, C2).

## The three causes

All three are in one kernel: the compute blit of Mesa's GL driver
(`asahi_blit_compute_shader`), which the driver runs for the levels of a
texture (a mipmap generation, an upload into a GPU-tiled level). Each
thread samples the source and stores its texel into a 32 by 32 imageblock
with `st_tile`, and the first thread writes the block with `imgwblk`
through state slot 2 (GZ18c). The program and its state slots are in
`measure/gz28n/trace-texture-vertex.txt.gz` and
`trace-texture-functions.txt.gz` (`VMLAB_HV_LOG` at debug for
`vmlab_hv_devices::apple::agx`, so the refused kernel is logged).

- **L1. `texture.vertex`: an RGBX image, which no host storage image
  takes.** The textures of `texture.vertex` are `GL_RGB8`, which Mesa
  holds as `R8G8B8X8_UNORM`. The PBE of slot 2 is a GPU-tiled 128 by 128
  rgba8 unorm image of 8 levels whose swizzle fields are R 0, G 1, B 2,
  A 0. The device read those fields as the memory channel of each
  component, so it saw "A into channel 0", no host storage format, and
  named the slot by address (GZ16c). The `imgwblk` of the translation had
  only the storage image path, so it found no image binding for ts2. The
  blit wrote nothing, and each vertex shader sampled levels the test did
  not make.
- **L2. `texture_functions`, the `float` cases: the block is `f16` and
  the `imgwblk` is `i16`.** For a half-float texture Mesa's compiler
  writes the `st_tile` of the block as `f16` and its `imgwblk` as `i16`,
  the block's 16-bit values as they are. The translation keyed the block
  by its tile offset and its class, so the second access refused "the
  block at tile offset 0 in two classes". 51 of the 96 failures had this
  line first (`measure/gz28k/gles3-texture-functions.txt.gz`).
- **L3. `texture_functions`, the `isampler` cases: the block widened
  16-bit integers without their sign.** For a destination of 8 or 16 bits
  a channel the blit clamps each integer and truncates it to 16 bits
  (`nir_u2u16`), and stores it with an `st_tile` of `i8` from 16-bit
  registers. The block, of the unsigned class, held -5 as 65531, which the
  signed storage image of the host does not hold as -5. These were the
  other 45 failures, all of signed integer textures and with no line of
  vmlab-hv. Only the texels the blit wrote were wrong, so a case failed
  only where its lookups reached a negative texel the blit wrote.

## What this card built

- **L4. An `imgwblk` writes into an image by address** (`block.rs`,
  `texel.rs`). When the device names the slot in `address_images`, each
  texel of the block inside the image's extent is converted and stored in
  guest memory at its `Miptree` place, as an `imgw` by address stores
  (GZ16c): `texel_place` is split so that the place of a texel can be
  computed from values (`texel_place_of`) and the store from components
  (`store_texel`).
- **L5. A PBE's swizzle names the component each memory channel takes**
  (`image::store_swizzle`). Mesa sets the field of memory channel `i` to
  the component the format's channel `i` holds (`agx_batch_upload_pbe` of
  the GL driver, the PBE of `hk_image_view.c`) and leaves the field of a
  channel that holds none at 0: the X of RGBX, the channels past an R8's.
  `decode_written` turns that into the memory channel of each component, a
  component that no channel takes dropped (4). An identity or BGRA
  swizzle reads the same both ways. `encode_pbe` writes the PBE form.
- **L6. The class of a block** (`block.rs`). An `imgwblk` of an integer
  format reads a block that an `st_tile` already filled in the class the
  texels were stored in (L2). An `st_tile` of an integer format into a
  block that the kernel writes into a signed image stores signed texels,
  each 16-bit register widened with its sign (L3), as GZ28e's signed tile
  of a fragment program does.
- **Tests.**
  `image_block_tests::a_block_written_into_an_image_by_address_lands_where_a_storage_image_puts_it`
  runs the blit of `block_tests.rs` two ways over the same guest memory,
  with a storage image and by address, for rgba8 sRGB, rgba8 and RGBX,
  each linear, twiddled and GPU-tiled: the memory must be equal word for
  word, only the texels of the image past the grid's place change, and
  the X of an RGBX texel is left as it was.
  `the_pbe_swizzle_names_the_component_each_memory_channel_takes` checks
  `store_swizzle` (a rotation tells the two readings apart) and decodes
  the PBE of slot 2 that `texture.vertex` launched: swizzle `[0, 1, 2, 4]`,
  no storage format, an image by address whose store leaves the X.
  `block_tests::an_i16_imgwblk_of_a_block_filled_as_f16_writes_its_floats`
  runs the half-float blit of the trace, and
  `a_block_of_16_bit_integers_into_a_signed_image_keeps_their_sign` the
  same blit with an `st_tile` of `i8` from a signed texture into a signed
  image: every texel is the sample's negative and positive values. That
  test fails without L6 (checked in a checkout that was never pushed).

## The reruns

Measured on 2026-12-10 in `/home/vmlab/src/stc/b1972` with GZ18b's runner
(`measure/gz18b/run.sh`, `GZ18B_DIR=b1972`), the must-pass EGL config
(`VMLAB_HV_TEST_APPLE_DEQP_CONFIG=rgba8888d24s8ms0`,
`VMLAB_HV_TEST_APPLE_DEQP_SIZE=256`), on RADV `renderD129` under
`win3d-gpu-AMD1.lock`. The assets were reflink copies of `b1965/assets`
and a `deqp-gles3` image built by the runner.

| Group | GZ28k (`8134b659e`) | `b2ecdf1f6` (L1, L2) | `40ef85852` (L1 to L3) |
|---|---|---|---|
| `texture.vertex` | 0 of 198 | 198 of 198 (at `94d73cf91`) | 198 of 198 |
| `texture_functions`, `_vertex` | 226 of 267 | 248 of 267 | 267 of 267 |
| `texture_functions`, `_fragment` | 264 of 319 | 293 of 319 | 319 of 319 |

- `texture.vertex` took 351 s at `94d73cf91` and 512 s at `76e4dc0fd`
  (198 of 198 both times), `texture_functions` 1083 s and then 658 s
  (the group prefix, one dEQP process for the group).
- After L1 and L2 every failure left was one of the 45 of L3, with no
  line of vmlab-hv; after L3 none is left.
- **The two `textureprojgrad.isampler2d_vec3_vertex` and `_vec4_vertex`
  cases** were L3: they sample a signed texture, they fail at `b2ecdf1f6`
  with no line of vmlab-hv and pass at `40ef85852`. Why their fragment
  twins passed before L3 was not traced further; the twins look up the
  texture at other places and levels.
- At `40ef85852` and after, no case of either group logged a warning of
  vmlab-hv.

The lines are in `measure/gz28n/`: `texture-vertex.txt.gz` (at `76e4dc0fd`,
the last code commit) and `texture-vertex-94d73cf91.txt.gz`, `texture-functions.txt.gz`
(at `40ef85852`) and `texture-functions-b2ecdf1f6.txt.gz`, and the two
traces of the refused kernels at `de8884d81`. Only the lines of cases
that did not pass, and vmlab-hv's lines, are kept by the runner.

## Commands

```
cargo test -p vmlab-hv-agx --lib translate::block
cargo test -p vmlab-hv-devices --lib apple::agx::image
VMLAB_HV_LOG=warn,vmlab_hv_devices::apple::agx=debug \
VMLAB_HV_TEST_APPLE_DEQP_CONFIG=rgba8888d24s8ms0 VMLAB_HV_TEST_APPLE_DEQP_SIZE=256 GZ18B_DIR=<work> \
    hv/docs/plans/phase-asahi/measure/gz18b/run.sh dEQP-GLES3.functional.texture.vertex.2d.filtering.nearest_nearest_clamp
VMLAB_HV_TEST_APPLE_DEQP_CONFIG=rgba8888d24s8ms0 VMLAB_HV_TEST_APPLE_DEQP_SIZE=256 GZ18B_DIR=<work> \
    hv/docs/plans/phase-asahi/measure/gz18b/run.sh dEQP-GLES3.functional.texture.vertex.
VMLAB_HV_TEST_APPLE_DEQP_CONFIG=rgba8888d24s8ms0 VMLAB_HV_TEST_APPLE_DEQP_SIZE=256 GZ18B_DIR=<work> \
    hv/docs/plans/phase-asahi/measure/gz18b/run.sh dEQP-GLES3.functional.shaders.texture_functions.
```

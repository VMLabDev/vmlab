---
slug: phase-asahi-gz16c
kind: verification
created: 2026-12-08
card: 1828
---

# GZ16c of phase asahi GS2: images by address in the translator

The verification report of GZ16c (GP-g of `GS1-GPU.md`, the split at the
end of `GZ16b-REPORT.md`). The codes are those of `GS1-GPU.md`. Codes `F1`
to `F4` are new and belong to this report. Mesa at `mesa-26.3.1` (commit
`fec8830e`) is the oracle as a running program through the committed
corpora. No Mesa source was read for this part, and nothing of Mesa was
copied. No Apple file is in the repo or in CI (C1, C2).

This part builds the load and the store of an image by address, with the
format's conversion in the shader, for a kernel with an image atomic and
for an image whose format the host does not bind. The multisampled store
is not built. The split is at the end.

## What this part built

- **The translator** (`vmlab-hv-agx`, `translate/texel.rs`). A slot named
  in the new `Bindings::address_images` is an `AddressImage`: the texel's
  place (`TexelLayout`) and its format (`TexelFormat`). An `imgw` into it,
  and an `smpi` load (`rw`) of it, compute the texel's GPU address and
  store or load its words through the address table of GD4. A texel of
  one or two bytes is stored with an atomic AND and an atomic OR on its
  word, as GZ15 stores a byte of local memory. A coordinate past the
  level's width, height or layers stores nothing and loads zero. In a
  kernel with `flush_memory_to_texture`, a slot without an image by
  address is still refused by name (GD14).
- **The texel's place.** `TexelLayout::offset` is the arithmetic of
  `Miptree::offset` for one level: the level's address, the layer stride,
  the bytes of an element, and the linear row stride or the tile (powers
  of two) and the tiles of a row, with the Morton order inside a tile. Of
  the card's two ways this is the second, the terms of `Miptree::offset`.
  They are constants of the module, not push constants: a kernel is
  translated for each launch (`compute::translate`), after the device has
  read the launch's descriptors, so the terms are known then (F1).
- **The format.** `TexelFormat` holds the channels at bit offsets from the
  texel's first byte (unorm, snorm, uint, sint, half and single float),
  or one of the two packed float formats (R11G11B10 and the shared
  exponent of E5B9G9R9), sRGB on the colour channels of an 8-bit unorm
  format, the memory channel of each stored component (the PBE's
  swizzle, so BGRA too), and what each loaded component reads (the
  texture descriptor's swizzle, with zero and one). The shader's
  conversion follows the Vulkan specification (round to the nearest even
  into a normalised integer, the sRGB curve), `EXT_packed_float` and
  `EXT_texture_shared_exponent`. `TexelFormat::encode` and `decode` are
  the same operations in Rust. Their unit tests pin them to values the
  formats fix (`texel_tests.rs`, 8 tests).
- **The device** (`vmlab-hv-devices`, `image.rs`, `compute.rs`).
  `texel_format` maps a descriptor's channels, type and sRGB to a
  `TexelFormat`, channel 0 in the low bits as GZ10's host formats read
  them. `WrittenImage::address_image` makes the `AddressImage` of a slot
  from the view's level of its `Miptree`. A kernel with an image atomic,
  or with an image whose format has no storage image on the device, now
  reaches every image by address: the dispatch binds no storage image,
  and it runs alone between two waits, as GZ16b's launch with an image
  atomic does. `Dispatcher::binds_storage` says what the device binds (the
  Vulkan device asks the format's features, GH10). A kernel that writes
  an image by address counts as a kernel with a store for GD14's hash
  check. Refused by name: the 16-bit packed channels with a one-bit alpha
  (`0x0d`, `0x0e`, whose bit order no source gives, as in GZ10), block
  formats, the emulated R32G32B32, and the formats the conversion does
  not take.

## Proofs

Every test below ran on helios, at commit `05320155b`, and all are in
`just ci::check`.

- **The harness of image atomics with images through state slots**
  (`image_atomic_tests.rs`,
  `image_atomics_land_where_their_glsl_puts_them_in_every_layout`).
  `atomic_load_2d_r32ui` and `atomic_store_2d_r32ui` are no longer
  refused: each of their state slots is an image by address, made by
  `WrittenImage::address_image` from the image of its descriptor, and the
  translation and the GLSL leave guest memory equal word for word in
  each layout of the harness. `atomic_load_2d_r32ui` loads the texel its
  atomic changed and stores twice it into a second r32ui image.
  `atomic_store_2d_r32ui` stores rgba8 into a second image, which the
  test packs itself, not through the model. Without the images by
  address both are refused by name. The level's address of each image by
  address is checked against `Miptree`. 1 passed.
- **A store in each format, at `Miptree::offset`**
  (`image_address_tests.rs`,
  `a_store_by_address_puts_each_format_at_its_miptree_offset`). Mesa's
  `store_2d_rgba32f`, `store_2d_rgba32ui` and `store_2d_rgba32i` run with
  their image by address in 16 formats: rgba8, rg8 and r8 sRGB, bgra8
  sRGB, r5g6b5, r4g4b4a4, E5B9G9R9 and R11G11B10 (GH10's), and rgba8,
  rgba8 snorm, rgb10a2, rgba16f, rgba32f, rgba16ui, rg16i and r8ui. Each
  runs in four layouts: linear with a padded stride, twiddled 32x8,
  GPU-tiled 160x72, and level 1 of a mipmapped GPU-tiled 256x64. The first
  way puts each texel the GLSL wrote at `Miptree::offset` of the view's
  level, through the model's conversion. The second is the translation.
  Guest memory is equal word for word, and each word the translation
  changed holds a texel the GLSL wrote. Six places of each layout are
  also checked directly, `TexelLayout::offset` against `Miptree::offset`.
  1 passed.
- **A load in each float format** (`image_address_tests.rs`,
  `a_load_by_address_reads_each_format_from_its_miptree_offset`). Mesa's
  `read_write` loads its image's texel by address and stores into the same
  texel, in the 12 float formats and the four layouts. 1 passed.
- **The device's choice** (`cdm_tests.rs`,
  `the_images_of_a_kernel_are_its_pbe_and_texture_descriptors`). An sRGB
  PBE, which GZ16 refused, is now stored by address: no storage image, the
  dispatch by address and with a store, and the order forget, dispatch,
  wait, forget. An rgba8 image of a device that does not bind
  `R8G8B8A8_UNORM` goes the same way. A PBE of channels `0x0d` is refused
  by name and slot. 1 passed.

`cargo test -p vmlab-hv-agx` gave 63 unit tests and every harness passed.
`cargo test -p vmlab-hv-devices --lib apple::agx` gave 250 passed, 0
failed. `cargo clippy` of both crates with `-D warnings` and `cargo fmt
--check` passed. The `just ci::check` run is in the card's result.

No device run was made: the device path of an image by address is the
address table of GD4 that GZ15's stores and GZ16b's atomics already run on
lavapipe, and the dispatch of such a launch is the one GZ16b ran there. A
lavapipe run of a kernel with an sRGB store belongs with GZ16d's seam.

## R2 of GZ23

This card does not remove R2 of `GZ23-REPORT.md`, the driver's read-back
kernel that samples a texture. GZ16b took the `intl` that R2 also named
(its F3). GZ16c takes images loaded and stored by address. No card of the
GZ16 split samples a texture in a kernel. **R2 is removed by #1843:**
`compute.rs` no longer refuses a kernel that samples a texture (`smpf`, or
an `smpi` without `rw`), and the driver's read-back kernel translates and
runs on the executor (`vmlab-hv-agx/tests/vk_kernel.rs`). `GZ23-REPORT.md`
says so.

## Findings

- **F1. The terms are constants, not push constants.** The card offered
  the sideband of the descriptor or `Miptree::offset`'s terms as push
  constants. A kernel is translated for each launch, after its
  descriptors are read, so the terms are written into the module. A kernel
  that reaches images at many addresses makes a module for each, which
  the pipeline cache of GD7 bounds (`MAX_KERNEL_PIPELINES`). Push
  constants would save those compilations at the cost of a wider push
  layout for every kernel. Not measured.
- **F2. The sideband serves only a PBE.** F1 of GZ16b is the address of a
  texel from the PBE's software fields. An image loaded through a texture
  descriptor carries no such fields, so the place of a loaded texel comes
  from `Miptree` in either way. One way for both is the simpler code.
- **F3. Rounding of the packed floats.** The 11-bit and 10-bit floats are
  made from the half float of the value with its low mantissa bits
  rounded to the nearest even. A value whose half float is itself a tie
  is rounded twice. `EXT_packed_float` leaves the rounding to the
  implementation, and the model does the same, so the harness does not
  see it. The chip's rounding is not known.
- **F4. A store by address of a texel narrower than a word is two
  atomics.** Another thread can store the neighbouring texel of the same
  word at the same time. The AND and the OR keep both, as in GZ15.

## What this part did not build, and the proposed split

- **GZ16e: the multisampled store.** Mesa's GL driver binds a multisampled
  image for a store as a linear 2D image 16,384 texels wide
  (`agx_batch_upload_pbe`) and lowers the store to a crawl of the
  descriptor (`agx_nir_lower_texture`), which the oracle compiles only with
  `agx_nir_lower_texture_early`. It needs that pass in
  `agx-oracle/cs.c`, a corpus of multisampled stores, the samples' place
  in the layout (`Miptree` takes no sample count today), and a
  descriptor from the heap in `imgw`, which the translator refuses. Proof:
  a multisampled store in the harness, its address against
  `Miptree::offset` with samples. Size S to M.
- **GZ16d: the seam and the dEQP baseline**, as `GZ16b-REPORT.md` wrote
  it, with a store into an sRGB image by address on lavapipe. Size S.

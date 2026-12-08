---
slug: phase-asahi-gz10a
kind: verification
created: 2026-12-08
card: 1754
updated: 2026-12-08 (card 1799, the textured cube mesh of GZ9c)
---

# GZ10 of phase asahi GS1, first part: the layouts, the descriptors and GH6

The verification report of the first part of row GZ10 of `GS1-GPU.md`. The
codes are those of `GS1-GPU.md`. Codes `F1` to `F5` and `S1` to `S4` are
new and belong to this report. Mesa at `mesa-26.3.1` was read for facts
(D3), and nothing was copied. No Apple file is in the repo or in CI (C1,
C2). No host GPU was used.

## The split

GZ10 is size L. Its seam, a guest program that draws a textured,
mipmapped quad and a cube, needs a draw, and no draw exists in `next`: GZ7
was split (`GZ7-REPORT.md`) and only its first part, the table and the VDM
walk, is built. GZ7b (the translator's `load`, `st_var` and pre-shader)
and GZ7c (the draw into the render pass) are not. So this card does the
part of GZ10 that needs no draw, and proposes the rest as three cards:

- **S1, this card (GZ10a).** GP-b step 5 as values: the `Texture`,
  `Sampler` and `Border` descriptors; the three layouts of GF16 with
  mipmaps, layers, cubes, 3D and block formats, and their conversion to
  the host form and back; the compressed form of GD6; GH6 for ETC2 and EAC.
  A fuzz target for the readers (GR8).
- **S2 (GZ10b): GU2, the changed-page tracking.** Arm the emulator's
  per-page watch words for the pages of a converted texture (GZ1's answer),
  log the first store into each, and keep the host images of S1 in a cache
  keyed by the descriptor (GD7) that drops an image whose pages were
  written. It touches `vmlab-hv-vmm` (`vcpu/guest_bus.rs`) and
  `vmlab-hv-tcg-jit`, beside the GPU model. Size M.
- **S3 (GZ10c): `smpf` and `smpi` with their modes.** Of GP-c slice 4:
  bias, explicit level, gradients, shadow compare, gather, offsets and
  texel fetch, translated to SPIR-V image operations; the executor of
  `vmlab-hv-agx` grown by sampled images; the harness of the sampling
  modes, programs compiled by Mesa's AGX compiler (GD5) and checked against
  the same program as SPIR-V. `smpf` is decoded since GZ8 (the dEQP corpus
  reaches it). Size M to L.
- **S4 (GZ10d): the textures in a draw, and the seam.** The host form
  uploaded into a Vulkan image per texture, a Vulkan sampler from each
  decoded `Sampler` with its border, bound for the draws of GZ7c; the guest
  program that draws a textured, mipmapped quad and a cube; a texture the
  guest changes shows the change in the next frame (GR5). After GZ7c, S2
  and S3. Size M.

## What this card built

- **The layouts** (`vmlab-hv-devices` `apple/agx/miptree.rs`). `Miptree::new`
  takes the numbers of a descriptor (`Shape`) and gives each level's offset,
  size in pixels and elements, layers, tile and row of tiles, the layer
  stride and the span, by the rules of `ail_initialize_linear`,
  `ail_initialize_gpu_tiled` (the large miptree of page tiles with its
  padded tiles, then the power-of-two tail in square tiles, the stride of a
  block format padded) and `ail_initialize_twiddled`. A mipmapped image has
  every level down to 1 by 1, as `ail_make_miptree` allocates them; a 3D
  image's depth minifies and counts toward the levels. `offset` is the one
  address function of the two non-linear layouts (tiles in raster order,
  Morton order inside). `to_host` and `to_guest` convert every level and
  layer to the packed rows a Vulkan buffer-to-image copy reads, and back,
  leaving the padding as it was. Limits (GR8): 16,384 a side, 98,304
  layers, 256 MiB in guest RAM and on the host, refused before a buffer is
  made.
- **The compressed form of GD6.** The metadata of a compressed image
  (`ail_initialize_compression`): 8 bytes for each 16 by 16 tile of each
  level of at least 16 pixels, interleaved over the smaller side
  (`index_metadata` of `libagx/compression.cl`), layers linear.
  `mark_uncompressed` writes the mode of an uncompressed tile into every
  tile. See F3 for why this is the form.
- **The descriptors** (`apple/agx/texture.rs`). `decode_texture` reads a
  `Texture` through the table of GF11 (GZ7a) into its dimension, channels,
  type, swizzle, sRGB, view levels, address, acceleration buffer and
  `Shape`: a cube's depth counts cubes (six layers each), a linear stride is
  written less 16, a linear array's layer stride less 128 in the extended
  word. The element of every `Channels` value Mesa's format table names,
  block formats with their block. Refused by name (GD8): multisampled and
  sparse images, `Interchange`, the 4:2:2 and PVRTC channels, a
  `Compression` other than 0, a compressed image with no extended word, a
  cube that is not square, a view past the image's levels. `decode_sampler`
  gives the filters, mip filter, wraps, level-of-detail range, anisotropy,
  compare and border; bicubic and GL's clamp, which Mesa does not emit, are
  refused. `decode_border` gives a custom border's four words.
- **GH6** (`apple/agx/etc.rs`). ETC2 RGB8 in its five modes (individual,
  differential, T, H, planar), RGB8A1 with punch-through alpha, RGBA8 with
  its EAC alpha, and EAC R11 and RG11, unsigned and signed, decoded on the
  host CPU to RGBA8 and to 16-bit channels. `decode_host` decodes the host
  form of a whole miptree level by level.
- **The fuzz target** T14 `apple_agx_texture` (`fuzz/fuzz_targets/`, row
  P82 of `docs/reviews/fuzz-coverage.md`). Its body
  `agx::texture_fuzzing::one` reads the input as each descriptor and as
  blocks of each ETC format, lays out the image of a texture, and converts
  it both ways when it spans at most 1 MiB. The tests run it over 3,000
  mutations of a mipmapped cube's descriptor, in the merge bar.

## Proofs

- **A test per layout against a conversion written twice**
  (`apple/agx/texture_tests.rs`). The second conversion walks each level
  the way `ail_tile` does (`layout/tiling.cc`): row by row, the Morton
  offset inside a tile advanced by the carry through the holes of a bit
  mask, not computed from the coordinates. Every element is a distinct
  value. For each shape the test puts the pattern into guest memory with
  `to_guest`, checks that every element is where the second walk puts it,
  inside the span and on no other element, that every byte no element owns
  kept its fill, and that `to_host` gives back the pattern. Shapes: linear
  (one image, arrays with the default and a given layer stride), GPU-tiled
  (mipmapped with all levels, padded large miptrees, a small image, every
  pixel size from 1 to 16 bytes, a cube, 3D with minifying depth, BC1 and
  ASTC 6x6 with the padded stride), twiddled (mipmapped arrays, every pixel
  size, a block format in a cube array, 3D), and compressed.
- **By hand**, from the rules of `layout.c`: the nine level offsets and
  tiles of a mipmapped 256 by 256 GPU-tiled image, the padded tile counts of
  150 by 150 and 200 by 72, the tile of a 40 by 20 image, the levels and
  layer stride of a twiddled 100 by 60 array, the metadata offsets and
  sizes of a compressed 64 by 40 array and a 128 by 16 image, the refusals
  and the limits.
- **The descriptors**: round trips of a cube array, a linear array, a
  compressed image and a mipmapped 3D image; a GPU-tiled and a linear
  descriptor written bit by bit from the genxml; each refusal; the element
  of every `Channels` value against its name; the sampler of Mesa's
  end-of-tile program and one with every mode.
- **GH6 against an independent decoder** (`apple/agx/etc_tests.rs`). 204
  blocks generated by `hv/scripts/agx-oracle/etc_vectors.py`, eight of each
  ETC2 RGB8 mode, twelve of each RGB8A1 mode with the opaque bit at random,
  RGBA8 in each mode, 32 R11 blocks including multiplier 0, and 16 RG11,
  decoded by the `texture2ddecoder` package (`etc_vectors.txt`). Every RGB
  pixel matches exactly (F1 aside); every EAC pixel matches the oracle's 8
  bits, and the 16-bit channel carries the 11 bits in its top. By hand: the
  all-zero block, a differential block at the largest modifier, a
  transparent punch-through block, an R11 block with multiplier 0, and the
  crop of a level that is not a multiple of 4.

On helios, `cargo test -p vmlab-hv-devices --lib apple::agx::` passed 179
tests and failed none, and `cargo check` of `fuzz/` with `--cfg fuzzing`
compiled T14. The card's result gives the command, commit, exit code and
counts of the last `just ci::check`.

## Findings

- **F1. The oracle keeps the colour of a transparent pixel.** In RGB8A1
  with the opaque bit clear, index 2 is transparent. The Khronos format and
  Mesa's decoder make it black, alpha 0; `texture2ddecoder` keeps the
  colour and sets alpha 0. The decoder follows the format, and the test
  compares those pixels with black.
- **F2. A linear stride shares its top two bits with two flags.** The
  genxml's `Stride` is 18 bits from bit 110, over `Page-aligned layers`
  (126) and `Extended` (127), which a linear array sets. The reader takes
  the 16 bits below the flags, which hold every stride up to 1 MiB, and
  refuses a linear texture with page-aligned layers.
- **F3. The compressed form.** The layout of a compressed tile is not in
  any source. What is: Mesa's decompression kernel reads each tile through a
  compressed descriptor, writes its texels through an uncompressed one at
  the same address, in the image's non-linear layout, and marks the tile
  with the uncompressed mode (`compression.cl`), after which the GPU reads
  the image as compressed again. So a compressed image whose every tile is
  marked uncompressed holds plain texels in its layout, which is the form
  the model writes (GD6) and reads. A fresh buffer's metadata is zero, and
  the model reads that image as plain too: no guest CPU reads a compressed
  image (GF16), so the only writer is the model.
- **F4. The descriptor carries no level count.** `Unk mipmapped` is the
  resource's having levels (`agx_pipe.c`), and Mesa allocates every level
  of a mipmapped image (`ail_make_miptree`), so the count is the log of the
  largest side plus one, the depth included for 3D.
- **F5. A twiddled image's layers are always at pages**
  (`ail_initialize_twiddled`), whatever the descriptor's flag says. A
  GPU-tiled one follows the flag.

## What this card did not show

- Nothing is sampled or drawn, and no host image is made: S3 and S4.
- No guest write is tracked: S2.
- ASTC is decoded nowhere. GZ1 measured the BC and ETC2 families only;
  whether the host drivers have ASTC is for S4 to measure, and a host
  without it needs a CPU decoder like GH6's.
- The layouts are checked against Mesa's rules as read, not against a
  running Mesa's images: S4's seam is the first that will.

## S4 (GZ10d): the textures in a draw and the seam (card 1772)

Measured on helios on 2026-12-08 at the commits of the branch `card-1772`.
The raw output is in `measure/gz10d/logs/`. Codes `F6` to `F10` are new
and belong to this section. Mesa at `mesa-26.3.1` was read for facts (D3),
and nothing was copied. No Apple file is in the repo or in CI (C2).

### What the card built

- **The textures and samplers of a draw** (`apple/agx/draw.rs`). Each
  shader's `Texture` words give the class of each slot to the translation
  (from the descriptor's `Type`); each texture the translation says the
  program samples is decoded (`decode_texture`) with its miptree, and each
  sampler is read from the shader's `Sampler` words, 8 bytes apart, or 24
  with its border behind it when the shader word's `Sampler states` is
  extended (F8). The vertex shader takes textures the same way.
- **The host values** (`apple/agx/sampling.rs`, pure). The host format of
  each `Channels` and `Type`, sRGB included, the packed 32-bit channels,
  `R5G6B5` and `R4G4B4A4` low bits first; ETC2 and EAC decoded by GH6 to
  RGBA8 and 16-bit channels; BC and ASTC as the host's block formats where
  the device samples them. The image of each dimension (a 1D descriptor as
  a 2D image of one row, a cube `CUBE_COMPATIBLE`, 3D with its minified
  depth), every level and layer, the view of the descriptor's levels and
  swizzle; the copy of each level from the host form. The sampler: filters,
  mip filter (none is the base level only), wraps, level-of-detail range,
  anisotropy, and the border: the fixed colours, float or integer by the
  texture's class, and a custom border unpacked from the format's channels
  as Mesa packs it (`agx_pack_border`) into the host's custom border
  colour. Refused by name (GD8): a depth comparison and the depth image it
  reads (GZ9b draws depth), unnormalised coordinates, the `XR` type, the
  16-bit channels with a one-bit alpha, the emulated R32G32B32, a custom
  border on a shader of more than one texture or under a swizzle, a texture
  whose dimension or class is not the program's.
- **The upload and the binding** (`apple/agx/vulkan.rs`). Each distinct
  texture of a job's draws once: its host form from the cache of GZ10b, or
  converted from guest RAM; one buffer of them; an image per texture filled
  by a copy per level before the render pass, with a barrier to the vertex
  and fragment stages; a sampler per sampler; each shader's set of the draw
  pipeline (GZ7c) has its sampled images at `1 + ts` and samplers at
  `128 + ss` beside its uniform buffer. The device enables
  `samplerAnisotropy`, `samplerMirrorClampToEdge`, `imageCubeArray` and
  `VK_EXT_custom_border_color` where it has them, and a sampler that needs
  a missing one is refused by name. At most 1 GiB of textures a job (GR8).
- **The cache in the machine** (GZ10b's open item). Each renderer keeps a
  `TextureCache`, keyed by the descriptor and the context's table base,
  with the guest physical ranges of each texture computed through the UAT
  page by page. The machine gives it the bus's `page_watch` once the bus
  exists (`vmlab-hv-vmm` `apple.rs`). The power domain going off clears it
  (`Renderer::reset`, a new default method of the shared trait). A drop by
  a guest write is logged.
- **The guest program** `hv/scripts/asahi-mesa/gz10-tex.c` (ours), built by
  `asahi-mesa.sh`. On a linear RGBA8 buffer of 128 by 64 it draws two
  frames of nine quads: a mipmapped 64 by 64 RGBA8 texture whose level 0 is
  a pattern and whose other levels are one colour each, at levels 0, 2 and
  4 (the implicit level of `gl_FragCoord` times 1/64, 1/16 and 1/4, nearest
  filters), and a 16 by 16 cube map whose six faces are one colour each, in
  the direction of each face. Both textures are GPU-tiled. Between the
  frames it changes a 16 by 16 square of level 0 and one face with
  `glTexSubImage2D`. It checks 34 points a frame.
- **The seam test**
  `a_gl_textured_quad_and_cube_on_mesa_asahi_are_drawn_and_a_changed_texture_shows_next_frame`
  (`vmlab-hv-tests` `s1_apple.rs`), the recipe `just asahi-gz10d`, and
  `measure/gz10d/seam.sh`.

### Proofs

- **Seam.** On RADV `renderD129` under C2 (`flock win3d-gpu-AMD1.lock`,
  `timeout 1800`, RADV's ICD alone), guest RAM imported as a udmabuf, the
  assets built from their pins in `/home/vmlab/src/stc/b1772/assets`:
  `frame 1: 0 of 34 points are wrong`, `frame 2: 0 of 34 points are
  wrong`, `gz10-tex exit 0`, the test passed (1 passed, 0 failed). Level 0
  is the texel under each pixel, levels 2 and 4 their colours, each face
  its colour; in frame 2 the changed square and face show the change and
  the rest is as before. vmlab-hv logged `the guest wrote the pages of 2
  cached texture(s): converted again (2 kept, 4 conversions, 0 hits so
  far)`, which the test asserts: frame 2 was converted again because the
  guest CPU's tiling store hit the armed pages (GR5), not because the
  descriptor moved.
- **Unit tests** (`apple/agx/sampling_tests.rs`): the host format of each
  kind of descriptor and each refusal; the image, view and copies of a
  mipmapped 2D texture, a cube, an array, a mipmapped 3D texture and a 1D
  one; the copies of an ETC texture from its decoded pixels; the dimension,
  class and depth refusals; the custom border of each channel kind; the
  host sampler's filters, wraps, levels, anisotropy and borders, the
  integer case, the custom border's pairing, and the refusals.
  `cargo test -p vmlab-hv-devices --lib apple::agx::` on helios: 219
  passed, 0 failed.

### Findings

- **F6. Level 0 alone, copied by a kernel.** The first seam run drew level
  0 as transparent black and every other level right. Mesa's state tracker
  allocates only level 0 when the minification filter is still GL's
  default at the first `glTexImage2D` (`allocate_full_mipmap`), then
  allocates the full texture at the next level and copies level 0 into it
  with a compute kernel, which the translation refused (`no instruction of
  the table matches 6800`, a channel error on the compute pipe). The
  program now sets the mipmap filter first. The kernel is GZ14's to take.
- **F7. Compression is off in the seam.** Mesa compresses a renderable
  texture of at least 16 by 16 (`agx_compression_allowed`) and uploads into
  it by a staging blit that writes an image from a compute kernel
  (`agx_transfer_map`), which is GZ16. The program sets
  `ASAHI_MESA_DEBUG=nocompress`. With GZ16 the seam can draw compressed
  textures.
- **F8. Samplers are 8 or 24 bytes apart.** With a custom border on any
  sampler of a stage, Mesa writes every sampler of that stage with its
  border behind it and says so in the shader word's `Sampler states` (`8
  extended`, `16 extended`). Sampler 0 of the GL driver is the fetch
  sampler, so the API's samplers start at slot 1.
- **F9. GLES 2 samples cubes seamful.** The state tracker sets
  `seamless_cube_map` only for GLES 3 and for GL's switch, so a GLES 2
  context writes `Seamful cube maps`. The host samples every cube
  seamless; the two differ only where a linear filter crosses a face edge.
- **F10. `gl_FragCoord` needs no varying.** The x and y of the position are
  the translation's `FragCoord`, read from no coefficient register, so the
  seam's coordinates do not need GZ9b's link of varyings, which the
  renderer still refuses.

### What this card did not show

- A cube as geometry with textured faces needs texture coordinates in
  varyings, which the renderer refuses until GZ9b links them. The seam
  draws a cube map instead; a textured cube mesh belongs in a seam after
  GZ9b.
- Linear filtering and linear mipmapping, anisotropy, borders, arrays, 3D,
  ETC, BC and ASTC, and textures in a vertex shader are built and unit
  tested but drawn by no guest program. Whether RADV samples ASTC was not
  measured; the device check refuses a format it does not sample.
- F1 of GZ10c (`textureLod` at level 0) is not measured: the seam samples
  only at the implicit level.
- No host render test samples a texture: the corpus programs of GZ10c read
  a varying, and helios has no software Vulkan (GZ5).

## The textured cube mesh (card 1799, with GZ9c)

Measured on helios on 2026-12-08 at `23ed8b61e` of the branch `card-1799`
(`measure/gz9c/logs/gz10-seam.log`). GZ10d left a cube as geometry for a
seam after GZ9b, because its texture coordinates are a varying.

- `gz10-tex` draws a third frame: a cube of side 1 rotated by 35 degrees
  about y and 25 about x, 24 vertices of a clip-space position and texture
  coordinates, 36 16-bit indices drawn by one `glDrawElements`, back faces
  culled, each face the whole of a 16 by 16 GPU-tiled texture of 4 by 4
  blocks of one colour, nearest filters, through
  `texture2D(tex, v_uv)`. The program projects the same cube, and checks
  every pixel at least a pixel from a face's edges and from a block's edges
  against its block, or the clear colour.
- On RADV `renderD129` under C2: `frame 3: 0 of 5938 points of the cube mesh
  are wrong`, frames 1 and 2 as before, the seam test passed (1 passed, 0
  failed). The renderer needed no change: GZ9b's link of the varyings
  carries the texture coordinates.


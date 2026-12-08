---
slug: phase-asahi-gz26
kind: verification
created: 2026-12-08
card: 1818
---

# GZ26 of phase asahi GS3: the render pass of the Vulkan driver, first part

The verification report of the first part of row GZ26 of `GS1-GPU.md`
(section "GS3: the Vulkan driver of Mesa", part GP-l). The codes are those
of `GS1-GPU.md`. Codes `F1` to `F5` are new and belong to this report.
Mesa at `mesa-26.3.1` was read for facts under D3 (`asahi/layout`,
`asahi/lib/agx_tilebuffer.c`, `asahi/libagx/compression.cl` and
`texture.cl`, `asahi/vulkan/hk_cmd_draw.c`, `hk_cmd_buffer.c` and
`hk_image_view.c`). Nothing of it was copied. No Apple file is in the repo
or in CI (C2).

The card is larger than one run. This part builds the attachments of the
Vulkan driver in guest memory, which every render pass of the driver
stores and the next control stream of the same render pass loads (GR22),
and the card's first proof: a test per attachment format of store then
load, exact. The host side of layers and samples, the seam and the two
dEQP baselines are not built. The split is at the end.

## What this part built

- **Every renderable format** (`target.rs`, `Format`). A render target's
  format is now the PBE's channels and type, sRGB, and whether its first
  three components are stored B, G, R. The renderable formats are the
  entries of Mesa's `ail_pixel_format` that name a renderable format: 56
  of them, in place of the 11 of GZ5. Each has the renderable format of
  the ISA that the tilebuffer holds, which gives its alignment and its
  bytes in a sample (F1). The host colour attachment of each is in
  `vulkan.rs` (`host_format`), with the texels' bytes of the guest's. Five
  have none and are refused by name: the packed 16-bit formats with alpha
  (`R4G4B4A4`, `R5G5B5A1`, in both orders), whose host formats are not
  core Vulkan 1.0, and the shared exponent `R9G9B9E5`, which no host
  renders to.
- **The tilebuffer layout of Mesa** (`tile_layout`, `tile_offsets`). The
  layout of `agx_build_tilebuffer_layout`, for both drivers: targets in
  the order of their indices, sorted stably by descending alignment, each
  of the renderable format's bytes (times its components where the
  renderable format holds one), and a target spilled when it would end
  past 64 bytes a sample or make a tile of 16 by 16 pixels at the job's
  samples larger than 32,767 bytes. The targets after a spilled one are
  still placed. Eight attachments fit where their bytes do. A spilled
  target is refused by name: the fragment program writes it as an image
  (GF40), which the renderer does not draw yet.
- **The view of an attachment** (`View`). The PBE of the driver's
  end-of-tile store (`pack_pbe`, `HK_DESC_USAGE_BG_EOT`) names the image's
  level 0 size, the rendered level and the image's levels, the view's
  layers from its first layer, two or four samples on the multisampled
  dimensions, page-aligned layers, and for a compressed image the
  metadata in the extended word (`Acceleration buffer`). `decode_pbe`
  reads all of it, and the layout is GZ10's `Miptree` with one element
  for all the samples of a pixel (F2). Refused by name: a sparse
  attachment (GZ27), a compressed one with no acceleration buffer or not
  GPU-tiled, levels that the mipmapped flag does not match, a level past
  the image's, layers on a dimension of one layer, a linear layered
  target, and the twiddled layout as before.
- **Store and load of every form** (`Target::store`, `Target::load`).
  The packed form on the host is, for each layer of the view, the rows of
  the rendered level, each pixel its samples side by side. A store moves
  the bytes of each element and leaves the padding and every other level
  as they were.
- **Compressed attachments** (`load_meta`, `mark_meta`). This removes R1
  of `GZ23-REPORT.md` for one level and one layer: the renderer now loads
  and writes back a compressed colour attachment. The metadata has 8 bytes
  for each 16 by 16 tile of the image in samples (F2). After the store,
  the renderer marks the tiles of the rendered level, every layer of the
  view, uncompressed. The other levels keep their metadata. At the load,
  a tile marked uncompressed, or zero, holds its texels plainly. A tile
  whose every subtile is solid is filled with its colour, which is at the
  start of the tile, eight copies of it, as `libagx_fast_clear` writes it
  (F3). A tile in another mode, or a solid tile whose copies differ, is
  refused by name.
- **What the renderer refuses** (`Target::drawable`). A layered or
  multisampled attachment is refused by name (GZ26b): its memory form is
  complete, but the host image of its layers or samples, and the upload
  of a multisampled image, are not built.

## Proofs

- **A test per attachment format of store then load, exact.**
  `every_attachment_format_is_loaded_exactly_as_it_was_stored`
  (`target_tests.rs`). For each of the 56 formats and each of nine forms
  (linear; GPU-tiled; level 2 of 7; 3 page-aligned layers; 2 samples; 4
  samples and 2 layers; compressed; compressed at level 1 of 6 with 2
  layers; compressed at 4 samples), the end-of-tile descriptor that the
  driver writes decodes to the target, and the load gives back every byte
  of every sample of every layer that the store wrote, over guest memory
  of random bytes. Storing the old contents back restores guest memory
  exactly, so the store writes nothing outside its texels. For a
  compressed target the marked metadata loads with no change. 504 cases.
- **Seven more tests** in `target_tests.rs`: the samples of a pixel side
  by side in the page tile of the whole pixel; a layer one layer stride
  after the last, and a level stored without touching level 0; the
  metadata of the rendered level marked and the other level's left alone,
  a solid tile filled and the two refusals; a solid tile of four samples
  covering 8 by 8 pixels; Mesa's tilebuffer layout for mixed formats,
  eight attachments, four samples and a spill; the refusals of
  `drawable` and the five formats with no host attachment; the
  descriptor's refusals.
- `cargo test -p vmlab-hv-devices --lib apple::agx` on helios: 256
  passed, 0 failed, with the two changed expectations of `render_tests.rs`
  (F1 and the new channels of the refusal test).

## Findings

- **F1. GZ6's tilebuffer order was wrong for more than one target.**
  `tile_offsets` sorted by the pixel's bytes. Mesa sorts by the block size
  of the renderable format of the ISA, which is 1 for every 8-bit format
  but sRGB (`U8NORM`, `S8NORM`, `I8`). So an `RGBA8` target and an `R32`
  target were in the opposite order from Mesa's when the `RGBA8` one has
  the lower index. Fixed. The expectation of
  `the_tile_offsets_of_several_targets_are_mesas` changed with it.
- **F2. A multisampled pixel is one element.** Its samples are side by
  side, and the tile is the page tile of the whole pixel
  (`ail_get_block_size_B`, `libagx_image_texel_address`). The metadata of
  a compressed image counts samples: a 4-sample pixel is 2 by 2 of them and
  a 2-sample pixel 1 by 2 (`ail_effective_width_sa`).
- **F3. The solid mode of a compressed tile.** The fast clear of the
  driver (`libagx_fast_clear`) marks a tile solid and writes its colour
  eight times at the start of the tile, addressed as the image's layout
  addresses the tile's first pixel. This is the only compressed mode
  whose meaning Mesa states. The model decodes it and no other.
- **F4. The end-of-tile store of the Vulkan driver names no sRGB.**
  `pack_pbe` writes the end-of-tile descriptor in the linear format
  (`util_format_linear`), because the tilebuffer already holds sRGB
  values. The GL driver sets the sRGB bit. So from the Vulkan driver's
  PBE alone an sRGB attachment looks like `UNORM`. The model gives it an
  `UNORM` host attachment, which stores the shader's linear value without
  the conversion, and places it in the tilebuffer at an alignment of 1
  where Mesa uses 4. The format the fragment program's `st_tile` names
  (`SRGBA8`) is where the model can learn it. Not built here (GZ26b).
- **F5. A target that the end-of-tile program does not store still takes
  its place in the tilebuffer.** An attachment with `storeOp` not `STORE`
  has no PBE in the end-of-tile words, but Mesa lays out the tilebuffer
  over every attachment of the render pass. The model lays out only the
  targets it sees, so the offsets of the others can differ from Mesa's.
  The background program's texture and clear words, and the fragment
  program's `st_tile` formats, name the missing ones. Not built here
  (GZ26b).

## What this part did not do, and the split

The rest of the row, proposed as two cards:

- **GZ26b. Layers, samples and the attachments the PBE does not name.**
  A host image of the view's layers and the layer output of the vertex
  program (GH14); a multisampled host image, its upload and read-back
  sample by sample through a shader (Vulkan copies no buffer into a
  multisampled image), and the background program's load of a
  multisampled or layered target; the tilebuffer layout at the job's
  samples (`tile_layout` takes them); the formats of F4 and F5 from the
  programs' `st_tile` and the background words; spilled attachments as
  image writes in a fragment program (GF40, GZ16's `imgw`); the local
  read of GH3 on eight attachments; sample locations by GH16 or refused by
  name (GX18); ASTC refused by name (GH15: no group of GZ28 names it).
  Proof: harness tests for each, and `gs3-vk` rendering to eight
  attachments and to a layered image, read back.
- **GZ26c. The seam and the baselines.** `gs3-vk` suspends and resumes a
  multisampled render pass, read back, on `renderD129` under C2, and the
  baselines of `dEQP-VK.renderpass.suballocation.simple.*` (9) and
  `dEQP-VK.multiview.masks.*` (8), recorded as GZ23's is. These need GZ26b
  and R2 of `GZ23-REPORT.md` (a kernel that samples a texture, the rest of
  GZ16), since every case reads its result back through the copy kernel.

## Commands

```sh
# on helios, in the checkout of the branch
cd hv
cargo test -q -p vmlab-hv-devices --lib apple::agx::target_tests
cargo test -q -p vmlab-hv-devices --lib apple::agx
```

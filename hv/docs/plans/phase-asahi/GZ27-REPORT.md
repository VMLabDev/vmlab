---
slug: phase-asahi-gz27
kind: verification
created: 2026-12-08
card: 1819
---

# GZ27 of phase asahi GS3: sparse images, the model's reader

The report of the first part of row GZ27 of `GS1-GPU.md` (section "GS3:
the Vulkan driver of Mesa", part GP-m, decision GD20), built by card #1819.
The row is larger than one run. This card built the reader of the sparse
page table, the conversion of a sparse texture through it and the
residency codes as a value. The sparse forms of the translator, the seam
and the baselines are left to two more cards (the split below). Mesa's
sources were read for facts (D3) at 26.1.0 on helios, where the facts of
GD20 are those of the pin `mesa-26.3.1`. Nothing of Mesa is in the repo.
No Apple file is in the repo or in CI (C2).

## What #1819 built

- **The descriptor.** `texture::decode_texture` takes `Mode` 3 (sparse)
  and marks the texture `sparse`: its address names the entry of the view's
  first layer in a sparse page table, not the image (`hk_image_view.c`).
  The modes 1 and 2, which no driver writes, stay refused by name. A kernel
  that loads a sparse image as a storage image is refused by name
  (`image.rs`).
- **The reader** (`sparse.rs`). `Table::new` gives the table of an image
  from its miptree: the pages of a layer, and the folios of 2,048 bytes
  that map 256 pages each, a layer taking whole folios
  (`ail_initialize_sparse_table`). The entry of page `p` of layer `z` is at
  word `((z * folios + p / 256) * 512) + p % 256`
  (`ail_page_to_sparse_index_el`). `Pages::read` decodes each `Sparse
  block` (an enable bit and the address of one 16K page). Refused by name
  (GD8, GR8): a linear image, an array whose layers are not whole pages, a
  table past `MAX_TABLE_BYTES` (1,024 folios) before it is read, a short
  table, and an entry with bits that no field has.
- **The conversion** (`vulkan.rs`, `sparse_texture`). The table is read at
  the descriptor's address, then each enabled page at its own address
  (`Pages::assemble`), and a page that is not enabled is zero, which is
  strict non-resident reads. The guest ranges of the cached image are the
  table's and the enabled pages', so a bind, which writes the table,
  converts the texture again (GU2). A table that changes between the read
  and the arm gives other ranges at the next lookup, which converts again.
- **The residency** (`Pages::residency`): one code for each tile of each
  level and layer, 0 resident and 1 not, the hardware's code in bit 0
  (`agx_nir_lower_texture.c`). For a GPU-tiled image before its mip tail a
  tile is one page, so the codes follow the binds exactly. Nothing binds
  them to a shader yet (GZ27b).
- **The fuzz target.** T14 (`apple_agx_texture`) compiles `sparse.rs` and
  runs every decoded texture's layout through `Table::new`, `Pages::read`
  of the input, and a table of Mesa's form whose enable bits are the
  input's through `assemble` and `residency`
  (`docs/reviews/fuzz-coverage.md`).

## Proof

`cargo test -p vmlab-hv-devices --lib apple::agx::` on helios: 256 passed,
0 failed, among them the eight tests of `sparse_tests.rs`. The test of the
row's proof is
`half_a_sparse_image_bound_reads_zero_and_not_resident_in_the_rest`: a
256 by 256 image with its first eight pages bound as two 64K blocks of
Vulkan (eight entries, as `hk_flush_bind` writes them) reads the bound
bytes from their memory and zero for the rest, with the top half resident
and the bottom half not; the rest bound gives every byte and every tile
resident; an unbind gives zero again.

## What is left, and the proposed split

- **GZ27b. The sparse forms in the translator and the renderer.** The
  `sparse` flag of `smpf`, `smpi` and the image load writes a residency
  code in the register after the four components (`agx_expand_tex_to`
  with no mask). The translator needs a binding for the residency codes of
  `Pages::residency` and the lookup of the tile that the sample's level and
  coordinate fall in; the renderer uploads the codes beside the host image.
  The write-back of a sparse attachment page by page belongs here too. The
  harness of GZ23 can carry its E check with a corpus program that uses
  `sparseTextureARB`-style residency.
- **GZ27c. The seam and the baselines.** `gs3-vk sparse` (bind half the
  blocks of a sparse 2D image, sample with the residency result, bind the
  rest, sample again, and write a sparse buffer in a compute shader) on
  `renderD129` under C2, and the dEQP baselines of
  `sparse_resources.image_sparse_residency.2d.*` (189) and `buffer.ssbo.*`
  (69). By GZ23's baseline, every case that reads its result back with the
  copy kernel fails on R1 and R2 until GZ26 and the rest of GZ16 land.
  Sparse binding of a buffer needs no model code beyond GP-a step 5 (GD20),
  and this seam is where that is shown.

## GZ27b: the sparse forms (card #1839)

- **The translator** (`vmlab-hv-agx`, `translate/residency.rs`,
  `sample.rs`). `smpf` and `smpi` with `sparse` take a mask of `xyzw` and
  write the residency code in the register element after the four
  components, 0 resident and 1 not. The code comes from a **residency
  block** of 1,024 words for each texture slot sampled in the sparse form,
  placed in the uniform buffer after the uniform registers
  (`Interface::residency`): a header with the view's levels and layers and,
  for each level, its first code, its tiles, its tile and its size in
  texels, then the codes one bit each. GD20 named a small host image; an
  image cannot carry each level's tile size, which the lookup needs, and
  the uniform buffer needs no descriptor of its own. The lookup takes the
  level nearest the sample's level of detail (the explicit level, or the
  one its gradients give at level 0's size with the bias and the minimum,
  level 0 for a gather), the texel that holds the coordinate and the layer,
  each clamped to the view. It does not follow the sampler's filter, bias
  or level clamp. Refused by name: the sparse form on a cube, a 3D or
  multisampled image, a computed texture, a comparison, a mask other than
  `xyzw`, and more than eight sparse slots (GR8). A load of a written image
  in the sparse form stays refused (`image.rs`).
- **The renderer** (`draw.rs`, `append_residency`). Each block is the
  sparse page table read at plan time, `Pages::residency`, and
  `Residency::block` for the view's levels; a texture that is not sparse
  gets a zero block, every code resident. Kernels sample no texture yet, so
  only draws take blocks.
- **The write-back page by page** (`uat.rs`, `UserVm::write_bound`). Each
  page of an attachment is written through its own translation, and a page
  that no table maps is dropped (GD20). Mesa binds an unbound range to
  scratch pages, so the drop matters for a guest that leaves it unmapped.
- **The corpus and the E check.** `SHADERS=vk-sparse
  hv/scripts/agx-vk-oracle.sh` made `tests/corpus/vk_sparse.jsonl` from
  `agx-oracle/vk-sparse/sparse.frag` (`sparseTextureLodARB` and
  `sparseTexelFetchARB`, `shaderResourceResidency` on). The driver's border
  emulation mixes the twin's code as it mixes a component.
  `the_sparse_forms_give_the_residency_of_the_tile_they_read` in
  `tests/vk_sample.rs` checks D, T, V and E: 24 points over the three sets
  of GZ23, with a sparse and a non-sparse block, 6 codes not resident.

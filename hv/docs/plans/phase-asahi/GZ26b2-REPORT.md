---
slug: phase-asahi-gz26b2
kind: verification
created: 2026-12-09
card: 1856
---

# GZ26b2 of phase asahi GS3: layers and samples on the host, first part

The verification report of the first part of GZ26b2, which
`GZ26b-REPORT.md` proposed. The codes `F1` to `F3` of that report are cited
as GZ26b F1 to F3. Codes `F1` and `F2` here are new and belong to this
report. No Apple file is in the repo or in CI (C2).

GZ26b2 is larger than one run. This part builds GZ26b F3, reviewer note F1
of #1845 and the host check of eight colour attachments with the local
read. The layered and multisampled host images and the `gs3-vk` proof are
not built. The split is at the end.

## What this part built

- **Reviewer note F1 of #1845** (`background::tile_stores`). The preamble
  runs once and the main program once per tile, and the main program does
  not start with the preamble's registers. Each part now has its own map
  of the constants in its registers. A main-program `imgwblk` whose offset
  register only the preamble set is refused by name ("set only in the
  preamble").
- **GZ26b F3: a clear or load of an attachment that is not stored**
  (`background::background`, `Background::discarded`). Each `st_tile` of
  the background program at an offset that the job's tile map does not
  name is given a render target number that no target of the job has. The
  host gives that number no attachment (a null view and an `UNDEFINED`
  format, or a location past the attachments), so the write is discarded.
  A load of such an attachment samples a 1 by 1 image of no contents of
  the class of the discarded writes. When all eight numbers are stored
  targets, the write is refused by name.
- **The host check of eight colour attachments with the local read**
  (`vulkan::host_attachments`, GH14). The device's `maxColorAttachments`
  and its input attachments of one shader (the smaller of
  `maxPerStageDescriptorInputAttachments` and
  `maxDescriptorSetInputAttachments`) are read at open. A job whose
  attachments by render target number pass the first, or a draw whose
  fragment shader reads the tile of more attachments than the second, is
  refused by name before anything is recorded.

## Proofs

- `tilebuffer_tests.rs`:
  `a_main_program_store_of_an_offset_the_preamble_set_is_refused` (F1 of
  #1845) and
  `eight_attachments_with_the_local_read_of_all_eight_fit_the_host_check`
  (GH14).
- `render_tests.rs`:
  `a_clear_or_load_of_an_attachment_that_is_not_stored_is_discarded`
  (GZ26b F3), with Mesa's clear and load programs of the corpus, a stored
  render target 1 at offset 8 and an unstored attachment at offset 0.
- `fuzzing.rs`: the invariant of the background program now takes a
  discarded output.
- `cargo test -q -p vmlab-hv-devices --lib apple::agx` on helios: 292
  passed, 0 failed.

## Findings

- **F1. The layer output of the vertex program needs Mesa's UVS layout of
  the layer.** `draw.rs` refuses an `Output Select` of a render target or
  a viewport. To translate the layer output (GH14), the model needs the
  UVS index and component of the layer and of the viewport index in
  Mesa's `agx_uvs.h` (`enum uvs_group`). This run could not read that file
  (the Mesa sites refused the fetch), so the vertex half is not built.
- **F2. The multisampled host image needs its own pipelines.** Every
  pipeline of the renderer is made with one sample
  (`rasterization_samples(TYPE_1)`), and the upload and read-back are
  buffer copies, which Vulkan does not allow for a multisampled image. The
  multisampled path needs the sample count in each pipeline key, an upload
  by a fragment shader that writes each sample from a storage buffer, and a
  read-back by a shader that fetches each sample into one.

## What this part did not do, and the split

- **GZ26b2b. Layers on the host.** A host image of the view's layers, an
  attachment view of type 2D array and `layerCount` in the rendering, the
  upload and read-back of every layer (the packed form already holds the
  layers one after the other, `Target::packed_size`), the background
  program drawn once per layer with `shaderOutputLayer`, and the layer
  output of the vertex program (F1). Proof: a harness test and `gs3-vk`
  rendering to a layered image, read back.
- **GZ26b2c. Samples on the host.** F2, with the background program's
  load of a multisampled target. Proof: a harness test and `gs3-vk`
  rendering to a multisampled image, read back sample by sample.
- **The `gs3-vk` proof of eight attachments** goes with GZ26b2b, which
  adds the program's second mode.

## Commands

```sh
# on helios, in the checkout of the branch
cd hv
cargo test -q -p vmlab-hv-devices --lib apple::agx::tilebuffer_tests
cargo test -q -p vmlab-hv-devices --lib apple::agx::render_tests::a_clear_or_load
cargo test -q -p vmlab-hv-devices --lib apple::agx
```

## GZ32r: a compressed texture in a fragment shader's read-write load (B2 of GZ32n, card #2191)

Codes `R1` to `R6` are new and belong to this section. Its source is B2 of
GZ32n. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock. Mesa's
sources and dEQP's (the copies in the deqp and Mesa assets on helios)
were read for facts under D3, nothing copied.

- **R1. What the case loads.** The fragment shader of each draw of
  `pipeline.monolithic.multisample.misc.multi_subpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r32g32b32a32_uint_d16_unorm.random_52`
  is dEQP's own (`initMultipassPrograms` of
  `vktPipelineMultisampledRenderToSingleSampledTests.cpp`, the variant
  with no `VK_EXT_multisampled_render_to_single_sampled`), and it reads
  no image. The load is Mesa's: colour attachment 1 (`r8g8b8a8_unorm`, 2
  samples) is a spilled render target, and the blending of Mesa's epilog
  loads it with `smpi ... rw, 2d_ms_array` through the texture
  descriptor at `u0+0x30`, beside its PBE at `u0+0x48`. Mesa's Vulkan
  driver writes the two descriptors differently (`hk_image_view.c`):
  the texture (`pack_texture`, usage EMRT) is the multisampled image,
  GPU-tiled and compressed when the image is; the PBE (`pack_pbe`) of a
  multisampled image is the buffer form, a linear 2D image 16,384 texels
  wide of one sample, never compressed, which the store addresses by its
  own arithmetic.
- **R2. The fix of B2.** `WrittenImage::loaded` (`image.rs`) takes a
  texture with an acceleration buffer: the image in the layout of one that
  is not compressed, and the metadata as a `Compressed`.
  `draw::storage_images` gives the compressed images it loads beside the
  images, and `draw::build` decompresses each in guest memory before the
  draw (`compute::decompress`, GZ28b), as a kernel's load of one is. The
  fragment job's plan is made when the job runs, after the jobs before it
  wrote guest memory, and the texels mean what they meant (N2 of GZ28j),
  so a render target's load or a cached sampled texture sees the same
  values. `WrittenImage::from_texture` still refuses a compressed texture,
  by a clearer name; its other callers (a kernel, which strips the
  metadata itself, and `computed_loads`, which drops the image) are
  unchanged.
- **R3. The cause behind it.** With R2 alone (code at `a9f10326e`) the
  case stopped at GZ31f's first line again: "smpi: an image of 1
  sample(s) reached with a dimension that is multisampled".
  `draw::spilled_images` gives the texture slot beside a spilled target's
  PBE the PBE's image (GZ26b3), and the translation takes the first image
  of a slot. For a multisampled target that image is R1's buffer form, of
  one sample. `draw::with_loaded` now lets a loaded image of more than one
  sample, the texture's, replace the spilled image of its slot; the PBE's
  own slot keeps its image for the store. A loaded image of one sample
  changes nothing, as before.
- **R4. Tests.**
  `image_compressed_tests::a_loaded_compressed_texture_is_read_after_it_is_decompressed`
  takes a compressed texture of 4 samples: `from_texture` refuses it, and
  `loaded` gives the image of the texture without its metadata and the
  metadata's address; decompressing a solid tile and a plain one gives the
  texels `Miptree::resolve_compression` reads and marks every tile plain.
  `spill_tests::a_fragment_shaders_preamble_loads_storage_images_in_the_memory_form_by_address`
  now also loads a compressed descriptor and gets the same slots and one
  `Compressed` back.
  `spill_tests::a_multisampled_loaded_image_replaces_the_spilled_image_of_its_slot`
  checks R3 with the buffer form and a texture of 2 samples and of 1.
- **R5. The reruns.** On helios on 2026-12-13, in `/home/vmlab/src/stc/b2191`
  (the assets copied from `gpu-assets`), on lavapipe in its container
  (`vulkan-swrast` and `mesa` 1:26.3.1-3, `vulkan-icd-loader`
  1.4.363.0-1, LLVM 23.1.5), the case alone (`GZ28_BATCH=1`). Every run
  gave a result, no line was cut and no start ended.

| Code | First line of vmlab-hv | Result |
|---|---|---|
| GZ32n (`52a0474b4`) | the loaded image of slot N: a loaded image: compressed | Fail |
| R2 (`a9f10326e`) | smpi: an image of 1 sample(s) reached with a dimension that is multisampled | Fail, colour attachments 1, 2 and 3 |
| R2 and R3 (`68342bbd9`) | (no line of vmlab-hv) | Fail, colour attachment 1 |

  The lines are in `measure/gz32r/b2-<commit>.txt.gz` (the `@H` lines at
  INFO and DEBUG left out; the last run had the `draw` module at DEBUG).
  Every draw of the last run translated, and its 2D-tiled, 2-sample,
  compressed spilled target was decompressed and loaded through its
  texture.
- **R6. Open, for the leader to card.** The case still fails, with no
  line of vmlab-hv: "Incorrect multisampled rendering for color
  attachment 1", the multisampled spilled target. Attachments 2 and 3,
  which failed with it while the render was refused, pass. Whether the
  store of the buffer form (Mesa's arithmetic over the sideband of
  `pack_pbe`: `aligned_width_msaa_sw`, `sample_count_log2_sw`, the tile
  sizes) and the load through the texture's layout (`Miptree` of 2
  samples) reach the same bytes, or the resolve reads them otherwise, was
  not looked into. A run with `GZ28_PRINT=1` for the differing texels, and
  the case on RADV (B7 of GZ32n), are the next steps.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` and the case name, with its `dEQP-VK.` prefix, in
`<work folder>/names.txt`:

```
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_NAMES=<work folder>/names.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic
```

`GZ28_LOG=info,vmlab_hv_devices::apple::agx::draw=debug` adds the
descriptor tables and the programs of the draws.

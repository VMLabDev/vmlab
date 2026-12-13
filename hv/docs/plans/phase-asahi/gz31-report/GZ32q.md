## GZ32q: a layered render with a depth or stencil buffer (B3 of GZ32n, Q4 of GZ32o, F3 of GZ26b2b, card #2190)

Codes `L1` to `L4` belong to this section. No Apple file is in the repo or
in CI (C2). Mesa (`hk_cmd_draw.c`, `hk_queue.c`) and the Asahi kernel
(`queue/render.rs`, linux-asahi-7.3.4-2) were read for facts only (D3).
Nothing of them is copied. Everything ran on lavapipe in the container
(MD15). The host GPU was not used.

**The 7 cases pass on lavapipe.** Before, each was refused with "a render of
N layers with a depth or stencil buffer, which the renderer does not draw
yet (GZ26b2b)". The new run gives:

| Case | Before (GZ32n, GZ32o) | Now |
| --- | --- | --- |
| `api.image_clearing.core.clear_depth_stencil_attachment.multiple_layers.d16_unorm_200x180` | Fail | Pass |
| `api.image_clearing.core.clear_depth_stencil_attachment.multiple_layers.d32_sfloat_s8_uint_200x180` | Fail | Pass |
| `api.image_clearing.core.partial_clear_depth_stencil_attachment.cube_layers.d16_unorm` | Fail | Pass |
| `api.image_clearing.core.partial_clear_depth_stencil_attachment.multiple_layers.s8_uint_64x11` | Fail | Pass |
| `api.image_clearing.dedicated_allocation.clear_depth_stencil_attachment.multiple_layers.d32_sfloat_s8_uint_separate_layouts_depth` | Fail | Pass |
| `api.image_clearing.dedicated_allocation.partial_clear_depth_stencil_attachment.multiple_layers.d32_sfloat_33x128` | Fail | Pass |
| `renderpasses.dynamic_rendering.primary_cmd_buff.unused_attachments.comb.depth_stencil.pipe_1_frag_1_layers_4_mask_0x05_formats_0xffffffff_handles_0xffffffff_depth_yes_def_valid_stencil_yes_def_valid` | Fail | Pass |

Each case ran in a start of its own (`GZ28_BATCH=1`), 0.7 to 3.8 s a case.
No case logged a warning of the model, no case was without a result, and the
kernel cut no line. Lavapipe was `vulkan-swrast 1:26.3.1-3` (llvmpipe, LLVM
23.1.5). The lines are in `measure/gz32q/rerun.txt.gz`.

### What changed in the repo

- `ZsPlan::layers` (`draw.rs`) is the render's layer count, and
  `ZsPlan::of_layers` sets it. The refusal of GZ26b2b F3 in `vulkan.rs` is
  gone. A job with no draws stores every layer too (`zs_without_draws`).
- The host attachment (`ZsHost`, `vulkan.rs`) has one layer for each layer
  of the render, with a 2D array view. The job's host buffer holds the
  layers one after the other, and each layer has its own depth and stencil
  part (`layer_size`, `stencil_at`). The upload and the read-back copy each
  aspect once a layer (`zs_copies`). `zs_load` and `zs_store` move each
  layer to and from its own buffer in guest memory. The clear of the
  attachment's load operation covers every layer.
- The metadata stride of a compressed buffer is read (`ZsWords::z_comp_stride`
  and `s_comp_stride`, at `0xa8` and `0xc8` of `JobParameters1`) and parsed
  as `zs::Buffer::meta_layer_stride`.

### Findings

- **L1. Where the layers are.** A layer of the depth or the stencil buffer is
  the buffer's address plus the layer times the stride word's bytes:
  `((word >> 14) + 1) * 16384` (pages, bit 0 set; `layer_stride`, already
  parsed but not used before). A layer's metadata is the metadata address
  plus the layer times `((word >> 14) + 1) * 0x80` (cache lines, no bit 0).
  Mesa's Vulkan driver writes both strides (`hk_cmd_draw.c`), and the kernel
  copies each to the load's and the store's word (`queue/render.rs`).
- **L2. The cases use compressed buffers.** `d16_unorm_200x180` logged "a
  compressed depth buffer of 200 by 180 is stored with its tiles marked
  uncompressed (GD6)". So the metadata of layers past 0 is found by its
  stride (L1). Before this card the stride was not read.
- **L3. Refused by name now:** a layered buffer of more than one sample (the
  read-back of samples of GZ26b2d is of one layer), and a layered buffer
  whose layers overlap, by values or by metadata. No case of the 7 reached
  either refusal.
- **L4. Not run:** RADV. This card may not use the host GPU. The 7 cases need
  a RADV run to say that the model passes them there too.

### Proofs

- `render_tests.rs`, on lavapipe in the container:
  `a_layered_render_with_a_depth_and_a_stencil_buffer_keeps_each_layer_apart`.
  It renders 2 layers with a float depth buffer and a stencil buffer, each
  buffer's layers 2 pages apart. The draw writes only layer 0. With a load,
  each layer keeps its own pattern except where the draw wrote. With a
  clear, every layer of both buffers gets the background's value except
  where the draw wrote. No byte after the values changes.
  `a_layered_depth_buffer_of_samples_or_overlapping_layers_is_refused_by_name`
  is the test of L3.
- `zs.rs`: `a_compressed_buffer_names_its_metadata_and_needs_it` now also
  checks the metadata stride.
- All of `apple::agx` on lavapipe: 468 passed, 0 failed, 1 ignored.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_NAMES=<absolute path of measure/gz32q/names-api.txt> hv/docs/plans/phase-asahi/measure/gz28/run.sh api
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_NAMES=<absolute path of measure/gz32q/names-renderpasses.dynamic_rendering.txt> hv/docs/plans/phase-asahi/measure/gz28/run.sh renderpasses.dynamic_rendering
```

The unit tests on lavapipe are the container of `measure/gz6/run.sh` without
its RADV part. On helios `b2190/unit.sh <filter> <label>` runs them.

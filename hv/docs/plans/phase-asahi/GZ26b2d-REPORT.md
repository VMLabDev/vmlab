---
slug: phase-asahi-gz26b2d
kind: verification
created: 2026-12-10
card: 1903
---

# GZ26b2d of phase asahi GS3: samples read by a shader

The verification report of GZ26b2d, from findings F2 to F5 of
`GZ26b2c-REPORT.md`, cited here as GZ26b2c F2 to F5. Codes `F1` to `F4`
here are new and belong to this report. No Apple file is in the repo or
in CI (C2). Nothing of Mesa is copied (D3).

## What was built

- **Multisampled textures in a draw** (GZ26b2c F4; `texture.rs`,
  `sampling.rs`, `vulkan.rs`). A texture descriptor of dimension 4 (2D
  multisampled) or 8 (2D array multisampled) decodes with its `Samples`
  (2 or 4), and a descriptor that is not multisampled with a sample count
  is refused by name. The host image of a multisampled texture has the
  texture's samples, and it is filled by the upload of GZ26b2c: the packed
  form is copied into a one-sample image of the samples side by side, and
  a draw run once per sample writes each layer of the texture. A fetch of
  the wrong kind (one sample fetched as multisampled, or the reverse), a
  sparse multisampled texture, one of more than one level and one of a
  block format are refused by name. A kernel that reads a multisampled
  texture is refused by name (`compute.rs`, `vulkan_kernels.rs`).
- **A compressed multisampled texture** (`miptree.rs`). Mesa's Vulkan
  driver gives the input attachment of a multisampled render target a
  compressed descriptor. Its texels keep the layout of the samples side by
  side, and its metadata covers the image in samples, a 4-sample pixel 2
  by 2 of them and a 2-sample pixel 1 by 2, as `target.rs` lays out a
  render target's metadata (F2).
- **Stores from a fragment shader** (`translate/kernel.rs`,
  `translate/mod.rs`). A fragment shader may store to memory. Its sample
  masks (special registers 60 and 124, Mesa's `internal_coverage_mask`)
  are the bit of the invocation's sample, and special register 14 is the
  log2 of the render pass's samples. Any other special register of a
  fragment program is refused by name.
- **Layered multisampled targets** (GZ26b2c F2; `vulkan.rs`,
  `background.rs`, `translate/mod.rs`, `spirv.rs`). The one-sample image of
  a multisampled target has the target's layers, and the upload and the
  read-back run per layer through views of one layer of both images. The
  end-of-tile store of a layered multisampled render pass (`imgwblk` of
  `2d_ms_array`) translates to a store into a multisampled storage image of
  layers, which takes the SPIR-V capability `ImageMSArray`.
- **A multisampled depth and stencil buffer** (GZ26b2c F3; `vulkan.rs`,
  `draw.rs`, `shaders/zs-*.frag`). The depth and stencil buffers of a
  render pass of 2 or 4 samples are laid out as a multisampled render
  target is, a pixel's samples side by side, with the metadata of a
  compressed one in samples (`ZsPlan::samples`, `ZsPlan::meta_tree`). The
  host attachment has the render pass's samples. Each aspect moves
  through a one-sample image of its samples side by side: `R32_SFLOAT` for
  a float depth, `R16_UNORM` for a 16-bit depth alone and `R8_UINT` for
  the stencil (`zs_wide_format`). The upload is a rendering of the
  attachment alone, run once per sample: the depth through `FragDepth`
  under a depth test that always passes and writes, the stencil through
  `FragStencilRefARB` (`VK_EXT_shader_stencil_export`) under a stencil
  test that always passes and replaces. The read-back samples the
  attachment through a view of each aspect into the one-sample image,
  which is copied to the job's buffer. A device without stencil export, a
  buffer wider than the one-sample image can be, and a format with no host
  image of the samples are refused by name (`Gpu::multisampled_zs`).
- **The oracle corpus of layered render passes** (`scripts/agx-oracle/
  corpus.c`, `tests/corpus/bg_eot_layered.jsonl`) now holds Mesa's
  programs of 1, 2 and 4 samples: 801 keys, 168 programs. Mesa's layered
  load of several samples fetches every sample in turn under the sample
  mask of each, and `tests/bg_eot.rs` follows it.
- **`gs3-vk samples` reads every sample through the shader**
  (`scripts/asahi-mesa/gs3-vk.c`, `gs3-vk-samples.frag`). A third render
  pass loads the image and draws, once per sample (`gl_SampleID`,
  `sampleRateShading`), a fragment shader that reads its sample of the
  attachment through `VK_KHR_dynamic_rendering_local_read` and stores it
  into a storage buffer, a word a sample. Each sample is checked through
  that read, and the CPU read of the memory stays the reference it must
  equal. `gs3-vk samples2` is the same frame of 2 samples, checked through
  the shader's read alone (GZ26b2c F5).

## Proofs

- Translator, with no device (`translate/kernel_tests.rs`):
  `a_fragment_shader_stores_its_sample_masks_and_the_samples_of_the_tile`
  and `an_unknown_special_register_of_a_fragment_program_is_refused_by_name`.
- Descriptors (`texture_tests.rs`):
  `a_multisampled_texture_decodes_with_its_samples` and
  `a_compressed_multisampled_texture_keeps_its_texels_and_has_metadata_in_samples`.
- `render_tests.rs` on lavapipe (MD15, `measure/gz26b2d/run.sh lavapipe`):
  `a_draw_fetches_every_sample_of_a_multisampled_texture` (Mesa's fetch
  `smpi ... 2d_ms` of each sample in turn gives back that sample, byte for
  byte), `a_layered_multisampled_render_pass_clears_and_loads_every_sample_of_every_layer`,
  `a_texture_of_the_wrong_samples_for_its_fetch_is_refused_by_name` and
  `the_fetch_of_a_sample_of_a_multisampled_texture_disassembles_as_mesas`
  and `a_multisampled_depth_and_stencil_buffer_is_loaded_drawn_and_stored_sample_by_sample`:
  a render pass of no render target and the standard locations of its
  samples loads a float depth buffer and a stencil buffer in which no two
  samples of a pixel are alike, draws a quad over the left half at depth
  0.5 that writes the stencil reference 0x5a, and stores both back. Every
  sample on the left holds 0.5 and 0x5a, every sample on the right keeps
  its value exactly, and no other byte of either span changes. Lavapipe
  has no 2 samples, and the tests skip them there by name. All of
  `apple::agx` on lavapipe at c964a5d4e: 340 passed, 0 failed.
- `render_tests.rs` on RADV (`measure/gz26b2d/run.sh radv`, renderD129,
  RADV's ICD alone, under `win3d-gpu-AMD1.lock`, at c964a5d4e): the
  multisampled render tests, the depth and stencil one included, of 2 and
  of 4 samples: 5 passed, 0 failed, no test skipped. No Xid and no device
  lost.
- `render_tests.rs`, with no device:
  `a_multisampled_depth_and_stencil_plan_lays_out_every_sample`.
- `tests/bg_eot.rs`: every layered program of 1, 2 and 4 samples
  translates and does what Mesa's does, 3 passed.
- The GS3 seam, `s1_apple.rs`:
  `a_multisampled_image_on_mesa_honeykrisp_is_read_back_sample_by_sample`,
  run by `measure/gz26b2d/run.sh seam` on helios, on renderD129 through
  RADV's ICD alone, under `win3d-gpu-AMD1.lock`, at 78bf7b277: passed in 19 s.
  `gs3-vk samples`: `0 of 16384 samples are wrong, 16 on an edge, 0
  unread`, `0 samples of the shader's read differ from the memory's`.
  `gs3-vk samples2`: `0 of 8192 samples are wrong, 16 on an edge, 0
  unread`, `931 pixels inside, 83 pixels of both colours, 576 samples of
  the second triangle`. Every render job ran with no refusal and no
  channel error. No Xid and no device lost.

## Findings

- **F1. The first seam run found the compressed input attachment.** The
  frame of 4 samples was right in memory, and the read through the shader
  was refused: "texture 0: an image of 4 samples that is linear, of a
  block format or compressed". The model writes a compressed image with
  every tile marked uncompressed (GD6), so the texels of a compressed
  multisampled texture that the model rendered are in the plain layout.
- **F2. The metadata of a multisampled texture is not read.** As for a
  texture of one sample, the draw reads the texels and not the metadata.
  A tile that the guest's own GPU compressed cannot reach the model,
  because only the model renders. The metadata layout is computed so that
  its size is bounded (GR8).
- **F3. The upload of a multisampled depth goes through `FragDepth`,
  which the viewport's depth range clamps.** A float depth outside [0, 1]
  in the guest's buffer would come back clamped. Mesa's depth range is
  [0, 1] unless the program enables `VK_EXT_depth_range_unrestricted`, so
  the values a guest stores are inside it. The stencil needs
  `VK_EXT_shader_stencil_export`, which RADV and lavapipe have.
- **F4. 2 samples are proven on RADV.** Lavapipe has no 2 samples, so the
  render tests skip them there by name. `run.sh radv` runs them on RADV,
  and `gs3-vk samples2` renders and reads 2 samples on RADV through the
  guest's Mesa.

## Commands

```sh
# on helios, in the checkout of the branch
cd hv
cargo test -q -p vmlab-hv-agx --lib translate::kernel_tests
cargo test -q -p vmlab-hv-agx --test bg_eot
cargo test -q -p vmlab-hv-devices --lib apple::agx::texture_tests
# apple::agx on lavapipe: the container of measure/gz6/run.sh
VMLAB_TARGET_ROOT=... bash docs/plans/phase-asahi/measure/gz26b2d/run.sh lavapipe
bash docs/plans/phase-asahi/measure/gz26b2d/run.sh radv
bash docs/plans/phase-asahi/measure/gz26b2d/run.sh assets
bash docs/plans/phase-asahi/measure/gz26b2d/run.sh seam
```

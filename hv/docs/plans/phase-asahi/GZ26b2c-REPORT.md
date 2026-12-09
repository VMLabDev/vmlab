---
slug: phase-asahi-gz26b2c
kind: verification
created: 2026-12-09
card: 1879
---

# GZ26b2c of phase asahi GS3: samples on the host

The verification report of GZ26b2c, which `GZ26b2-REPORT.md` split off.
Its codes are cited as GZ26b2 F1 and F2. Codes `F1` to `F5` here are new
and belong to this report. No Apple file is in the repo or in CI (C2).
Nothing of Mesa is copied (D3).

## What was built

- **The multisampled host image** (`vulkan.rs`, GZ26b2 F2). A render
  target of 2 or 4 samples is a host image of its samples, made with
  `MUTABLE_FORMAT`. Each pipeline of a render pass takes the samples of
  the job: the background program's (its cache key holds them), each
  draw's (`DrawKey`), and the passes below. `Target::drawable`, which
  refused every multisampled target, is gone.
- **The upload and the read-back sample by sample** (`vulkan.rs`,
  `shaders/spread.frag`, `shaders/gather.frag`). Vulkan has no buffer copy
  of a multisampled image, so each multisampled target has a one-sample
  image of its packed form: `samples` texels a pixel, side by side, as
  `Target::packed_size` lays them out. The packed form is copied into it.
  The upload is a draw into the attachment, run once per sample
  (`gl_SampleID`), that fetches texel `x * samples + sample`. The
  read-back is a draw into the one-sample image that fetches sample
  `x % samples` of pixel `x / samples` from the attachment, and the image
  is copied back to the packed form. Both passes view both images in the
  raw format of the texel's size (`raw_format`: unsigned normalised bytes
  or 16-bit components, `R32G32B32A32_SFLOAT` for 16 bytes), which a float
  carries exactly (F1).
- **The load of a multisampled target by the background program**
  (`vulkan.rs`, `background.rs`). The copy that a load samples is a
  multisampled image, filled by the same upload. The translation already
  fetches the invocation's sample of a multisampled texture (GZ6). A
  background program whose texture is multisampled in a render pass of
  one sample, or the reverse, is refused by name.
- **What a multisampled render pass refuses by name**
  (`Gpu::multisampled`): a device without `sampleRateShading` (now enabled
  where the device has it), a sample count that the device does not give
  float and integer colour attachments and sampled images, a target
  wider than `maxImageDimension2D` or `maxFramebufferWidth` once its
  samples are side by side, a format with no host image of the samples, a
  layered target (F2), a depth or stencil buffer (F3), and the test
  shader's program.
- **`gs3-vk samples`** (`scripts/asahi-mesa/gs3-vk.c`,
  `gs3-vk-samples-tri.frag`, `gs3-vk-samples-two.frag`). One render pass
  clears an RGBA8 image of 4 samples, 64 by 64, in optimal tiling and
  draws the triangle. A second render pass loads the image and draws a
  second triangle in a colour of its own. Vulkan reads no multisampled
  image back to the host, so the CPU reads the image's memory, which is
  host-visible on the M1, in the AGX layout (facts of Mesa's `ail`, D3):
  GPU-tiled, a pixel one element of its 4 samples side by side, tiles of
  32 by 32 pixels in raster order with the bits of x and y in turn inside
  (F4). Each sample of each pixel is checked against the two triangles'
  cover of the standard location of that sample, and the pixels on the
  edges that hold both colours are counted.

## Proofs

- `render_tests.rs` on lavapipe (MD15, `measure/gz26b2c/run.sh
  lavapipe`): `a_multisampled_render_pass_clears_and_loads_every_sample`.
  Mesa's clear program of 4 samples writes every sample of every pixel,
  and Mesa's load program of 4 samples gives back a pattern in which no
  two samples of a pixel are alike, byte for byte, with no byte of the
  span changed. Lavapipe has no 2 samples, and the test skips them there
  by name. All of `apple::agx` on lavapipe: 319 passed, 0 failed.
- `render_tests.rs`, with no device:
  `a_load_of_one_sample_in_a_multisampled_render_pass_is_refused_by_name`.
- The GS3 seam, `s1_apple.rs`:
  `a_multisampled_image_on_mesa_honeykrisp_is_read_back_sample_by_sample`,
  run by `measure/gz26b2c/run.sh seam` on helios, on renderD129 through
  RADV's ICD alone, under `win3d-gpu-AMD1.lock`: passed in 8 s.
  `gs3-vk samples`: `framebufferColorSampleCounts 0x7`, `0 of 16384
  samples are wrong, 16 on an edge`, `918 pixels inside, 108 pixels of
  both colours, 1152 samples of the second triangle`. Both render jobs ran
  with no refusal. No Xid and no device lost.

## Findings

- **F1. The raw format is needed, and it is not an integer format.** A
  view in the target's own format would not move every value unchanged: a
  signed normalised -128 comes back as -127, and an sRGB value is decoded
  and encoded again. An unsigned integer view of the texel's size would,
  but RADV and lavapipe render no multisampled integer framebuffer
  (`framebufferIntegerColorSampleCounts` is 1). Unsigned normalised bytes
  and 16-bit components move exactly through a float. A texel of 16 bytes
  moves as four 32-bit floats, which a device may change for a NaN
  payload or a denormal.
- **F2. A layered multisampled target is refused.** It needs the passes
  per layer, with a view of each layer. Left for a later card.
- **F3. A multisampled depth or stencil buffer is refused.** It needs the
  same passes for the depth and stencil aspects, which a fragment shader
  writes through `FragDepth` and `FragStencilRef`. Left for a later card,
  with GZ26b2b F3.
- **F4. A guest read of a multisampled image by a shader is not drawn.**
  The first `gs3-vk samples` read every sample back through local read
  in a second render pass. Mesa reads a multisampled input attachment as
  a texture of dimension `2d_ms`, which the texture path of a draw
  refuses (`sampling.rs`, "a multisampled texture"), and the shader read
  `internal_coverage_mask` and stored to a buffer, which the fragment
  translation refuses. Multisampled textures in a draw (their host image
  needs the upload of this card), and stores from a fragment shader, are
  left for a later card. The proof reads the memory on the CPU instead.
- **F5. 2 samples are not proven on the host.** Lavapipe's
  `framebufferColorSampleCounts` is 1, 4 and 8, so the harness proves 4
  samples and skips 2 by name, and `gs3-vk samples` renders 4. The 2-sample
  path is the same code with another count.

## Commands

```sh
# on helios, in the checkout of the branch
cd hv
cargo test -q -p vmlab-hv-devices --lib apple::agx::render_tests::a_multisampled
cargo test -q -p vmlab-hv-devices --lib apple::agx::render_tests::a_load_of_one_sample
# apple::agx on lavapipe: the container of measure/gz6/run.sh
VMLAB_TARGET_ROOT=... bash docs/plans/phase-asahi/measure/gz26b2c/run.sh lavapipe
bash docs/plans/phase-asahi/measure/gz26b2c/run.sh assets
bash docs/plans/phase-asahi/measure/gz26b2c/run.sh seam
```

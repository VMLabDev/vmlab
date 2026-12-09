---
slug: phase-asahi-gz26b2c
kind: verification
created: 2026-12-09
card: 1879
---

# GZ26b2c of phase asahi GS3: samples on the host

The verification report of GZ26b2c, which `GZ26b2-REPORT.md` split off.
Its codes are cited as GZ26b2 F1 and F2. Codes `F1` to `F3` here are new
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
  unsigned format of the texel's size (`raw_format`: `R8_UINT` to
  `R32G32B32A32_UINT`), so every bit moves unchanged (F1).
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
  `gs3-vk-samples-tri.frag`, `gs3-vk-samples.frag`). One render pass
  clears an RGBA8 image of 4 samples in optimal tiling and draws the
  triangle. A second render pass loads the image and draws over it a
  fragment shader that runs once per sample, reads its own sample
  through `VK_KHR_dynamic_rendering_local_read` and writes it into a
  storage buffer, one word a sample. The CPU checks each sample of each
  pixel against the triangle's cover of the standard location of that
  sample, and counts the pixels on the edges that hold both colours.

## Proofs

- `render_tests.rs` on lavapipe (MD15, `measure/gz26b2c/run.sh
  lavapipe`): `a_multisampled_render_pass_clears_and_loads_every_sample`.
  Mesa's clear program of 4 samples writes every sample of every pixel,
  and Mesa's load program of 4 samples gives back a pattern in which no
  two samples of a pixel are alike, byte for byte, with no byte of the
  span changed. Lavapipe has no 2 samples, and the test skips them there
  by name. RESULT-LAVAPIPE
- `render_tests.rs`, with no device:
  `a_load_of_one_sample_in_a_multisampled_render_pass_is_refused_by_name`.
- The GS3 seam, `s1_apple.rs`:
  `a_multisampled_image_on_mesa_honeykrisp_is_read_back_sample_by_sample`,
  run by `measure/gz26b2c/run.sh seam`. RESULT-SEAM

## Findings

- **F1. The raw format is needed.** A float view of the passes would not
  move every value unchanged: a signed normalised -128 comes back as -127,
  and an sRGB value is decoded and encoded again. Every host colour format
  is 1, 2, 4, 8 or 16 bytes a texel, and an unsigned format of that size
  is in its compatibility class.
- **F2. A layered multisampled target is refused.** It needs the passes
  per layer, with a view of each layer. Left for a later card.
- **F3. A multisampled depth or stencil buffer is refused.** It needs the
  same passes for the depth and stencil aspects, which a fragment shader
  writes through `FragDepth` and `FragStencilRef`. Left for a later card,
  with GZ26b2b F3.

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

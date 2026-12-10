---
slug: phase-asahi-gz28k
kind: verification
created: 2026-12-10
card: 1960
---

# GZ28k of phase asahi GS3: the depth comparison of a shadow sample, and the two `usampler1d_vertex` mismatches

The report of card #1960: what `GZ28c-REPORT.md` left (the shadow cases
stopped at GZ9b's refusal "a depth comparison, which samples a depth
texture", and the two `textureoffset_pcoffset.*.usampler1d_vertex` image
mismatches), the one shadow case of the GZ28 baseline with that refusal,
and N2 of the review of #1941. Codes `K1` to `K5` are new and belong to
this report. Mesa's `genxml/cmdbuf.xml` and `layout/formats.c` were read
for facts (D3), nothing copied. No Apple file is in the repo or in CI
(C1, C2).

## What this card built

- **K1. A shadow sample samples a host depth image** (`sampling.rs`).
  The translation already wrote every `shadow` form as a SPIR-V `Dref`
  sample on an image declared as depth (GZ10c); the renderer refused the
  image and the sampler. Now `host_image` gives the image of a `Dref`
  sample the host depth format of the same bytes: a 32-bit float channel
  (`Channels` 0x21, `Type` float) is `D32_SFLOAT`, a 16-bit unorm one
  (0x09, unorm) `D16_UNORM`, the forms Mesa gives a depth texture. Any
  other format, and a multisampled texture, is refused by name. The view
  swizzles nothing, so the comparison's one value is the result. The
  aspect of the image, its view, its copies and its barriers is depth
  (`HostImage::aspect`, in `vulkan.rs` and `vulkan_kernels.rs`). A blank
  table image of a comparison (GZ24) is a `D32_SFLOAT` texel.
- **K2. The sampler's `Compare func` is the host's `compareOp`**
  (`sampling::compare_op`, `HostSampler::compare`), by the names of
  `cmdbuf.xml`: `Lequal` 0, `Gequal` 1, `Less` 2, `Greater` 3, `Equal`
  4, `Not Equal` 5, `Always` 6, `Never` 7. The reference is on the left
  of the comparison, as Vulkan and GL both define it, and the host
  sampler sets `compareEnable` with that op.
- **K3. A texture sampled both ways is two host images.** The renderer's
  per-job key of a texture is now its descriptor, view type and host
  format, so a draw that samples a texture with a comparison and another
  that samples it as a colour do not share one image.
- **Tests.**
  `sampling_tests::a_comparison_is_the_hosts_compare_op_of_its_function`
  (each of the eight functions, and none without compare enabled) and
  `the_depth_image_of_a_comparison_is_a_host_depth_format` (the 32-bit
  float and 16-bit unorm forms, the depth aspect, no swizzle, the colour
  form of the same texture, an RGBA8 and a multisampled texture refused
  by name), which replace the test of the refusal.
  `render_tests::a_shadow_sample_compares_its_reference_with_the_depth_texel`
  runs on the host device: a fragment shader whose main part is the
  `shadow_2d` sample of the GL corpus behind the preamble of `tex2d` of
  the Vulkan corpus samples a 32 by 32 depth texture, of each format,
  through a sampler of each of the eight functions, and every pixel of
  the 64 by 64 square is 255 where the reference passes the function
  against its texel and 0 where it fails, byte for byte (18 cases, `Equal`
  and `Not Equal` also at a reference equal to one float texel).
  `the_shadow_sample_of_the_depth_comparison_scene_disassembles_as_mesas`
  checks the hand-written instructions.

## The rerun

Measured on 2026-12-10 in `/home/vmlab/src/stc/b1960` with
`GZ28_NAMES=measure/gz28k/cases.txt measure/gz28/run.sh glsl 0` at
`8134b659e`, on RADV `renderD129` under `win3d-gpu-AMD1.lock` (124 s) and
then with `GZ28_LAVAPIPE=1` on lavapipe in the container (Mesa 26.3.1,
136 s). The assets were reflink copies of `b1951/assets`. The 26 cases of
`cases.txt`: the 15 shadow cases of GZ28c's case list (the 11 it ran and
the 4 `_vertex` ones GZ28i ran), the GZ28 case
`opaque_type_indexing.sampler.const_expression.fragment.sampler2darrayshadow`,
the 8 `depth32f` gathers that stopped on the same refusal (GZ28e), and the
two `usampler1d_vertex` cases. The lines are in `measure/gz28k/radv.txt.gz`
and `lavapipe.txt.gz`.

| Cases | Before | RADV | lavapipe |
|---|---|---|---|
| shadow, fragment | 8 Fail | 8 Pass | 8 Pass |
| shadow, vertex | 7 Fail | 7 Pass | 7 Pass |
| `opaque_type_indexing` shadow | 1 Fail | Pass | Pass |
| `depth32f` gathers | 8 Fail | 8 Pass | 8 Pass |
| `usampler1d_vertex` | 2 Fail | 2 Pass | 2 Pass |
| **all** | 26 Fail | 26 Pass | 26 Pass |

No case logged a warning of vmlab-hv; no device was lost and no Xid seen.
The `apple::agx` tests of `vmlab-hv-devices` (384, the render tests among
them) pass on lavapipe at this commit, and the two new render tests on
RADV `renderD129`.

## K4. The two `usampler1d_vertex` mismatches were #1941's cause

GZ28c measured them at `dad044f0c`, which does not hold `8523da677`
(#1941), the fix that moved a vertex shader's textures and samplers from
set 0 to the vertex set. At this branch they pass on both devices. With
#1941's three decorations undone in a worktree that was never pushed
(`translate/sample.rs`, `descriptor_set(self.stage)` back to set 0), both
fail again with an image mismatch, and GZ28i's guard names the cause
(`measure/gz28k/radv-1941-undone.txt.gz`): "the vertex shader reads set
0 binding 1, set 0 binding 129, set 0 binding 4096, which the draw's
layout does not give it (set 1, bindings [0, 1, 129, 4096])". The vertex
shader sampled the fragment shader's set, where nothing of it was bound.
No fix was needed past #1941.

## K5. N2 of #1941: the GLES 3 groups whose vertex shaders sample

See the section below.

## Commands

```
cargo test -p vmlab-hv-devices --lib sampling_tests
cargo test -p vmlab-hv-devices --lib the_shadow_sample   # a device: lavapipe or VMLAB_HV_TEST_AGX_RENDER_NODE
GZ28_DIR=<work> GZ28_NAMES=<repo>/hv/docs/plans/phase-asahi/measure/gz28k/cases.txt \
    hv/docs/plans/phase-asahi/measure/gz28/run.sh glsl 0
```

---
slug: phase-asahi-gz28c
kind: verification
created: 2026-12-10
card: 1947
---

# GZ28c of phase asahi GS3: a texel offset that is not a constant, outside a gather

The report of card #1947, S4 of `GZ28-REPORT.md`: the 111 cases of the
GZ28 baseline (`measure/gz28/baseline.txt.gz`) whose first line of
vmlab-hv was `smpf` or `smpi`: "an offset that is not a constant, which
Vulkan takes on a gather only". Codes `F1` to `F5` are new and belong to
this report. Mesa's AGX compiler was read for facts only through the
corpus of its output (D3). No Apple file is in the repo or in CI (C1, C2).

## The cause

- **F1. Mesa emits a computed offset for every form, not only a gather.**
  The compare/offset operand of `smpf` and `smpi` is a register for every
  sample mode: the corpus of `sample.c` loads a constant offset with an
  `ldimm` before `offset`, `offset_lod`, `offset_shadow` and `txf_offset`,
  and computes one in the preamble for `offset_gather_u`. The chip so
  takes a register offset for any sample. 104 of the 111 cases are dEQP's
  `*_pcoffset` cases, which give the offset as a push constant (Vulkan's
  `maintenance8`, which honeykrisp states); the other 7 are shadow cases
  with a constant offset in the GLSL whose half the translation's trace
  does not know (`textureoffset.clamp_to_edge.sampler2dshadow_fragment`,
  `textureprojoffset.mirrored_repeat.sampler1dshadow_bias_fragment` and
  five `_vertex` cases).
- By stage and form: 12 `smpi` (all fragment), 99 `smpf`, of which 29 in
  a vertex shader (the case list `measure/gz28c/cases.txt`).

## What this card built

- **F2. A fetch adds a computed offset to its coordinate**
  (`translate/sample.rs`). `texelFetchOffset` is the fetch of the
  coordinate plus the offset, so the translation adds each 4-bit field to
  its integer coordinate component and passes no `Offset`. Exact, and it
  needs no host feature.
- **F3. A sample takes a computed offset as `Offset`** with
  `ImageGatherExtended`, as a gather already did. Outside a gather that is
  the host's `VK_KHR_maintenance8`, so the translation sets
  `Interface::sample_offsets`, which the renderer carries on a draw's
  shader (`draw::Shader::sample_offsets`) and a kernel's launch
  (`compute::Dispatch::sample_offsets`).
- **F4. The renderer enables `maintenance8`** (`vulkan.rs`) where the
  device states the extension and the feature, with
  `shaderImageGatherExtended`, which it now enables wherever the device
  has it. The `ash` of the workspace (1.3.281) predates the extension, so
  `VkPhysicalDeviceMaintenance8FeaturesKHR` is declared beside it. A draw
  or launch whose module needs it on a host without it is refused by name
  (GZ28c). RADV on helios (Mesa 26.2.6) and lavapipe in the container
  (Mesa 26.3.1) both state it.
- **The runner takes a list of names** (`VMLAB_HV_TEST_APPLE_<row>_NAMES`,
  `GZ28_NAMES` of `measure/gz28/run.sh`): only the cases of the case list
  that the file names.
- **Tests** (`vmlab-hv-agx/tests/sample.rs`):
  `a_computed_offset_outside_a_gather_samples_at_that_offset_in_a_fragment_shader`
  (`offset_lod`, `offset_shadow` and `txf_offset` with the offset loaded
  from uniform word 7, four offsets, four sets of uniforms, four pixels:
  the executor's texture unit is asked for exactly the sample at that
  offset, or the fetch of the coordinate plus it, and the colour is its
  answer) and
  `a_computed_offset_outside_a_gather_samples_at_that_offset_in_a_vertex_shader`
  (the same sample and fetch alone in a vertex shader). Both check the
  module with `spirv-val --target-env vulkan1.0
  --allow-offset-texture-operand`, and that `sample_offsets` is set for
  the sample and not for the fetch.

## The rerun

Measured on 2026-12-10 in `/home/vmlab/src/stc/b1947` with
`GZ28_NAMES=measure/gz28c/cases.txt measure/gz28/run.sh glsl` at
`dad044f0c` (the code of `bee4d9326`), on RADV `renderD129` under
`win3d-gpu-AMD1.lock`, and the fragment cases that run did not reach on
lavapipe in the container (Mesa 26.3.1). The lines are in
`measure/gz28c/radv.txt.gz` and `lavapipe.txt.gz`.

| Cases | Run | Pass | Fail | Not run |
|---|---|---|---|---|
| fragment, no comparison | 74 | 74 | 0 | 0 |
| fragment, shadow | 8 | 0 | 8 | 0 |
| vertex, no comparison | 3 | 0 | 3 | 19 |
| vertex, shadow | 3 | 0 | 3 | 4 |
| **all** | 88 | 74 | 14 | 23 |

RADV ran 76 cases (64 Pass, 12 Fail), lavapipe 12 (10 Pass, 2 Fail). No
case of the 88 stops at the offset any more:

- The 11 shadow cases now stop at the next refusal, "a depth comparison,
  which samples a depth texture (GZ9b)", a cause of its own.
- `textureoffset_pcoffset.clamp_to_edge.usampler1d_vertex` and
  `.repeat.usampler1d_vertex`: an image mismatch with no line of
  vmlab-hv. On lavapipe the first ended vmlab-hv (a crash report in the
  container, no backtrace), as F6 of GZ28 did.
- **F5. RADV lost the device** on
  `textureoffset_pcoffset.mirrored.isampler2darray_vertex`: a job ran
  122 s on the host and `vkGetQueryPoolResults` returned
  `VK_ERROR_DEVICE_LOST`. By the card's rules the GPU run stopped there,
  and the 23 `_vertex` cases after it in the list
  (`measure/gz28c/not-run.txt`) were not run. The baseline already holds
  24 lost devices in `texture_functions` `_vertex` cases, with constant
  offsets and without one (`texture.sampler2d_fixed_vertex`,
  `textureoffset.repeat.isampler2d_vertex`, ...), so this is that cause,
  which card #1945 (F6) traces, and not one of the offset. That is
  inferred from the pattern, not traced.

No Xid was seen.

## What is left

- The 23 `_vertex` cases of `not-run.txt`: rerun by GZ28i (#1958, the
  GZ28 report), 19 Pass and the 4 shadow cases Fail, no lost device.
- The 11 shadow cases: the depth comparison of GZ9b.
- The two `usampler1d_vertex` mismatches, which may be the same cause as
  the vertex shader's lost devices.

## Commands

```
cargo test -p vmlab-hv-agx --test sample
GZ28_DIR=<work> GZ28_NAMES=<repo>/hv/docs/plans/phase-asahi/measure/gz28c/cases.txt \
    hv/docs/plans/phase-asahi/measure/gz28/run.sh glsl
```

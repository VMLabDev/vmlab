---
slug: phase-asahi-gz9-fragment
kind: verification
created: 2026-12-08
card: 1753
---

# GZ9 of GS1: varyings, depth, stencil, blending and multisampling

The verification report of row GZ9 of `GS1-GPU.md` (GP-c slice 4 less
sampling, GF15, GH3 to GH5, the depth and stencil state and buffers, the
scissor and depth bias arrays, GR3). The codes are those of `GS1-GPU.md`.
Every number is *measured* on helios on 2026-12-08 at the commits of the
branch `card-1753`.

The seam of the row, a guest program that draws overlapping blended,
depth-tested triangles, is not in this card (see "The seam" at the end).

## What the card built

- **The corpus** (`hv/scripts/agx-oracle/vary.c`, run by
  `agx-oracle.sh`): 28 fragment programs built as NIR and compiled by
  Mesa's AGX compiler at the pin of GW2, through the passes of Mesa's GL
  driver in its order (discard to `zs_emit`, the tilebuffer lowering with
  blending, the sample mask, interpolation). Varyings: smooth,
  noperspective, centroid (both), at a sample (a constant and a uniform
  index), two varyings, `gl_FragCoord.zw`, 16-bit. `ldcf`: flat, flat with
  smooth, at an offset (both). Blending in RGBA8, RGBA16F, RGBA32F, RGBA8
  at 4 samples, and an integer target. Discard: conditional, with the
  tests flag, in a branch, always, at 4 samples. Depth, stencil, both,
  depth with discard, depth at 4 samples. Each line carries its
  coefficient register bindings, the tilebuffer offsets and the sample
  count. Kept as `vmlab-hv-agx/tests/corpus/vary.jsonl`; the oracle
  reproduced `encodings.jsonl` and `alu.jsonl` unchanged.
- **The table** (`isa.rs`): `iter`, `iterproj`, `ldcf`, `ld_tile`,
  `sample_mask`, `zs_emit`, `pixwait`, `pixrel`, `st_var`, `no_var`, with
  the coefficient register operand and Mesa's printed forms.
- **Slice 4 less sampling** (`translate/frag.rs`):
  - `iter`/`iterproj`: a coefficient register binding is a SPIR-V input at
    its location, with `Flat`, `NoPerspective`, `Centroid` (as
    `InterpolateAtCentroid`) or a sample (`InterpolateAtSample`). The POS
    slot's z and w are `FragCoord.z` and `FragCoord.w`.
  - `ldcf` (GH4): the plane (A, B, C) of a varying. Flat is (0, v, v).
    Smooth is built from `DPdx`/`DPdy` of the varying (times 1/w when
    perspective) in a prologue at the start of the module, before any
    control flow, with C = L − A·(x mod 32) − B·(y mod 32). It needs no
    barycentric extension, so it runs on lavapipe and RADV alike. This is
    the decision GH4 left to GZ9.
  - `ld_tile` (GH3): an input attachment per render target (binding
    96 + rt, `InputAttachmentIndex` rt) read in a prologue. The class of
    the value follows the `st_tile` of the same target, because Mesa loads
    16F and 32F targets as raw integers.
  - `sample_mask`: a killed mask, `SampleMask[0]` written as its
    complement.
  - `zs_emit` (GH5): `FragDepth` with `DepthReplacing`, and
    `FragStencilRefEXT` under `StencilExportEXT`. A mask other than 0xff
    writes only on a matching `SampleId`.
- **Starting values** (`output_prologue`): SPIR-V leaves a variable that
  has no store undefined, so the outputs these instructions read back get
  a value at the start of the module, ahead of any control flow. The
  killed mask starts at 0 and `SampleMask` at every sample. `FragDepth`
  starts at `FragCoord.z` and `FragStencilRefEXT` at 0, which a `zs_emit`
  of some samples keeps for the others. A colour output that `st_tile`
  writes starts at 0, because `st_tile` (GZ8) loads it to keep the
  channels outside its mask. The executor refuses a load of a Private or
  Output variable that has no store yet, which is how the `st_tile` case
  was found.
- **The executor** (`exec.rs`): inputs per pixel and sample, the
  `InterpolateAt*` functions, subpass reads, the builtin outputs, and
  `DPdx`/`DPdy` by running the module again for the neighbouring pixel up to
  the derivative.
- **The depth and stencil of a render pass** (`vmlab-hv-devices`,
  `apple/agx/zs.rs`, `queue.rs`): the fragment job's words for depth and
  stencil (`ZsWords`: `zls_ctrl`, the load and store addresses and strides,
  the scissor and depth bias array bases, the background depth and values)
  are read with the job. `Buffers::of` makes them the two buffers, the
  depth format and the clear values. `state` makes the PPP parts the depth
  compare and write and the stencil of both faces. `read_scissor` and
  `read_depth_bias` read an entry of the arrays by index. Unit tests for
  each.

## The harness and its count

`cargo test -p vmlab-hv-agx --test vary` checks each program five ways:
D (Mesa's disassembly), S (decode), T (translate), V (`spirv-val`
vulkan1.0) and E (the executor at 4 pixels and the uniform sets against a
reference written for the program).

| What | Count |
| --- | --- |
| programs | 28 |
| points the executor checks | 512 |
| points skipped as undefined | 16 |
| modules `spirv-val` accepts | 28 |

The 16 skipped points are `sample_u` with an index of 4 or more: GL leaves
a sample index past the pixel's samples undefined, and Mesa uses the low
bits.

The dEQP corpus of GZ8 now decodes `iter`, `st_var`, `sample_mask` and
`pixwait`.

## GR3, measured

`gr3_derivatives_in_control_flow_are_counted` in `tests/deqp.rs` counts
the instructions of the dEQP corpus that need a derivative (`dfdx`, `dfdy`
and a sample at an implicit level) and where they sit: in a branch when an
`if` is open, in a loop when between a backward `jmp_any` and its target.

| Where | Instructions |
| --- | --- |
| all | 165 |
| in a branch | 8 |
| in a loop | 1 |
| cases with either | 8 |

So 156 of 165 sit in uniform control flow, where SPIR-V's derivatives are
defined, and the 9 others are in 8 cases. The `ldcf` prologue takes the
derivatives that the translator itself adds out of control flow. `dfdx` and
`dfdy` of the program are still refused, naming GR3: moving them out of a
branch is the work of the card that translates them, with the sampling of
GZ10.

## Left for later cards

- **The seam.** It needs the draw path of GZ7: the vertex stage with
  `st_var` and the draw itself. GZ7 shipped as GZ7a only; GZ7b and GZ7c do
  not exist, so no guest program can draw triangles here. `st_var` and
  `no_var` are decoded and refused as vertex-stage instructions.
- Per-sample shading loops of the epilog, and the translation of `dfdx`
  and `dfdy` (with the 9 that sit in control flow).
- The renderer use of `zs::State`, `Buffers` and the arrays as Vulkan
  depth/stencil state, which is the renderer of GZ7.

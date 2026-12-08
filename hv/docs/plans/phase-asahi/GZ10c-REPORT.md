---
slug: phase-asahi-gz10c
kind: verification
created: 2026-12-08
card: 1771
---

# GZ10 of phase asahi GS1, third part: `smpf` and `smpi` with their modes

The verification report of S3 of `GZ10-REPORT.md` (GZ10c): of GP-c slice
4, bias, explicit level, gradients, shadow compare, gather, offsets and
texel fetch, translated to SPIR-V image operations; the executor of
`vmlab-hv-agx` grown by sampled images; the harness of the sampling modes.
The codes are those of `GS1-GPU.md`. Codes `F1` to `F4` are new and belong
to this report. Mesa at `mesa-26.3.1` was read for facts (D3), nothing was
copied. No Apple file is in the repo or in CI (C1, C2). No host GPU was
used: Mesa's compiler ran under its drm-shim in a container with no device.

## What this card built

- **The corpus** (`hv/scripts/agx-oracle/sample.c`, run by
  `agx-oracle.sh`): 40 fragment programs built as NIR and compiled by
  Mesa's AGX compiler at the pin of GW2, through the texture lowerings of
  Mesa's GL driver in its order (`agx_nir_lower_texture_early`,
  `agx_nir_lower_texture`), then the fragment lowerings of `vary.c`. Each
  samples at the coordinate of a smooth varying and writes render target 0.
  Implicit level in 1D, 2D, 3D, cube, 2D array and cube array, two
  textures with two samplers, a half result; bias, bias with a minimum
  level; explicit level in 2D and cube, level 0; gradients in 2D, 3D and a
  2D array, with a minimum level; shadow compare at the implicit level, an
  explicit level, a bias, in a cube and a 2D array; gather of the r, g, b
  and a components, a shadow gather, an integer gather; constant offsets
  with an implicit level, a level, gradients, a shadow compare and a
  gather, and a computed offset on a gather; texel fetch in 2D, at a level,
  with an offset, in a 2D array, in 3D, of a sample, and of an unsigned
  texture. Kept as `vmlab-hv-agx/tests/corpus/sample.jsonl`. Mesa refused
  none.
- **The translation** (`translate/sample.rs`), by `lod_type`:
  `auto_lod`, `auto_lod_bias` and `auto_lod_bias_min` to
  `OpImageSampleImplicitLod` with `Bias` and `MinLod`; `lod_min`,
  `lod_grad` and `lod_grad_min` to `OpImageSampleExplicitLod` with `Lod`,
  `Grad` and `MinLod`; `shadow` to the `Dref` form of each on an image
  declared as depth; `gather_*` to `OpImageGather` of the component, and
  with `shadow` to `OpImageDrefGather`; `smpi` to `OpImageFetch` with its
  level or sample. An offset is a `ConstOffset` when the register holds a
  constant the translation knows, which is how Mesa writes it (a `mov` of a
  known register is now known too); a gather takes a computed one as
  `Offset` with `ImageGatherExtended`. A texture is a sampled image of the
  dimension and arrayedness of its `dim` at binding `1 + ts`, a sampler a
  sampler variable at binding `128 + ss`. Refused by name (GD8): a texture
  from the heap or a register, a sampler from a register, `query_lod`,
  sparse residency, `kill`, `rw`, `coherent`, `1d` and `1d_array` (Mesa
  lowers them to 2D), a sample of a multisampled image, an offset on a
  cube, a computed offset outside a gather (Vulkan takes `Offset` on
  gathers only), an implicit level outside a fragment program, and every
  operand form Mesa does not write.
- **The executor** (`exec.rs`): `OpSampledImage`, the four sample
  instructions, both gathers, and every fetch other than the plain 2D one
  hand the environment a `Sample`: the instruction, the image and sampler
  bindings, the image's `Dim` and arrayedness, the coordinate, the
  reference, the bias, level, gradients and minimum level, the offset, the
  sample and the component. The filtering, like the interpolation of an
  input (GZ9), is the host's (GX5).

## The operands, as Mesa writes them

These are the facts the translation rests on, read from `agx_emit_tex`
and `agx_nir_lower_texture.c` and confirmed by the corpus's disassembly.

- The coordinate is 32-bit floats for `smpf`, two for 2D and three for 3D
  and a cube; for an array the layer follows as an integer in the low 16
  bits of the next element, already rounded and clamped below at 0. A fetch
  takes 32-bit integers (16-bit in the background programs of GZ6), and a
  multisampled image the sample in the element after the coordinate.
- The level operand: one 16-bit float for a bias or a level (a 16-bit
  integer for a fetch), two for a bias and a minimum level, the gradients
  as 32-bit floats `dx.x, dy.x, dx.y, dy.y` (and `dx.z, dy.z`), and after
  them the minimum level as a 16-bit float in the low half of a word.
- The compare/offset operand: the reference as a 32-bit float, then the
  offset as 4-bit two's complement fields, x in bits 0 to 3, y in 4 to 7,
  z in 8 to 11. Its encoding says which of the two are there.

## The harness and its count

`cargo test -p vmlab-hv-agx --test sample` checks each program five ways:
D (Mesa's disassembly), S (decode), T (translate), V (`spirv-val`
vulkan1.0) and E: the executor runs the module at 4 pixels for each of 4
sets of uniforms, and the requests it makes of the texture unit must equal,
field by field, the requests a reference written for the NIR program makes,
and the colour must be the texture unit's answer in the components the
program writes. The answer is a hash of the whole request, so a request
that differs in anything gives a different colour as well.

Measured on helios on 2026-12-08 at the commits of `card-1771`:

| What | Count |
| --- | --- |
| programs | 40 |
| points the executor checks | 640 |
| modules `spirv-val` accepts | 40 |
| `smpf` and `smpi` at `auto_lod` | 28 |
| at `auto_lod_bias` / `auto_lod_bias_min` | 2 / 1 |
| at `lod_min` | 5 |
| at `lod_grad` / `lod_grad_min` | 4 / 1 |
| with `shadow` / a gather | 7 / 7 |

Swapping the y gradient for the x one and taking the wrong gather
component in the translation made 144 points fail; the harness was then
green again with the translation restored. Two smaller tests: a level query
(`query_lod` set on a sample) is refused by name, and the identity of F1
below.

## Findings

- **F1. `textureLod` at level 0 is the code of an implicit level.** Mesa
  writes `auto_lod` both for `texture` and for `textureLod` with a
  constant level 0 (`agx_lod_mode_for_nir`), and the two programs of the
  corpus are byte for byte the same. The translation can only give the
  code one meaning; it gives the implicit level, as the name of the mode
  says. Which one the chip computes for a minified texture is not in any
  source; a dEQP group that samples `textureLod(…, 0.0)` on a minified
  mipmapped texture in the guest is the measure, at the seam of S4.
- **F2. Arrays need `AGX_TEXTURE_FLAG_NO_CLAMP` to stay in slice 4.**
  Without it the lowering clamps the layer to the texture's layer count,
  and a fetch at a level or of an array is made robust, both by reading
  the texture descriptor through memory (`libagx_txs`,
  `libagx_lower_txf_robustness`), which is slice 5. The corpus sets the
  flag; the clamp itself is plain arithmetic once `load` exists.
- **F3. A shadow gather keeps its four results only in the old shadow
  style.** NIR gives one result for a shadow instruction of the new style,
  a gather included (`nir_tex_instr_result_size`), and Mesa then writes a
  gather with mask `x`. GLSL's frontend marks a shadow gather as the old
  style, and `sample.c` does the same.
- **F4. Implicit levels in control flow.** An implicit-level sample in a
  branch is translated in place, where SPIR-V leaves its derivatives
  undefined if the branch is not uniform across the quad. GR3 counted 9
  instructions of the dEQP corpus that need a derivative (a `dfdx`, a
  `dfdy` or an implicit-level sample) inside control flow
  (`GZ9-REPORT.md`); moving them out is still the work of the card that
  translates `dfdx` and `dfdy`.

## What this card did not show

- Nothing is drawn: the textures in a draw, the host images and samplers
  made from the descriptors of GZ10a, and the seam, are S4 (GZ10d).
- The comparison on a real Vulkan driver: the executor checks the
  request, not the filtering. S4's seam is the first that samples on a
  host GPU.
- Bindless textures and samplers (the heap), `query_lod`, sparse
  residency, and the layer clamp of F2 are refused, as the GL driver's
  programs reach them only through slice 5.

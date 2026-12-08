---
slug: phase-asahi-gz9-fragment
kind: verification
created: 2026-12-08
card: 1753
updated: 2026-12-08 (card 1799, GZ9c: the guest seam of blending and depth)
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

## GZ9b: the draws' varyings, depth, stencil and blending (card 1769)

Measured on helios on 2026-12-08 at the commits of the branch `card-1769`.
The raw output is in `measure/gz9b/radv.log`. Codes `F1` to `F6` are new
and belong to this section. Mesa at `mesa-26.3.1` (commit `fec8830e`) was
read for facts (D3), and nothing was copied. No Apple file is in the repo or
in CI (C2).

### What the card built

- **User varyings** (`translate/vertex.rs`): `st_var` of an index other
  than the position and the point size is a scalar output at location
  `index / 4`, component `index % 4` (`uvs_place`), starting at 0 ahead
  of the control flow. With `Bindings::uvs_varyings` a fragment program's
  coefficient bindings name UVS indices, and each component is the input
  at the same place, so the two modules of a draw meet with no table
  between them. An index past 128 is refused by name. The executor reports
  scalar outputs as `Effects::varyings`.
- **The corpus** (`agx-oracle/tri.c`): `pos2_colour`, a vertex shader of a
  position and a colour from two vertex buffers that writes the colour to
  `VARYING_SLOT_VAR0`, and `smooth_blend`, a fragment shader whose colour
  is that varying, smoothly interpolated, through an epilog that blends it
  over the tile with `SRC_ALPHA`, `ONE_MINUS_SRC_ALPHA` (`iterproj`,
  `ld_tile`, the arithmetic, `st_tile`). The oracle rerun in
  `b1769/work` wrote the other seven programs of `tri.jsonl` and every
  other corpus byte for byte as the repo holds them. The `tri` harness
  checks E for both: the colour at its UVS place at five vertices, and the
  blend.
- **The renderer** (`draw.rs`, `vulkan.rs`):
  - the coefficient binding table of `Fragment Shader Word 2`, converted
    to UVS indices (F2); a flat binding of another vertex than the first,
    a point coordinate, a primitive ID and barycentrics are refused by name,
    and so is a fragment input the vertex shader does not write;
  - the point size at the last index of the UVS (F3), from the VDM state's
    output count; an `Output Select` of clip distances, a viewport or a
    render target is refused by name;
  - each draw's `zs::State` as dynamic state (depth test, write and
    compare, the stencil test, ops, masks and reference of both faces), with
    a write under `Always` a test that always passes, because the host
    writes depth only under a test;
  - the job's `zs::Buffers` as a depth and stencil attachment (`D32_SFLOAT`,
    `D16_UNORM`, `S8_UINT`, or `D32_SFLOAT_S8_UINT` for both, a 16-bit
    depth converted), cleared to the background's values, or loaded from
    guest memory in the GPU tiling, and stored back with the padding kept;
    a compressed or twiddled buffer is refused by name;
  - a fragment shader that reads the tile reads the colour attachment as an
    input attachment through `VK_KHR_dynamic_rendering_local_read`, in
    `RENDERING_LOCAL_READ_KHR`. The draws run in a second rendering after
    the background program's, with the depth and stencil attachment, which
    the background program's pipeline does not name. The host leaves the
    fragments of one draw that read and write a pixel unordered, so such a
    draw of a list is issued one primitive at a time with a barrier by
    region between them, at most 65,536 primitives a job (GR8); a strip or
    a fan is refused by name. A device without local read refuses the job
    by name.

### Proofs

- **On the host, through the job engine** (`render_tests.rs`), on RADV
  `renderD129` under C2 (`flock win3d-gpu-AMD1.lock`, `timeout 1500`,
  RADV's ICD alone, `measure/gz9b/run.sh`), at `f732680ca`:
  `blended_depth_tested_triangles_of_smooth_colours_match_the_reference`.
  Mesa's `pos2_colour` and `smooth_blend` draw two overlapping triangles of
  smooth colours at depth 0.25 in one draw and a third at 0.75 in a second
  draw over the top of both and the clear colour beside them, under
  `LessOrEqual` with writes. A reference written in the test (barycentric
  interpolation at the pixel centre, the blend, the 8-bit rounding after
  each blend, the depth test) gives 4,786 pixels away from every edge
  (GX5); every one is within two steps of each channel, and the stored
  depth buffer, cleared to 1.0, holds 0.25, 0.75 or 1.0 exactly. A second
  test loads a depth buffer of 0.5: the far draw fails everywhere, and the
  stored buffer keeps 0.5 where the near one did not draw. A compressed
  depth buffer is refused by name with nothing written. All 27 render
  tests passed, those of GZ5 to GZ7c included (27 passed, 0 failed).
- In `ci::check` the render tests print `SKIP`, as helios has no software
  Vulkan (`GZ5-REPORT.md`); the refusal needs no device and runs.

### Findings

- **F1. The card's starting point was wrong.** It says `st_var` and
  `no_var` are translated by GZ7b. GZ7b translated the position and the
  point size and refused every user varying; this card translates them.
- **F2. A CF binding's slot is not a UVS index.** Mesa's
  `agx_link_varyings_vs_fs` writes `Base slot` as `user_base + (UVS index
  - 4) + offset`, with slot 0 for W, slot 1 for `Fragcoord Z` when the
  shader reads it, and `user_base` 1 or 2 after them. The renderer undoes
  that to the UVS index.
- **F3. The point size follows the user varyings.** Mesa's `enum
  uvs_group` orders the UVS position, varyings, point size, layer and
  viewport, clip distances. `pos2_colour` writes the colour at 4 to 7 and
  the point size at 8; the renderer of GZ7c put the point size at 4, which
  holds only for a shader with no varyings.
- **F4. Flat varyings of GL's default provoking vertex are refused.** GL
  takes the last vertex, the host the first; the shade models `Flat vertex
  1` and `Flat vertex 2` need `VK_EXT_provoking_vertex`, which this card
  does not use.
- **F5. A depth buffer can be compressed.** The ZLS words carry
  `Compress` from the resource's layout (`agx_pack_zls_control`). Whether
  the GL driver's depth buffers are compressed was not checked; the
  renderer refuses a compressed buffer by name, so the guest seam shows
  it.
- **F6. A depth bias is still refused.** `zs::read_depth_bias` reads the
  array entry, but the units of its constant against the host's
  `depthBiasConstantFactor` were not settled.

### What this card did not show, and the split it proposes

The card is larger than one run. It shipped the renderer half, which the
guest seam needs, and proposes the rest as two cards:

- **GZ9c: the guest seam.** A guest program of ours that draws overlapping
  blended, depth-tested triangles of smooth colours with Mesa's GL driver,
  read back against a reference within GX5, as `gz7-tri` does for GZ7c,
  with the Mesa forms the host tests do not show: the compressed depth
  buffer if Mesa makes one (F5), the flat provoking vertex (F4), the depth bias (F6), and a
  depth buffer that is stored by a job with no draws (the renderer takes
  the depth and stencil attachment only for a job that draws).
- **GZ9d: derivatives and per-sample shading.** `dfdx` and `dfdy` of the
  program, including the 9 instructions of the dEQP corpus in control flow
  (GR3), and the per-sample loops of the epilog, with their tests on the
  executor.

## GZ9c: the guest seam of blending and depth (card 1799)

Measured on helios on 2026-12-08 at the commits of the branch `card-1799`.
The raw output is in `measure/gz9c/logs/`. Codes `F7` to `F10` are new and
belong to this section; `F4` to `F6` are those of GZ9b. Mesa at
`mesa-26.3.1` (commit `fec8830e`) and the Asahi fork at `asahi-7.3.4-2`
were read for facts (D3), and nothing was copied. No Apple file is in the
repo or in CI (C2).

### What the card built

- **The guest program** `hv/scripts/asahi-mesa/gz9-blend.c` (ours), built
  by `asahi-mesa.sh`. An OpenGL ES 3.0 context, a linear RGBA8 buffer of
  128 by 64 and a `GL_DEPTH_COMPONENT32F` renderbuffer, compression left
  on. Five frames, each read back with `glReadPixels`:
  1. the colour and the depth (0.5) cleared, nothing drawn, `glFinish`: a
     render job with no draws that stores the depth buffer;
  2. only the colour cleared, so frame 1's depth is loaded: a quad at 0.75
     fails `Less`, one at 0.25 passes;
  3. one draw of two overlapping triangles of smooth colours at 0.25, the
     second blended over the first (`SRC_ALPHA`, `ONE_MINUS_SRC_ALPHA`),
     and a second draw of a third triangle at 0.75 over and beside them,
     under `LessOrEqual` with writes; every pixel whose centre is at least
     a pixel from each edge (GX5) is checked against a reference computed
     in the program (the barycentric colour at the centre, each blend
     rounded to 8 bits, the depth test), within two steps;
  4. two triangles of three vertex colours through a `flat` varying: each
     is its last vertex's colour;
  5. a quad at 0.5, then three quads at 0.5 + 64 r (r = 2^-24) under
     `Less`, with `glPolygonOffset(0, u)` for u = -48, -16 and -96.
- **The renderer** (`draw.rs`, `zs.rs`, `vulkan.rs`, `queue.rs`):
  - F4: a CF binding of `Flat vertex 2` is a flat input of the host's last
    vertex: the draw pipeline takes
    `VkPipelineRasterizationProvokingVertexStateCreateInfoEXT` with
    `LAST_VERTEX` (`VK_EXT_provoking_vertex`, enabled where the device has
    `provokingVertexLast`, else such a draw is refused by name). `Flat
    vertex 1`, and flat bindings of both the first and the last vertex in
    one fragment shader, are refused by name.
  - F6: a draw with `Depth bias enable` reads the entry of the job's depth
    bias array that `Depth bias/Scissor` names and sets it as dynamic
    state (`DEPTH_BIAS_ENABLE`, `DEPTH_BIAS`): the constant, slope and
    clamp unchanged (F8). A 16-bit depth buffer's bias is refused by name
    (F9); a clamp on a device without `depthBiasClamp` too.
  - F5: a compressed depth or stencil buffer is loaded and stored. The
    fragment job's parameters give the metadata addresses (`z_load_comp`,
    `z_store_comp`, `s_load_comp`, `s_store_comp` at 0xa0 to 0xd8 of
    `JobParameters1`, F7). The values are in the buffer's GPU tiling, as
    GD6's form holds them (`GZ10-REPORT.md` F3); a load accepts a tile
    whose metadata is the uncompressed mode or zero and refuses any other
    mode by name (`zs::check_plain`); a store marks every tile of the
    buffer uncompressed (`Miptree::mark_uncompressed`).
  - A job with no draws stores the depth and stencil buffers it names:
    what it loaded, else the background's clear values, moved on the CPU
    without the device (`zs_without_draws`), with a log line the seam
    asserts.
- **Tests that need no device**, in the merge bar (`render_tests.rs`,
  `zs.rs`): a draw-less job stores its cleared and its loaded depth; a
  compressed depth buffer is stored with its 7 by 5 tiles marked and the
  padding tiles kept, loads from fresh metadata, and refuses a tile in a
  compressed mode; a compressed buffer with no metadata address and a bias
  on a 16-bit depth buffer are refused by name; the metadata layout and
  `check_plain` by hand.
- **The seam test**
  `blended_depth_tested_triangles_on_mesa_asahi_match_with_a_stored_depth_flat_varyings_and_a_bias`
  (`vmlab-hv-tests` `s1_apple.rs`), the recipe `just asahi-gz9c`, and
  `measure/gz9c/seam.sh`.

### Proofs

- **Seam.** On RADV `renderD129` under C2 (`flock win3d-gpu-AMD1.lock`,
  `timeout 1800`, RADV's ICD alone), guest RAM imported as a udmabuf, the
  assets built from their pins in `/home/vmlab/src/stc/b1799/assets`, at
  `23ed8b61e`: `loaded depth: 0 of 800 points are wrong`, `blend: 0 of
  6596`, `flat: 0 of 7328`, `depth bias: 0 of 1736`, `gz9-blend exit 0`, the
  test passed (1 passed, 0 failed). vmlab-hv logged `a job with no draws
  stores its depth buffer of 128 by 64` and `a compressed depth buffer of
  128 by 64 is stored with its tiles marked uncompressed (GD6)`.
- The seams of GZ6, GZ7c and GZ10d pass at the same commit on the same
  device (`measure/gz9c/logs/regress.log`, `gz10-seam.log`).
- `cargo test -p vmlab-hv-devices --lib apple::agx::` on helios: 227
  passed, 0 failed.

### Findings

- **F7. Mesa's GL driver compresses the depth renderbuffer.** A 128 by 64
  `GL_DEPTH_COMPONENT32F` renderbuffer is compressed (`Z Load Compress`
  and `Z Store Compress`, `agx_compression_allowed`), so F5 is the common
  case, not an edge. Its metadata is at its own addresses in the job,
  after the four strides.
- **F8. The hardware's bias is the host's for a float depth buffer, and
  GL's units are doubled.** Mesa's GL driver writes `offset_units * 2`
  (`agx_upload_depth_bias`), and Mesa's Vulkan driver writes the Vulkan
  constant factor unchanged for a float depth format
  (`hk_depth_bias_factor` is 1.0), so the entry is the host's constant
  factor. The seam pins both: u = -48 brings the quad 96 r forward and
  passes, u = -16 brings it 32 r and fails; a host that halved or doubled
  the entry would fail one of the two.
- **F9. A 16-bit depth buffer's bias is an integer.** Mesa sets
  `DRM_ASAHI_RENDER_DBIAS_IS_INT` for a Z16 buffer, and its Vulkan driver
  divides the constant by 2^15 or 2^16 for D16. The host's unit for D16 is
  the driver's, so the renderer refuses the case by name rather than
  guess; `VK_EXT_depth_bias_control` could make it exact.
- **F10. A clear alone is a render job with no draws.** `glClear` and
  `glFinish` submit a fragment job that stores the depth buffer and draws
  nothing; GZ9b's renderer took the depth attachment only for a job that
  draws, which would have left the buffer as it was.

### What this card did not show

- A slope-scaled bias, a clamped one and a stencil buffer from the guest
  are built but drawn by no guest program (the bias seam's quads have no
  slope).
- A tile the GPU compressed is refused, not decoded: only the model writes
  these buffers (GF16), and it writes them uncompressed.
- GZ9d (derivatives and per-sample shading) is untouched.


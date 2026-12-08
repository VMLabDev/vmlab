---
slug: phase-asahi-gz7a
kind: verification
created: 2026-12-08
card: 1742
updated: 2026-12-08 (card 1768, S3: the draw into the render pass and the triangle seam)
---

# GZ7 of phase asahi GS1, first part: the command stream's table and the VDM walk

The verification report of the first part of row GZ7 of `GS1-GPU.md`. The
codes are those of `GS1-GPU.md` and `DESIGN.md`. Codes `F1` to `F4` and
`S1` to `S3` are new and belong to this report. Mesa at `mesa-26.3.1`
(commit `fec8830e`) was read for facts (D3), and nothing was copied. No
Apple file is in the repo or in CI (C1, C2).

## The split

GZ7 is size L (6 units). GZ6, a size M, took two cards (the harness, then
the seam). This card does the part of GZ7 that needs no guest and no host
GPU, and proposes the rest as two cards:

- **S1, this card (GZ7a): GP-b steps 1 and 3 as values.** The reader of
  the 84 structures of GF11 as a table, with a test per structure, and the
  walk of a vertex job's VDM stream to a list of draws, each with the
  vertex state and the PPP state current at it (viewport, scissor and
  depth bias indices, cull, the fragment shader's words). A fuzz target for
  both (GR8).
- **S2 (GZ7b): the translator's half.** Of GP-c: `load` through the
  address table, `st_var` for the position, the pre-shader, with the
  harness of GD5 grown by the vertex and fragment shaders that Mesa's GL
  driver compiles for a one-colour triangle (the oracle script builds them
  under the drm-shim, as it builds the background programs now). Size M.
- **S3 (GZ7c): the draw and the seam.** GP-b steps 2 and 4: the walk run
  for the fragment job that follows a vertex job (GD3), the draws issued
  into the render pass between the background program and the store, a
  pipeline per pair of translated shaders and fixed state, the viewport
  and the scissor as dynamic state; the seam of the card (a triangle of one
  colour, read back inside and outside, away from the edges, GX5) and GU3.
  Size M.

## What this card built

- **The table** (`vmlab-hv-devices` `apple/agx/cmdbuf_table.rs`). The 37
  enumerations and the 84 structures of `genxml/cmdbuf.xml`, each
  structure as its name, its size in bytes and its fields; each field as
  its name, first bit, width, kind (number, flag, address, float, half,
  level of detail, enumeration), the modifier of its encoding (`minus`,
  `shr`, `log2`, `groups`) and the value it must hold, if any. A
  structure with no size in the file (`VDM Barrier`) takes the bytes of its
  last field, as Mesa's generator does.
- **The reader** (`apple/agx/cmdbuf.rs`). `Struct::unpack` holds a
  structure to what Mesa's GL driver emits (GD8): a bit no field covers
  must be zero, a fixed field must hold its value, and an enumerated field
  must hold a value that has a name. `Unpacked::get` gives a field's value
  with its modifier undone, `float` its float. `Struct::pack` writes the
  same encoding, for the tests and for the scenes that stand in for Mesa.
- **The walk** (`apple/agx/vdm.rs`, `walk`). The blocks of the stream in
  order: a PPP state update reads its record whole and applies each part
  the record's header marks, in the order of `agx_ppp_update_size`, to
  exactly the record's end; a VDM state update sets the restart index, the
  vertex shader's two words, the outputs and the vertex control word, and
  is padded to 8 bytes; an index list is one draw, direct or indexed; a
  stream link jumps, or calls with a return; a barrier may return; the
  terminate ends the walk. The result is a `Vec<Draw>`. Refused by name:
  tessellation (the block and the words), indirect draws, the index list's
  two unknown words, a direct draw that carries index buffer fields, a draw
  of no instances, and a returning barrier with no call. Limits (GR8):
  65,536 blocks, 16,384 draws, links with a return nested 8 deep, a PPP
  record of at most 255 words (the field's width).
- **The fuzz target** T13 `apple_agx_vdm` (`fuzz/fuzz_targets/`, row P81
  of `docs/reviews/fuzz-coverage.md`). Its body `agx::vdm_fuzzing::one`
  reads every structure from the input's start, the input as a PPP record,
  and walks the stream with the input as the context's only memory. The
  tests run it over 3,000 mutations of a one-triangle stream in the form of
  Mesa's, in the merge bar.

The renderer does not draw yet: the walk is not called by a job (S3).

## Proofs

- **A test per structure** (`apple/agx/cmdbuf_tests.rs`): 84 tests, one
  for each structure, generated from one list, and a test that the list
  and the table both have exactly the 84. Each checks the structure's size,
  that every field lies inside it, that the field names are distinct, that
  a flag is one bit, that a short buffer is refused, that each field reads
  back as the value its encoding means at 0, 1, all ones and a pattern (for
  an enumeration, at each named value) with the fields it does not overlap
  unchanged, that `encode` undoes `decode`, that an unnamed enumeration
  value, a fixed field at another value and each bit no field covers are
  refused.
- **Worked examples**: the barrier Mesa puts first in a batch, the VDM
  state update of a changed vertex shader with its words, the direct draw
  of three vertices, a PPP state update, a stream link with a return, a
  viewport and a scissor of 100 by 70, a half and a level of detail, all
  written out by hand from the bit positions. The USC `Uniform` and
  `Texture` words and the PBE that `target.rs` already decodes on its own
  (GZ5, GZ6) read the same through the table.
- **The walk** (`apple/agx/vdm_tests.rs`): one triangle as Mesa's GL
  driver emits it (the batch's barrier and fixed state, the vertex shader,
  the viewport and scissor, the fragment shader and rasteriser state, one
  direct draw, the terminate) is one draw with all of that state; a second
  draw keeps the state the first had and sees what changed between them;
  an indexed draw with primitive restart; links that jump, call and
  return; each refusal by name; a PPP record one word too long or too
  short; and each limit.

On helios, `cargo test -p vmlab-hv-devices --lib apple::agx::` passed 154
tests and failed none, and `cargo check` of `fuzz/` with `--cfg fuzzing`
compiled T13 with T10 and T12. The card's result gives the command, commit,
exit code and counts of the last `just ci::check`.

## Findings

- **F1. `Index List` words come in Mesa's order, not in bit order.** The
  genxml says the order in the stream is the bit order of the flags, but
  Mesa's emitter (`agx_vdm_draw`) and its decoder put the index buffer size
  last, after the start, although its flag is bit 20. The walk follows the
  emitter.
- **F2. A VDM state update is padded to 8 bytes, the other blocks are
  not.** `agx_encode_state` writes four zero bytes after the vertex
  control word, and the decoder aligns a VDM state update to 8 unless the
  tessellation scale is present. A barrier is 4 bytes and leaves the next
  block 4-aligned.
- **F3. The terminate is 32 bytes**, of which the walk reads the first
  word. A stream that ends exactly at a page boundary before the rest would
  fault on a longer read.
- **F4. The holding to Mesa's emission is strict.** A set bit that no
  field covers refuses the job. This is GD8, and the GL driver writes every
  structure through the same table, but no stream of a running Mesa has
  been walked yet: S3's seam is the first that will. If Mesa sets a bit the
  genxml does not name, the refusal says which structure, byte and bits.

## What this card did not show

- No stream that a running Mesa wrote: the streams of the tests are written
  here in Mesa's form from its sources. S3 walks the guest's.
- Nothing is drawn, and GU3 is not measured (S3).
- The CDM stream's structures are in the table and tested, but no walk
  reads them (outside GS1).

## S2 (GZ7b): the vertex half of the translator (card 1767)

Measured on helios on 2026-12-08 at the commits of the branch `card-1767`.
Codes `F5` to `F9` are new and belong to this section. Mesa at
`mesa-26.3.1` (commit `fec8830e`) was read for facts (D3), and nothing was
copied. No Apple file is in the repo or in CI (C2).

### What the card built

- **The corpus** (`hv/scripts/agx-oracle/tri.c`, run by `agx-oracle.sh`,
  kept as `vmlab-hv-agx/tests/corpus/tri.jsonl`): the shaders of a
  one-colour triangle as Mesa's GL driver makes them (F5). A vertex shader
  is the API shader lowered by the passes of `agx_compile_variant` in its
  order, Mesa's VS prolog (`agx_nir_vs_prolog`) for the vertex elements,
  and the two joined by Mesa's own `agx_fast_link`. A fragment shader is
  Mesa's prolog (`agx_nir_fs_prolog`), the API shader with its colour
  lowered to the epilog, and Mesa's epilog (`agx_nir_fs_epilog`), fast-linked
  the same way, with the GL driver's keys for one sample and the default
  blend state. Each line carries the linked code, the main part's preamble
  apart (the pre-shader, F6), the promoted constants (F7) and the uniform
  layout. Seven programs: positions of 4, 2 and 3 floats (the last with a
  stride of 20), a position scaled by a product of two uniforms that Mesa
  computes in the pre-shader, and a constant or a uniform colour into
  RGBA8 or BGRA8.
- **The table** (`isa.rs`): `load`, the memory load of AGX2, with its
  64-bit base (registers or uniforms), its index (a 32-bit register,
  zero-extended or `.sx`, or a 16-bit immediate), shift, format, mask,
  coherency and wait group.
- **The vertex stage** (`translate/vertex.rs`): `Stage::Vertex` runs the
  linked program once per vertex. `r5` and `r6` start as `VertexIndex` and
  `InstanceIndex`. `load` reads guest memory by GPU address through the
  address table of GD4, in the layout of the renderer's `address_table`
  (`vulkan.rs`), by device address (`PhysicalStorageBuffer64`, the table's
  address and that of eight zero bytes in 16 bytes of push constants). A GPU
  address that maps nothing reads 0 through the zero bytes, with no branch;
  a component that is not word-aligned is put together from two words. Of
  the formats, `i8`, `i16` and `i32` are taken and the converting ones are
  refused by name (F8). `load` is refused outside a vertex program,
  because only a vertex program's pipeline carries the address table, and
  the renderer also refuses a background or end-of-tile translation that
  declares push constants (review of card 1767). `st_var` of UVS indices 0 to 3 is `Position` and of
  the point size's index (`Bindings::uvs_point_size`, 4 in Mesa's layout)
  `PointSize`; a user varying is refused by name. The pre-shader is
  translated in front of the main program, as GZ6 does for the background
  programs, and `program::from_parts` puts a program together from the two
  pieces of guest memory that the USC words' `SHADER` and `PRESHADER`
  name.
- **The executor** (`exec.rs`): vertex inputs and outputs, push constants
  and device-address loads against a memory given by the test.
- The fuzz body of T12 also translates its programs for the vertex stage.

### The harness and its count

`cargo test -p vmlab-hv-agx --test tri` checks each program: D, every
line of the linked code and of the pre-shader equals Mesa's disassembly;
S, both decode, each to its `stop`; T, it translates; V, `spirv-val`
accepts the module (Vulkan 1.2 for one that reads memory, 1.0 otherwise);
E, the executor computes the GL shader's meaning. For a vertex shader E
runs at vertices 0, 1, 2, 7 and 20 with two uniform sets: the vertex buffer
lies across a page boundary, its pages at device addresses apart and in
the other order, and the bytes that are no attribute are `0xdeadbeef`.
`Position` must be the attribute with the missing components 0 and 1,
scaled for the scaled program, z moved by the clip control coefficient
(`z + c (w - z)`, F9), and vertex 20, past the clamp, vertex 0's; the
point size the uniform. For a fragment shader E checks the colour output.

| What | Count |
| --- | --- |
| programs | 7 (4 vertex, 3 fragment) |
| instructions decoded, each matched to Mesa's line | 76 |
| modules `spirv-val` accepts | 7 |
| vertex runs checked | 40 |

A second test shows that E fails a wrong stride. Unit tests
(`translate/vertex_tests.rs`, 13) cover `load` (Mesa's encoding and line,
each vertex through the table, an unmapped page, a VA in another 32 MiB, a
VA past 39 bits, a page boundary, an unaligned address, an immediate and
a sign-extended index, a refused converting format, a refused index
encoding), `st_var` (the position and the point size, a user varying and a
fragment program refused) and the pre-shader (it runs ahead of the main
program and replaces the uniform it writes), and `r5` and `r6`. GZ8's
sweep of Mesa's encodings now also matches the memory `load` lines; the
`load` of a texture or sampler state slot shares the display and stays
outside the table.

On helios `cargo test -p vmlab-hv-agx` passed every test (lib 26, and the
harnesses `alu`, `bg_eot`, `deqp`, `tri`, `vary`). `agx-oracle.sh`, run again from
the pushed branch in the work folder `/home/vmlab/src/stc/b1767/work`,
wrote all five corpora (`bg_eot`, `alu`, `encodings`, `vary`, `tri`) byte
for byte as the repo holds them. The card's result gives
the command, commit, exit code and counts of the last `just ci::check`.

### Findings

- **F5. The GL driver's shaders are linked from parts.** The vertex
  shader the hardware runs is the VS prolog, which fetches the attributes
  (`load` from `du0`, the vertex buffer's base at uniform halves 0 to 3,
  with the stride as the load's shift where it can be), followed by the
  API shader's main part. The fragment shader is prolog, main part and
  epilog; the epilog writes the tile. Two lowerings of that path live in
  the gallium driver (`agx_nir_lower_sysvals`, `agx_nir_layout_uniforms`),
  so the oracle puts the main part's system values at fixed uniform halves
  instead, which is the form those passes give them.
- **F6. The pre-shader is the main part's preamble, outside the linked
  code.** `agx_fast_link` copies only the main runs; the USC words name the
  preamble in the main part's own binary. None of the six plain programs
  has one; a product of two uniforms gets one (`fmul r0, u7, u8`,
  `mov u9, r0`).
- **F7. A constant colour is a uniform.** With `promote_constants`, Mesa
  moves the constants of the main part into uniforms (`u12` to `u14` for
  the colour) that the USC words fill from the binary's read-only data
  (`agx_rodata`). The renderer must push them like any other uniform.
- **F8. Normalized 8- and 16-bit attributes use converting loads.** Mesa's
  VS prolog loads a float or 32-bit attribute as `i32`, but an 8- or
  16-bit normalized one with the converting format (`u8norm`, `u16norm`,
  `agx_nir_lower_vbo`). Those are refused by name here and are left for
  later work.
- **F9. The GL driver always writes the point size and moves z.** Every
  vertex shader writes UVS index 4 from a uniform (the fixed point size of
  `agx_nir_lower_point_size`), and `nir_lower_clip_halfz_dynamic` adds
  `c (w - z)` to z with `c` a uniform. The prolog also clamps the vertex
  number to the attribute's clamp uniform (`csel r0, u2, r5, 0, r5, ult`)
  at the robustness level the GL driver uses by default, so a renderer must
  give that uniform the buffer's last vertex. The NIR pass read for facts
  clamps only from robustness level GL up; why the default level clamps
  too was not settled.

### What this card did not show

- No translated vertex shader has run on a Vulkan driver: the modules run
  on the executor. The draw, the pipeline and the push constants of the
  renderer are S3 (GZ7c), which also gives the translation its
  `uvs_point_size` and the address table at a draw.
- User varyings (`st_var` past the point size) and the link to the
  fragment shader's coefficient bindings are not built (GZ7c, GZ9).
- Converting loads (F8), instanced attributes (the instance divisor's
  division is in the prolog's arithmetic and was not in the corpus) and
  more than one vertex buffer are not in the corpus.

## S3 (GZ7c): the draw into the render pass and the triangle seam (card 1768)

Measured on helios on 2026-12-08 at the commits of the branch `card-1768`.
The raw output is in `measure/gz7c/logs/`. Codes `F10` to `F13` are new and
belong to this section. The Asahi fork at `asahi-7.3.4-2` and Mesa at
`mesa-26.3.1` were read for facts (D3), and nothing was copied. No Apple
file is in the repo or in CI (C2).

### What the card built

- **The walk runs for the fragment job** (GD3, `vulkan.rs`). A vertex job
  leaves its VDM stream in a queue of its context; the fragment job that
  follows takes the oldest and walks it. The kernel queues a render's
  vertex job first and the fragment job waits for it on a barrier, so the
  oldest stream is the job's. At most 16 streams wait per context (GR8).
- **The draws as values** (`apple/agx/draw.rs`, `plan`). For each draw of
  the walk: the topology, the vertex shader that the VDM state's USC words
  name and the fragment shader that the PPP state's name, each decoded with
  its pre-shader, translated once a job and its uniform words read once
  (F10); the viewport, the scissor of the job's scissor array, culling,
  and the index buffer of an indexed draw, copied from guest memory as 16-
  or 32-bit indices. Refused by name before the device opens (GD8): line
  loops and quads, a depth or stencil test or a depth bias (GZ9), more than
  one viewport, a fragment shader that reads varyings, the tile or textures
  (GZ9b, GZ10), a vertex shader that names textures, a primitive restart in
  a list or with an index other than all ones, more than 64 MiB of indices.
  A rasterizer discard, an empty scissor or a viewport of no area draws
  nothing.
- **The draws in the render pass** (`vulkan.rs`, `record_draw`): after the
  background program's full-screen triangle and before the end of the pass
  that the write-back stores, in the order of the stream. A pipeline per
  pair of translated shaders and fixed state (the topology, the primitive
  restart, the attachment formats, the push constants), cached, at most 256
  (GD7, GR8). The viewport, the scissor, the cull mode and the front face
  are dynamic state. Each shader's uniforms are a block of one buffer of
  the job; set 0 is the fragment shader's, set 1 the vertex shader's
  (`translate::VERTEX_SET`, F11). The address table of GD4 is in 16 bytes of
  push constants that both shaders see (F12).
- **The guest program** `hv/scripts/asahi-mesa/gz7-tri.c` (ours), built by
  `asahi-mesa.sh` beside `gz6-clear`. For each layout, linear and
  GPU-tiled, it clears an RGBA8 buffer of 100 by 70 and draws with one
  `glDrawArrays` two triangles of one uniform colour from a vertex buffer:
  on the left counter-clockwise, on the right clockwise, with back faces
  culled. It reads every pixel back and checks 11 points away from the
  edges (GX5).
- **The seam test**
  `a_gl_triangle_on_mesa_asahi_is_drawn_and_its_back_face_culled_in_both_layouts`
  (`vmlab-hv-tests` `s1_apple.rs`) and the recipe `just asahi-gz7c`.

### Proofs

- **Seam.** On RADV `renderD129` under C2 (`flock win3d-gpu-AMD1.lock`,
  `timeout 1800`, RADV's ICD alone), guest RAM imported as a udmabuf, at
  `b8199d821` and again at `84ac49f74`: `linear: 0 of 11 points are wrong, 1120 pixels are the
  triangle's colour`, the same for `gpu-tiled` (modifier
  `0xc00000000000001`), `gz7-tri exit 0`; the test passed (1 passed, 0
  failed). Inside the counter-clockwise triangle the pixels are its colour
  255 0 128 255, inside the culled one and outside both the clear colour
  64 128 191 255. The assets are those of `just asahi-gz3` built from their
  pins in the work folder `/home/vmlab/src/stc/b1768/assets`
  (`measure/gz7c/seam.sh`).
- **On the host, through the job engine** (`apple/agx/render_tests.rs`),
  with the shaders of the corpus of GZ7b (`pos2`, `uniform`) and the clear
  of GZ6: the triangle drawn between the clear and the store with a
  clockwise one culled, and drawn too when culling is off; the scissor of
  a draw clipping it to the left half; a draw of quads refused by name with
  nothing written. `measure/gz7c/run.sh` ran the tests of `apple::agx` at
  `0c219e26c`: on lavapipe (Arch `vulkan-swrast` 26.3.1) 197 passed, 0
  failed; on RADV `renderD129` under C2 the render tests passed, 24 passed,
  0 failed. In `ci::check` the render tests print `SKIP`, as helios has no
  software Vulkan (`GZ5-REPORT.md`); the refusal needs no device and runs.

### GU3: the time of a frame by part

The first part, the walk and the translation, measured by the renderer
(`VulkanRenderer::timing`) on the host test's job of two draws, printed by
the test: 766 us on lavapipe and 749 us on RADV, against 23.0 ms and 8.7 ms
for the render pass with its write-back, which includes making the
pipeline of the first job. The translation is a small part of a frame of
one draw. GZ11 measures the whole frame.

### Findings

- **F10. Both pipes have one USC heap.** The kernel fills
  `usc_exec_base_ta` of the vertex job and `usc_exec_base_isp` of the
  fragment job from the same field of the queue (`queue/render.rs`), so the
  fragment job's base names the vertex shader's USC words too.
- **F11. A draw needs two uniform buffers.** The translation put every
  module's uniform buffer at set 0, binding 0. A draw binds a vertex and a
  fragment module in one pipeline, so a vertex module's bindings are now in
  set 1. The executor of GD5 does not look at sets, so the harnesses are
  unchanged.
- **F12. The GL driver's fragment shader loads its uniforms.** The first
  guest run refused the job: the fragment shader's pre-shader has a
  `load`, which GZ7b allowed only in a vertex program. The corpus of GZ7b
  puts the main part's values at fixed uniform halves (F5), so it did not
  show this. The draw now gives both shaders the address table; a `load`
  stays refused in a compute program (an end-of-tile program's dispatch has
  no table), and the renderer still refuses a background program that
  reads memory.
- **F13. `Front face CCW` is gallium's winding, rows down.** The second
  guest run drew the culled triangle and culled the drawn one. Mesa's
  state tracker flips GL's `front_ccw` for an FBO, whose rows run up
  (`st_atom_rasterizer.c`), and the GL driver writes gallium's value
  (`agx_state.c`). Under a viewport that gives the host the guest's
  framebuffer coordinates the bit is Vulkan's `COUNTER_CLOCKWISE`.

### What this card did not show

- One draw state per job in the seam; indexed draws, primitive restart,
  points and lines are built and refused by name where the host differs,
  but no guest program has drawn them.
- Varyings, depth, stencil and blending are refused (GZ9, GZ9b), textures
  (GZ10). The region clips are not applied: Mesa derives them from the
  same viewport and scissor that the draw is clipped to.
- In the copy fallback of GD4 (a region of RAM that does not import), the
  pages a shader loads from are not copied, so its loads read zeros. Both
  devices on helios import guest RAM.

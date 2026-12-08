---
slug: phase-asahi-gz7a
kind: verification
created: 2026-12-08
card: 1742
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

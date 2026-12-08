---
slug: phase-asahi-gz17b
kind: verification
created: 2026-12-08
card: 1824
---

# GZ17b of phase asahi GS2: Mesa's own kernels, first group

The verification report of the second half of row GZ17 of `GS1-GPU.md`
(S2 of `GZ17-REPORT.md`). The codes are those of `GS1-GPU.md`. Codes `F1`
to `F6` and `P1` to `P3` are new and belong to this report. Mesa at
`mesa-26.3.1` (commit `fec8830e`) was built and run as a program under its
asahi drm-shim, and its sources were read for facts (D3). Nothing of Mesa
was copied: the corpus is the output of Mesa's build, and the references are
ours, written from what each kernel is for. No Apple file is in the repo or
in CI (C1, C2).

## What this card built

- **The oracle** (`hv/scripts/agx-oracle/libagx.c`, `libagx.py`, a step of
  `agx-oracle.sh`): a program linked against the same Mesa build as
  `cs.c` walks `libagx_g13g[]` and prints each of its 62 variants as a
  corpus line: the header `agx_precompiled_kernel_info` (offsets, registers,
  workgroup size, bytes of local memory, the constants it maps as uniforms),
  the code, and Mesa's disassembly of the preamble and the main part.
  `libagx.py` joins the names, the variant's compile-time arguments and the
  packed argument structure of each kernel from `libagx_shaders.h`.
  `libagx --layout` prints the offsets of the structures of libpoly and
  libagx that the kernels reach by pointer. The corpus is
  `tests/corpus/libagx.jsonl.gz` and `libagx_layout.json`.
- **The harness** (`hv/crates/vmlab-hv-agx/tests/libagx.rs`): a launch
  maps the argument structure as uniforms from `u0` and the variant's
  constants at their base uniform (F1), runs the translation over whole
  groups with the global size in its push constants, against a memory whose
  pages are found through the address table of GD4, and compares every word
  of every mapped page with what the reference leaves in a copy of the same
  memory.

## Proofs

On helios, `cargo test -p vmlab-hv-agx --test libagx` (debug build), and
in `just ci::check`:

- `every_variant_decodes_as_mesa_prints_it`: D for 61 of the 62 variants,
  every line equal to Mesa's; the helper does not decode (F6). T: 43
  variants translate. Each refused kernel is named with the words of its
  refusal (`REFUSED`), and the test fails when one more or one less is
  refused.
- `kernels_compute_what_their_references_compute`: E for **20 kernels of
  29, 22 variants**, 47 s:

| Kernel | What the reference checks |
| --- | --- |
| `fill`, `copy_uint4`, `fill_uint4` | the words of a ragged launch, a 2D launch with a layer stride |
| `predicate_indirect` (both) | draws copied below the count with a stride, zeros past it, 4 and 5 words |
| `draw_without_adj` | three primitives with adjacency, an index buffer moved to its first vertex |
| `increment_ia` | the counters for four primitives, some pointers null |
| `increment_ia_restart` | one group of 1,024: the indices that are not the restart index, 16 and 32 bits, the primitives of each run |
| `gs_setup_indirect` | grids, primitives, the draw of each of the four shapes, three heap allocations |
| `prefix_sum_geom` | 2,500 rows of two words: two whole passes of 1,024 and a remainder, one group a word |
| `prefix_sum_tess` (both) | prefix sums of 1,500, 37 and 600 counts, the heap allocation, the indexed draw, the clipper counters |
| `tess_setup_indirect` | the patches, one heap allocation, the grids of the three stages, the control counter |
| `copy_query` | availability by word and by mark, occlusion slots, 32 and 64 bits, partial results |
| `reset_query`, `copy_query_gl` | the three pools; every value type, boolean size and saturation |
| `copy_xfb_counters`, `increment_statistic`, `increment_cs_invocations`, `write_u32s`, `copy_timestamp`, `write_u32` | their words |

## GU8, for the kernels

The 62 variants reach 62 mnemonics of Mesa (the test prints the counts).
Among them `shuffle` 85, `ballot` 78, `simd` 19, `barrier` 49, `atomic`
81, `latomic` 1, `lload` and `lstore` 29 each, `imgw` 24 (`fast_clear`),
and `while`, `jmp_any` and `jmp_none` loops. The helper alone reaches
`doorbell`, `jmp_if_skipping_doorbell`, `map` and `unmap`.

## GR10

No kernel is refused by GR10. The prefix sums of 1,024 threads, with their
subgroup scans, broadcasts from lane 31 and barriers inside a loop
(`poly_work_group_scan_inclusive_add`), translate and equal their
references, as do the kernels whose compiled asserts hold ballots and
shuffles under a selection (F2).

## Findings

- **F1. A launch's arguments are uniforms.** `agx_launch_precomp`
  uploads the packed structure and maps it from `u0`
  (`agx_usc_words_precomp`); the variant's constants (`rodata`) are mapped
  at its base uniform from the bytes of its code, as for the programs of
  GF13. The renderer must do both for a precompiled kernel; the harness
  does.
- **F2. Mesa compiles the kernels' asserts.** `fill` and `copy_uint4`
  carry an abort path: an `atomic` on a printf buffer whose address is one
  of the variant's constants, a `ballot`, a `shuffle` and a `stop` under a
  selection. The proof does not take it. A guest that does writes to that
  buffer's address.
- **F3. An 8-bit store refuses three kernels**, 15 variants:
  `copy_uchar`, `draw_robust_index` and `unroll_restart` (the indices of 8
  bits). The translator stores only `i32` (GZ14b).
- **F4. `decompress` reads its image with `smpi`** through a texture
  descriptor of the launch, so it needs the bindings of GZ16 and GZ23 in a
  kernel: 3 variants refused.
- **F5. `fast_clear` translates but has no reference yet.** It writes the
  body of a compressed image with `imgw` through a PBE descriptor and its
  metadata by address, so its reference needs the compression layout and
  an image in the harness: 15 variants.
- **F6. The helper of GX6 does not decode** (its doorbells and stack maps).
  The row leaves it out, as it leaves out the three tessellators, whose
  reference is the seam (GD16): those 6 variants translate.

## What is left, proposed

- **P1.** 8-bit and 16-bit stores by address in the translator (F3), and
  the references of `copy_uchar`, `draw_robust_index` (3 variants) and
  `unroll_restart` (11 variants).
- **P2.** The texture and PBE bindings of a kernel launch, and the
  references of `decompress` (3) and `fast_clear` (15) from the compression
  layout (F4, F5).
- **P3.** The tessellators at the seam, by the picture of the same GLES
  program (GD16), with GZ19.

With P1 and P2 the 25 kernels of the row are done.

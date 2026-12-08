---
slug: phase-asahi-gz17c
kind: verification
created: 2026-12-08
card: 1832
---

# GZ17c of phase asahi GS2: the rest of Mesa's kernels

The verification report of P1 and P2 of `GZ17b-REPORT.md`, and of the
reviewer notes N1 and N2 of #1824. The codes are those of `GS1-GPU.md` and
of `GZ17b-REPORT.md`. Codes `F7` and `F8` and `P4` are new and belong to
this report. Mesa at `mesa-26.3.1` (commit `fec8830e`) was read for facts
(D3): `libagx/copy.cl`, `draws.cl`, `geometry.cl`, `compression.cl`,
`query.cl`, `libagx_dgc.h`, `texture.cl`, `poly/cl/restart.h`,
`poly/prim.h`, `poly/geometry.h` and `u_decomposed_prims_for_vertices` of
`compiler/shader_enums.h`. Nothing of Mesa was copied. The corpus is the
one of GZ17b, unchanged. No Apple file is in the repo or in CI (C1, C2).

## What this card built

- **8-bit and 16-bit stores by address** (`translate/kernel.rs`, P1). A
  `store` of format `i8` or `i16` is a part of a word that another thread
  may write at the same time, so it is two atomics on that word in device
  scope, as `lstore` writes local memory: an AND that clears the element's
  bits and an OR that sets them. The element is placed by the format's
  size, shifted. An element that is not a multiple of its size writes
  nothing, as a 32-bit store at an address that is not a multiple of four
  writes nothing. A converting format is refused by name.
- **The references** of `copy_uchar`, `draw_robust_index` (3 variants),
  `unroll_restart` (11 variants) and `fast_clear` (15 variants), in
  `tests/libagx.rs`.
- **The bindings of `decompress`**: its preamble loads the texture
  descriptor of the compressed image into state slot 0 and the PBE
  descriptor of the uncompressed image into slot 1, from the launch's
  `images` (`compression.h`). The harness binds slot 0 as a texture and
  slot 1 as an image of the device, and the three variants translate.

## Proofs

On helios, `cargo test -p vmlab-hv-agx --test libagx` (debug build), and
in `just ci::check`:

- `every_variant_decodes_as_mesa_prints_it`: T for **61 variants of 62**.
  The one refused is the helper (F6 of GZ17b), which does not decode.
- `kernels_compute_what_their_references_compute`: E for **24 kernels of
  29, 52 variants**, 221 s:

| Kernel | What the reference checks |
| --- | --- |
| `copy_uchar` | 77 bytes between buffers that are not word aligned |
| `draw_robust_index` (3) | the six VDM words of the draw for 8, 16 and 32-bit indices: the index buffer kept, the zero page for a draw that starts past the buffer, and a copy from the heap padded with zero indices for a draw that reads past it |
| `unroll_restart` (11) | every primitive type with and without the first vertex provoking: three runs, one empty, indices past the buffer that read 0, the heap allocation and the draw; for points, a run longer than the group of 1,024 |
| `fast_clear` (15) | every block size and sample count, two images: the metadata of each tile in both words, and the eight copies of the colour at the tile's twiddled place in the body, layers strided |

- `decompress_runs_thread_zero_alone_without_the_lockstep_of_its_simd_group`
  holds F8 for the three variants of `decompress`, texel for texel at one
  sample.
- `translate::kernel::tests`: an 8-bit and a 16-bit store by 13 threads
  into neighbouring bytes of the same words keep each other's bytes and
  the bytes nothing wrote; a 16-bit store at an odd address writes
  nothing; a converting store is refused.

Of the 25 kernels of the row (the 29 without the three tessellators and the
helper), **24** are covered. `decompress` is the one left (F8).

## Findings

- **N1. No 16-bit refusal follows the 8-bit stores.** With `i8` and `i16`
  stores taken, every variant of `copy_uchar`, `draw_robust_index` and
  `unroll_restart` translates.
- **N2. `ref_copy_query` is right.** `libagx_copy_query` reads the
  availability of a query in a pool without availability words as
  `results[query] != LIBAGX_QUERY_UNAVAILABLE`, at the query's index in
  64-bit words and not at its first report (`query_report`), whatever the
  reports per query and `oq_index`. The reference reads the same word. Its
  comment now says so.
- **F5 of GZ17b was wrong.** `fast_clear` has no image instruction: it
  writes the metadata and the body with `store` by address only. The 24
  `imgw` of the corpus are those of `decompress` (8 in each variant). Its
  reference needs the twiddled layout (`libagx_twiddle_coordinates`) and
  the metadata order (`index_metadata`), and no image binding.
- **F7. Mesa's robust index copy stores words at a place that is not a
  word.** `libagx_memcpy_to_aligned` copies the bytes before the source's
  first word one by one, then stores whole words at the destination moved
  by the same number of bytes, which is not a multiple of four when the
  source is not word aligned (an 8 or 16-bit index buffer at an odd first
  index). The translation writes nothing for such a word, as for any store
  of `i32` at an address that is not a multiple of four. What the GPU does
  there is not known. The reference copies from a word.
- **F8. `decompress` needs the lockstep of its SIMD group.** Every thread
  of a group loads the tile's metadata and returns when it already marks
  the tile uncompressed. Thread 0 writes that mark at the end, with no
  barrier between: Mesa's group of 32 threads is one SIMD group, whose
  threads all load before any of them stores (`compression.cl`: "Matching
  the warp size eliminates cross-warp barriers"). The executor runs the
  threads of a group one after another to the next barrier, so thread 0
  marks the tile and the other 31 return. A host's work group promises no
  lockstep either. The translation is otherwise right at one sample: the
  half row of thread 0 is read through slot 0 and written through slot 1,
  every texel at its place, and the metadata is marked. The multisampled
  variants store through a 2D image at a place Mesa computes
  (`agx_nir_lower_texture_early`), which is the multisampled store by
  address of GZ16e.

## What is left, proposed

- **P4.** The order of a SIMD group's memory accesses in a kernel of at
  most 32 threads: a work group barrier before each device `store` and
  `atomic`, cut out of the run of instructions as GD13 cuts an exchange,
  so that every thread's earlier loads come first. It is a decision of the
  form of GD13 and changes every small kernel, so it is not taken here.
  With it, `decompress` at one sample joins the references, and the test
  of F8 fails and is replaced.
- The multisampled variants of `decompress` wait for GZ16e.
- P3 of GZ17b (the tessellators at the seam) stays with GZ19.

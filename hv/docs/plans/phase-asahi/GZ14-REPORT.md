---
slug: phase-asahi-gz14a
kind: verification
created: 2026-12-08
card: 1781
---

# GZ14 of phase asahi GS2, first part: the CDM stream and the refusal of GF31

The verification report of the first part of row GZ14 of `GS1-GPU.md`. The
codes are those of `GS1-GPU.md`. Codes `F1` to `F3` and `S1` to `S3` are
new and belong to this report. Mesa at `mesa-26.3.1` (commit `fec8830e`)
and the Asahi kernel at `asahi-7.3.4-2` were read for facts (D3), and
nothing was copied. No Apple file is in the repo or in CI (C1, C2).

## The split

GZ14 is size M on paper, but its row holds three pieces of work that each
took a card in GZ7: the walk of a stream, the translator's half with a new
harness, and the dispatch with a seam. This card does the first, and
proposes the rest as two cards:

- **S1, this card (GZ14a): GP-e as values and the refusal of GF31.** The
  walk of the CDM stream with its limits (GR8), the three modes, the grid
  of each launch with the guard's numbers, the kernel's USC word list and
  code read as GP-b reads a shader's, a fuzz target, a test per mode, and
  the compute job failing by name where it completed silently.
- **S2 (GZ14b): the kernel half of the translator and GR14.** GP-f steps
  1 and 5 for a kernel without barriers: the entry of a kernel with its
  local size, the special registers of GF23 that a kernel without
  subgroups reads, the guard of the global size, `store` through the
  address table of GD4, and the executor running many invocations. The
  harness of GD16: a corpus of kernels that Mesa compiles (a new
  `agx-oracle/cs.c`), each writing a function of its thread's place into
  a buffer, checked against the SPIR-V of the same GLSL. GR14 decided with
  the size of the executor in hand. Size M.
- **S3 (GZ14c): the dispatch and the seam.** GD9 and GD10 in `vulkan.rs`:
  a compute pipeline per translated kernel and local size, cached (GD7),
  one dispatch per launch with a barrier between them, the indirect words
  read after the dispatch before them, the stores reaching guest RAM through
  the import or written back after a copy (GD4), the stamp after the last
  dispatch. The seam: a GLES 3.1 program in the guest dispatches a compute
  shader that fills a storage buffer, directly and indirectly, and reads it
  back. It follows GZ7c, whose seam brings the guest's draw path up. Size M.

## What this card built

- **The walk** (`vmlab-hv-devices` `apple/agx/cdm.rs`, `walk`). The blocks
  of the stream in order: a launch is its two words and then its sizes by
  mode (`Direct`: global and local size; `Indirect global`: an address and
  a local size; `Indirect local`: an address); a barrier ends the dispatch
  before it; a stream link jumps, or calls with a return; a stream return
  goes back; the terminate ends the walk. The result is a `Vec<Launch>`,
  each with its place, its register counts, its kernel's word list
  relative to the job's USC base, and its sizes. Refused by name: a barrier
  with its `Returns` bit, a return with no call, an unknown block type, and
  every bit the table does not cover (so the word of G14X's multi-cluster
  GPUs, which the M1 does not have). Limits (GR8): 65,536 blocks, 16,384
  launches, links with a return nested 8 deep.
- **The grid** (`cdm::grid`). A direct launch's sizes, or an indirect
  launch's words read from guest memory when it is called, which the
  renderer does after the dispatches before it have finished (GD10). The
  groups are the global size divided by the local size and rounded up; a
  grid with a global size of 0 on an axis is no dispatch; `is_ragged` says
  when the guard of the global size has threads to stop. Limits: a local
  size of 1 to 1,024 threads (GH7), at most 65,535 groups on an axis (the
  Vulkan minimum of `maxComputeWorkGroupCount`), a global size that fits
  32 bits.
- **The compute job** (`apple/agx/compute.rs`). The start operation of
  `RunCompute` now also reads `usc_exec_base_cp` (`JobParameters1` +0x30,
  `Job::usc_base`). The renderer walks the job's stream through its
  context, reads each launch's grid, and for a launch with threads reads its
  kernel: the USC word list at the USC base and the code its `Shader` and
  `Preshader` words name, through the readers of GZ6. That launch then fails
  the job by name, with its place and its grid ("kernels are not run yet").
  A job whose stream has no launch with threads completes.
- **The fuzz target** T15 `apple_agx_cdm` (`fuzz/fuzz_targets/`, row P83 of
  `docs/reviews/fuzz-coverage.md`). Its body `agx::cdm_fuzzing::one` walks
  the stream with the input as the context's only memory and reads the grid
  of each launch. The tests run it over 3,000 mutations of a stream of the
  three modes, in the merge bar. It found F3 before the first commit was
  checked.

## Proofs

`apple/agx/cdm_tests.rs`, 13 tests:

- a test per mode: `Direct` (`glDispatchCompute(3, 2, 1)` of 8 by 4
  threads as the GL driver writes it, with the batch's first barrier and
  the barrier after the launch: one launch, its counts, its kernel, three
  by two groups), `Indirect global` (the words read when the grid is asked
  for, not at the walk; five by two groups of 16; zero groups is empty; a
  count past 32 bits of threads refused), `Indirect local` (a vertex shader
  as a kernel, 100 vertices by 3 instances in groups of 64, as
  `agx_launch_gs_prerast` launches it; an unmapped word refused);
- a ragged global size, launches of three modes in stream order at their
  places, a stream of no launch, links that jump, call and return (mark D:
  the GL driver writes none);
- each refusal by name, each grid limit at and past its value, each walk
  limit;
- the block types and modes against the table;
- the compute job at the renderer: a stream of only the barrier completes,
  a launch of no threads is skipped, the next launch's kernel is read and
  the job is refused with its place and grid, a word list that maps nothing
  and a stream the walk refuses each fail by name;
- the fuzz body over 3,000 mutations.

On helios `cargo test -p vmlab-hv-devices --lib apple::agx::` passed 207
tests and failed none. The card's result gives the command, commit, exit
code and counts of the last `just ci::check`.

## Findings

- **F1. The words of `Indirect global` are counts of thread groups.** GF21
  says "three words of global size", which reads as threads, as in a direct
  launch. They are the group counts: the GL driver passes the guest's
  indirect dispatch buffer straight through (`agx_launch_grid`,
  `agx_grid_indirect`), and uses the same address as the table of
  `load_num_workgroups` (`agx_launch`), where a direct launch uploads the
  global size divided by the local size. `Indirect local` is different:
  its six words are a global size in threads and a local size
  (`poly/geometry.h`, `poly_vertex_params`). The walk follows this.
- **F2. The USC base of a compute job is in its own parameters.**
  `usc_exec_base_cp` sits at +0x30 of the compute job's `JobParameters1`,
  after the preemption buffer, the stream base and four more preemption
  buffers (GW1, `fw/compute.rs`). A launch's `Pipeline` is relative to it,
  as a fragment program's is to `usc_exec_base_isp`.
- **F3. The thread count of a group can pass 64 bits.** The product of the
  three 32-bit axes of a local size is up to 2^96. The first version of the
  limit multiplied in 64 bits, and the fuzz body's mutations overflowed it
  in a test build. The limit now saturates.

## What this card did not show

- No kernel is translated or dispatched, and no guest program ran a
  compute shader: a compute job with work now fails by name (S2, S3).
- No stream that a running Mesa wrote was walked: the streams of the tests
  are written here in the form of Mesa's from its sources (S3's seam is the
  first).
- GR14 is not decided: it needs the size of the executor, which is S2's.

S2 and S3 are reported in `GZ14b-REPORT.md` and `GZ14c-REPORT.md`.

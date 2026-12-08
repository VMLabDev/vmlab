---
slug: phase-asahi-gz17
kind: verification
created: 2026-12-08
card: 1802
---

# GZ17 of phase asahi GS2: subgroup instructions, first part

The verification report of the first part of row GZ17 of `GS1-GPU.md`.
The codes are those of `GS1-GPU.md`. Codes `F1` to `F7` and `S1` to `S2`
are new and belong to this report. Mesa at `mesa-26.3.1` (commit
`fec8830e`) was read for facts (D3) and run as a program under its asahi
drm-shim, as in GZ14b. The semantics of the subgroup instructions are also
from the applegpu documentation (Dougall Johnson, `docs.html`), read for
facts. Nothing of either was copied. No Apple file is in the repo or in CI
(C1, C2).

## The split

The row has two halves of about the same size, and this card did the
first:

- **S1, this card: GP-f step 3 (GD13).** The subgroup instructions in the
  decoder, the exchange of GD13 in the translator with the obligations of
  GR10, the group instructions of SPIR-V in the executor, and the harness
  of the card's proof for them: each ballot, shuffle mode and subgroup
  operation on generated inputs with threads masked off, and two prefix
  sums of 1,024 threads.
- **S2 (GZ17b): the 29 kernels of GF26 through the harness.** Not started.
  Each kernel needs its own corpus line, its argument structure laid out in
  guest memory, and a reference of ours on the host CPU (GD16). The
  facts measured for it: the build of the oracle already makes
  `src/asahi/lib/libagx_shaders.c`, which holds 62 precompiled variants of
  the 29 kernels for the M1 (`_g13g`), each a header of
  `agx_shader_info` followed by the code. S2 needs an oracle program of
  ours, linked against the same build as `cs.c`, that walks
  `libagx_g13g[]` and prints each variant as a corpus line (code, offsets,
  disassembly, the argument structure from `libagx_shaders.h`). The
  instructions those kernels reach (GU8 for the kernels) and which of them
  GR10 refuses are S2's to count.

## What this part built

- **The instructions** (`vmlab-hv-agx`, `isa.rs`): `ballot` (the alias of
  the mask of the active threads), `icmp_ballot`, `fcmp_ballot`, `shuffle`,
  and the subgroup arithmetic `quad` and `simd`, with the enumerations
  `QUAD`, `SHUFFLE_OP` and `SUBOP` of AGX2. Every line of the corpora
  prints as Mesa's disassembler prints it.
- **The exchange of GD13** (`translate/subgroup.rs`): a kernel with a
  subgroup instruction gets one `Workgroup` array of three words a thread
  and one more word (`exchange_bytes`). At an instruction every thread of
  the group writes its operand, its second operand (the index of a
  `shuffle`) and whether it is active, passes a control barrier, reads the
  slots of its subgroup of 32 or its quad of four in the order of the thread
  index, computes the result, and passes a second barrier. A thread is
  active when the execution flag of slice 2 is set and it is inside the
  global size; the guard of the global size clears a flag instead of
  returning in such a kernel, as for a barrier (GZ15).
  - `ballot`: bit `k` for each active thread `k` whose comparison holds;
    the quad form gives the four bits of the quad from bit 0 (its result is
    16 bits and Mesa only compares it with zero).
  - `shuffle`: the GPU's choice of one lane in each quad, the OR of the low
    two bits of the index of every thread of that quad, active or not,
    which is why Mesa keeps the index of an inactive thread zero in `r0h`
    (`agx_lower_divergent_shuffle.c`). The emulation reads each thread's own
    registers, which an inactive thread keeps, so it computes the same. The
    quad form and its `xor` (`quad_swap_*`). The SIMD `xor`, `up` and
    `down` and `rotate` are lowered by Mesa (`lower_relative_shuffle`) and
    refused by name.
  - `quad` and `simd`: the twelve operations folded in lane order over the
    active threads, with `prefix` the exclusive scan from the operation's
    identity; a 16-bit operand in 16 bits, a half float for the float
    operations.
  - The registers `active_thread_index_in_quadgroup`,
    `total_active_threads_in_quadgroup`,
    `active_thread_index_in_simdgroup` and
    `total_active_threads_in_simdgroup` by exchange;
    `thread_index_in_simdgroup` and `simdgroup_index_in_threadgroup` from
    the thread index.
- **GR10 by construction** (`translate/flow.rs`): an exchange and a thread
  group barrier are never left inside a selection. A run of instructions is
  cut before them and opened again after, as for a derivative (GR3), and
  only the exchange's write runs under the execution flag. A loop that
  holds an exchange or a barrier, at any depth, repeats while any thread of
  the group is active (`Tx::group_any`, one exchange of a word in three
  barriers), so every thread of the group reaches each of its exchanges.
  An inactive thread that goes round again runs only control flow
  instructions, which leave it inactive. A subgroup instruction outside a
  kernel is refused by name.
- **The renderer** (`vmlab-hv-devices`, `compute.rs`,
  `vulkan_kernels.rs`): a dispatch carries `exchange_bytes`, and a kernel
  whose local memory and hidden array together pass the device's
  `maxComputeSharedMemorySize` is refused by name (GD11, GD13).
- **The executor** (`exec.rs`, `exec_group.rs`): the non-uniform group
  instructions of SPIR-V and the subgroup built-ins, with GD13's subgroup of
  32 in the order of `LocalInvocationIndex`, so that a GLSL kernel's own
  SPIR-V is the reference of its translation. An invocation stops at a group
  instruction as at a barrier; the invocations of one subgroup stopped at
  one instruction are its active ones and get their results together. Also
  `FindILsb`, and a bitcast to a 16-bit integer that keeps its width (F7).

## The corpus

`agx-oracle/sg/` holds 17 GLSL kernels, compiled by glslang and Mesa's
compiler as the compute kernels are (`agx-oracle.sh`,
`tests/corpus/sg.jsonl`). Their inputs are the generated words of `IN`
(`input` of `tests/cs.rs`), and most run under a mask of those words that
turns threads off:

| Kernel | What it shows |
| --- | --- |
| `sg_ballot`, `sg_ballot_float` | a ballot of an integer and of a float comparison under a mask, the first in a ragged launch |
| `sg_active` | the count of active threads, the elected one, the index among the active ones, the lane, the subgroup and their number, ragged, groups of 128 |
| `sg_vote` | `subgroupAll`, `subgroupAny`, `subgroupAllEqual` under a mask |
| `sg_broadcast` | a broadcast from lane 5 (ragged) and from the first active thread under a mask |
| `sg_shuffle`, `sg_shuffle_masked` | shuffles by a lane, by XOR, up and down; a shuffle under a mask to the next active thread |
| `sg_reduce`, `sg_mul`, `sg_scan` | every integer reduction, the product (lowered to shuffles), inclusive and exclusive scans |
| `sg_float` | float sums, scans, product, minimum and maximum |
| `sg_quad`, `sg_clustered` | the quad broadcast and the three swaps; the reductions of a quad under a mask |
| `sg_loop` | a reduction and a ballot inside a loop each thread leaves at its own iteration |
| `sg_scan_1024`, `sg_scan_loop_1024` | prefix sums of a group of 1,024 threads: subgroup scans, local memory and barriers; the second with a broadcast from lane 31 and barriers inside a loop of a count read from memory, the form of `poly_work_group_scan_inclusive_add` (GF26) |
| `sg_i16` | 16-bit signed and unsigned reductions and an exclusive scan |

## Proofs

All on helios in `just ci::check` (the lines below are from the local run
of the same tests, debug build):

- **The harness of the card's proof** (`tests/cs.rs`,
  `subgroup_kernels_compute_what_their_glsl_computes`): for each of the 17
  kernels D (every line equals Mesa's), T, V (`spirv-val` for Vulkan 1.2
  where it is installed), and E: the memory the translation leaves over
  whole groups equals word for word what the GLSL's SPIR-V leaves on the
  executor with only the threads inside the global size. 17 of 17, 31 s.
- **The compute corpus of GZ15** (`kernels_compute_what_their_glsl_computes`):
  48 of 48 now, `latomic_ticket` included, which GZ15 refused for GZ17.
- **The dEQP GLES 3.1 compute corpus** (`tests/deqp31.rs`): 3,795
  instructions, all decoded and equal to Mesa's lines (from 3,710); 82
  main parts translate as kernels (from 64). The cases left are the seven
  of GZ16's images.
- `translate/subgroup_tests.rs`, 5 tests: every exchange takes the hidden
  array of its group, and a kernel without one none; the SIMD shuffle
  `up`, `down` and `xor` and `rotate` are refused by name; a subgroup
  instruction outside a kernel is refused by name; `fcmp_ballot` and its
  quad form decode as AGX2 prints them and translate, and with `abs` set
  are refused by name (F1); the quad prefix translates.
- `translate/kernel_tests.rs`,
  `the_registers_of_the_subgroup_count_the_threads_of_the_grid`: the six
  registers in groups of 64 with a global size of 100, so that the last
  subgroup has four threads inside it.
- `isa.rs`: the subgroup instructions print as Mesa printed them for the
  dEQP corpus.

## GU8, for the subgroup corpus

The subgroup kernels reach 35 instructions by Mesa's mnemonic, among them
`shuffle` 209, `simd` 26, `ballot` 13, `quad` 2 and `barrier` 5, and the
registers `active_thread_index_in_simdgroup`,
`total_active_threads_in_simdgroup` and `thread_index_in_simdgroup`. The
`simd` operations reached are all twelve but `fmin` and `fmax`, which Mesa
lowers to shuffles. No call, return or stack instruction (GU10).

## GR10

No kernel of either corpus is refused by GR10: every exchange is taken out
of its selection and every loop around one runs for the whole group, by
construction. What the translator refuses by name are the forms Mesa does
not write (the SIMD relative shuffles, `rotate`), an `fcmp_ballot` source
with `abs` or `neg` (F1), and a subgroup instruction outside a kernel.

## Findings

- **F1. AGX2 and Mesa's packer place the high register bits of
  `fcmp_ballot` differently.** AGX2 reads bits 42 and 43 of its first
  source as `abs` and `neg`; the packer writes the high bits of the register
  there for every ballot (`agx_pack.c`, `extend_offset`). The disassembly
  follows AGX2, and a source with either bit is refused by name. No corpus
  reaches `fcmp_ballot`: Mesa compiles a float comparison into a boolean
  and an `icmp_ballot` of it.
- **F2. Mesa writes many exchanges.** Every SIMD shuffle variant, the
  product, and the float minimum and maximum become plain shuffles, four
  for each read of another lane (`agx_nir_lower_subgroups.c`). `sg_float`
  has about 200. Each exchange is two barriers.
- **F3. The executor copied whole variables.** A load copied the whole
  variable before indexing it, which for the register file and the hidden
  array of 1,024 threads made a run quadratic; a resumed invocation made its
  variables again. With both fixed the subgroup harness went from 127 s to
  31 s and the compute harness of GZ15 from 33 s to 24 s (local debug
  build).
- **F4. Barriers leave their selection too.** GZ15 left the thread group
  barrier inside the selection on the execution flag, which is right only
  while every thread is active. It is now emitted outside, and a loop
  around one runs while any thread of the group is active (GD13). The
  kernels of GZ15 give the same memory.
- **F5. The oracle's tools moved.** Made again today with
  `archlinux:latest`, 8 of the 48 kernels of `cs.jsonl` come out with
  different code (glslang and spirv-opt, Mesa is pinned), and `img.jsonl`
  differs in bytes but not in any field. The committed `cs.jsonl` and
  `img.jsonl` are kept; `sg.jsonl` is today's.
- **F6. The quad ballot's bits.** Neither source documents the bits of
  the quad ballot. Its result is 16 bits and Mesa compares it only with
  zero (`quad_vote_any`, `quad_vote_all`), so the four bits of the quad
  from bit 0 are taken.
- **F7. A 16-bit bitcast lost its width in the executor**, so a signed
  16-bit group operation compared zero-extended values. Fixed.

## What this card did not show

- GU9 on a Vulkan driver: the exchanges ran on the executor only, not on
  RADV or in the lavapipe container, and no guest program ran one (no seam
  is in the row).
- The 29 kernels of GF26 (S2).

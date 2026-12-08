---
slug: phase-asahi-gz15
kind: verification
created: 2026-12-08
card: 1782
---

# GZ15 of phase asahi GS2: atomics, local memory and barriers

The verification report of row GZ15 of `GS1-GPU.md`. The codes are those
of `GS1-GPU.md`. Codes `F1` to `F6` and `S1` to `S2` are new and belong to
this report. Mesa at `mesa-26.3.1` (commit `fec8830e`) was read for facts
(D3) and run as a program under its asahi drm-shim, and VK-GL-CTS at
`opengl-es-cts-3.2.14.1` (commit `067e8832`) was run against it. Nothing
of either was copied. No Apple file is in the repo or in CI (C1, C2).

## The split

This card did GP-f steps 2 and 4 and the harness half of the proof. The
seam half, the pass rate of the dEQP compute groups in the guest, is not
done. It needs `deqp-gles31` built for the guest's Mesa and run in the
emulated M1, which is a piece of work of its own. Proposed:

- **S1, this card: the translator, the executor, the renderer and the
  harness.** Everything under "What this card built".
- **S2 (GZ15b): the seam baseline.** `deqp-gles31` for aarch64 against the
  Mesa of the pinned Fedora image (the way of GZ21's `deqp-vk`), put in the
  guest beside `gz14-cs`, and `dEQP-GLES31.functional.compute.*` run there
  on RADV `renderD129` under C2, with the pass rate and each failure
  named. F2 and F3 predict where it fails: the 25 distinct kernels below
  that need GZ16 or GZ17 fail by name, and the rest are expected to pass.

## What this card built

- **The instructions** (`vmlab-hv-agx`, `isa.rs`): `atomic`, `latomic`,
  `lload`, `lstore`, `barrier` and the twelve memory barriers of GF24, with
  the operand encodings `atomic_dest`, `local_atomic_dest`,
  `atomic_source`, `localmembase` and `localmemindex`. Every line of the
  corpora prints as Mesa's disassembler prints it, and the swept
  encodings of GZ8 (`encodings.jsonl`), which already held 48 `lload`, 48
  `lstore`, one `atomic` and one of seven memory barriers, now decode and
  match too.
- **The translation** (`translate/memory.rs`, GP-f step 2):
  - Local memory is one `Workgroup` array of 32-bit words, as long as the
    launch's `USC Shared` word names (`Bindings::local_bytes`). `lload` and
    `lstore` take `i8`, `i16` and `i32` by a byte address. Mesa's compiler
    always writes the index 0, so another index is refused by name. An 8-bit
    or 16-bit store is an atomic AND and an atomic OR on its word (F4). A
    word past the array reads 0 and is not written.
  - `latomic` is the SPIR-V atomic on its word in work group scope, and
    `atomic` the atomic on the word of a 64-bit address through the address
    table of GD4, in device scope (GD12). All eleven operations. An address
    that maps nothing writes nothing and reads 0. A compare and exchange
    takes the new value, then the value compared (F5).
  - `barrier` is `OpControlBarrier` in work group scope with the semantics
    of work group and device memory. The memory barriers emit nothing
    (GX13). `unknown_barrier_1` and `unknown_barrier_2` are taken only in
    Mesa's sequence of seven, and refused by name anywhere else.
  - A load or store by address in a kernel is `Volatile` (GZ13's F1).
  - In a kernel with a barrier, the guard of the global size clears a flag
    and does not return, and every write of an invocation without the flag
    is skipped (GP-f step 1, as GZ14b foresaw).
- **The executor** (`exec.rs`, GP-f step 5, GR14): the module is parsed
  once for a dispatch. The invocations of a group run one after another to
  the group's next control barrier, each stopped there as a value, then on
  to the next. Every invocation of a group must reach the same barriers, or
  the run fails. Work group memory is the group's and starts zero. The
  eleven atomics are exact, because one invocation runs at a time.
  `OpMemoryBarrier` is nothing.
- **The renderer** (`vmlab-hv-devices`): the `USC Shared` word is read
  into the USC list (`target::SharedWord`), and a kernel gets its bytes of
  local memory from it, 0 counting 65,536 (GF22). An imageblock layout is
  refused by name. A kernel whose local memory is past the device's
  `maxComputeSharedMemorySize` is refused by name (O2 of GD11).
- **The oracle**: `agx-oracle/cs.c` lowers local memory as Mesa's Vulkan
  driver does (`nir_lower_vars_to_explicit_types`, then byte offsets),
  keys an atomic for the M1 (`needs_g13x_coherency = NO`), and states the
  kernel's `local_bytes`. `agx-deqp.sh` runs the GLES 3.1 compute groups
  with `AGX_DEQP_SUITE=gles31-compute`.

## The corpora

`agx-oracle/cs/` gained 34 kernels (48 with the 14 of GZ14b):

| Kernels | What they show |
| --- | --- |
| `atomic_add`, `_and`, `_or`, `_xor`, `_xchg`, `_umin`, `_umax`, `_imin`, `_imax` | each operation on eight words that every thread hits, and on a word of each thread whose old value it keeps |
| `atomic_cmpxchg` | a counter moved on by a compare-and-exchange loop |
| `atomic_noreturn` | an atomic with no destination |
| `latomic_*` (the same nine) | the same on local memory, written out after a barrier |
| `latomic_cmpxchg` | the counter on local memory |
| `latomic_ticket` | an atomic whose result every thread uses (F2) |
| `local_u8`, `local_u16`, `local_u32` | neighbouring cells of each width from different threads |
| `local_uvec2`, `local_uvec4`, `local_mixed` | two and four words at once, and 32, 16 and 8 bits in one struct |
| `barrier_reduce`, `barrier_scan` | a tree sum over 256 threads, a prefix sum over 1,024 |
| `barrier_2d`, `barrier_loop` | a tile transposed in a group of two axes; barriers in a loop of a count read from memory |
| `barrier_device`, `barrier_all` | a store by address read by another thread after a barrier; the GLSL memory barriers |
| `barrier_ragged` | a barrier in a launch of 200 threads in groups of 64 |

The atomic kernels are written so that no result depends on the order of
the threads (GX12). GLSL has no atomic subtraction, and Mesa lowers SPIR-V's
to an addition, so no kernel reaches `sub` (F3).

`tests/corpus/deqp31cs.jsonl.gz` holds what Mesa's GL driver wrote for
`dEQP-GLES31.functional.compute.*`: 195 cases (`basic` 41, `shared_var`
136, `indirect_dispatch` 18), 296 compiled parts, 107 distinct, 17 of them
preambles. The drm-shim runs no dispatch, so the pass rate of that run
means nothing and is not kept.

## Proofs

All on helios, in the checkout of the branch, debug build:

- `cargo test -p vmlab-hv-agx --test cs`: 48 kernels. For 47, D (every
  line equals Mesa's), T, V (`spirv-val` for Vulkan 1.2, 47 modules) and E
  (the memory the translation leaves equals what the GLSL's SPIR-V leaves,
  word for word, both on the executor). `latomic_ticket` is refused for
  GZ17 (F2). 28.5 s.
- `cargo test -p vmlab-hv-agx --test deqp31`: 3,795 instructions, 3,710
  decoded and equal to Mesa's lines. The 85 instructions refused are the
  `ballot`, `shuffle`, `simd` and `imgw` of later cards. 85 parts decode
  whole, and their main parts give 64 translations. The others are
  refused for a sample (GZ16) or a register of the subgroup (GZ17).
- `translate/memory_tests.rs`, 5 tests: a barrier is a control barrier,
  and the guard a flag (one return); Mesa's sequence of memory barriers
  emits nothing; an unknown barrier alone, or the sequence cut short, is
  refused by name; local memory, atomics and barriers are refused outside a
  kernel; a local atomic is one `OpAtomicIAdd`.
- `apple/agx/cdm_tests.rs`: a compute job with a `USC Shared` word gives
  each dispatch its bytes, 65,536 for the field's 0, none without the flag,
  and an imageblock layout fails the job by name.
- The other corpora made again by the oracle are byte for byte as
  committed (`md5sum`): `alu`, `vary`, `sample`, `tri`, `encodings`,
  `bg_eot`.

## GU8 and GU10, for the compute groups

- **GU8.** The dEQP compute kernels reach 47 instructions by Mesa's
  mnemonic. Of the new ones: `barrier` 121, `lstore` 99, `lload` 96,
  `latomic` 23, `atomic` 9, and `image_barrier_1` to `_4` twice each.
  Beyond GZ15: `ballot` 36, `shuffle` 31, `simd` 13 (GZ17), `imgw` 5 and
  `smpi` 3 (GZ16). The special registers are those of GZ14b plus the two
  counts of active threads of the subgroup (GZ17). The atomic operations
  reached are add, and, or, xor, the four minima and maxima, exchange and
  compare and exchange: all but `sub`. No image format was reached by a
  kernel that translates.
- **GU10.** No call, return, `jmp_incomplete` or stack instruction in any
  kernel of either corpus.
- **GD11, O1 or O2.** The largest local memory in the corpora is 4,096
  bytes (`barrier_scan`). That is far under the 32,768 that the gate's
  lavapipe states, so O2 is taken: a kernel past the device's limit is
  refused by name.

## GR14

`exec.rs` is 1,869 lines, from 1,595: 274 added for the barrier, work
group memory and atomics, against the 550 estimated. The harness of
48 kernels takes 28.5 s in the debug build. Both stay under the fallback's
lines (2,500 lines, 60 s), so `ci::check` keeps running kernel results on
the executor.

## Findings

- **F1. Mesa unrolls a loop of constant count around a barrier.** The
  barriers of `barrier_reduce` and `barrier_scan` come out as straight
  code. A barrier inside an AGX loop needs a count Mesa cannot know
  (`barrier_loop`). The structured loop of slice 2 runs one host invocation
  per thread, so a barrier inside it is right when every thread of the
  group goes round as often, which GLSL requires of a barrier.
- **F2. An atomic whose result every thread uses becomes a subgroup
  atomic.** Mesa's `nir_opt_uniform_atomics` makes one thread of each
  subgroup do the atomic for all, and the others take their value from a
  ballot, a shuffle and a `simd` scan. This is in `latomic_ticket`, and in
  19 distinct dEQP kernels: every `shared_var.atomic.*` case of a `lowp` or
  `mediump` type, the atomic counter cases and `shared_atomic_op_*`. So
  most of the dEQP atomic cases pass only with GZ17's subgroups, not with
  GZ15's atomics.
- **F3. Mesa never writes `sub`.** `spirv_to_nir` turns `OpAtomicISub`
  into an addition of the negation. `sub` is decoded and translated (to
  `OpAtomicISub`) but reached by no program.
- **F4. Local memory needs no explicit layout.** GD11 planned the explicit
  layout of GH9, so that bytes, 16-bit values and words alias. One array
  of words with an atomic AND and OR for an 8-bit or 16-bit store gives the
  same result without the extension and without F3 of GZ13, and leaves
  room for GD13's hidden array behind the kernel's bytes in the same
  array. A 32-bit store of one thread and a narrower store of another to
  the same word at the same time is a data race in GLSL, so mixing a plain
  store with the atomics changes nothing for a valid kernel.
- **F5. A compare and exchange takes the new value first.** Mesa packs
  `vec2(new, compared)` (`agx_emit_atomic`). The E check of
  `atomic_cmpxchg` and `latomic_cmpxchg` holds with that order.
- **F6. The memory barriers are always in Mesa's sequence.** For
  `memoryBarrierBuffer()` and `memoryBarrier()` Mesa writes the seven of
  the device sequence, and for an image the four image barriers around the
  thread group barrier. `flush_memory_to_texture` was reached by no
  kernel here (GZ16's image atomics write it).

## What this card did not show

- The seam: no kernel with a barrier, local memory or an atomic ran on a
  Vulkan driver, and no dEQP case ran in the guest (S2). The render tests
  of `apple::agx` did not gain a kernel with a barrier.
- An invocation past the global size of a kernel with a barrier still runs
  the program with its writes skipped. A loop whose end depends on what it
  reads could run longer there than in the GPU's threads (GR12). No GL
  dispatch is ragged (GZ14b's F5).
- 64-bit atomics: Mesa's packer refuses them ("no 64-bit atomics yet").

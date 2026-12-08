---
slug: phase-asahi-gz15
kind: verification
created: 2026-12-08
card: 1782
---

# GZ15 of phase asahi GS2: atomics, local memory and barriers

The verification report of row GZ15 of `GS1-GPU.md`. The codes are those
of `GS1-GPU.md`. Codes `F1` to `F6` and `S1` to `S2` are new and belong to
this report, and `F7` to `F10` to its GZ15b section. Mesa at `mesa-26.3.1` (commit `fec8830e`) was read for facts
(D3) and run as a program under its asahi drm-shim, and VK-GL-CTS at
`opengl-es-cts-3.2.14.1` (commit `067e8832`) was run against it. Nothing
of either was copied. No Apple file is in the repo or in CI (C1, C2).

## The split

This card did GP-f steps 2 and 4 and the harness half of the proof. The
seam half, the pass rate of the dEQP compute groups in the guest, was not
done here. Card #1811 did it (section "GZ15b: the baseline in the
guest"). It needs `deqp-gles31` built for the guest's Mesa and run in the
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
  Vulkan driver, and no dEQP case ran in the guest (S2, done by GZ15b
  below). The render tests
  of `apple::agx` did not gain a kernel with a barrier.
- An invocation past the global size of a kernel with a barrier still runs
  the program with its writes skipped. A loop whose end depends on what it
  reads could run longer there than in the GPU's threads (GR12). No GL
  dispatch is ragged (GZ14b's F5).
- 64-bit atomics: Mesa's packer refuses them ("no 64-bit atomics yet").

## GZ15b: the baseline in the guest

S2, card #1811. Measured on helios on 2026-12-08 in the work folder
`/home/vmlab/src/stc/b1811`, on RADV `renderD129` (C2,
`flock win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone) with guest
RAM imported as a udmabuf. The raw results are in `measure/gz15b/logs/`.

### What it built

- **`deqp-gles31` and its image** (`hv/scripts/asahi-deqp-gles31.sh`). The
  script cross-builds `deqp-gles31` of VK-GL-CTS at the pin of this
  report's corpus (`opengl-es-cts-3.2.14.1`, `067e8832`) for aarch64 with
  the target `surfaceless`, linked against the GL stubs of Debian for arm64,
  whose sonames Mesa's `libEGL.so.1` and `libGLESv2.so.2` in the guest
  satisfy. It packs the program, its data, `libstdc++` and `libgcc_s`, the
  whole must-pass list `gles31-main` (`/caselists/gles31-main.txt`, 37,796
  cases, with the count of each group in `groups.txt`) and the runner into an
  ext4 image of 43 MiB (44,724,224 bytes; the files take 22.5 MB) that the guest mounts from the ANS2. The Mesa of the
  guest is the one of `asahi-mesa.sh` (`mesa-26.3.1`), the tree of the
  stage gz22 that holds `gz14-cs`. The card named "the Mesa of the pinned
  Fedora image", but that image has no driver that this tree lacks, and the
  seams of GS2 and GS3 run on this tree, so the assumption is this tree.
- **The runner** (`hv/scripts/asahi-deqp-gles31/run-gles31.sh`, ours).
  It takes case names, or prefixes that end in `.`, runs `deqp-gles31` on a
  pbuffer of 64 by 64, and prints `@R <status> <case> <message>` for each
  case that did not pass and `@C` counts. A case that ends the program is
  `Crash` and the program starts again after it.
- **The seam test** `the_deqp_gles31_cases_run_on_mesa_asahi_in_the_guest`
  (`s1_apple.rs`) and the recipe `just asahi-gz15b`. The test boots the
  stage gz22 with the image, lists the cases named by
  `VMLAB_HV_TEST_APPLE_GZ15B_CASES` (default
  `dEQP-GLES31.functional.compute.`), and runs them one start of the
  program each, so that each line of vmlab-hv about the GPU is kept beside
  the case that made it (`@H`). It asserts that every case got a result, not
  the pass rate: the results are the baseline.
- **The measure scripts** (`measure/gz15b/run.sh`, `table.py`). `run.sh`
  builds the assets and runs the test under the lock. With `GZ15B_EACH=1`
  it runs each argument in a machine of its own, all in one hold of the
  lock (F9). `table.py` makes the tables below from the results.

GZ16 (#1783) and GZ17 (#1802) rerun their groups from the same image, for
example `measure/gz15b/run.sh dEQP-GLES31.functional.image_load_store.`.

### The baseline

Run at `a6f6b195e` in one machine, 676 s including the asset check, of
which the test took 115 s. Every case got a result, none crashed.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| basic | 41 | 29 | 12 |
| shared_var | 136 | 100 | 36 |
| indirect_dispatch | 18 | 10 | 8 |
| **all** | 195 | 139 | 56 |

The pass rate is **139 of 195 (71.3%)**. Of `shared_var`, the 100 cases
that are not an atomic of `add`, `min`, `max`, `and`, `or` or `xor` pass:
the plain shared variables of every type and the `exchange` and `compswap`
atomics at every precision. Of `basic`, every case without an image, an
atomic counter or a shared atomic of a whole group passes.

Each case that failed, with the first warning vmlab-hv logged while it
ran. For 40 of the 56 the first run had no new warning (F9). Those 40 were
run again at `9de2f14b4`, one machine each (`logs/each.txt`), with the same
result for each, and each then logged its refusal.

| Case (under `dEQP-GLES31.functional.compute.`) | dEQP | Refusal of the renderer | Card |
|---|---|---|---|
| `basic.shared_atomic_op_single_group` | Fail: Comparison failed for Output.values[0] | an instruction the decoder does not have | GZ17 |
| `basic.shared_atomic_op_multiple_groups` | Fail: Comparison failed for Output.values[0] | an instruction the decoder does not have | GZ17 |
| `basic.copy_image_to_ssbo_small` | Fail: Comparison failed for Output.values[0] | a kernel samples a texture | GZ16 |
| `basic.copy_image_to_ssbo_large` | Fail: Comparison failed for Output.values[0] | a kernel samples a texture | GZ16 |
| `basic.copy_ssbo_to_image_small` | Fail: Comparison failed for pixel 0 | a kernel samples a texture | GZ16 |
| `basic.copy_ssbo_to_image_large` | Fail: Comparison failed for pixel 0 | a kernel samples a texture | GZ16 |
| `basic.image_atomic_op_local_size_1` | Fail: Comparison failed for pixel 0 | the bit interleave of an image address (`intl`) | GZ16 |
| `basic.image_atomic_op_local_size_8` | Fail: Comparison failed for pixel 0 | an instruction the decoder does not have | GZ17 |
| `basic.image_barrier_single` | Fail: Comparison failed | an image load (`smpi`) | GZ16 |
| `basic.image_barrier_multiple` | Fail: Comparison failed | an image load (`smpi`) | GZ16 |
| `basic.atomic_counter_single_group` | Fail: Invalid atomic counter value | an instruction the decoder does not have | GZ17 |
| `basic.atomic_counter_multiple_groups` | Fail: Invalid atomic counter value | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.add.lowp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.add.lowp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.add.mediump_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.add.mediump_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.add.highp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.add.highp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.min.lowp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.min.lowp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.min.mediump_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.min.mediump_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.min.highp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.min.highp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.max.lowp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.max.lowp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.max.mediump_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.max.mediump_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.max.highp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.max.highp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.and.lowp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.and.lowp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.and.mediump_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.and.mediump_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.and.highp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.and.highp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.or.lowp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.or.lowp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.or.mediump_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.or.mediump_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.or.highp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.or.highp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.xor.lowp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.xor.lowp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.xor.mediump_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.xor.mediump_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.xor.highp_uint` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `shared_var.atomic.xor.highp_int` | Fail: Comparison failed | an instruction the decoder does not have | GZ17 |
| `indirect_dispatch.upload_buffer.multiple_groups_multiple_invocations` | Fail: Invalid values in result buffer | a register of the subgroup | GZ17 |
| `indirect_dispatch.upload_buffer.large_offset_multiple_invocations` | Fail: Invalid values in result buffer | a register of the subgroup | GZ17 |
| `indirect_dispatch.upload_buffer.multi_dispatch` | Fail: Invalid values in result buffer | a register of the subgroup | GZ17 |
| `indirect_dispatch.upload_buffer.multi_dispatch_reuse_command` | Fail: Invalid values in result buffer | a register of the subgroup | GZ17 |
| `indirect_dispatch.gen_in_compute.multiple_groups_multiple_invocations` | Fail: Invalid values in result buffer | a register of the subgroup | GZ17 |
| `indirect_dispatch.gen_in_compute.large_offset_multiple_invocations` | Fail: Invalid values in result buffer | a register of the subgroup | GZ17 |
| `indirect_dispatch.gen_in_compute.multi_dispatch` | Fail: Invalid values in result buffer | a register of the subgroup | GZ17 |
| `indirect_dispatch.gen_in_compute.multi_dispatch_reuse_command` | Fail: Invalid values in result buffer | a register of the subgroup | GZ17 |

The refusals:

| Refusal (the first warning of vmlab-hv in the case) | Card | Cases |
|---|---|---|
| the kernel of the launch at ... samples the texture of state slot 0, which a kernel does not yet | GZ16 | 4 |
| the kernel of the launch at ...: main offset 0x8: smpi: a load of a written image at a level not known to be 0 | GZ16 | 2 |
| the kernel of the launch at ...: main offset 0x7c: intl: the bit interleave has no source of its meaning | GZ16 | 1 |
| the kernel of the launch at ...: the main at ...: main: offset 0x56: no instruction of the table matches ef95 | GZ17 | 36 |
| the kernel of the launch at ...: main offset 0x2c: mfsr: total_active_threads_in_simdgroup is a register of the subgroup, which is emulated in GZ17 (GD13) | GZ17 | 8 |
| the kernel of the launch at ...: the main at ...: main: offset 0x62: no instruction of the table matches 320d | GZ17 | 2 |
| the kernel of the launch at ...: the main at ...: main: offset 0x98: no instruction of the table matches 6f85 | GZ17 | 1 |
| the kernel of the launch at ...: the main at ...: main: offset 0x6e: no instruction of the table matches 3211 | GZ17 | 1 |
| the kernel of the launch at ...: the main at ...: main: offset 0x70: no instruction of the table matches b215 | GZ17 | 1 |

The bytes the decoder does not know are, in the corpus of
`deqp31cs.jsonl.gz` at the same offsets, Mesa's `ballot` (`320d`, `3211`,
`b215`) and `simd ..., prefix, iadd` (`ef95`). `6f85` in
`image_atomic_op_local_size_8` is at an offset the corpus does not have
for that case. The corpus has `ballot`, `shuffle` and `imgw` in that kernel,
so it needs GZ16 and GZ17.

Failures by card: GZ16 7, GZ17 49. No case failed without a refusal of a
later card.

### Findings of GZ15b

- **F7. F2 and F3 hold: every failure is a refusal by name of GZ16 or
  GZ17.** No case failed on a kernel that the translator took. The
  barriers, the local memory and the atomics of GZ15 pass wherever the
  kernel reaches the device.
- **F8. Subgroup atomics are at every precision, not only `lowp` and
  `mediump`.** F2 counted the `shared_var.atomic` cases of `lowp` and
  `mediump`. In the guest all 36 cases of `add`, `min`, `max`, `and`, `or`
  and `xor` fail on `simd ..., prefix, iadd`, `highp` included. The 12 cases
  of `exchange` and `compswap` pass. The eight `indirect_dispatch` cases of
  more than one invocation or more than one dispatch read
  `total_active_threads_in_simdgroup` (GZ17, GD13).
- **F9. vmlab-hv logs each refusal once per process.** The renderer's
  notes go through `Firmware::once`, by their text, and the text names the
  kernel's address, which Mesa reuses from one start of the program to the
  next. So in one machine only the first case of a kernel shows its
  refusal. `run.sh` with `GZ15B_EACH=1` gives each case a machine of its own
  (about 18 s each).
- **F10. A failed job is a channel error the guest recovers from.** Each
  refused job logs `a channel error on pipe 2` and `RecoverChannel`, the
  context goes on, and `deqp-gles31` reports `Fail`, not a crash or a hang.

### Recipe

On helios as vmlab, in a checkout of the branch:

```sh
hv/docs/plans/phase-asahi/measure/gz15b/run.sh            # the compute group, one machine
GZ15B_EACH=1 GZ15B_OUT=$PWD/each.txt \
  hv/docs/plans/phase-asahi/measure/gz15b/run.sh <case>...  # a machine per case
python3 hv/docs/plans/phase-asahi/measure/gz15b/table.py <gz15b.txt> [each.txt]
```

or `just asahi-gz15b dir=<dir> cases=<prefix> out=<absolute path>` from
`hv/`.

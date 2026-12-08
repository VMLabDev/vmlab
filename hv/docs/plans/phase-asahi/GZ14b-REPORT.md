---
slug: phase-asahi-gz14b
kind: verification
created: 2026-12-08
card: 1788
---

# GZ14 of phase asahi GS2, second part: the kernel half of the translator, and GR14

The verification report of S2 of `GZ14-REPORT.md` (GZ14b). The codes are
those of `GS1-GPU.md`. Codes `F1` to `F5` are new and belong to this
report. Mesa at `mesa-26.3.1` (commit `fec8830e`) was read for facts (D3)
and run as a program under its asahi drm-shim. Nothing of it was copied.
No Apple file is in the repo or in CI (C1, C2).

## What this card built

- **The kernel as a program** (`vmlab-hv-agx`, `translate/kernel.rs`,
  `Stage::Kernel`). GP-f step 1 for a kernel without barriers:
  - a `GLCompute` entry with the local size of the launch
    (`Bindings::local_size`);
  - the special registers of GF23 that such a kernel reads:
    `thread_in_grid` as `GlobalInvocationId`, `threadgroup_in_grid` as
    `WorkgroupId`, `thread_in_threadgroup` as `LocalInvocationId`,
    `thread_index_in_threadgroup` as `LocalInvocationIndex`, and
    `threads_per_threadgroup` as the local size, a constant;
  - the registers of the subgroup refused by name for GZ17, and the
    others (`core_index`, `vm_slot` and the rest) refused by name;
  - the guard of the global size: the module returns at its start in an
    invocation past the global size on any axis, with the global size in
    the push constants after the address table's two addresses
    (`PUSH_GLOBAL`, `KERNEL_PUSH_BYTES` = 40), so that one pipeline serves
    every launch of a kernel and local size (GD7).
- **`store`** (slice 5, GD4). It is in the table: the layout of `load`
  with the registers as a source (F2). It is translated through the
  address table of GD4. A store to an address that maps nothing, or that
  is not a multiple of four, writes nothing. `i32` is taken. An 8-bit or
  16-bit store is refused by name. `load` is now taken in a kernel too.
- **The executor runs a grid** (`exec.rs`, `dispatch`, GP-f step 5).
  It runs every invocation of every group, one after another, against one
  `DeviceMemory` that loads read and stores write. This is an order the
  host may choose for a kernel without barriers, shared memory or atomics
  (GX12). `Grid::limit` runs only the threads inside a global size, as the
  GPU does. With it the executor gained what the SPIR-V of the corpus
  needs:
  - the compute built-ins;
  - access chains through a device address, by the `Offset` and
    `ArrayStride` decorations;
  - the integer operations on vectors, `OpUDiv` and `OpUMod`;
  - a device address bitcast to a pointer (F4).
  A run is bounded at 65,536 invocations, as a run of one invocation is
  bounded in steps.
- **The harness of GD16** (`tests/cs.rs`). The corpus is
  `tests/corpus/cs.jsonl`. `hv/scripts/agx-oracle.sh` makes it with the new
  `agx-oracle/cs.c`:
  - The 14 kernels of `agx-oracle/cs/` are written in GLSL.
  - glslang compiles each to SPIR-V, and spirv-opt inlines it.
  - Mesa's AGX compiler compiles that same SPIR-V through `spirv_to_nir`,
    with the passes of its Vulkan driver that a kernel without
    descriptors needs.
  - Each kernel writes a function of its thread's place into a buffer at a
    fixed GPU address. One kernel reads a second buffer.

  For each kernel the test checks four things:
  - D: every line of our disassembly equals Mesa's.
  - T: the kernel translates.
  - V: `spirv-val` accepts the translation for Vulkan 1.2, where the tool
    is installed.
  - E: the memory the two ways leave is equal word for word.

  The first way runs the SPIR-V of the GLSL on the executor for the
  threads inside the global size, against a memory where the GPU address
  is the device address. The second way runs the translation over whole
  groups, against a memory where each page of the buffers is somewhere
  else and found through the address table, and reads the buffers back by
  GPU address.
- **The fuzz target** of the shaders (`apple_agx_shaders`) translates each
  input as a kernel too.

## The corpus

| Kernel | Local size | Global size | What it shows |
| --- | --- | --- | --- |
| `linear` | 64, 1, 1 | 200, 1, 1 | the place in a line, ragged |
| `grid_xy` | 8, 8, 1 | 20, 13, 1 | two axes, both ragged |
| `group_local` | 4, 2, 2 | 10, 6, 5 | the group and the thread in it, three axes |
| `local_index` | 7, 3, 1 | 30, 7, 1 | the index in the group, odd sizes |
| `group_size` | 5, 3, 1 | 17, 9, 1 | the group size against the thread's numbers |
| `branch` | 32, 1, 1 | 100, 1, 1 | an `if` and an `else` |
| `loop` | 16, 1, 1 | 50, 1, 1 | a loop whose count is a function of the place |
| `some_store` | 16, 2, 1 | 64, 4, 1 | a store that only some threads make |
| `two_stores` | 8, 1, 1 | 40, 1, 1 | two stores of one thread |
| `load_store` | 64, 1, 1 | 300, 1, 1 | a load from another buffer |
| `big_group` | 1,024, 1, 1 | 2,050, 1, 1 | a group of 1,024 threads (GH7) |
| `cube` | 4, 4, 4 | 9, 9, 9 | ragged on three axes |
| `single` | 1, 1, 1 | 5, 3, 2 | groups of one thread |
| `pages` | 128, 1, 1 | 5,000, 1, 1 | a buffer across two pages of 16 KiB |

Mesa took all 14. The translation of all 14 passed D, T, V and E. That is
12,325 invocations of the translations, of which 9,478 are inside their
global sizes, and 9,478 invocations of the SPIR-V of the GLSL.

## Proofs

- `tests/cs.rs`, 1 test over the corpus. On helios, `cargo test -p
  vmlab-hv-agx --test cs` passed in 4.9 s in the debug build. The output
  says "14 kernels, 14 validated by spirv-val".
- `translate/kernel_tests.rs`, 9 tests:
  - the local size as a constant;
  - the guard: a global size of 13 in groups of 8 gives 13 writes, and a
    global size of 0 on another axis gives none;
  - a store where nothing maps, and to an address that is not a multiple
    of four, writes nothing;
  - the registers of the subgroup and `core_index` are refused by name;
  - a store of 8 and 16 bits is refused by name;
  - a store outside a kernel is refused;
  - the entry's `LocalSize` and the push constant size;
  - a device store outside a dispatch is an error, and the bound of a
    grid holds.
- On helios, `cargo test -p vmlab-hv-agx` passed every test of the crate.
- `hv/scripts/agx-oracle.sh` run again on helios made all seven corpora
  byte for byte as committed (`cmp`), `cs.jsonl` among them.

## GR14, decided: the executor grows

The question was whether a run of threads to a barrier and on makes
`exec.rs` a second compute model, larger than what it tests. These are
the measured sizes:

- **Measured.** `exec.rs` was 1,313 lines and is 1,574 (292 added, 31
  removed) for everything in the third item of "What this card built":
  many invocations, device stores, the built-ins, the access chains, the
  vector operations and what glslang writes. The kernel half of the
  translator added `kernel.rs`, 249 lines with its documentation. The
  corpus runs in 4.9 s in the debug build of the merge bar.
- ***Est.* for GZ15.** A barrier needs the invocations of a group run as
  resumable states: the state of the run (values, variables, the
  instruction) moves from `run_inner`'s locals into a value, and a loop
  runs every invocation of the group to the barrier and then on, about
  300 lines. Work group memory shared by the group is about 100 lines.
  The atomics of GD12 are about 150 lines, and they are exact because the
  executor runs one invocation at a time. That makes about 2,100 lines,
  against the 5,000 lines (*est.*) of GP-f that it checks, and it stays a
  reader of SPIR-V words with no scheduler of its own beyond the barrier.

**Decision.** `exec.rs` grows. `ci::check` keeps running the results of
the kernels on our executor, as it does for the shaders of GS1. Lavapipe
stays where it is: at the seam (S3, GZ14c) and in the containers of
`measure/`. The fallback of GR14 applies when one of two things happens:
`exec.rs` passes 2,500 lines, or the harness of a later card takes more
than 60 s in the debug build of the merge bar. The fallback is structural
checks in `ci::check` and the results on lavapipe. The card that passes
the line says so in its report.

## Findings

- **F1. Mesa's compiler reads the compute system values from special
  registers**, one for each (`agx_compile.c`, `agx_load_compute_dimension`):
  `thread_in_grid`, `threadgroup_in_grid`, `thread_in_threadgroup`,
  `thread_index_in_threadgroup` and `threads_per_threadgroup`. A GLSL
  `gl_WorkGroupSize` is a constant of the SPIR-V, so Mesa folds it, and no
  kernel of the corpus reads `threads_per_threadgroup`. The translation
  takes it as the local size. None of the 14 kernels has a preamble or
  uniform words: Mesa writes their constant addresses with `ldimm`.
- **F2. `store` is the layout of `load`** with bit 6 of the opcode set
  (`0x45` against `0x05`), and its memory registers are a source. Our
  lines equal Mesa's for every `store` of the corpus.
- **F3. The Vulkan environment of `spirv_to_nir` adds a base group** (it
  asks for `load_base_global_invocation_id` and
  `load_base_workgroup_id`), which Mesa's backend does not take: its Vulkan
  driver lowers them. A GL dispatch has no base, so `cs.c` makes them
  zero. This is the one place where the oracle's path differs from the GL
  driver's, and it changes no value.
- **F4. glslang writes the constructor of a buffer reference as an
  `OpBitcast`** of a 64-bit integer to a pointer, not as
  `OpConvertUToPtr`. glslang also cannot index a buffer reference written
  inline (`Words(OUT).w[i]`), so the kernels write through a local, and
  spirv-opt inlines their functions, because the executor runs one
  function.
- **F5. A GL dispatch is never ragged.** `glDispatchCompute` counts
  groups, so the GL driver writes a global size that is a whole number of
  groups. The guard matters for Mesa's own launches in threads: for
  example, the vertex shader as a kernel on a grid of vertices in groups
  of 64 (GF27). The harness therefore makes its grids ragged itself. The
  first way runs only the threads inside the global size, and the second
  relies on the guard.

## What this card did not show

- No kernel ran on a Vulkan driver and no guest dispatched one. A compute
  job with work still fails by name at the renderer, "kernels are not run
  yet" (GZ14a). The dispatch, the pipeline cache and the seam are S3
  (GZ14c).
- Uniform words and a pre-shader in a kernel: the path is the one of a
  draw (GZ7b), and no kernel of the corpus has either (F1).
- A store of 8 or 16 bits, `atomic`, local memory and barriers (GZ15). The
  guard is a return at the start of the module, which GZ15 changes into a
  flag, because a barrier needs every invocation of the group. GZ13's F1
  (`Coherent` on memory reached by a device address) matters only within
  one dispatch after a barrier, so it is GZ15's too.
- The subgroup registers and instructions (GZ17).

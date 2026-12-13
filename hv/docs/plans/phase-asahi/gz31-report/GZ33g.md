## GZ33g: memory_model message passing and write-after-read on lavapipe, C4 of GZ33d (card #2226)

Codes `G1` to `G9` are new and belong to this section. No Apple file is
in the repo or in CI (C2). The card ran on lavapipe only, in the
container of MD15: no host GPU and no lock.

**Result.** The 6 cases of C4 pass, one start of `deqp-vk` a case, in
two runs. They failed for two causes, one of each shader stage, and
neither is in the guest's code. The compute cases lost the order of an
AGX SIMD group in a group of 961 threads (G3). The fragment cases lost
the order of a memory barrier, which lavapipe removes from every
fragment shader (G4). GZ33d's sample of `memory_model` gives 38 Pass,
0 Fail and 261 NotSupported, where it gave 32 Pass and 6 Fail.
GZ33d's sample of `subgroups`, the group with the most kernels that
G6 changes, gives what it gave: 96 Pass, the 2 Fail of C8 and 202
NotSupported.

### How it ran

- **G1. Where.** On helios on 2026-12-14, in the work folder
  `/home/vmlab/src/stc/b2226`, on lavapipe in the throwaway archlinux
  container (MD15: `vulkan-swrast` and `mesa` 26.3.1-3,
  `vulkan-icd-loader` 1.4.363.0-1). The assets are a copy of
  `/home/vmlab/src/stc/gpu-assets`, and the image of `deqp-vk` was built
  again in the copy with GZ33d's case lists (`gpu-assets` does not have
  `memory_model` yet). The cases are `measure/gz33g/names.txt`, each run
  by `measure/gz33g/lvp.sh` (`GZ28_LAVAPIPE=1`, `GZ28_BATCH=1`). The
  before run is on `fda55897d` (`next` at `0daad4188` and the helpers of
  this card) with the measurement patch `measure/gz33g/dump.patch` (not
  in the product), which logs every kernel and draw program that is
  translated, in Mesa's syntax, as `@H` lines. It gave 6 Fail, as GZ33d.

### The causes

- **G2. The guest's code is right.** The dump shows both kernels and
  the fragment shader in the order of the GLSL: Mesa's device-wide
  sequence of seven barriers (GX13) after the payload's store and again
  after the guard's load in the fragment shader, and the loads and
  stores of local memory in the kernels in the order of the source.
  Mesa writes nothing for a barrier of subgroup scope ("Nothing to do
  for subgroup barriers", `agx_compile.c`), nor for a memory barrier of
  local memory only, because the 32 threads of an AGX SIMD group run
  each instruction together.
- **G3. The compute cases: a group of 961 threads lost the order of its
  SIMD groups.** The 4 `write_after_read` cases run at subgroup scope
  in groups of 31 by 31 threads (`DIM = 31` of the test), and pair a
  thread with the one at its lane XOR 31, through `subgroupShuffleXor`
  (exchanges of GD13). One side of each pair is local memory
  (`payload_nonlocal.workgroup` or `guard_nonlocal.workgroup`), which a
  thread sets to 0 and then reads at its partner's place, with only
  `subgroupBarrier()` between. GD25 puts the barriers that give a SIMD
  group's order only into a kernel of 2 to 32 threads, so on the host a
  thread read its partner's word before the partner set it, and found
  what an earlier group of the same host thread left there (the guard
  1, or the payload written). On the GPU the group runs in step and
  reads 0.
- **G4. The fragment cases: lavapipe removes the memory barriers of a
  fragment shader.** The 2 `message_passing` cases at device scope
  write the payload in a storage buffer and the guard by address. The
  qpa log of the before run names 74 failed invocations of 61,504. For
  every one of them, the pixel and its partner (`DIM - 1 - local` in the
  same block of 31 by 31) are in two 64 by 64 tiles, which llvmpipe
  shades on two threads at the same time (`measure/gz33g/failed-invocations.txt`):
  the thread saw its partner's guard and then read the payload from
  before the partner's store. GZ31p made each of Mesa's barriers in a
  fragment shader the host's `OpMemoryBarrier`. Lavapipe removes every
  barrier of a stage that is not compute before it compiles
  (`lvp_pipeline.c`, `remove_barriers`), so nothing ordered the loads
  by address around the guard on the host.
- **G5. What did not fix G4.** Making every load by address of a
  fragment shader with a memory barrier `Volatile`, as a kernel's are
  (GZ13's F1), was tried first (`872091c17`). The 4 compute cases passed
  with G6, and the 2 fragment cases still failed: gallivm, llvmpipe's
  compiler, does not carry `Volatile` into LLVM. That change was taken
  out again (`45abbb147`).

### The fixes

- **G6. GD25 for a wider group with an exchange.** A kernel of more
  than 32 threads now takes the order of its SIMD groups where its
  program has an exchange of GD13 (`translate/order.rs`, `ordered`): a
  kernel that reads the other threads of its SIMD group can lean on
  their order too. The barrier is the host's barrier of the whole work
  group, which orders more than one SIMD group needs and costs only
  time. A wider group without an exchange stays as it was, so the
  kernels that GZ32x and #1912 resume in parts are not touched. GD25 in
  `GS1-GPU.md` carries the amendment.
- **G7. A fragment shader's memory barrier is also an atomic.**
  `memory_barrier`, the first barrier of any memory barrier of device
  memory Mesa writes, is in a fragment shader also an `OpAtomicOr` of 0,
  in device scope with `AcquireRelease | UniformMemory`, on the zero
  bytes the draw's push constants name (`translate/memory.rs`,
  `memory_barrier`). A host keeps an atomic, and llvmpipe makes every
  atomic sequentially consistent (`lp_bld_nir_soa.c`), which orders the
  loads and stores around it. The bytes stay zero. The atomic is a
  draw's write (`Interface::stores`), as a store or an atomic of the
  shader is, so the draw keeps what GZ26b4 gives a draw that writes. The
  six other barriers of the sequence stay `OpMemoryBarrier` alone.
- **G8. The tests.** On the executor:
  `a_wide_group_with_an_exchange_reads_local_memory_in_its_simd_groups_order`
  (`translate/kernel_tests.rs`) runs a group of 64 threads with a
  `shuffle` in which each thread stores 7 times its index into local
  memory and reads the word of the thread at its lane XOR 1, with nothing
  between, from Mesa's instructions of `local_u32` and `sg_shuffle`.
  Without G6 thread 0 reads 0 (the executor runs the threads one after
  another), with it 7. `a_fragment_shaders_memory_barrier_is_an_atomic_on_the_zero_bytes_too`
  (`translate/memory_tests.rs`) translates Mesa's sequence in a fragment
  shader, counts one atomic and seven `OpMemoryBarrier`, and runs it as
  a draw's invocation: it writes the one zero word, with 0. GD25's rule
  has two more cases in `order_tests.rs`. A test on the executor cannot
  show G4 itself, which needs two host threads at the same time: the
  rerun on lavapipe shows it.

### The rerun

- **G9. The cases and the samples.** On `711d47f64` (the fixes and the
  helpers) the 6 cases each pass, one start a case, in two runs
  (`measure/gz33g/lavapipe-after.txt` and `lavapipe-after-again.txt`;
  `lavapipe-before.txt` is the before run). GZ33d's samples run again
  with `measure/gz33g/sample.sh` (one start of `deqp-vk` for the slice):

| Group | Cases | Pass | Fail | NotSupported | GZ33d |
|---|---|---|---|---|---|
| memory_model | 299 | 38 | 0 | 261 | 32 Pass, 6 Fail |
| subgroups | 300 | 96 | 2 | 202 | the same |

  The 2 Fail of `subgroups` are C8 (GX15, refused by name). The run of
  `subgroups` ends with the runner's panic on the guest's RCU stalls, as
  in GZ33d (C3), after every case gave a result. Its case time is
  10.2 min, against 11.3 min in GZ33d: G6's barriers cost no time that
  this sample shows.

  `measure/gz33g/sample-memory_model.txt` holds the `@R` and `@T` lines
  of the sample of `memory_model`.

### Commands

On helios, as vmlab, `measure/gz33g/setup.sh` (`b2226-setup.sh`) clones
the branch into `b2226/src`, copies the assets and builds the image of
`deqp-vk` again. Then:

```
b2226-lvp.sh before fda55897d            # the 6 cases with dump.patch
b2226-lvp.sh after 711d47f64 nopatch     # the 6 cases on the fixes
b2226-sample.sh 711d47f64 memory_model subgroups
```

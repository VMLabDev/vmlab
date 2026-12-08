---
slug: phase-asahi-gz10b
kind: verification
created: 2026-12-08
card: 1770
---

# GZ10 of phase asahi GS1, second part: GU2, the changed-page tracking

The verification report of S2 of `GZ10-REPORT.md` (GZ10b). The codes are
those of `GS1-GPU.md` and `GZ10-REPORT.md`. Codes `F1` to `F3` are new and
belong to this report. No Apple file is in the repo or in CI (C1, C2). No
host GPU was used.

## What this card built

- **A GPU bit in the watch words** (`vmlab-hv-tcg` `memory.rs`,
  `vmlab-hv-vmm` `vcpu/guest_bus.rs`, module comment "The GPU watch"). Bit
  0 is the code watch of card S3 as before (`WATCH_CODE`), bit 1 is the GPU
  model's (`WATCH_GPU`), and the count of the writes that ended a watch is
  above them. A write that finds either bit set comes past `Stamps::wrote`,
  which clears both and logs each page whose GPU bit it cleared. Only a
  cleared code bit ends code (`ended_code`, `code_ends`), and `watch_holds`
  does not compare the GPU bit, so the GPU watch never costs a translated
  block its stamp.
- **The readers test both bits.** The inlined store of the JIT tests
  `WATCH_BITS` (3) where it tested 1: the same `test byte [rcx], imm8`
  (`vmlab-hv-tcg-jit` `emit.rs`). The aarch64 interpreter's straight store
  and its fill of the fast TLB test `WATCHED` the same way. A compile-time
  assert keeps the JIT's bits and the memory's equal.
- **The arm and the log** (`PageWatch` in `vmlab-hv-devices` `lib.rs`, a
  new shared trait; `GuestBus::page_watch`). `arm` sets the GPU bit of each
  4 KiB page of a range with an atomic or, then runs
  `membarrier(MEMBARRIER_CMD_PRIVATE_EXPEDITED)`, registered at the first
  arm, also with one CPU (F1). `take` empties the log.
- **The texture cache** (`apple/agx/texcache.rs`). Host images keyed by the
  descriptor and the context's translation table base (GD7), with the guest
  physical ranges of each. `get_or_convert` takes the log and drops every
  image of a logged page, gives a kept image whose ranges are the lookup's,
  and else arms the ranges before it runs the conversion, which reads
  guest RAM. An image whose ranges moved is converted again; room is made
  by dropping the image used longest ago; an image that could not be armed
  or is larger than the cache is given and not kept.

## Proofs

- `vcpu::emulated_tests::a_cpu_store_into_a_texture_drops_its_cached_image`:
  the cache on a real `GuestBus`. A CPU store next to the texture keeps the
  image, a store into its middle page drops it, and the next lookup
  converts the new bytes and arms the pages again.
- `a_gpu_watch_logs_the_first_write_into_each_armed_page`, with one and
  two CPUs: a straight store, a store over a page boundary, a device write
  through vm-memory, an atomic and a compare and store each log their
  armed page once; a failed compare logs nothing; nothing ends code; the
  GPU arm leaves a translator's word holding, and a write into a page with
  both bits ends both.
- `a_compiled_store_into_an_armed_page_is_logged`: a guest loop compiled by
  the JIT, its store's fast TLB entry filled while the page was unarmed,
  then the page armed: the first compiled store logs it, and the next run
  logs nothing.
- `tests::a_store_into_a_watched_page_tells_the_thunk_after_its_write`
  (`vmlab-hv-tcg-jit`): words 4, 5, 6 and 7, the thunk called for the
  three with a bit set.
- Four tests of the cache against a fake watch (`texcache_tests.rs`): drops
  by a write, two images on one page, moved ranges and another context, the
  byte limit and what is not kept.

## The bench rows

The change in the TCG fast path is the immediate of one test, so a page
that is not watched takes the same instructions as before. The suite of
`bench/run.py` ran on helios on 2026-12-08 with `--backend vmlab-hv
--vcpus 1 --repeats 2 --guest debian-13`, the release binary of `next`
(`85cbc86df`) and of this branch (`4829eb342`) alternated over two rounds.
The host was shared: its load average was 38 to 40 on 32 threads. Medians
of each run of two repeats, in seconds:

| Guest | Workload | next, round 1 / 2 | branch, round 1 / 2 |
|---|---|---|---|
| aarch64 | boot_to_agent_ready | 40.32 / 38.83 | 38.52 / 43.23 |
| aarch64 | sha256_256M | 1.15 / 1.41 | 1.14 / 1.06 |
| aarch64 | xz_9_32M | 2.31 / 2.66 | 2.40 / 2.32 |
| riscv64 | boot_to_agent_ready | 86.29 / 53.68 | 52.28 / 70.80 |
| riscv64 | sha256_256M | 5.34 / 5.70 | 5.93 / 5.37 |
| riscv64 | xz_9_32M | 9.69 / 11.64 | 11.12 / 11.39 |

The two rounds of one binary differ more than the two binaries do, in each
row. No row moved beyond that noise. A quiet host would bound it tighter.
The aarch64 rows used the AAVMF pair of an earlier bench folder
(`VMLAB_HV_FIRMWARE_DIR_AARCH64`), as the vmlab account has none under
`~/.local/share/vmlab/guest/firmware/aarch64`.

## Findings

- **F1. The arm needs the barrier with one CPU too.** The code watch runs
  none with one CPU, as its translator is the CPU's own thread. The GPU
  model is another thread, and a straight store is a plain store followed
  by a plain load of the word, so without a fence in the CPU's thread the
  store could miss the bit while the model's read misses the store.
- **F2. The model's own write-back is logged.** GZ1 said that the GD6
  write-back goes around the log. It does not: vm-memory's writes come past
  the region's bitmap, which calls `wrote`. That is what the cache needs: a
  texture that the GPU rendered into has changed.
- **F3. A dropped image leaves its pages armed.** No disarm exists. The
  first write into such a page later costs the one logged store of GZ1's
  measure (30 to 50 ns) and drops nothing.

## What this card did not show

- No machine builds a cache yet: the GPU model has no draw that samples a
  texture. S4 (GZ10d) creates one per GPU on `page_watch` of the machine's
  bus, computes each texture's ranges through the UAT and clears it at a
  reset (GD7).
- The membarrier under running vCPUs is not measured, as in GZ1.

---
slug: phase-3c-riscv64-speed
kind: design
created: 2026-12-02
card: 1523
---

# Phase 3c of vmlab-hv: the speed of riscv64

This document is the design of sub-phase 3c. `Dn` without a prefix is a row
of `../phase-3-tcg/MAP.md`. `3b:`, `3d:` and `3e:` point into
`../phase-3b-riscv64/DESIGN.md`, `../phase-3d-aarch64/DESIGN.md` and
`../phase-3e-aarch64-jit/DESIGN.md`. The codes of this document (`S`, `M`,
`W`, `K`, `H`, `R`, `C`, `Q`) are stable.

Every number marked *measured* comes from helios (Ryzen 9 9950X, QEMU
11.1.3) on 2026-12-02, under the load of other cards (load average 9 to 42
of 32 threads; the host-wide cap of four project VMs was full for most of
the day, so each launch waited for a slot). Each run was pinned by the bench
pin of #1205 (`lib.reserve_cores`, no `--cpus`), one VM at a time. The tools
are in `measure/`. "How to measure again" is at the end. A number marked
*est.* is an estimate, with its basis.

No speed bar is set here. As for 3e (3e:Q4, operator answer of
2026-11-28), QEMU's speed is tracked and recorded, and no percentage of it
gates a card or the phase (Q1).

The sources rule of 3b holds for every 3c card: X1 (no QEMU source under
`target/riscv`, `fpu`, `tcg` and `accel/tcg`; QEMU is a black-box oracle of
the CPU only) and X2 (no Unicorn, no GPL emulator). The techniques named
here (blocks keyed by physical address and translated position-independent,
an address-space-tagged software TLB, a per-page invalidation) are described
in the published literature on dynamic binary translation and are written
from that description.

## Summary

- **After C2 to C6** (C8, section 9, measured on `next` without C7): a
  Debian boot at one vCPU takes 46.3 s where it took 66.0 s, 1.73 times
  QEMU's 26.8 s (2.1 before), and 2.0 times at four vCPUs (2.1 before).
  sha256 and xz stay at 1.4 to 1.9 times. Compiled code is now half or
  more of a boot. What remains of the machinery: blocks that are never
  kept (K8, 80 % of a boot's translations), a code region smaller than
  the store (K9), the lookups of the round trips (K10), and four vCPUs
  (K11). Q4 recommends three riscv64 cards on K8 to K10 before
  superblocks.
- **Where the time goes** (W1, measured, the three boots at one vCPU):
  compiled code holds 40 to 46 % of the samples of a vCPU. The rest is the
  machinery around it: translation and compile 15 %, the round trips to the
  Rust loop 12 to 13 %, the fast TLB's misses with the softmmu behind them
  12 to 15 %, the jump-cache misses served from the block store 4 to 6 %,
  and 10 % of heap calls and other code.
- **The fork-and-exec loop of C10 is a translation cost** (W2, measured).
  400 runs of `/bin/true` and 200 of `ls` take 55 to 130 ms per process. 68
  to 95 % of their translations are of a physical block that the hart had
  already translated at another virtual address, and translation with
  compile takes 22 to 41 % of the time (timers) and 18 to 29 % of the
  samples. The block key holds the virtual PC, so every process that maps
  a library at a new address translates it again.
- **The interpreter is not a cost.** C10's note names "the interpreter
  before a block is compiled". The measurement does not show that: every
  block is compiled at its first run (there is no threshold), and the
  interpreter ran 2.8 to 3.4 million instructions of 20 to 35 billion in a
  boot (0.01 %). What runs in the interpreter is 17 to 35 million blocks of
  *zero* instructions per boot: a block that starts at an AMO, `lr`, `sc`,
  a full `fence` or a CSR access has no compiled form (K2), so each such
  instruction at a block head costs a full round trip through `run_block`,
  `run_compiled` and the interpreter.
- **The fast TLB is dropped far too often** (K3). The riscv64 forms drop
  the whole fast TLB at every change between user and supervisor data
  accesses (2.4 to 3.9 million times a boot) and drop the fast TLB *and*
  the jump cache at every `sfence.vma`, also one of a single page (0.5 to
  0.9 million times a boot). The shared `FastTlb` already keeps two levels
  and address-space sets for aarch64 (3e:V6); riscv64 does not use them.
- **QEMU is 7 to 9 times faster on the fork-and-exec loop** of Debian
  (M2: 3 s against 22 to 26 s for 400 processes), against 1.5 to 3.1 times
  on a boot. That loop is what K1 to K4 act on together.
- **The block store has no bound** (K5). After a Debian boot and 400
  processes it held 4.3 million blocks, and at agent ready of a 2 GiB
  Fedora guest (4.1 million blocks) vmlab-hv had a resident size of
  5.3 GB.
- **The cards** (section 8): C1 the counters and the rows, then C2 (stops
  inside compiled code), C3 (the fast TLB and the jump cache by level,
  address space and page) and C4 (position-independent blocks shared across
  virtual addresses) side by side, then C5 (a bounded block store), C6
  (cheaper translation and compile), C7 (a compile threshold, only if C1's
  counts ask for it), C8 (measure again). *Est.* after C2 to C6: a boot 18
  to 25 % shorter and the fork-and-exec loop 25 to 50 % shorter (section
  7).

## 1. The state today

### S1. The rows against QEMU (measured before this card)

From the C10 part of `crates/vmlab-hv-tcg-rv64/VERIFICATION.md` (vmlab-hv
`1490701e`, JIT on, QEMU 11.1.3 with the CPU of 3b:M2), medians of three:

| Workload | vCPUs | vmlab-hv (s) | QEMU (s) | Ratio |
|---|---|---|---|---|
| boot_to_agent_ready | 1 | 66.0 | 31.0 | 2.1 |
| sha256_256M | 1 | 5.63 | 3.05 | 1.8 |
| xz_9_32M | 1 | 10.27 | 7.09 | 1.4 |
| boot_to_agent_ready | 4 | 36.3 | 16.9 | 2.1 |
| sha256_256M | 4 | 5.63 | 2.86 | 2.0 |
| xz_9_32M | 4 | 9.58 | 6.99 | 1.4 |

The rows of this card are M1 and M2.

### S2. What the core does now

- **S2a. The block key** is `(virtual PC, physical PC, limit, context)`
  (`exec.rs` `run_block`), the context being the privilege, the
  translation mode of `satp` and whether `time` may be read
  (`jit::context_key`). A block holds one page of code. Its lowered form
  and its compiled code hold the virtual PC as a constant: an `auipc`, the
  link register of a `jal`, the next PC of every exit.
- **S2b. When a block is compiled.** At its first run (`run_compiled`),
  when it is kept, watched and on a uniform page. There is no threshold.
  `compile` refuses a block whose last exit completes no instruction: a
  block that starts at a stop (S2c).
- **S2c. Stops.** The AMOs, `lr`, `sc`, a `fence` that orders stores
  before loads (C10: a host full fence), CSR accesses, `ecall`, `ebreak`,
  `mret`, `sret`, `wfi`, `sfence.vma` and `fence.i` end their block and run
  in the loop (3b:G8d planned the AMOs as direct calls; card C8 left them,
  with `lr` and `sc`, to a later card). A block that ends before a stop runs it from
  `run_compiled` without a lookup. A block that *starts* at one (the
  target of a branch to `lr` in a retry loop, two stops in a row, the
  return of a trap) has no compiled form: compiled code leaves to the
  loop, which translates the PC, looks the block up, calls `run_compiled`
  (which settles the forms and returns nothing), and interprets an empty
  block before it runs the stop.
- **S2d. The fast TLB** (`exec/jit.rs` `settle`) holds one key for each of
  the two levels (user, and supervisor or machine data accesses) but drops
  everything when the key of the *other* level was set, so every change of
  level drops it. A change of `satp` or of `Mmu::epoch` drops everything
  too, and an epoch change also clears the jump cache. `Mmu::sfence` moves
  the epoch for every `sfence.vma`, also one with an address.
- **S2e. The block store** is a hash map without a bound or an eviction,
  emptied only by `Cpu::flush`. The code region of `vmlab-hv-tcg-jit` has
  its own size and, when full, drops the part of it written longest ago;
  the lowered blocks stay in the store.

## 2. Measurements

### M1. The bench pin of #1205, the release build of `next`

`measure/rows.sh`, the bench pin of #1205 (`bench/run.py --backend vmlab-hv
--arch riscv64 --vcpus 1 --repeats 1 --suite boot --probe <W2's probe>`, no
`--cpus`), the release build of this card's base (`next` at `81cbf674`,
the same core as C10 and C11), one VM at a time. The two loops are the
guest's times around them, to the second. The pin's `free` or `loaded` is
`lib.reserve_cores`' word for whether it found idle cores.

| Run | Boot to agent ready (s) | `/bin/true` x400 (s) | `ls /` x200 (s) | Pin | Load |
|---|---|---|---|---|---|
| debian-13, 1 | 94.1 | 26 | 19 | 9,15,25,31 loaded | 16.0 to 23.6 |
| debian-13, 2 | 89.2 | 29 | 16 | 14-15,30-31 loaded | 23.6 to 16.8 |
| debian-13, 3 | 104.5 | 26 | 16 | 14-15,30-31 free | 11.4 to 23.4 |
| fedora-42, 1 | 284.5 | 83 | 24 | 9,15,25,31 loaded | 16.8 to 24.5 |
| fedora-42, 2 | emergency mode | | | 14-15,30-31 | 24 to 42 |
| fedora-42, 3 | emergency mode | | | 14-15,30-31 free | 12 to 20 |
| ubuntu-24.04, 1 | 156.5 | 64 | 15 | 7,15,23,31 loaded | 28.5 to 16.7 |

- **M1a.** These rows measure the host more than the core. The Debian
  median is 94.1 s against C10's 66.0 s and C11's 68.3 s with the same
  core, and the sampled probe build of W1 booted Debian in 79.0 s at a
  load of 12 to 19 an hour earlier. `just ci::check` of this card and the
  hv gates of two other cards ran on the host during M1. The design's
  shares come from W1 and W2, which are ratios inside one run and depend
  far less on the load.
- **M1b.** Two of three Fedora boots went to emergency mode: `Timed out
  waiting for device /dev/disk/by-uuid/060E-D623`, then `boot-efi.mount`
  and `local-fs.target` failed. The guest waits 90 s of its clock, which
  follows host time, for udev, and the vCPU had 3 minutes of CPU in the
  first 11 minutes of the run. This is C7's and C10's F1 (carried in the
  C10 part of `VERIFICATION.md`): a loaded host, not a defect of the
  core seen here. Speed is also its cure: the same boot at twice the speed
  leaves twice the margin under the same load (R6). The two runs were
  stopped by hand and are not in any median.
- **M1c.** Not recorded in `bench/history/riscv64.jsonl`: rows under this
  load would move the noise band that `bench-check` uses. C1 records the
  before rows of 3c at a quiet hour.

### M2. QEMU on the same probe

The same pin and probe, `--backend qemu --qemu-cpu` with the CPU of 3b:M2
(`rv64,…,sstc=off,…`), one run each, the same hour as M1:

| Template | Boot (s) | `/bin/true` x400 (s) | `ls /` x200 (s) | Pin | Load | vmlab-hv M1 median boot, loops (s) | vmlab-hv W1/W2 boot, loops (s) |
|---|---|---|---|---|---|---|---|
| debian-13 | 30.8 | 3 | 2 | 14-15,30-31 free | 18.4 to 17.0 | 94.1, 26, 16 | 79.0, 22, 15 |
| fedora-42 | 104.8 | 10 | 7 | 11,13,27,29 loaded | 30.3 to 28.5 | 284.5, 83, 24 | 154.0, 35, 20 |
| ubuntu-24.04 | 54.5 | 12 | 5 | 8,14,24,30 loaded | 17.0 to 30.3 | 156.5, 64, 15 | 113.0, 51, 13 |

- **M2a.** On Debian at a free pin, QEMU booted in 30.8 s (C10's QEMU row:
  31.0 s): the load moved QEMU little there. Its Fedora boot (104.8 s
  against 46.0 s in 3b:M3) ran at a load of 30.
- **M2b.** The fork-and-exec loop is where vmlab-hv is furthest behind: 7
  to 9 times QEMU's time on Debian (22 to 26 s against 3 s for 400
  processes, 15 to 16 s against 2 s for 200 `ls`), 2.6 to 8 times on
  Fedora and Ubuntu. On a boot it is 1.5 to 3.1 times here (the probe
  build's runs against M1's), 2.1 at the quieter hour of C10. The loop
  times of QEMU are 2 to 12 s read from a clock of one-second steps: each
  is ±1 s.

## 3. Where the time goes

### W1. The boots (measured)

`measure/probe.patch`, applied to the release build with line tables and
frame pointers (as 3e:W1), adds counters to the core and prints them every
2 s of a running hart. `ipraw` (`../phase-3e-aarch64-jit/measure/ipraw.c`)
sampled the vCPU thread of each whole run, user mode only, and
`measure/rvclass.py` classed each sample by the innermost frame in the hv
crates. Each template once, one vCPU, 2 GiB, the bench's boot suite with
the probe of W2 after it (`measure/drive.sh`). The counts are those from
the launch to agent ready.

| | debian-13 | fedora-42 | ubuntu-24.04 |
|---|---|---|---|
| Boot to agent ready, this build (s) | 79.0 | 154.0 | 113.0 |
| Instructions | 20.60 G | 35.22 G | 34.21 G |
| MIPS | 261 | 229 | 303 |
| Translations | 5.08 M | 7.55 M | 7.26 M |
| of them aliases (W2) | 32.5 % | 41.7 % | 41.3 % |
| Translation time (timer) | 8.41 s | 12.86 s | 11.87 s |
| Compiles, and their time | 2.68 M, 4.43 s | 5.02 M, 7.79 s | 4.67 M, 6.94 s |
| Instructions per compiled run | 492 | 404 | 558 |
| Runs of compiled code | 41.9 M | 87.3 M | 61.3 M |
| Blocks of zero instructions run in the interpreter (K2) | 17.4 M | 34.6 M | 23.9 M |
| Jump-cache hits, misses served from the store | 480 M, 44.5 M | 952 M, 135 M | 806 M, 70.8 M |
| Inline accesses, fast TLB misses (rate) | 5.67 G, 92.6 M (1.6 %) | 11.75 G, 236 M (2.0 %) | 10.16 G, 163 M (1.6 %) |
| Fast TLB drops: change of level, epoch, `satp` | 2.40 M, 0.51 M, 15 k | 3.94 M, 0.91 M, 74 k | 2.64 M, 0.59 M, 31 k |
| `sfence.vma`: one page, one ASID, all | 494 k, 1.2 k, 11 k | 902 k, 1.7 k, 3.2 k | 584 k, 1.9 k, 1.8 k |

The share of the samples by class:

| Class | debian-13 | fedora-42 | ubuntu-24.04 |
|---|---|---|---|
| Compiled code (the blocks and the trampoline) | 41.1 % | 39.9 % | 45.5 % |
| Translation and compile (decode, lift, graph, lowering, emitter) | 15.2 % | 14.5 % | 14.7 % |
| Round trips to the Rust loop (`run_block`, `run_compiled`, entry and exit, links, the interpreter, the stops) | 13.2 % | 13.0 % | 12.2 % |
| Fast TLB misses: the thunk, the TLB of `mmu` and PMP, the RAM path of `GuestBus` | 12.6 % | 15.3 % | 11.8 % |
| Jump-cache misses served from the block store (`Current::current`, `run::serve`) | 5.7 % | 6.4 % | 4.4 % |
| Other: heap calls through std, libraries, devices, the rest | 10.6 % | 9.7 % | 10.1 % |
| Samples | 74,831 | 150,394 | 108,979 |

- **W1a.** The leaf functions above 3 % are the same in the three boots:
  `run_compiled` (5.2 to 5.9 %), `Current::current` (the stamp check of a
  served jump-cache miss, 4.2 to 4.5 %), `thunk` (3.9 to 5.0 %) and
  `run_block` (2.9 to 3.0 %).
- **W1b.** Translation costs 1.6 to 1.7 µs a block and a compile 1.5 to
  1.7 µs (the timers of `probe.patch`, over the counts). 3e:J11 measured
  the same work for aarch64 and removed its heap calls; the riscv64 core
  has its own lifter and lowering (`grow_amortized` of a `Vec` is 1.3 % of
  the Debian boot by itself).
- **W1c.** What the timers and the sampler leave out: kernel time of the
  vmlab-hv process (page faults of the code region and of the block store
  among it), and the other threads (the I/O threads of the devices). The
  timers add two `Instant::now` calls a translation and a compile, about
  0.3 s of a boot.

### W2. The fork-and-exec loop (measured)

The probe that `drive.sh` runs in the guest after agent ready: 400 runs of
`/bin/true`, then 200 of `ls /`, with the guest's time at each mark (the
guest's clock matched the host's to the second). Same build and runs as
W1. An *alias* is a translation of `(physical PC, context)` that the hart
had already translated at another virtual PC.

| | `/bin/true` ×400 | | | `ls /` ×200 | | |
|---|---|---|---|---|---|---|
| | debian | fedora | ubuntu | debian | fedora | ubuntu |
| Time (s) | 22 | 35 | 51 | 15 | 20 | 13 |
| Per process (ms) | 55 | 88 | 128 | 75 | 100 | 65 |
| Translations | 2.01 M | 2.03 M | 3.05 M | 1.41 M | 1.53 M | 1.45 M |
| Translations per process | 5,030 | 5,080 | 7,630 | 7,030 | 7,650 | 7,260 |
| Aliases | 83.5 % | 79.7 % | 68.5 % | 95.1 % | 92.7 % | 92.8 % |
| Translation and compile, timers (s) | 7.87 | 7.78 | 11.58 | 5.48 | 5.84 | 5.37 |
| as a share of the time | 36 % | 22 % | 23 % | 37 % | 29 % | 41 % |
| Translation and compile, samples | 24.9 % | 20.4 % | 17.7 % | 26.0 % | 23.2 % | 28.7 % |
| Compiled code, samples | 26.6 % | 29.5 % | 31.9 % | 24.5 % | 27.1 % | 21.3 % |
| Fast TLB miss rate | 3.0 % | 3.6 % | 4.8 % | 3.1 % | 4.1 % | 4.3 % |
| Instructions per compiled run | 147 | 150 | 198 | 98 | 108 | 110 |

- **W2a.** The aliases are user code (99.9 % of them in each window): the
  dynamic loader and the libraries that each new process maps at a new
  address, and the program itself under PIE. The physical pages are the
  page cache's, the same for every process.
- **W2b.** The "other" class rises from 10 % in a boot to 15 to 20 % here,
  with translation: most of it is heap calls through std (`grow_amortized`
  and the allocator) and libc. Which callers make them is for C6, by the
  method of 3e:J11.
- **W2c.** S1's 2.1 times QEMU on a boot and the C10 note agree with this:
  the boot itself translates 5 to 7.5 million blocks, 32 to 42 % of them
  aliases, because a boot starts hundreds of processes (systemd's units,
  udev's helpers, shell scripts).

## 4. The costs

Each cost with its share of a boot (W1) and of the fork-and-exec loop (W2),
from the samples unless marked.

- **K1. Re-translation of the same physical code at another virtual
  address.** 32 to 42 % of the translations of a boot and 68 to 95 % in the
  loop. The share of time: translation and compile are 15 % of a boot and
  18 to 29 % of the loop (22 to 41 % by the timers), so K1 is *est.* 5 to
  6 % of a boot and 12 to 35 % of the loop, plus its part of "other" and of
  the code region that its compiles fill (K5).
- **K2. Stops at a block head.** 17 to 35 million round trips a boot, one
  for every 1,000 to 1,400 instructions, against 42 to 87 million runs of
  compiled code. The round-trip class is 12 to 13 % of a boot. *Est.* a
  third of it is these stops (by their share of the entries into the
  loop), 4 % of a boot. The stops at the *end* of a block (an AMO after
  other instructions) are cheaper but still leave compiled code, and are
  not counted apart yet (C1).
- **K3. Fast TLB and jump cache drops.** 3 to 5 million drops of the
  whole fast TLB a boot (S2d), each followed by misses through the thunk
  and the TLB of `mmu`. The miss rate is 1.6 to 2.0 % of inline accesses
  in a boot and 3 to 5 % in the loop; 16 to 25 % of the misses fill no
  entry (device accesses, which always miss). With the jump-cache misses
  that an epoch clear causes, the classes are 16 to 22 % of a boot.
  *Est.* half of that is caused by the drops and not by the first touch of
  a page, 8 to 10 % of a boot: the misses after a change of level refill
  pages that the kernel and the process had a moment before.
- **K4. Translation and compile per block.** 3.2 to 3.4 µs a block (W1b).
  The whole is 15 % of a boot. Halving it (C6) is *est.* 6 to 7 % of a
  boot, and less after K1 removes the aliases.
- **K5. The memory of the block store.** No bound (S2e). Not a cost of
  speed in these runs, but a risk: a long-running guest that starts
  processes grows the store without end (4.3 million blocks after one
  Debian boot and 400 processes; a resident size of 5.3 GB for a 2 GiB
  Fedora guest at agent ready, with 4.1 million blocks).
- **K6. Compiled code itself.** 40 to 46 % of a boot. Its quality is the
  shared emitter's (3e), and the riscv64 forms add little of their own. A
  boot in compiled code alone would take 32 s (Debian), about QEMU's whole
  boot (S1). This design does not change the emitter; superblocks (3e:J14)
  and a return-address stack are for after C8 (Q4).
- **K7. Time and the timer.** Not measured here. A boot without Sstc sets
  its timer through an SBI call into OpenSBI (an `ecall`, a trap to M-mode,
  the CLINT), and each is a stop. The QEMU baseline of 3b:M2 also runs
  with `sstc=off`, so the comparison is fair. Sstc is guest-visible
  (Q3).

## 5. The changes

### H1. Stops inside compiled code (K2)

- **H1a.** The AMOs, `lr` and `sc` as direct calls of compiled code, as
  3b:G8d planned and C8 left: a call through the effect of `vmlab-hv-tcg-jit`
  that does what `Cpu::atomic` does now, with the access fault as a leave
  of the block (3e:H9). `sc` keeps its compare-and-exchange against the
  value the `lr` read (C10).
- **H1b.** A `fence` with W in its predecessor set and R in its successor
  set as an inline host full fence (`mfence`) inside the block; the other
  fences stay nothing (C10).
- **H1c.** The CSR reads that a boot runs most (C1 names them; `time` is
  already a helper) as helper calls; CSR writes, `ecall`, the returns and
  `sfence.vma` stay stops.
- **H1d.** A block that starts at a stop that remains is never sent to
  `run_compiled`: `run_block` runs the stop at once, without the empty
  block and without settling the forms.

### H2. The fast TLB and the jump cache (K3)

- **H2a.** Keep both levels: a change of level switches the table that
  compiled code reads and drops nothing; a level is dropped only when its
  own key (privilege, SUM, MXR) changes.
- **H2b.** Keep a set per address space: a write of `satp` that changes
  the ASID calls `FastTlb::switch(asid)` (3e:V6, card #1218) instead of a
  flush, and global mappings stay in the set given to a new space.
- **H2c.** `sfence.vma` with an address drops that page from the fast TLB
  (`FastTlb::flush_page`) and the jump-cache entries of that page (or
  only the jump cache, which refills from the store without a page walk,
  if a per-page drop of it costs more), with an ASID only that space
  (`drop_space`), and moves no epoch that drops everything. `Mmu::sfence`
  reports what it dropped, and the forms follow it.
- **H2d.** The stamp check of a served jump-cache miss (`Current::current`
  computes the code stamp of the block each time) as a comparison with the
  code mark when nothing was written into code since the block's stamp was
  taken.

### H3. Position-independent blocks keyed by physical address (K1)

- **H3a.** The lifter writes every use of the PC as the entry PC plus a
  constant: `auipc`, the link of `jal` and `jalr`, the next PC of every
  exit, the PC of a trap. The entry PC is an input of the block (the PC
  slot), so one block form serves every virtual address with the same page
  offset, which a mapping of the same physical page always has.
- **H3b.** The block store is keyed by `(physical PC, limit, context)`.
  The jump cache stays keyed by the virtual PC and the address space, and
  maps it to the shared compiled code.
- **H3c.** A linked jump stays inside the page of its block (3b:G8c), so
  its target is the same physical page under every mapping and the link
  holds for all of them.
- **H3d.** The fetch check stays per virtual address: a block is entered
  only after the fetch of its virtual PC was translated and checked
  (execute permission, PMP), as today; only the translation work is
  shared.
- **H3e.** The context key keeps the privilege and the translation mode,
  so a user block is never run in supervisor mode.

### H4. A bounded block store (K5)

- **H4a.** A block count or a byte budget per hart; past it, the store is
  emptied, or its older part dropped by a generation as the code region
  drops its oldest part (3e:H13c). C5 measures the curve of the boot time and
  the resident size against the bound.
- **H4b.** One copy of the operations and the frame of a compiled block:
  `compile` clones both from the lowered form today, and the compiled form
  needs its own only where it rewrites the next PC (`relative`).

### H5. Cheaper translation and compile (K4)

- **H5a.** No heap allocation per block in the lifter, the graph, the
  lowering and the compile: buffers kept by the hart, as 3e:J11 and card
  #1282 did for aarch64.
- **H5b.** The per-block costs of the riscv64 path that aarch64 does not
  have, named by the profile of C1 (`Graph::insert` of the native IR
  is 1.4 to 1.6 % of the loop and `Graph::retain_into` 0.9 %).

### H6. A compile threshold (only if C1 asks for it)

Interpret a block for its first N runs and compile it at run N. It saves a
compile (1.5 to 1.7 µs) for each block that runs fewer than N times, and
costs the interpreter (about 22 times slower per instruction than compiled
code on CoreMark, C10) for its first runs. With H3 the aliases are not
compiled again, so the blocks that run once are fewer. C1 counts the runs
of each block before a decision; without that count this is not designed
further.

- **H6a. The count (card C7, `next` at `4a5f5dd0`, after C4 and C6).**
  C1's histogram counts the runs that pass the loop, not the chained runs
  inside compiled code (4.96 G of them in a Debian boot against 26.7 M
  entries from the loop), so it is an upper bound: 72 to 75 % of the
  blocks of a boot below 8 runs, 81 to 83 % below 16 (Debian, Fedora,
  Ubuntu). The exact count comes from a probe build that counts only the
  blocks the JIT would compile, run with `VMLAB_HV_JIT=0` so that every
  run passes the loop: of the 810 k such blocks of a Debian boot, 26.2 %
  run once, 40.5 % fewer than 4 times, 51.4 % fewer than 8, 59.7 % fewer
  than 16. So 51 to 60 % of the compiles are of blocks that run fewer than
  ten times: row C7's condition holds, by a small margin.
- **H6b. The threshold.** A block runs in the interpreter until its run N
  (`Cpu::set_compile_at`), and the JIT compiles it at that run. Every run
  of a block without code passes the loop, because a miss of the jump
  cache serves only a compiled block, so the loop's count is the exact
  count. The vCPU of a VM takes N = 8 (`exec::VM_COMPILE_AT`, or
  `VMLAB_HV_RV64_COMPILE_AT`); a `Cpu` keeps N = 1, so the unit tests, the
  Sail lockstep and the oracles still compile every block at its first
  run.
- **H6c. What it gives (C7's measurements).** At N = 8 a Debian boot
  makes 48 % fewer compiles (676 k to 352 k), compiles for 0.6 s instead
  of 1.0 s, writes 136 MB of code instead of 257 MB, and runs 0.06 % of
  its instructions in the interpreter (12.4 M of 21 G, against 2.8 M at
  N = 1). N = 4 is between (419 k compiles, 0.04 %). The boot time and
  the CPU time of the process do not change outside the noise of the host
  (section Rows of card C7 in `VERIFICATION.md`): the saving is about
  0.4 s of compiling against the interpreter's extra runs, and the code
  region holds half the bytes.

### H7. Sstc (K7, only if Q3 says yes)

`stimecmp` in S-mode, so that a timer is set without an SBI call. It is
guest-visible (the ISA string, the device tree), and the QEMU baseline
would then be measured with `sstc=on` too.

## 6. Risks

- **R1. H3 breaks precise state.** A trap inside a shared block must
  report the virtual PC of the faulting instruction, not the one the block
  was first translated at. The PC of each leave becomes entry PC plus a
  constant, the same rule as H3a. Proof: the replay check (3b:O2) with
  two mappings of one physical page, and the Sail lockstep's memory and
  privileged groups with the JIT on.
- **R2. H3 and self-modifying code.** A write into a physical page drops
  every block of it under every virtual address; today the stamps already
  name the physical range of a block, so this holds, but the jump cache
  entries of all the virtual addresses must go too (the code mark does
  that today by clearing everything).
- **R3. H2c and a stale translation.** Keeping fast TLB entries across an
  `sfence.vma` of another page is correct only if every entry of the
  dropped page goes, including the ones a large mapping (a megapage)
  filled at many places. `FastTlb` keeps large mappings apart (`LARGE`)
  for aarch64; riscv64's megapages and gigapages must be filled through
  that path, and C3 checks how the riscv64 fill records them today.
- **R4. H1a and more than one hart.** An AMO as a direct call must keep
  the host atomic of C10 and the lock of `SharedMemory`; the stress tests
  of C8 at 2 and 4 vCPUs with the JIT on are its proof.
- **R5. The measurement load.** Every number here is from a loaded host
  (W1, M1). The boot times of one build spread by 20 % across runs (C11:
  54.6 to 68.4 s). Each card compares before and after in turn, three
  repeats, as 3e's cards did.
- **R6. Speed and the emergency mode of a loaded host.** M1b: Fedora
  went to emergency mode in two of three boots under load, as in C7 and
  C10. The guest's timeouts follow host time. Each card's rows record
  the boots that did not reach agent ready, and C8 counts them at one and
  two vCPUs; a faster core makes them rarer but this design does not
  claim to remove them.

## 7. The gain of each step (est.)

| Step | Boot (est.) | Fork-and-exec loop (est.) | Basis |
|---|---|---|---|
| C2 (H1) | 3 to 5 % | 2 to 4 % | a third of the round-trip class (K2) |
| C3 (H2) | 7 to 10 % | 5 to 8 % | half of the TLB and jump-cache classes (K3) |
| C4 (H3) | 5 to 6 % | 12 to 35 % | the alias share of translation and compile (K1) |
| C5 (H4) | 0 % | 0 % | memory only |
| C6 (H5) | 4 to 6 % | 5 to 8 % | half of the per-block cost left after C4 |
| Together | 18 to 25 % | 25 to 50 % | the sum, less overlap |

A Debian boot at 66 s (S1) would be 50 to 54 s, against QEMU's 31 s:
about 1.6 to 1.75 times QEMU. The rest is mostly compiled code (K6).

## 8. The cards

The order is the number. "With" names the cards that can run at the same
time. Every card:

- ends with `just ci::check` at exit 0, keeps X1 and X2 and lists the
  sources that it read,
- adds rows to `hv/bench/history/riscv64.jsonl` with the bench pin of
  #1205, before and after in turn, three repeats: the boot of the three
  templates at one vCPU and Debian at two, and the probe of W2 (`--probe`),
- runs the replay check (3b:O2) on a Debian boot, and the Sail lockstep
  groups that its forms touch with the JIT on (3b:O1).

| Card | What to do | Proof | After | With |
|---|---|---|---|---|
| C1 | The counters of `probe.patch` as product code: a JIT line on stderr at the end of a run, as aarch64 prints, with translations, aliases, compiles and their time, stops by kind at a block head and at a block end, fast TLB drops by cause, `sfence.vma` by kind, the block store's size, the SBI timer calls (Q3), and a histogram of runs per block; the boot instruction count in the bench rows of riscv64 (`boot_mips`, as aarch64's). | The counts of the three boots and of the W2 probe in the card's report; the before rows of 3c with `boot_mips`, at a quiet hour (M1c). | none | none |
| C2 | H1: the AMOs, `lr` and `sc` as direct calls, the full `fence` inline, the CSR reads C1 names as helpers, a stop at a block head without `run_compiled`. | The zero-instruction blocks of a boot below 1 % of today's; the Sail lockstep's memory group with the JIT on, 100,000 per form; the stress tests of C8 at 2 and 4 vCPUs with the JIT on; the rows. | C1 | C3, C4 |
| C3 | H2: the fast TLB by level and address space, `sfence.vma` by page and by ASID without an epoch that drops everything, the stamp check of a served miss by the code mark. | Unit tests of each drop rule; the privileged group of the Sail lockstep with the JIT on; the fast TLB drops and the miss rate before and after; the rows. | C1 | C2, C4 |
| C4 | H3: position-independent blocks, the store keyed by physical PC, the jump cache by virtual PC. | The aliases of a boot and of the W2 probe at zero; the replay check with one physical page mapped at two addresses in a test; the window lockstep of 3b:O3 on a Debian boot; the rows. | C1 | C2, C3 |
| C5 | H4: a bounded block store, and one copy of the operations and the frame of a compiled block. | The resident size of a Fedora boot with the W2 probe, before and after; the boot time against the bound (a curve of three sizes); the rows. | C4 | C6 |
| C6 | H5: no heap calls per block, and the per-block costs that C1's profile names. | The translation and compile time per block before and after (C1's line); a test that counts heap calls of one translation and one compile (as 3e:J11's); the rows. | C4 | C5 |
| C7 | H6, only if C1's histogram shows that most compiles are of blocks that run fewer than ten times after C4: a compile threshold. | The rows before and after; the share of instructions in the interpreter. | C4, C6 | none |
| C8 | Measure again: the profile of W1 and W2, the full bench suite at 1 and 4 vCPUs against QEMU, and an update of this document with what comes next (Q4). | The numbers in the history and here. | C2 to C6 | none |

Side by side: after C1, three agents (C2, C3, C4). The longest chain is
C1, C4, C6, C7, C8.

## 9. After C2 to C6 (card C8)

Measured on helios on 2026-12-03 between 21:50 and 22:44 at a load
average of 7 to 17, the quietest window of the 3c cards, on `next` at
`8c083f96` (C2 to C6, **without C7**, which was not merged). The tables
with every count are in the C8 part of
`crates/vmlab-hv-tcg-rv64/VERIFICATION.md`.

### M3. The rows against QEMU (measured)

The full suite on Debian, medians of three:

| Workload | vCPUs | vmlab-hv (s) | QEMU (s) | Ratio | S1's ratio |
|---|---|---|---|---|---|
| boot_to_agent_ready | 1 | 46.3 | 26.8 | 1.73 | 2.1 |
| sha256_256M | 1 | 5.66 | 3.03 | 1.87 | 1.8 |
| xz_9_32M | 1 | 12.05 | 7.21 | 1.67 | 1.4 |
| boot_to_agent_ready | 4 | 33.8 | 16.9 | 2.00 | 2.1 |
| sha256_256M | 4 | 5.32 | 2.99 | 1.78 | 2.0 |
| xz_9_32M | 4 | 10.14 | 7.13 | 1.42 | 1.4 |

### M4. The boots and the loop (measured)

The boot rows at one vCPU (medians of three) were 62.6 s (Debian), no
row (Fedora) and 132.9 s (Ubuntu) on C1's build, and are 46.3, 120.2 and
92.3 s; Debian at two vCPUs went from 48.8 to 36.4 s. The fork-and-exec
loop, one run each with QEMU beside it:

| Template | vmlab-hv `/bin/true` x400, `ls /` x200 (s) | QEMU (s) | Ratio | M2's ratio |
|---|---|---|---|---|
| debian-13 | 7, 3 | 5, 3 | 1.4, 1.0 | 7 to 9, 7.5 to 8 |
| fedora-42 | 17, 7 | 10, 4 | 1.7, 1.8 | 3.5 to 8.3, 2.9 to 3.4 |
| ubuntu-24.04 | 13, 15 and 34, 9 (two runs) | 15, 4 | 0.9 to 2.3, 2.3 to 3.8 | 4.3 to 5.3, 2.6 to 3 |

- **M4a.** The loop is no longer where vmlab-hv is furthest behind on
  Debian and Fedora: it is now about the boot's ratio or below it. The
  ±1 s of the guest's clock is a large part of QEMU's times.
- **M4b.** Ubuntu's two runs disagree (one on a loaded pin); its counts
  show K9 below. One Ubuntu probe run of 17 boots at one vCPU went to
  emergency mode (R6), none at two or four vCPUs.

### W3. Where the time goes now (measured)

The profile of W1 and W2 again (the same tools, `measure/jitwin.py` for
the counts):

| Class | Boots (W1 then) | Boots now | Loop (W2 then) | Loop now |
|---|---|---|---|---|
| Compiled code | 40 to 46 % | 50 to 58 % | 21 to 32 % | 39 to 50 % |
| Translation and compile | 15 % | 12 to 15 % | 18 to 29 % | 9 to 12 % |
| Round trips to the Rust loop | 12 to 13 % | 13 to 16 % | not classed | 16 to 22 % |
| Fast TLB misses | 12 to 15 % | 11 to 13 % | not classed | 13 to 17 % |
| Jump-cache misses served | 4 to 6 % | 1.4 to 1.8 % | not classed | 3 to 4 % |
| Other | 10 % | 5 to 6 % | 15 to 20 % | 6 to 7 % |

- **W3a.** What each card removed: the aliases (K1, C4: 32 to 42 % of a
  boot's translations, now 0.1 to 0.3 %), the zero-instruction blocks
  (K2, C2: 17 to 35 million a boot, now none), the drops of the fast TLB
  (K3, C3: by level an eighth to a fortieth, of everything a fortieth
  or less),
  the store without a bound (K5, C5), and a fifth to a quarter of a
  translation (K4, C6). A Debian boot translates 3.2 million blocks
  where it translated 5.2 million, and compiles 0.62 million where it
  compiled 2.7 million.
- **W3b.** Against section 7's estimate (a boot 18 to 25 % shorter, the
  loop 25 to 50 %): the Debian boot is 30 % shorter at one vCPU (66.0 to
  46.3 s) and 7 % at four. The loops are 43 to 73 % shorter on Debian
  and Fedora and about a third on Ubuntu, against W2 (Ubuntu's
  `/bin/true` matched the 34 s of C1's run). The host was quieter than in S1 (QEMU
  too was 14 % faster), so part of the one-vCPU gain is the host.

### The costs that remain

- **K8. Blocks that are not kept.** 2.6 to 3.3 million blocks of one
  instruction a boot are translated, interpreted and dropped, at every
  run: 80 % of the translations of a boot, *est.* 2 to 3 s of a Debian
  boot of 46 s (their share of the translation time, with their round
  trips). `run_block` keeps a block only when its page is uniform for PMP
  and no instruction of it crosses a page. Which of the two it is, and at
  which PCs, is not counted yet.
- **K9. The code region against the store.** The region of 256 MiB
  resets twice in a Fedora or Ubuntu boot and four times in Ubuntu's
  `/bin/true` loop, and each reset makes every block that the store still
  holds compile again (722 k compiles for 1.31 M translations in that
  window). C5 bounded the store at two generations of 256 MiB of blocks,
  so the store can hold more blocks than the region holds code.
- **K10. The lookup of a round trip.** Each entry from the loop into
  compiled code and each served jump-cache miss looks the block up in
  the store's hash map: `Store::get` and its probe are 4 to 5 % of a boot
  and 7 to 8 % of the loop, the loop and `run_compiled` 13 to 22 %
  together. 8 to 17 million CSR writes a boot still stop at a block head
  and as many at a block end (C1: `sstatus` writes of SUM and SIE first),
  each a round trip.
- **K6 again. Compiled code** is now half or more of every boot (50 to
  58 %) and 39 to 50 % of the loop. The compile itself (the shared
  emitter) is 8 to 10 % of a boot, at 1.4 µs a block (C6).
- **K11. Four vCPUs.** The four-vCPU boot got 7 % shorter (36.3 to 33.8
  s) where the one-vCPU boot got 30 % shorter, and stays at 2.0 times
  QEMU. This card profiled one vCPU only (W1's method); what the harts
  share (the lock of `SharedMemory`, the code marks, the AMOs as calls)
  is not measured apart.

## Questions for the operator

- **Q1. No speed bar.** As 3e:Q4 decided for aarch64, QEMU's speed is
  tracked in every card's rows and in C8, and no percentage of it gates a
  card or the phase. *Recommended: yes, the same answer.* The other answer
  would be a bar such as "a boot at most 1.5 times QEMU's time"; the
  estimate of section 7 puts that at the edge of what C2 to C6 reach.
- **Q2. H3, position-independent blocks.** It is the change with the
  largest gain on process-heavy work (the loop, and every boot) and the
  largest change to the riscv64 lifter. *O1 (recommended):* C4 as
  designed. *O2:* keep the virtual key and cache only the decoded and
  lifted form by physical address, which saves translation but not the
  compile (about half of K1's gain).
  *Answer (operator, 2026-12-03, thread 3 post 256): O1*, C4 as designed:
  blocks keyed by the physical address, with the proofs R1 (a trap in a
  shared block reports the right virtual PC: the replay check with one
  page mapped twice, the Sail lockstep with the JIT on) and R2 (a write
  into code drops the block under every address).
- **Q3. Sstc** (H7, K7). It changes what the guest sees (3b:Q2 approved
  the CPU without it). *Recommended: not in 3c*; C1 counts the SBI timer
  calls of a boot, and the question comes back with that number.
  *Answer (operator, 2026-12-03, thread 3 post 260): O1, the
  recommendation*: no Sstc for now, open to change later.
  The SBI timer calls of a boot to agent ready at one vCPU (C1's line):
  27.1 k (Debian), 224 k and 230 k (Fedora), 66.9 k (Ubuntu) on C1's
  build, and 18.2 k, 158 k and 39.2 k on C8's (to vCPU 0's last line
  before agent ready, 3 to 5 s short of it).
- **Q4. What comes after C8.** Superblocks and a return-address stack in
  the shared emitter (3e:J14 did superblocks for aarch64) would act on
  K6, the largest class. *Recommended:* decided with C8's numbers.
  *C8's numbers (section 9):* compiled code is 50 to 58 % of a boot (K6),
  and the machinery around it still 40 to 45 %, of which K8 to K10 are
  local to the riscv64 core. *O1 (recommended):* three riscv64 cards
  first, each with C1's line as its proof: K8 (count the blocks that are
  not kept by cause and keep them, *est.* 4 to 6 % of a boot), K9 (a reset
  of the code region drops the compiled forms of the store, or the region
  is sized to the store, so that no block compiles twice; the Ubuntu
  loop), and K10 (a cache of the last blocks before the store's hash map
  for the round trips, and the `sstatus` writes of SUM and SIE inside the
  block, *est.* 3 to 5 % of a boot); then superblocks and a return-address
  stack for K6, with K11 profiled at four vCPUs before. *O2:* superblocks
  and the return-address stack first: the largest class, a change of the
  shared emitter and the lifter, and the largest card. *O3:* stop 3c here:
  a boot at 1.73 times QEMU at one vCPU and 2.0 times at four, with no
  speed bar (Q1).

## How to measure again

Since C1 the counters are product code (the JIT line of each vCPU), so
`probe.patch` and `probesum.py` are not needed: build the sampled binary
from the plain checkout, and read the counts of a window with
`measure/jitwin.py <stderr.log> <from> <to>` (card C8 did so, in
`/home/vmlab/src/stc/b1550`). The steps below are those of this card.

On helios, as the account `vmlab`, in a work folder `B` (this card used
`/home/vmlab/src/stc/b1523`):

```sh
# two checkouts of the commit: plain, and probe with the counters
git worktree add --detach $B/plain <commit>
git worktree add --detach $B/probe <commit>
(cd $B/probe && git apply hv/docs/plans/phase-3c-riscv64-speed/measure/probe.patch)
(cd $B/plain/hv && CARGO_TARGET_DIR=$B/target-plain cargo build --release -p vmlab-hv)
(cd $B/probe/hv && CARGO_PROFILE_RELEASE_DEBUG=line-tables-only \
   RUSTFLAGS="-C force-frame-pointers=yes" CARGO_TARGET_DIR=$B/target-probe \
   cargo build --release -p vmlab-hv)
cc -O2 -o $B/ipraw $B/plain/hv/docs/plans/phase-3e-aarch64-jit/measure/ipraw.c

# W1, W2, M1 and M2, one VM at a time, each waiting for a slot under the cap
bash $B/plain/hv/docs/plans/phase-3c-riscv64-speed/measure/rows.sh $B

# W1 and W2 of one template: the windows are the launch (drive.sh's marks),
# agent ready (launch plus boot_to_agent_ready) and the three guest times
# that the probe prints (the bench log)
python3 measure/probesum.py <run dir>/stderr.log <from> <to>
python3 measure/rvclass.py $B/target-probe/release/vmlab-hv out/w/<guest>-1.raw --window <from> <to>

# M1 and M2 as tables
python3 measure/rowsum.py $B/out
```

This card ran `rows.sh` in full for W1 and W2, and for M1 and M2 until
the host's load made the Fedora boots fail (M1b): the last two Fedora
repeats were not run, and the QEMU rows and the Ubuntu row were run with
the same commands from a short script (`run_slot` of `rows.sh`).

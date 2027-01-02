---
slug: phase-3e-aarch64-jit
kind: design
created: 2026-11-27
card: 1145
---

# Phase 3e of vmlab-hv: the aarch64 JIT

This document is the design of sub-phase 3e. `Dn` without a prefix is a row of
`../phase-3-tcg/MAP.md`. `HV-Dn` is a row of `../vmlab-hypervisor/MAP.md`. A
code with the prefix `3d:` is a code of `../phase-3d-aarch64/DESIGN.md`. The
codes of this document (`E`, `T`, `W`, `B`, `H`, `K`, `Y`, `A`, `R`, `G`, `Q`,
`J`) are stable.

Every number marked *measured* comes from helios (Ryzen 9 9950X, QEMU 11.1.3)
on 2026-11-27. Other cards ran boots and builds on the host at the same time
(load average 9 to 17 of 32 threads), so each run was pinned to four cores and
repeated. The tools are in `measure/`. "How to measure again" is at the end. A
number marked *est.* is an estimate, with its basis.

The sources rule of 3d holds for every 3e card: X1 to X3. No agent reads
QEMU's `tcg`, `accel/tcg` or `target/arm`. What this design says about QEMU is
its measured speed. The techniques named here (a block cache, direct block
chaining, an inlined TLB lookup, lazy flags) are described in the published
literature on dynamic binary translation and are written from that
description.

## Summary

- **The result.** Compile every pre-decoded block of the interpreter to
  x86-64 with a small emitter of our own, at the moment the block is
  translated. No tiering and no traces in the first cards. The interpreter
  stays as the reference, as the cold path and as the per-block fallback.
- **Why not Cranelift (D5).** Measured on the same blocks: Cranelift needs 24
  to 160 µs to compile a block, our emitter 0.2 to 1.1 µs. Cranelift's code is
  8 to 53 % faster on a block alone. Chaining and lazy flags are worth more
  than that (1.25 to 2.1 times and 1.2 to 1.7 times) and do not depend on the
  back end. This changes D5. The operator decided it on 2026-11-27 (Q1): our
  own emitter.
- **What the JIT can reach.** *Est.*: 250 to 450 MIPS on a boot and 1,500 to
  3,000 MIPS on CoreMark after cards J1 to J7. The first useful bar (T1, about
  150 MIPS on a boot) is inside that. D1 on a boot (the boot time of QEMU) is
  not certain: after the JIT, most of the time is in what the JIT does not
  remove (R1). *Measured* by card J9 after J1 to J8: 279 MIPS on a Debian
  boot (42 % of QEMU's speed) and 2,025 MIPS on CoreMark (79 % of QEMU's).
  Only 19 % of the boot is in compiled code (J9a).
- **The first card** (J1) compiles the integer operations, guards and exits,
  calls the existing Rust paths for memory and helpers, and records CoreMark
  and boot MIPS.

## 1. Target and bar

### E1. Today's numbers, flat images (measured)

`bench/a64` images, one vCPU, no MMU, pinned to cores 28 to 31, three repeats,
median with the range. MIPS is instructions of the image over the run time.

| Runner | Commit | CoreMark mix, MIPS | Scalar loop, MIPS |
|---|---|---|---|
| QEMU 11.1.3 TCG, `-cpu cortex-a53` | | 2,311 (2,248 to 2,365) | 2,830 (2,705 to 2,966) |
| QEMU, the history line of 03:36 the same day, a quieter host | | 2,703 | 3,442 |
| Interpreter, `next` | `5bf56574` | 132 (132.0 to 132.5) | 127.5 (127.5 to 133.1) |
| Interpreter, the tip of card #1048 | `f7346539` | 120 (117.0 to 120.6) | 116 (115.2 to 117.0) |
| Interpreter, the history line of card C5, before the MMU and the system cards | `0053c015` | 167 | 168 |

QEMU is 17.5 times faster than `next` on CoreMark, and 19 times faster than
the tip of card #1048. The changes of #1048 made a boot faster and a flat
image 9 % slower. The basis of an explanation, not measured: the loop now
reads the interrupt lines and the timer deadline before every block. Card #1142 (S1, lazy flags, not merged) reports 138 to 156
MIPS on CoreMark and 136 to 195 on the loop on its branch.

### E2. Today's numbers, a boot (measured)

Debian 13, one vCPU, 2 GiB, the binary of `f7346539` (the fixes F4 to F6 of
card #1048: RAM through its mapping, the hasher, the block store), built with
frame pointers, pinned to cores 12 to 15, with the sampler of W1 attached.
The instruction counts are the counter of the vCPU.

| Phase of the boot | Time (s) | Instructions | MIPS |
|---|---|---|---|
| AAVMF and GRUB | 0 to 95 | 7.33e9 | 87, then 60 |
| Kernel | 95 to 186 | 5.46e9 | 69, then 51 |
| User space (systemd) | 186 to 322 | 4.85e9 | 49, 25, 33 |
| Whole busy part | 0 to 330 | 17.9e9 | 54 |

This run did not reach agent ready inside 600 s under the sampler. A second
run of the same commit without the sampler and without frame pointers, on
cores 8 to 11 with the host at a load average of 15, fell into emergency
mode: a device unit timed out. Card #1048 measured the same commit at 278 s,
285 s and 302 s to agent ready, with emergency mode on Fedora at 1 and 2
vCPUs and on Ubuntu at 1 vCPU. So Debian at one vCPU is at the edge today. A
boot of `next` was not measured again: `next` does not have the fixes of
#1048, and F3 of that card measured it at 45 MIPS with Debian in emergency
mode.

QEMU booted the same template on the same cores a minute later in 33.1 s,
30.0 s and 30.8 s (median 30.8 s, 585 MIPS average).

The QEMU side for all four templates, from `bench/history/aarch64.jsonl`
(2026-11-26, a quieter host, three repeats, median) and the instruction
counts of 3d:M2:

| Template | QEMU, 1 vCPU (s) | 2 vCPUs (s) | 4 vCPUs (s) | Instructions, 1 vCPU | QEMU average MIPS, 1 vCPU |
|---|---|---|---|---|---|
| alpine-3.23 | 48.8 | 46.1 | 42.5 | 29.33e9 | 601 |
| debian-13 | 26.1 | 20.2 | 17.4 | 18.01e9 | 690 |
| fedora-44 | 61.8 | 46.4 | 40.2 | 30.70e9 | 497 |
| ubuntu-24.04 | 44.2 | 28.3 | 24.2 | 20.64e9 | 467 |

The average includes idle time, so QEMU is faster than this while it executes.

### T1. The first useful bar

All four templates reach agent ready at 1 and 2 vCPUs in three runs of
three, with no unit in emergency mode, and the boot MIPS row of Debian at one
vCPU is at least 150.

The basis: the failures of card #1048 are device units that miss a 90 s
timeout at 45 to 60 MIPS, and its worker wrote that a boot "needs about twice
that". 150 MIPS is 2.8 times the measured 54, which gives a margin over the
factor of two. At 150 MIPS the largest boot (Fedora, 30.7e9 instructions) is
205 s of execution.

At T1 the JIT is on by default for `accel: tcg` on aarch64 (decided by the
operator, Q2), and card C13 of 3d can be accepted.

### T2. The bar of D1

For each of the four templates, at 1 and at 4 vCPUs: boot to agent ready in at
most the time of QEMU in the table above. For CPU work: the CoreMark row at
least the QEMU row, and the `sha256` and `xz` workloads of the D2 suite at
most QEMU's time.

In MIPS that is 470 to 690 on a boot average and 2,300 to 2,700 on CoreMark:
9 to 13 times today's boot and 17 to 20 times today's CoreMark. Section 7 says
which part of that is measured and which is estimated. Open question Q15 of
the MAP (how D1 is treated) stays open until card J9 has measured numbers.
Card J9 measured them (J9b) and proposes an answer (Q4).

## 2. Where the time goes today

### W1. The profile (measured)

A sampler on the instruction pointer of the vCPU thread (`perf_event_open`,
user space only, about 1 kHz). Each sample is resolved to its chain of inlined
functions, and the innermost function decides the class
(`measure/ipclass.py`). The binary is `f7346539` with line tables and frame
pointers. Boot: the run of E2. CoreMark: three runs of the flat image.

| Class | AAVMF and GRUB | Kernel and user space | CoreMark, flat |
|---|---|---|---|
| Samples | 49,202 | 116,855 | 4,102 |
| W1a. Operation loop: fetch, dispatch and the pure operations | 35.8 % | 39.4 % | 53.6 % |
| W1b. Block lookup and the checks of the loop (`run_inner`, `usable`, the block store) | 17.0 % | 21.7 % | 27.5 % |
| W1c. RAM behind a TLB hit: the bounds, the region and the copy of `GuestBus` | 20.9 % | 16.2 % | 0 % |
| W1d. Other frames of the VMM (most are in `vcpu/guest_bus.rs`) | 14.9 % | 6.3 % | 0 % |
| W1e. Softmmu: the TLB lookup, the load and store paths | 2.9 % | 5.4 % | 1.9 % |
| W1f. Register copies at the entry and the exit of a block | 3.5 % | 3.6 % | 6.2 % |
| W1g. Page walk and TLB fill | 1.1 % | 1.5 % | 1.3 % |
| W1h. Translation: lift, graph, lowering | 1.1 % | 1.0 % | 0 % |
| W1i. Helpers: FP, vector, crypto | 0 % | 1.0 % | 0 % |
| W1j. System: exceptions, system registers, timer, interrupts | 0.2 % | 0.5 % | 0 % |
| W1k. Effect dispatch | 0 % | 0.4 % | 0 % |
| W1l. Other in the binary, and libraries | 2.5 % | 3.0 % | 9.5 % |

Read with these facts:

- Translation was 28 % before the block store of card #1048 (F5) and is 1 %
  now, at 8 to 17 µs per translation (measured by the counter of that card).
- Flags are inside W1a. F7 of #1048 counted 23 operations per block and 4.2
  per guest instruction, most of them the NZCV of flag-setting instructions.
- Interrupt and exception entry is small as leaf time (W1j). A boot takes
  460,000 to 1.5 million exceptions and 8,000 to 114,000 interrupts (3d).
- User space runs at half the MIPS of the firmware (E2) with the same class
  shares. The basis of an explanation, not measured: more distinct blocks, so
  more misses of the 4,096-entry block cache and of the host caches on the
  per-block vectors.

### W2. What a JIT removes, and what it does not

| Class | A JIT removes | A JIT does not remove |
|---|---|---|
| W1a, W1k | The fetch and dispatch of every operation, and the frame: an operation is one to three host instructions on host registers. Lazy flags (card #1142) remove flag operations that nothing reads, and compiled code turns a compare and a branch into `cmp` and `jcc` (H8). | The operations themselves. |
| W1b | Chaining (H5) and the jump cache (H6) take the lookup away for most block exits. The validity check (`usable`) goes, because invalidation becomes eager (H11). | One check of the budget per block (H10). A lookup for a jump cache miss. |
| W1c, W1d, W1e | The inlined TLB lookup (H7) reaches host memory in about 10 host instructions. The path through `GuestBus` runs only on a miss, on MMIO and on a page that holds code. | TLB misses and MMIO. |
| W1f | Registers are read from the state at first use and written at exits. | |
| W1g, W1h, W1i, W1j, W1l | Nothing. Translation gets 0.2 to 1.1 µs longer per block (B1). | Page walks, translation, FP and vector helpers through SoftFloat, exception entry and return, device models. |

The classes that a JIT can attack (W1a to W1f and W1k) are 93.0 % of the
kernel and user space samples. The rest (W1g to W1j and W1l) is 7.0 %, and it is the limit: if the 93 % cost nothing, a
boot would run 14 times faster than today (about 770 MIPS). R1 follows from
this.

## 3. The compiler back end

### B1. The spike (measured)

`measure/jitspike` holds a copy of the pre-decoded block form (`block::Op`: a
code, two operand words, a result word, on a frame of 64-bit words) and four
executors for it. The blocks are written as the lifters write them, with the
full NZCV of `add_with_carry`. A load and a store go through a direct-mapped
TLB of 256 entries, inlined, with the miss as a call. Every executor is run
through the same dispatcher (a table by PC) and must leave the same registers
and memory as the interpreter.

- **Interpreter**: the loop of `exec` over the operations, without its checks.
- **Cranelift** 0.138.0, the newest, one function per block, at `opt_level`
  `none` and `speed`. Version 0.123.23 gave the same numbers within 10 %.
- **Template**: one stencil of machine code per operation, with holes for the
  words of the frame, copied and patched. Every value lives in its word of the
  frame. This is the simplest copy-and-patch form. A stencil library built by
  a C compiler could pass a few values in registers between stencils. That
  form was not built.
- **Direct**: x86-64 from an assembler of 250 lines, values in host registers,
  one pass over the block: a register from a pool at the definition, given
  back at the last use, constants as immediates.

Three blocks: six instructions of the integer immediate group with `SUBS` and
`B.NE`. A load, a store, three immediate instructions, `SUBS` and `B.NE`. A
block of 33 instructions that mixes both. Median of three runs, pinned.

| Block | Executor | MIPS | Compile time per block | Code bytes |
|---|---|---|---|---|
| Integer, 6 instructions, 14 operations | Interpreter | 410 | | |
| | Cranelift `none` | 3,033 | 23.7 µs | 208 |
| | Cranelift `speed` | 3,218 | 42.3 µs | 176 |
| | Template | 1,538 | 0.18 µs | 533 |
| | Direct | 2,107 | 0.35 µs | 241 |
| Load and store, 7 instructions, 16 operations | Interpreter | 414 | | |
| | Cranelift `none` | 2,451 | 42.0 µs | 384 |
| | Cranelift `speed` | 2,635 | 77.7 µs | 392 |
| | Template | 1,486 | 0.18 µs | 720 |
| | Direct | 2,430 | 0.47 µs | 460 |
| Mixed, 33 instructions, 44 operations | Interpreter | 842 | | |
| | Cranelift `none` | 7,341 | 85.0 µs | 792 |
| | Cranelift `speed` | 7,089 | 160.1 µs | 808 |
| | Template | 3,097 | 0.48 µs | 1,710 |
| | Direct | 5,562 | 1.09 µs | 1,137 |

Two steps that do not depend on the back end, measured on the direct emitter:

| Block | Direct | With the exit to itself chained | With lazy flags too |
|---|---|---|---|
| Integer | 2,107 | 4,401 (2.1 times) | 7,361 (1.7 times more) |
| Load and store | 2,430 | 3,602 (1.5 times) | 5,500 (1.5 times more) |
| Mixed | 5,562 | 6,955 (1.25 times) | 8,164 (1.2 times more) |

"Chained": the block jumps to its own head while a budget in the state lasts,
without the dispatcher. "Lazy flags": the block keeps the two operands of the
`SUBS` and branches on its result, and writes no N, Z, C and V.

What the spike does not show:

- **B1a.** It is three blocks. A boot has many forms of blocks.
- **B1b.** The spike interpreter runs at 410 MIPS and the real one at 120 to
  132 on CoreMark: the real loop has a block lookup, a validity check and the
  interrupt check (W1b). The MIPS of the table are speeds of a block, not of
  a workload.
- **B1c.** The direct emitter has no spill. The mixed block fits 12 registers
  only because the last value of a guest register is written to the state
  where it is computed (H3).
- **B1d.** Cranelift compiles one function per block here. A trace of several
  blocks would be one function with more for its optimiser to do, at a longer
  compile time.

### B2. Licences and what is pulled in

| Option | Pulled in | Licences |
|---|---|---|
| Cranelift | 34 crates in the build of the spike for this host (38 with version 0.123.23), 19 of them from the Cranelift and Wasmtime project (`cranelift-*`, `regalloc2`, `target-lexicon`, `wasmtime-internal-*`). The spike binary is 7.0 MB. | Apache-2.0 WITH LLVM-exception for those 19. The others MIT or Apache-2.0, one Zlib, one with Unicode-3.0. All usable as dependencies under `hv/AGENTS.md`. |
| Copy-and-patch from stencils of a C compiler | No run-time crate. At build time: clang (already used by `build.rs` for C helpers) and a reader of relocations. | Our own code. |
| Template, stencils from our assembler | Nothing. | Our own code. |
| Direct emission | Nothing. | Our own code. Encodings from the Intel manual, which `hv/AGENTS.md` names as a source. |

### B3. The comparison

| Code | Option | For | Against |
|---|---|---|---|
| O1 | Cranelift (the choice of D5) | A tested register allocator and optimiser. The fastest code on a block alone: 8 to 53 % over the direct emitter in B1. A second host architecture for free. | 24 to 160 µs per block. A boot makes 1.1 to 2.3 million translations (F6 of #1048, with and without the 1.2 million that card #1143 removes), so compiling each is 30 to 360 s of host time. The boot of QEMU is 26 to 62 s. So Cranelift needs tiering: a count per block, a threshold, the interpreter for everything below it. A boot is mostly warm code, not hot code, and the interpreter stays in most of it. The documentation read for the spike shows no direct jump that is patched later (chaining) in its JIT module, so a block would chain through an indirect jump or a tail call. This was not checked further and not measured. The host is x86-64 only (HV-D3), so a second architecture has no use. |
| O2 | Template JIT | The simplest emitter. The same compile time as O3. | About half the speed of O3 (1,486 to 3,097 against 2,107 to 5,562), because every value passes through memory. Three times the code bytes. |
| O3 | Direct emission | 0.2 to 1.1 µs per block: under 10 % of the 8 to 17 µs that a translation costs today. So every block is compiled when it is translated, with no tiering, no counters and no second code path for warm code. Code layout is ours: a patchable jump, a cold stub and a precise exit are plain bytes. No dependency. | We own an assembler and a register allocator with a spill. The code is slower than Cranelift's on a block alone. No optimiser across blocks. |

**Recommendation: O3.** The measured difference in code speed (8 to 53 %) is
smaller than each of the two steps that are free of the back end (chaining,
lazy flags), and the difference in compile time (70 to 160 times) decides
whether the design needs tiering at all.

**What the plan's choice of Cranelift costs or saves.** It saves writing an
allocator and gives better code inside a block or a trace. It costs a tiering
design before the first measured gain, 30 to 360 s of compile time per boot if
tiering is left out, 34 crates, and an unmeasured way to chain. D5 chose it
for "cross-block optimisation" in hot traces. That stays possible later as a
second tier over O3 for the hottest regions, if the numbers of card J9 ask for
it. It is not needed for T1.

This replaces "Cranelift trace JIT" in D5 for aarch64, and by Y1 for riscv64.
The operator decided it on 2026-11-27 (Q1): O3.

## 4. The shape

### H1. What is compiled

The unit is the existing pre-decoded block (`exec::Compiled`): the stream of
`block::Op` with its guards, loads, stores, helper calls and exits. The
emitter consumes that stream and knows nothing of aarch64. It is at most 64
guest instructions (`BLOCK_INSTRUCTIONS`), keyed by the physical address of
its code and its `Context`, and independent of its virtual address after card
#1143.

No traces in the cards J1 to J8. A trace needs counters, a recorder and exits
into the middle of other blocks. Chaining gives most of the gain of a trace
for a loop (B1). Card J9 measures whether a superblock (several blocks
compiled as one unit, with registers kept across the joins) is the next step.
Card J14 built superblocks without counters: the lifter goes on at the target
of a direct branch in the page of the block (section "J14, measured by card
J14").

### H2. When

Every block, when it is translated. The basis is B1: 0.2 to 1.1 µs against 8
to 17 µs for the lift and the lowering.

The interpreter stays, for five things:

- **H2a.** The reference of the differential tests (K2, K3).
- **H2b.** A block with an operation that the emitter has no form for yet.
  Such a block runs in the interpreter whole. The count of these blocks and
  of the instructions they run is in every bench row. Card J6 brings it to
  zero on a boot.
- **H2c.** One instruction at a time: the debug port, the end of a budget,
  and the instruction that writes into its own block.
- **H2d.** A run with the access log on (lockstep).
- **H2e.** `VMLAB_HV_JIT=0`, the switch that D2 asks for.

### H3. Registers

- R15 holds the address of the CPU context for the whole time in compiled
  code: the register slots of `State` (3d:R11), then the JIT fields (the TLB
  tables, the budget, the jump cache). RSP is the host stack with the spill
  area. Every other register is in the pool or scratch.
- Inside a block a value lives in a host register. A guest register is read
  from the state at its first use.
- The allocator is one pass over the straight-line block, with the last use of
  every word known from a pass before it. When the pool is empty, the value
  whose next use is furthest goes to a spill slot.
- Values of two words (`Bits(65..=128)`, `Integer`) take two registers or two
  spill slots. Vector registers stay in the state and are passed to helpers by
  address (H12).
- Write-back: a block writes the registers that it changed at each exit, as
  `Compiled::outputs` and `Leave::outputs` say today. An optimisation that the
  spike used and card J6 may take: write the last value of a guest register at
  the end of the instruction that computes it, so it holds no host register to
  the end of the block. The state is exact for every later instruction of the
  block, because that value is the one they see.

### H4. Entry and exit

Compiled blocks are not functions. One trampoline `enter(context, code)` saves
the callee-saved registers, loads R15 and jumps to the block. A block leaves
by a jump to a common exit that restores them and returns an exit record to
the Rust loop: the block, the exit index, and why (end of the budget, a
lookup miss, a fault, a helper that asks to leave). The spike paid twelve
pushes and pops per block for a prologue and an epilogue. This shape pays them
once per entry from Rust.

### H5. Chaining

An exit whose target is a constant (`B`, `BL`, a conditional branch, the fall
through) starts as a jump to a stub that leaves to the Rust loop with the exit
index. The loop finds or translates the target. It then patches the jump to
go to the target's code, when all of these hold:

- **H5a.** The target has the same `Context` as the block.
- **H5b.** The target is in the same guest page as the instruction that jumps
  (4 KiB, the unit of the softmmu, for every granule). A block was entered
  through a valid translation of its page, so a target in that page has the
  same physical page. A target in another page goes through the jump cache
  (H6), which is invalidated with the TLB.
- **H5c.** The exit is not after an instruction that can change the context
  or the translation: `MSR`, `ERET`, an exception, a TLBI, a hypercall.

The JIT keeps the jumps that were patched to reach each block. When the
block is invalidated, they are set back to their stubs. After a turn of the
block store the links are cut a few at a time, and those to a block that the
turn dropped before that block is freed: until then it is whole and its code
is right (card #2967). Changed code still cuts every link at once.

### H6. Indirect branches

`BR`, `BLR`, `RET`, and a direct branch into another page, look up the target
in a jump cache of the vCPU: 16,384 entries of (virtual PC, context, host
address), direct-mapped by PC and address space, inlined: an index, two
compares and an indirect jump. A miss leaves to the Rust loop, which fills the entry. The cache is
cleared when the TLB is flushed for more than one page, when the `Context`
key cannot tell two address spaces apart (a change of ASID), and when a block
is invalidated. A return stack that predicts `RET` is not in the first cards.

Since card #2990 a `TLBI` that names a page, a range or an ASID drops only the
entries fetched through a mapping of what it names. A `TLBI` of everything, of
a whole regime, of stage 2, or one whose reach is not clear still clears the
cache. The numbers are in `VERIFICATION.md` of `vmlab-hv-tcg-aarch64`.

Card #3048 raised the cache from 4,096 to 16,384 entries and gave each address
space of aarch64 places of its own. A new table base under the ASID of now, a
range of any length, and a write of the permission registers of SPRR that moves
no right to execute no longer clear it.

macos-m1 card #3866 made it 32,768 sets of two entries, the one that was used
last first, in one line of the host's cache (2 MiB on one huge page). The tag of an entry is the
ASID, the guarded state and the rights to execute of SPRR, so that new rights
no longer clear the cache. Code of the privileged level has no ASID in its tag
as long as it comes from global mappings, as a global entry of the TLB has none;
the first page that is not global puts the ASID back until the next clear. After
a miss the entry of the PC in its set is taken again when it was made for the
physical address that the PC has now and nothing ended code since.

Behind it a vCPU has its own table of the blocks that it took last, named by the
physical address and the context (card #3783). Since card #3866 an entry has
eight bytes, so that a look reads one line of the host's cache: 65,536 lines of
eight entries, 4 MiB. The address and the number of the context are mixed by a
product that can be undone. The line is a part of the result and the entry holds
the rest, so an entry never answers for another block, and a drop of a page finds
the address again.

### H7. The softmmu fast path

Today a load is: `Mmu::hit` (the architectural TLB with ASID and permissions),
then `Memory::read` through `GuestBus` (16 % to 21 % of the time, W1c).

The JIT adds a **fast TLB** per vCPU beside the architectural one: two tables
(reads and writes) for each of EL0 and EL1, 4,096 entries (macos-m1 card #3836,
before it 1,024: card #3048), direct-mapped by the 4 KiB page of the virtual address. An
entry is (tag, addend): the tag is the page address, and host address is
virtual address plus addend. The inlined lookup masks the address so that an access that is not aligned to its
size, or crosses its page, misses.

- **H7a.** An entry exists only for a RAM page with the permission, with no
  translated code in it (for the write table), no watch, and no log. MMIO,
  ROM writes, a page of translated code, an exclusive access and 16-byte
  accesses call the existing Rust path (`Side::load`, `Side::store`), which
  also fills the fast TLB. An unprivileged access (`LDTR`, `STTR`) looks up
  the tables of EL0 at either level (card #1221, below). An exclusive mark
  of the CPU does not keep its plain stores from the write table (card
  #2916): a straight store moves no stamp, and the exclusive store compares
  the value. Until then the thunk took the write table away while a mark was
  set, and a guest that leaves marks set paid a call for every store.
- **H7b.** Every flush of the architectural TLB flushes the fast TLB the same
  way: TLBI, a write of `TCR` or `SCTLR`. A
  bitmap of the filled places keeps the cost of a flush or a drop at what the
  tables hold, not at their size. A new ASID changes the set of tables that compiled code reads and
  flushes nothing (card V6, below): the fast TLB keeps a set for each of the
  last eight ASIDs, as the architectural TLB keeps its tagged entries.
- **What an event does not name stays (macos-m1 card #3836).** Three events
  took more than they had to, and take now:
  - a `TLBI` by address the entries of that page, and not those of other pages
    at its places,
  - a `TLBI` of a range over 512 pages of 4K the entries with a page in the
    range (of every ASID), and not every entry,
  - new permission registers of SPRR the entries whose rights are others now.
    An entry has for this the index of its page into those registers
    (`Mmu::rights_changed`). A change of any other control still takes all.

  The architectural TLB does the last two in the same way. The entries of the
  guarded state that does not run are compared with the registers when it
  comes back (`Mmu::flip`).
- **H7c.** A miss is a call that keeps the host registers, in a cold stub
  after the block. It can come back with a fault. Then the block leaves
  through the exit of that instruction (H9).
- **H7d.** 16K and 64K guest pages need no change: the table is in 4 KiB host
  pages (3d:A4).
- **H7e.** The dirty marking of `GuestBus` (`mark_dirty` shows in the
  profile) must still happen for a store through the fast TLB. Card J3 reads
  what it is for today (it is `WriteDiscard` on this path) and either proves
  it is nothing or keeps the write table empty for pages that need it.

### H8. Flags

Card #1142 (S1) makes the flags lazy in the interpreter: a flag-setting
instruction records its operands and its kind, and a reader computes what it
needs. In compiled code:

- **H8a.** A reader in the same block as the writer becomes host flags: `SUBS`
  or `CMP` then `B.cond` is `cmp` and `jcc`, `CSEL` is `cmov`, `CCMP` is a
  compare under a branch. The condition maps directly for a subtraction, with
  the carry inverted (Arm sets C where x86 clears it): HS is `ae`, LO is `b`,
  HI is `a`, LS is `be`, and the signed conditions are the same. For an
  addition and for a logical operation the map is a table of its own.
- **H8b.** At an exit the block writes the lazy record (the kind and two
  operands: two or three stores), not four flags.
- **H8c.** A reader in another block computes the flag from the record, with
  an inlined sequence for the common kinds and a call for the rest.
- **H8d.** Until #1142 is merged, the compiled code computes NZCV as the
  lifters write them today. B1 measured both forms.

### H9. Exceptions and precise state

An instruction that can fault has a `Leave` today: the registers as they were
before it, and the count of completed instructions. The emitter writes one
cold stub per `Leave`. The allocator records where each of those registers is
(a host register, a spill slot, a constant) at that point. The stub writes
them to the state, sets the exit record and leaves. So a fault in the middle
of a block gives the same state as the interpreter gives, and the Rust loop
raises the exception as it does today.

A guard that fails (an alignment check, a range check) is the same stub. An
ordered helper that changes state outside the register slots sees the slots
as they were at the entry of the block, as today (`HelperFn::Ordered`), or the
lifter ends the block before it.

### H10. Interrupts and the budget

At its head a block subtracts its instruction count from a budget in the
context and leaves when the budget is spent. This one check serves three
things:

- **H10a.** The instruction count of the vCPU and the slice.
- **H10b.** The timer deadline: the Rust loop sets the budget so that the
  vCPU leaves in time, as card #1048 made it do within 64 blocks.
- **H10c.** A kick from another thread: an interrupt line that rises, a
  pause, a TLBI from another vCPU, a snapshot. The other thread stores a spent
  budget, and the vCPU leaves at the next block head, at most 64 instructions
  later. A chained loop passes a block head on every turn.

The interrupt is then taken by the Rust loop, at a block boundary, with exact
state.

### H11. Self-modifying code and invalidation

Today a block is checked when it is looked up (`usable`: an epoch, then a
code stamp). Chained code skips the lookup, so invalidation is eager:

- **H11a.** A page that holds translated code has no entry in any write
  table of the fast TLB (H7a). Every store into it takes the Rust path, which
  invalidates the blocks of the page: their entries, their chains (H5), the
  jump cache.
- **H11b.** A store into the block that is running leaves through the exit of
  its instruction, runs that instruction alone in the interpreter, and then
  drops the block, as `Halt::Retry` does today.
- **H11c.** When a page first gets translated code, its write entries must go
  from the fast TLB of every vCPU **before** the code bytes are read. The
  translating vCPU marks the page in a table of the machine, kicks the others
  (H10c) and waits until each has left compiled code once or is outside it.
  The wait is at most one block of the other vCPU. A machine with one vCPU has
  no wait.
- **H11d.** `IC IVAU` and the other cache operations keep what they do today.

### H12. Helpers, FP and vectors

FP, AdvSIMD, crypto and system instructions stay helper calls (3d:G3d), now
called from compiled code with the System V convention: the arguments from
host registers, vector operands by the address of their slots. They are 1 %
of a boot (W1i). Host-FPU fast paths (D11) and inlined AdvSIMD are not in the
cards J1 to J8. Card J9 measures a workload that needs them (`xz`, `sha256`,
a `memcpy` loop of glibc) before a card is written.

### H13. The code cache, eviction, W^X and memory

- **H13a. One cache per vCPU**, as the block cache is today. No lock is on
  the hot path, and a jump is patched only by the thread that runs it. The
  cost is that code used by several vCPUs is compiled once for each, at 0.2
  to 1.1 µs a block.
- **H13b. Size.** B1 measured 34 to 66 bytes of code per guest instruction.
  The default is one region of 256 MiB per vCPU (64 MiB until card
  T3-D3, T3-D3e), reserved at once and touched
  as it fills. It is inside the memory cap of the VM process, beside the 256
  MiB young generation of the block store.
  An `apple-m1` CPU has 512 MiB (`M1_CODE_BYTES`, card #2980): a boot of
  macOS runs about 540 MB of distinct code on each busy vCPU.
- **H13c. Eviction.** The region is cut into parts of 4 MiB (four parts of
  64 MiB until card #2967, whose drop stopped the vCPU for 8 to 17 ms; a
  region under 16 MiB has four), written one after another. When the part that the JIT writes into is full, it goes on to
  the next one, the part written longest ago, and drops only the code in
  it: the blocks of that part lose their code address, the jumps of the
  other parts that are linked into it go back to their stubs, and the jump
  cache is cleared. The code of the other parts stays. The
  pre-decoded blocks stay in the block store, so a block is compiled again
  in about a microsecond when it runs next. Until card J11 the whole region
  was dropped, and the recompiles after a drop were 56 % of the compiles of
  a Debian boot (J11a).
- **H13d. W^X.** The region is a `memfd` mapped twice: one view readable and
  writable, where the emitter writes, and one view readable and executable,
  where the vCPU runs. No page is writable and executable in one mapping.
  `mprotect` around each compile is rejected: two system calls cost more than
  the compile. A single mapping with all three rights is simpler and weaker.
  The operator decided on 2026-11-27 (Q3): the double mapping.
- **H13e.** A perf map file (`/tmp/perf-<pid>.map`) names each compiled block
  by its guest PC, behind a switch, as D2 asks.

### H14. More than one vCPU

- One host thread, one block store, one code cache, one fast TLB and one jump
  cache per vCPU.
- Plain loads and stores are plain host `mov`. The host's ordering (TSO) is
  stronger than what the guest architecture asks, so no barrier is added.
  `DMB`, `DSB` and `ISB` keep their helper.
- Exclusives (`LDXR`, `STXR`) stay calls to `load_reserved` and
  `store_conditional` (3d:R3). A v8.0 kernel uses them for every atomic, so
  card J7 measures their share at 2 and 4 vCPUs. The LSE set (3d:G2, a later
  set) maps to `lock cmpxchg`, `xchg` and `lock xadd` after a fast TLB hit.
- A TLBI that reaches every vCPU, and a page that becomes code (H11c), use
  the kick of H10c.

### H15. Where the code lives

- A new crate `vmlab-hv-tcg-jit`: the assembler, the allocator and the
  emitter over the block form, the code region, the trampoline, chaining, the
  jump cache, the layout of the fast TLB and its inlined sequences, the perf
  map. It knows no guest architecture.
- The block form (`block.rs`: `Op`, `Code`, `Lowering`, `Generic`) moves from
  `vmlab-hv-tcg-aarch64` into `vmlab-hv-tcg-ir`, unchanged. Its header says
  that it knows nothing of aarch64.
- `vmlab-hv-tcg-aarch64` keeps the Rust loop, the exits, the flag maps of H8,
  the fill and the flush of the fast TLB, and the helpers.

## 5. Correctness

The interpreter is proven against QEMU by O3 and O4 of 3d. The JIT is proven
against the interpreter, and against QEMU through the same two harnesses.

- **K1. O3 with the JIT on.** The lockstep compares before every instruction,
  so it runs blocks of one instruction. With the JIT on, each of those is
  compiled. Every operation form, every guard, every fault exit and every
  helper call of the emitter is then compared with QEMU, with the same
  streams, counts and seeds as the 3d cards. Each J card that adds an emitter
  form runs the groups it touches.
- **K2. The block differential in `ci::check`.** Random blocks of 1 to 64
  instructions from the stream generator of O3, on two copies of a
  `FlatMemory`: the interpreter on one, the compiled block on the other. The
  registers, the memory, the exit and the count of instructions must be the
  same. This needs no QEMU, so a bounded run with a fixed seed is a test of
  the merge bar, and a long run is a recipe. It covers what K1 cannot: the
  allocator over many instructions, spills, write-back, flag fusion across
  instructions.
- **K3. The replay check on a real boot.** A switch (`VMLAB_HV_JIT_CHECK=1`)
  runs every block twice. First the interpreter runs it with the access log
  on. Then the compiled block runs from the saved registers with an empty fast
  TLB, so every access calls a helper that serves the load from the log and
  compares the store with the log without making it. The registers and the
  exit are compared. A difference stops the machine with the block, both
  states and the log. This proves the emitter on the blocks of a real boot,
  with MMIO and faults. It does not prove the inlined TLB sequence, which K2
  and unit tests cover. Speed: below the interpreter.
  - **K3a.** `VMLAB_HV_JIT_CHECK_RUNS=<n>` checks the first n runs of each
    compiled block, and every later run is a plain run of its code. Every
    block that runs is still checked, at least once after each compile. A
    check of every run is too slow for the 90 s device timeouts of a Debian
    boot (J2a), so the boot of the proof uses n = 1000.
- **K4. O4 with the JIT on.** The boot lockstep runs as in 3d, with compiled
  one-instruction blocks. It is the nightly and by-hand run that it is today.
- **K5. kvm-unit-tests and S1** with the JIT on, at 1, 2 and 4 vCPUs: the
  timer, the GIC, PSCI, SMP, and the templates. This is the test of
  interrupts at block boundaries, of chaining with a budget, and of H11c.
- **K6. Invalidation tests**: the existing tests of a store into translated
  code, at one address and at two (card #1143), run with the JIT on, plus a
  chained pair and a store from a second vCPU.
- **K7. Snapshots and the debug port.** Compiled code is never saved (D13). A
  restore, a reset and a state replace drop the code cache, the fast TLB and
  the jump cache. A pause stops a vCPU at a block head (H10c), where the
  state is exact, so the debug port reads the same registers as today. A step
  uses the interpreter (H2c). A breakpoint invalidates the block that holds
  its address. The S1 snapshot tests of card C14 run with the JIT on.

What stays unprovable:

- **U1.** Interleavings of several vCPUs in chained code, and the window of
  H11c. Tests find a defect and do not show its absence (3d:U5).
- **U2.** The point where an interrupt is taken differs between the
  interpreter and the JIT. Both are block boundaries and both are valid. No
  test compares them.
- **U3.** That the inlined fast path equals the Rust path for every address
  and every state of the TLB. K2 and the unit tests sample it.
- **U4.** That host flags equal the lazy record for every operand pair (H8a).
  K2 samples it with boundary values.
- **U5.** Everything that 3d already lists (3d:U1 to U7).

## 6. What is shared, and the M1

### Y. riscv64 (3b and 3c)

- **Y1.** The crate of H15 is built once. The riscv64 runtime of 3a records
  Sail frames into the same graph (`vmlab-hv-tcg-ir::native`) and runs it
  with the slot executor `packed`. When 3c lowers its blocks to the block
  form of H15, it gets the emitter, the code cache, chaining and the jump
  cache without new code. So Q1 decides the back end of 3c too.
- **Y2.** The fast TLB of H7 is the softmmu that 3d:R12 said 3b can use. Its
  layout and its inlined sequences are in the shared crate. The fill and the
  flush are per architecture.
- **Y3.** K2 and K3 take the interpreter and the block form as parameters.
- **Y4.** Not shared: the flag maps (riscv64 has no flags), the context key,
  the exits, and the Sail continuation of a failed guard, which 3c must turn
  into an exit of H9.

### A. An Apple M1-class machine

| Code | Need | What this design does |
|---|---|---|
| A1 | 16K pages | H7d: the fast TLB and the chaining rule H5b work in 4 KiB units for every granule. |
| A2 | Pointer authentication | The PAC instructions are helper calls with the keys read from the system register table (3d:A2). `RETAA` and `BRAA` authenticate in a helper and then use the jump cache. A failed authentication is a fault exit (H9). Nothing in the emitter is specific to it. |
| A3 | The extra instruction sets (LSE, RDM, FP16, DotProd, JSCVT, FCMA, LRCPC, SHA3, SHA512, FlagM, FRINT) | Lifters and helpers, by the cards of 3d:A1. LSE gets inlined host atomics (H14). FlagM adds kinds to the lazy record (H8). The rest reaches the emitter as helper calls. |
| A4 | EL2 with VHE | The fast TLB has one pair of tables per translation regime. EL2 adds a pair. The `Context` key already holds the level. |
| A5 | Speed of FP and vector code, which an M1-class guest (macOS, a desktop) uses far more than a server boot | Not in J1 to J8. H12 names the later cards: host-FPU fast paths under D11 and inlined AdvSIMD. |

## 7. Risks and gains

### The three largest risks

- **R1. The JIT alone does not reach D1 on a boot.** The classes that the JIT
  does not touch are 7 % of today's time (W2), which is 1.3 ns per guest
  instruction at 54 MIPS. That alone caps a boot at about 770 MIPS, and QEMU
  averages 470 to 690 with its idle time inside. Each exception, interrupt,
  page walk and device access must also get cheaper. The answer in the plan:
  card J9 profiles a boot on the JIT and writes the next cards from what it
  finds. T1 does not depend on this.
- **R2. A wrong block that no test sees.** A compiled block that differs from
  the interpreter in a rare case (a spill, a flag fusion, a fault exit, a
  write-back) corrupts a guest silently. The answer: K1 to K3 are built
  before the emitter grows (J1 has K1 and K2, J2 has K3), and every later
  card must pass them. The per-block fallback (H2b) lets a card ship an
  emitter form only when it is proven.
- **R3. Invalidation and chaining with several vCPUs.** H11c and the unlinking
  of H5 are the parts with the least test coverage and the worst failure (a
  vCPU that runs stale code). The answer: one cache per vCPU (H13a) so that
  no patch crosses a thread, the stop of H11c before the code bytes are read,
  a stress test in J7, and a switch that turns chaining off for a bisect.

Smaller risks: the allocator's spill is new code (K2 covers it). A code cache
flush in the middle of a boot costs a recompile of the working set (measured
in J4 as a count). The eager write-back of H3 is only an option.

### G. The gain of each step

| Code | Step | Gain | Kind |
|---|---|---|---|
| G1 | Compiled pure operations, without the dispatch (J1) | 5.1 to 6.6 times on the block itself (interpreter 410 to 842 MIPS, direct 2,107 to 5,562) | measured on the spike |
| | | A boot: 1.4 to 1.6 times. CoreMark: 1.7 to 2 times. Basis: W1a is 39 % and 54 % of the time and becomes a fifth of itself. Memory and block lookup are unchanged in J1. | est. |
| G2 | The inlined softmmu (J3) | A load and store block runs at 2,430 MIPS with the TLB inlined | measured on the spike |
| | | A boot: 1.3 to 1.5 times more. Basis: W1c, W1d and W1e are 22 % to 28 % of today's time. | est. |
| G3 | Chaining, the jump cache, no register copies (J4) | 1.25 to 2.1 times on a block that loops | measured on the spike |
| | | A boot: 1.5 to 2 times more. Basis: W1b and W1f are 25 % of today's time, which is most of what is left after G1 and G2. | est. |
| G4 | Flags as host flags (J5) | 1.2 to 1.7 times on a block that ends in a compare and a branch | measured on the spike |
| | | In the interpreter alone, card #1142 reports 13 % on CoreMark. | reported by that card |
| G5 | All of J1 to J8 | A Debian boot at 1 vCPU: 279.2 MIPS, 64.4 s to agent ready. CoreMark: 2,024.8 MIPS. The scalar loop: 2,040.4 MIPS. The estimate was 250 to 450 and 1,500 to 3,000 MIPS. | measured by card J9 (J9b) |
| G6 | Translation cost added by the emitter | 0.2 to 1.1 µs per block on top of 8 to 17 µs | measured |

Each J card replaces the estimate of its row by a measured bench row.

### G1, measured by card J1

Helios, 2026-11-27, one vCPU, *measured*. Other cards ran boots and builds
at the same time (load average 5 to 19 of 32 threads), so the interpreter
side moved by a factor of 1.6 between two runs of the same commit. The rows
are in `bench/history/aarch64.jsonl` (backends `interpreter` and `jit` for
the flat images, `vmlab-hv` with `env.jit` for the boot).

| Workload | Interpreter | JIT (J1) | Gain |
|---|---|---|---|
| CoreMark mix, flat, MIPS (median of 3, cores 28 to 31) | 93.4 | 147.7 | 1.58 times |
| Scalar loop, flat, MIPS | 95.1 | 167.2 | 1.76 times |
| Debian 13 boot to agent ready, s (cores 12 to 15) | 244.5, and 390.5 in an earlier run | 193.1, and 186.9 in an earlier run | 1.27 to 2.1 times |
| The same, average MIPS over 18.01e9 instructions (3d:M2) | 74, and 46 | 93, and 96 | |

- **J1a.** CoreMark's checksums hold on both sides. No instruction of the
  flat images runs in the interpreter (H2b). In the boot, 52.3 million of
  19.0e9 instructions (0.28 %) ran in the interpreter, in 6.7 million runs
  of 361 blocks that the emitter refused: `RBIT` has no inline form yet, and
  the string functions of the kernel and of glibc use it.
- **J1b.** Compile time is larger than B1 said. The boot compiled 1.13
  million blocks in 12.4 s (11 µs a block, 6 % of the boot) to 448 MB of
  code (395 bytes a block), and the 64 MiB region was full and dropped 6
  times (H13c). CoreMark: 337 blocks in 1.5 ms (4.4 µs a block). The basis
  of an explanation, not measured: the emitter allocates its use lists and
  effect lists on the heap per block, and every drop of the region compiles
  the working set again.
- **J1c.** The gain is below the estimate of G1 (1.7 to 2 times on CoreMark).
  The basis of an explanation, not measured: every load and store goes
  through the thunk, which puts the words that it reads into the frame and
  saves the caller-saved registers that hold values. J3 inlines them.

### G2, measured by card J3

Helios, 2026-11-27, one vCPU, *measured*, the JIT on for both columns.
"Before" is J1 with card S3 (#1147, RAM straight from the TLB entry)
merged in, commit `55866877`, because J3 builds on the host address of the
S3 entry (H7 below). "After" is J3 on top of it, commit `4e079406`. Other
cards ran boots and builds at the same time (load average 4 to 9 of 32
threads). The rows are in `bench/history/aarch64.jsonl`.

| Workload | Before (J1 and S3) | After (J3) | Gain |
|---|---|---|---|
| CoreMark mix, flat, MIPS (median of 3, cores 28 to 31) | 196.1 | 228.9 | 1.17 times |
| Scalar loop, flat, MIPS (no load or store in its loop) | 175.2 | 167.8 | none: noise |
| Debian 13 boot to agent ready, s (median of 3, cores 28 to 31) | 180.3 | 152.3 | 1.18 times |
| The same, boot MIPS of the bench | 99.6 | 118.5 | 1.19 times |

- **J3a. The hit rate.** CoreMark: 67,145,095 inlined loads and stores in
  the blocks that ran to their end, 6 misses. The boot, at 17.0e9
  instructions: 3,448,872,419 inlined accesses and 70,434,658 misses, a
  hit rate of 98.0 %. In both, no block and no instruction of the flat
  images ran in the interpreter (H2b). The boot ran 44.8 million of 17.0e9
  instructions (0.26 %) in the interpreter, in 358 refused blocks, as in
  J1a.
- **J3b. One fast path.** The fast TLB is not a second softmmu: its entries
  are copies of the entries of the architectural TLB with the host address
  that card S3 put there, filled where the Rust paths of S3 reach RAM
  through that address and under the same rules (H7a, H11a), and flushed
  with them (H7b). The Rust paths are those of S3, unchanged.
- **J3c. H7e settled.** `mark_dirty` of `WriteDiscard` does two things.
  It moves the write generations (the stamps of code and of reservations),
  which a store needs only for a page with a watch word that is odd or
  with code of this CPU, and such a page has no write entry or tells the
  memory after its write (`WATCHED`), as the straight store of S3 does. And
  it drops the private pages of a region that `arm` armed (the PAM banks of
  q35), and a memory with such a region hands out no host pages at all
  (`GuestBus::direct`), so it has no fast entries. Nothing else reads it.
- **J3d. Exact for one vCPU and the same as S3 for more.** A store through
  the fast TLB reads the watch word after its write, as the straight store
  of S3 does, so the argument of S3 for a page that another vCPU starts to
  translate (`membarrier`) holds for it. H11c, which drops the write
  entries of every vCPU before the code is read, is J7.
- **J3e. The lockstep.** The lockstep keeps every access of the CPU, so its
  blocks are compiled with every hit kept (`jit::Memory::Logged`), with the
  same lookup as in a run without the log. K2 keeps the accesses of every
  other round and compares the two lists.
### J2, the proof tools (measured)

Helios, 2026-11-27, *measured*, with the load average of the host at 5 to
14 of 32 threads. The tools: `VMLAB_HV_JIT_CHECK` (K3, K3a),
`VMLAB_HV_JIT_PERF_MAP` (H13e), the counters of the debug log, and
`Cpu::seed_jit_defect` for the tests.

| Proof | Result |
|---|---|
| K3 on a Debian 13 boot, 1 vCPU, `VMLAB_HV_JIT_CHECK=1` and `VMLAB_HV_JIT_CHECK_RUNS=1000` | The login prompt on `ttyAMA0` after 244.1 s, no difference. 855,603 compiles and 134.3 million checked runs (637.7 million instructions) up to the last counter line, at 18.0e9 instructions. The same setting reached agent ready in 266.6 s in a run of the bench. |
| K3 of every run on the same boot | No difference in 2.45 billion checked runs (14.97e9 instructions). At 32 MIPS the boot fell into emergency mode on the 90 s device timeouts after 544 s, before the login prompt (J2a). |
| K3 on the K2 streams, seed `0x3e0001`, 1,000 rounds (`tests/jit.rs`) | 5,185 checked runs, no difference. |
| A seeded defect (`Defect::AddSubtracts`: `Code::Add` subtracts) | K2 finds it in round 1 (the states differ). K3 finds it in round 1: a store at another address than the interpreter's. |

The rows before (`cc6060d7`, `next`) and after (`76a9a1dd`), interleaved on
the same cores, in `bench/history/aarch64.jsonl`. MIPS, median of 3, cores 20
to 23 for the flat images; one boot each, side by side on cores 12 to 15 and
16 to 19. The second pass of the flat images ran while the load rose; its
rows are in the history too.

| Workload | Before | After |
|---|---|---|
| CoreMark mix, flat, JIT | 160.3 | 158.4 |
| Scalar loop, flat, JIT | 176.5 | 175.5 |
| CoreMark mix, flat, interpreter | 133.5 | 113.3 |
| Scalar loop, flat, interpreter | 149.7 | 131.4 |
| Debian 13 boot with the JIT, to agent ready, s | 219.1 | 187.1 |
| The same, boot MIPS | 82.5 | 96.0 |
| Instructions in the interpreter (H2b) in the boot, in blocks | 48.6 million in 6.17 million | 45.2 million in 5.74 million |

No instruction of the flat images ran in the interpreter. The interpreter rows
of the flat images moved by 13 % between the two passes of one commit as well
(`cc6060d7`: 133.5 and 108.9 on CoreMark), so the difference in that pair is
the noise of the host. J2 changes no emitter form and the plain run of a
compiled block only by its counters.

- **J2a.** K3 costs per block a copy of the 72 register slots and one
  compare, the slow paths of the loads and stores in the interpreter (the
  log is on), and the replay through its own thunk. A block with an ordered
  helper call copies and compares the whole state. The first build cloned the
  whole state twice per block and formatted the two ends of every run: 15 to
  20 MIPS. Without both, 32 MIPS. A first build of J2 also slowed the plain
  JIT by a fifth (145 against 181 MIPS on the loop): the replay was a branch
  in the one thunk, and the run of compiled code was no longer inlined.
- **J2b.** The perf map is `/tmp/perf-<pid>.map` behind
  `VMLAB_HV_JIT_PERF_MAP=1`: the trampoline as `vmlab-hv-jit enter`, and each
  block as `a64 <pc> pa <physical address> el<n> <count> insns`. After a reset
  of the region an address can carry two names: the later line names the
  code that is there now.
- **J2c.** The counter line of the debug log (every 1e9 instructions, from
  `vmlab_hv_vmm::vcpu::emulated`) gains the fallbacks (runs of refused blocks,
  and runs that the budget sent to the interpreter), the exits of compiled
  runs by kind (the end of the block, an exception, a store into translated
  code, a stop) and the runs and instructions that K3 checked. The bench reads
  them into `jit_reports`.
- **J2d.** K6: the tests of a store into translated code (into its own
  block, through another address, under an address that maps other code, at
  two addresses, a write from outside, a data store that keeps the blocks)
  run on the interpreter, on the JIT and on the JIT with K3, and a new test
  stores from a second CPU into code that the first ran. A chained pair waits
  for J4.
- **J2e.** No emitter form changed, so K1 had no group to run. K2 ran in
  `ci::check` (`tests/jit.rs`).
### G3, measured by card J4

Helios, 2026-11-27, one vCPU, *measured*. Before: `b640db7c` (`next` with
J1). After: `f286f9b3`. Other cards ran boots and builds at the same time
(load average 7 to 27 of 32 threads). The rows are in
`bench/history/aarch64.jsonl`.

| Workload | JIT, J1 | JIT, J4 | Gain |
|---|---|---|---|
| Scalar loop, flat, MIPS (median of 3, cores 28 to 31) | 163.6 | 1,901.9 | 11.6 times |
| CoreMark mix, flat, MIPS | 143.6 | 315.2 | 2.2 times |
| Debian 13 boot to agent ready, s (median of 3, cores 12 to 15) | 168.4 (166.3 to 170.5) | 136.4 (132.4 to 157.8) | 1.23 times |
| The same, boot MIPS | 106.5 | 132.1 | 1.24 times |

- **J4a. Where the exits go.** An exit of a block is a linked jump, a hit
  of the jump cache, or a return to the Rust loop. CoreMark: 54.37 million
  linked, 1.65 million hits, 463 to the loop. The boot, the last report of
  the first run (18.0e9 instructions): 2,496 million linked (81 %), 339
  million hits (11 %), 247 million to the loop (8 %), of which 106 million
  are misses of the jump cache (a hit rate of 76 %) and 33 million are jumps
  not linked yet. The jump cache was emptied 1.28 million times: every write
  of TTBR0 or TTBR1, every TLBI, and every new epoch. The kernel has no
  hardware PAN (`cortex-a53`), so it writes TTBR0 at every entry from EL0
  and every return to it.
- **J4b. The interpreter share** is that of J1: 47.4 million of 18.0e9
  instructions (0.26 %) in 6.0 million runs of 361 refused blocks. No
  instruction of the flat images runs in the interpreter.
- **J4c. With `VMLAB_HV_JIT_CHAIN=0`** the flat rows are those of J1 (163.1
  and 142.9 MIPS): the switch leaves the code of J1.
- **J4d. Code.** The boot compiled 826,000 blocks to 284 MB of code (344
  bytes a block) and dropped the region 4 times, against 550,000 blocks, 120
  MB and one drop before: the exits are longer, and every drop compiles the
  working set again.
- **J4e. Two boots fell into emergency mode** at the first commits of the
  card (`01d6a923`, `e8e239ff`), both with heavy work of other processes on
  the host: udev did not find the EFI partition within its 90 s, where the
  other boots needed 22 to 35 s. A boot with only the linked jumps, one with
  only the jump cache, and one with both passed at low load. At those
  commits each clear of the jump cache wrote all of its 128 KiB, and a phase
  with many system calls paid two to four of those writes for each call.
  Since `ca9d9be6` a clear moves a generation that every key holds, and the
  three boots of the rows passed at a load of 15 to 27. That the clear was
  the cause, and not a defect of the chaining, is an explanation and not
  proven. Its basis: the failed phase ran the same instructions in more host
  time, the boots of each half and the boots after the change passed, and
  K1 and K2 found no difference.

### J7, more than one vCPU (measured)

What card J7 built:

- **J7a. The seat (H10c).** The context of compiled code is no longer on
  the stack of a run. It is in a seat (`vmlab-hv-tcg-jit::seat`) at an
  address that lives as long as the CPU: the seat of its interrupt lines
  (`exec::Lines`), or a seat of its own. Another thread kicks the run with
  one atomic subtraction of 2^40 from the budget, and the next block head
  leaves. The head subtracts with a plain read-modify-write, so a kick that
  lands inside it is lost. A thread that waits for the CPU kicks again
  every 64 turns of its wait. The owner reads the budget back as its
  remainder by 2^40, so the count of instructions is exact after any
  number of kicks, and a run holds at most 2^38 instructions.
- **J7b. Who kicks.** An interrupt line that rises (`CpuLine::set_level`).
  A kick of the VMM (a pause, a snapshot, a change of the run state), which
  also sets `Lines::leave`, so that `run` ends at the next block and not at
  the end of its slice. Every post to a mailbox. The thunk kicks its own
  run, as before, after a store into translated code, and after a wait of
  J7c in which the CPU took code mail or an invalidation of its TLB: the
  rest of the run would follow links and a jump cache of translations
  that are gone. A line and a kick of the VMM kick once. When the head of a
  block overwrites that kick, the interrupt or the pause waits for the end
  of the run, as before J7 (`CHAIN_SLICE`); only a waiter of a mailbox
  kicks again.
- **J7c. Code mail (H11a with several vCPUs).** A store that ended
  translated code of some CPU made the watch word of its page even. The
  memory counts these writes for each handle (`Memory::ended_code`). The
  CPU that made the store posts code mail to the others, kicks them and
  waits until each one that runs has taken it, before the store
  instruction completes. It waits after it lets go of the lock of an
  exclusive store. A CPU that takes code mail starts a new epoch: its
  compiled code leaves at the next block head, every link is unlinked,
  and each block passes its code stamp again before it runs. Before J7 a
  CPU learned of such a store at the end of its slice of 65,536
  instructions, and ran the old code of a chained loop until then.
- **J7d. H11c.** A CPU that translates code in a page that it holds no
  code of posts the page (`Invalidation::CodePage`) after it makes the
  watch word odd and before it reads the code. It waits until every other
  CPU that runs has dropped its write entries of the page from its fast
  TLB. A translation whose watch word changed while it read the code
  (`watch_holds` is false) ends its epoch after its run: a block without a
  stamp chained and ran until the next epoch before.
- **J7e. The TLBI broadcast** is that of card C13 with the kick. A CPU
  applies the mail to its architectural TLB, which flushes the fast TLB the
  same way (H7b), and the next run empties the jump cache, because the
  changes of the MMU moved. A broadcaster waited up to `CHAIN_SLICE` (4,096
  instructions) of each other CPU before J7 and waits one block now.
- **J7f. Counts.** The JIT line of the debug log ends with what the CPUs
  of a machine told each other: exclusive loads and stores, code mails,
  code pages, and the time spent waiting. `bench/lib.py` reads them.

Proof, helios, 2026-11-27, *measured*:

| Proof | Result |
|---|---|
| The stress test of J7 (`a_cpu_in_chained_code_runs_the_code_that_another_cpu_stored`, two CPUs on two threads on a `GuestBus`, the JIT and chaining on): the writer stores `MOVZ X1, #round` into a function that the runner calls from a chained loop, then publishes the round; the runner checks the value and acknowledges | 10,000,000 rounds in 43.2 s, no stale execution (`VMLAB_HV_J7_ROUNDS=10000000`). The test of `ci::check` runs 20,000 rounds. A build that told the others after the stores of the Rust paths but not after the store that `Memory::write` serves stopped in its first rounds with the runner on old code: the test sees the defect. |
| The exclusives stress test of card C3 (`two_cpus_count_under_a_spinlock_and_with_exclusives_and_lose_nothing`) | Passes on the interpreter and with the JIT and chaining, both with the mailboxes of two CPUs. |
| K3 on a Debian 13 boot at 2 vCPUs, `VMLAB_HV_JIT_CHECK=1` and `VMLAB_HV_JIT_CHECK_RUNS=1000` | Agent ready after 93.7 s, no difference. 150.1 million checked runs (722.7 million instructions) over both vCPUs up to their last counter lines, at 18.0e9 instructions. |
| kvm-unit-tests (`just tcg-a64-kvm-unit-tests`, `VMLAB_HV_JIT=1`; `selftest-smp`, `gicv2-ipi`, `gicv2-mmio`, `gicv2-mmio-3p`, `gicv2-active` and `psci` at 4 vCPUs) | 11 tests. vmlab-hv passes every subtest that it passes on the interpreter. QEMU failed `psci: cpu-on` in one of its two runs. |

The rows, before (`6242195c`, `next`) and after (`3b07327b`), side by
side: cores 20 to 23 and 24 to 27 for the boots, 28 to 31 for the flat
images, the median of 3, at a load of 3 to 11 of 32 threads. The boot rows
of both sides are marked dirty: the flat rows of the same checkout were
written first.

| Workload | Before | After |
|---|---|---|
| Scalar loop, flat, JIT, MIPS | 1,876.0 | 1,959.2 |
| CoreMark mix, flat, JIT, MIPS | 1,479.9 | 1,558.0 |
| Debian 13 boot to agent ready, 1 vCPU, s | 102.9 | 93.0 |
| The same, boot MIPS | 174.3 | 191.7 |
| Debian 13 boot, 2 vCPUs, s | 80.2 | 72.2 |
| The same, boot MIPS (both vCPUs) | 231.0 | 256.2 |
| Debian 13 boot, 4 vCPUs, s | 108.8 | 114.3 |
| The same, boot MIPS (four vCPUs) | 179.0 | 171.8 |
| Instructions in the interpreter (H2b), 1 vCPU, at the last report | 44.0 million of 17.0e9 in 5.60 million runs | 43.5 million of 17.0e9 in 5.56 million runs |

No instruction of the flat images ran in the interpreter. The 4 vCPU
boots of both sides slowed from repeat to repeat (76 to 143 s and 72 to
145 s) while the load of the host rose, so that row holds no difference
of the two.

- **J7g. The share of exclusives** (after, the sum over the vCPUs at their
  last report, about 17e9 instructions). It is a share of the instructions
  that ran, from the counts of J7f, not a sampled profile of the host time.

  | vCPUs | Exclusive loads | Exclusive stores | Share of the instructions | Code mails | Code pages | Waiting |
  |---|---|---|---|---|---|---|
  | 1 | 12.0 million | 11.9 million | 0.14 % | 0 | 0 | 0 |
  | 2 | 27.3 to 30.9 million | 11.3 to 12.9 million | 0.23 to 0.24 % | 2,412 to 2,559 | 11,259 to 11,573 | 114 to 136 ms |
  | 4 | 44.9 to 64.6 million | 10.6 to 11.2 million | 0.33 to 0.42 % | 2,392 to 2,442 | 16,408 to 17,447 | 2.6 to 8.2 s |

  The stores stay at about 11 million and the loads grow with the vCPUs:
  the extra loads are spins of a lock (`LDAXR` until the lock is free). At
  4 vCPUs on 4 host cores the waits of J7c and J7d took 2.6 to 8.2 s of
  CPU time over a boot of 72 to 145 s, 0.2 to 0.5 ms a wait. The basis of
  an explanation, not measured: a waited CPU whose thread is not on a
  core (four vCPU threads and the threads of the devices share four
  cores) takes its mail only when it runs again.

### G4, measured by card J5

Helios, 2026-11-27, one vCPU, cores 28 to 31, three repeats, *measured*.
Both sides are one binary: `VMLAB_HV_JIT_FLAGS=0` turns the forms of H8 off
and leaves the forms of J1. Other cards ran builds and boots at the same time
(load average 5 to 25). The rows are in `bench/history/aarch64.jsonl` with
the note "card J5".

| Workload | J1 forms | Host flags (J5) |
|---|---|---|
| CoreMark mix, flat, MIPS (median) | 164.4 | 169.6 |
| Scalar loop, flat, MIPS (median) | 158.3 | 154.4 |
| Debian 13 boot MIPS to agent ready (median, two sets) | 132.7 and 109.0 | 127.0 |

- **J5a.** What is built. H8a: a comparison (`Equal`, `NotEqual`, `Less`,
  `LessEqual`, `IsZero`) whose one reader is the next operation, a `Select`
  or a `Guard`, is a `cmp` and a `cmov` or a `jcc`. A signed order, which the
  lifter writes as an unsigned order of two values with flipped sign bits,
  is a `cmp` at 32 or 64 bits with a signed condition, and an `And` compared
  with zero is a `test`. H8b needed no change: the lifter of #1142 writes the
  record (the kind and two operands) as outputs of the block, a store each.
  H8c: a call of `a64_condition` is inline for seven kinds of record (a
  compare at 64 and 32 bits, a logical result at both, the explicit flags as
  a mask of 16 bits, a sum without a carry in at both), from the map
  `flags::host_forms`, and a call for the rest. HI and LS after a sum have
  no host condition and call.
- **J5b.** The gain is below G4 (1.2 to 1.7 times): CoreMark gains 3 %, and
  the loop and the boot move by less than the noise. CoreMark has 545 fused
  comparisons in 337 blocks and no lazy condition. The basis of an
  explanation, not measured: a fused comparison saves a `setcc`, a `test`
  and a register, about two host instructions of the 40 to 60 of a block,
  and every block still leaves to the Rust loop. The spike measured G4 on
  chained blocks, which J4 brings.
- **J5c.** Not fused: the `And` and `Or` of comparisons that `CCMP` leaves,
  a lazy condition whose reader is a `Select` (it is a `setcc` and a
  `test`), and a comparison that is not just before its reader. In the
  blocks of `CMP` with `B.cond`, `CSEL` and `CSET`, `TST` with `B.cond` and
  `CMN` with `CSET`, the reader is always next.
- **J5d.** One boot of the twelve went to emergency mode, with the host
  flags on: `systemd-udevd` took more than 90 s to start, `/boot/efi` timed
  out, and the vCPU ran 1e9 instructions in 66 s, so the guest was mostly
  waiting. That set of three has no row. The other five boots with the host
  flags on and all six without them reached agent ready. No serial log of
  the twelve has a segfault, a trap or an oops. K1 and K2 found no
  difference. This card does not show whether the JIT caused it. It is a
  risk for T1 (J8).

### J6, measured by card J6

Helios, 2026-11-27, one vCPU, *measured*, the JIT on for both columns.
Before: `6242195c` (`next` before J5 was merged). After: `078143df`, the
same base with this card. Both sides lack J5 (G4). The two boots of
each pair ran side by side, on cores 12 to 15 and 16 to 19. Other cards ran
builds and boots at the same time, and the merge bar of this card ran
during the third pair of Debian boots (load average 6 to 15 of 32 threads).
The rows are in `bench/history/aarch64.jsonl`.

| Workload | Before | After | Gain |
|---|---|---|---|
| CoreMark mix, flat, MIPS (median of 3, cores 28 to 31) | 1,562.9 | 1,854.2 | 1.19 times |
| Scalar loop, flat, MIPS | 1,967.9 | 1,983.0 | none: noise |
| Debian 13 boot to agent ready, s (median of 3) | 88.3 (82.7 to 112.3) | 84.4 (81.4 to 118.6) | 1.05 times |
| The same, boot MIPS | 203.1 | 212.3 | 1.05 times |
| Blocks refused by the emitter in the Debian boot (H2b), each repeat | 357, 347, 354 | 0, 0, 0 | |
| Instructions in the interpreter in the Debian boot, each repeat | 44.0, 43.7, 46.9 million in 5.60, 5.57, 5.98 million runs of refused blocks | 15, 9, 0, in 2, 1, 0 runs at the budget (H2c) | |
| Fedora 44, the same counts at 29e9 to 31e9 instructions (J6f) | 757 blocks refused, 283.3 million instructions in 21.4 million runs | 0 refused, 30 and 34 instructions in 3 runs at the budget, in two runs | |
| K3 on Debian 13 (`VMLAB_HV_JIT_CHECK_RUNS=1000`), agent ready, s | | 144.2, no difference, 137.3 million runs checked | |

- **J6a. The fallback count is zero.** No block of the Debian or the Fedora
  boot runs in the interpreter for a missing form. What runs there is H2c:
  a block that the budget does not hold whole runs one instruction at a time
  (0 to 15 instructions a boot). No instruction of the flat images runs in
  the interpreter, before or after.
- **J6b. What the boots refused** was `RBIT`, as J1a found: with its form
  no block is refused, and on a host with `lzcnt`, `bmi1` and `popcnt`
  (helios) the emitter has no other refusal of a form.
- **J6c. The other forms** replace calls of the thunk, which were no
  fallback. The gain on CoreMark is theirs: no block of the flat images was
  refused before either. Which of them gives it is not measured. The basis
  of an explanation: its functions save and restore registers in pairs,
  and an `LDP` or an `STP` is now inline over the fast TLB.
- **J6d. Code.** The Debian boot compiled 0.95 million blocks to 455 MB of
  code (479 bytes a block) and dropped the region 6 times, against 0.88
  million, 368 MB (418 bytes a block) and 5 drops before, and every drop
  compiles the working set again. Compile time 6.8 s against 5.7 s. The
  basis of an explanation, not measured: a pair and a generic of two words
  are longer inline than a call of the thunk.
- **J6e. Not done:** the eager write-back of H3, which the card left
  optional: neither built nor measured.
- **J6f. Fedora at one vCPU** reached emergency mode in both runs of this
  card and in the run of `next` beside the first, on a 90 s device timeout
  (`boot-efi.mount`, `boot.mount`), as card #1048 found. Its counts in the
  table are those of the counter line at 29e9 to 31e9 instructions, into
  systemd, of the 30.7e9 of a whole boot (3d:M2). T1 (J8) still asks for
  Fedora at agent ready.

### T1, measured by card J8

Helios, 2026-11-28, *measured*. The JIT is on by default (Q2): every boot
of the after column ran with no `VMLAB_HV_JIT` in its environment, and each
vCPU said in its log that the JIT was on. Other cards ran builds and boots
at the same time (load average 2 to 10 of 32 threads). The rows are in
`bench/history/aarch64.jsonl` with the note "card J8". The boots of the
1 vCPU column ran on cores 20 to 23, those of the 2 vCPU column on cores 24
to 27, the two columns side by side.

| Template | 1 vCPU, s (each repeat) | 2 vCPUs, s (each repeat) |
|---|---|---|
| alpine-3.23 | 124.3, 88.4, 93.9 | 108.6, 120.3, 96.3 |
| debian-13 | 92.5, 78.2, 96.2 | 57.4, 60.2, 53.6 |
| fedora-44 | 168.5, 148.4, 150.4 | 168.5, 159.0, 160.4 |
| ubuntu-24.04 | 108.7, 107.0, 106.8 | 100.3, 96.4, 95.0 |

- **J8a. T1 holds.** All 24 boots reached agent ready. No serial log of
  the 24 has a line of emergency mode, a failed dependency or a timed-out
  job. The boot MIPS row of Debian at one vCPU is 195.5 (189.6 to 230.3),
  above 150. Fedora at one vCPU, which fell into emergency mode in every
  run of J6 (J6f) and of #1048, reached agent ready in 148 to 169 s.
- **J8b. The fallback count is zero** in every boot: no block refused, and
  85 to 7,788 instructions a boot in the interpreter at the budget (H2c).
- **J8c. Before and after.** The JIT code did not change, only its default,
  so the two sides measure the same code. Before: `next` (`a734a48c`) with
  `VMLAB_HV_JIT=1`. After: this card with no switch. Side by side, Debian at
  one vCPU, the median of 3, cores 12 to 15 and 16 to 19: 70.1 s (256.5
  MIPS) before and 74.6 s (241.2 MIPS) after, inside the spread of each
  side (23.9 and 23.0 s). An earlier pair one after the other on cores 20
  to 23: 57.1 s before and 76.2 s after, with the load of the host
  changing between them. The flat images, cores 16 to 19: CoreMark 2,036
  MIPS before and 2,075 after, the scalar loop 2,091 and 2,126. No
  instruction of the flat images ran in the interpreter.
- **J8d. bench-check** compares a JIT row with the JIT row before it and an
  interpreter row with the interpreter row before it, leaves the rows of K3
  out, and fails a JIT row whose boots ran more blocks in the interpreter
  for a missing form than the JIT row before it.
- **J8e. K7.** The snapshot, debug port and reset tests of card C14 run with
  the JIT and on the interpreter, in `vmlab-hv-vmm` and at S1 over the
  control socket (VERIFICATION.md, card J8).
- **J8f. K4, the first difference and its fix.** `just
  tcg-a64-boot-lockstep` (AAVMF 2026.08+ds-2 of `guest/fetch-firmware.sh`,
  QEMU 11.1.3, cores 28 to 31) with the JIT on, as every machine CPU runs
  now: every instruction ran as a compiled block of one (the report counts
  the runs of compiled code). The first run stopped at a CPU difference
  after 318,699,178 instructions: at an `ISB` after `MSR DAIFClr` our CPU
  took an interrupt that the leader did not take there. It was the harness,
  not the JIT: since card C13 a CPU of a machine reads the lines of its
  machine before every block, so the follower took an interrupt that its
  GIC had pending, where the lockstep means the leader to lead every
  interrupt. The interpreter reads them the same way, and no O4 run had
  passed that point since C13. The lockstep now runs its CPU without those
  lines. The second run had no CPU difference in 351,352,701 instructions,
  all of them compiled, with 4 interrupts taken where the leader took them,
  each pending in our GIC, 2 host calls and 1,266 device reads with no
  device finding. There the leader stopped writing its stream, before the
  boot menu: QEMU with the plugin and no follower (`--leader-only 1`)
  stops at the same instruction, 351,352,700, so the end of that run is
  the leader's and not ours. Why QEMU stops there is not known.
- **J8g. Not done: K4 for Debian to agent ready.** The boot lockstep boots
  the firmware with no disk. A Debian boot needs the disk and the virtio
  devices on both sides, with the leader leading their completions, and an
  agent at its end. The leader runs at 0.53 million instructions a second
  with the plugin, so the 18e9 instructions of a Debian boot are about 9.4
  hours. Neither the follower for that boot nor its nightly run was built.
  Card #1187 built both: "K4, measured by card #1187" below.

### C13b, measured by card C13b (#1144)

Helios, 2026-11-28, *measured*, `next` at `4af3439a` with the JIT on by
default. Other cards ran builds and boots at the same time, and so did this
card: its merge bar, the boot that wrote the windows of O4w and the window
lockstep (load average 4 to 12 of 32 threads).

**The stack profile.** Debian 13 to agent ready at one vCPU, cores 16 to
19, a W1 build (line tables, frame pointers), `VMLAB_HV_JIT_PERF_MAP=1`,
sampled by `measure/ipstack.c` at 1000 Hz with the user call chain over
frame pointers, every 5 s from the release of the CPUs to agent ready (79.0
s, 16 windows, 73,954 samples, 99.2 % of them on `vcpu-0`), and resolved by
`measure/ipstack.py`. Compiled code keeps no frame pointer, so a chain that
starts in it ends there: the leaf is what the numbers below count.

| Leaf (its caller) | Share of the vCPU |
|---|---|
| Compiled code | 17.3 % |
| `Seat::prepare` (`run_chained`) | 10.7 % |
| libc, a function that it does not export, with no frame below (called from compiled code or a helper) | 8.4 % |
| `run_chained` (`execute`) | 5.4 % |
| `execute` (`run_inner`, and `Cpu::run_block_within`) | 6.0 % |
| `Cpu::run` (`EmulatedVcpu::run`) | 4.5 % |
| `thunk` (compiled code) | 3.3 % |
| `Jit::link` (`make_link`) | 2.5 % |
| The map of blocks by (address, context): `remove` and `insert` | 2.2 % |
| libc again, called from `Cpu` (1.4 %), from `asynchronous` (1.1 %), from the translation (1.0 %) and from `Vec` growth (1.3 %) | 4.8 % |
| `Cache::revive` | 1.2 % |
| `GuestBus::write` and `load_reserved` behind a store pair, a `DC ZVA` and a load | 2.5 % |
| The translation (class of `ipclass.py`) | 6.0 % |
| FP and vector helpers (`simd::same`, `lane`, `eval`, `run`) | 2.7 % |

- **C13b-P1. The three largest costs that remain.**
  1. *Into and out of compiled code*: `Seat::prepare`, `run_chained`,
     `execute`, `Cpu::run`, `run_inner` and the thunk, 31.5 % together. The
     J8 rows count 247 million entries into compiled code in a Debian boot,
     one for every 73 instructions. `Seat::prepare` writes the budget of the
     seat with a sequentially consistent store at each entry, which on x86
     waits for the store buffer of the code before it (basis of the
     explanation, not measured apart): its 10.7 % of 79 s are about 34 ns
     an entry.
  2. *Translation and the code cache*: the lift and the emitter (6.0 %),
     `Jit::link`, the map of blocks, `Cache::revive` and the allocations of
     the translation, about 14 % together. J6d counts 0.95 million blocks
     and 6 drops of the region in a boot, each drop compiling the working
     set again.
  3. *Memory behind the fast TLB*: the libc function with no frame (8.4 %),
     libc under `asynchronous` (1.1 %) and the RAM paths of `GuestBus`
     (2.5 %), about 12 %. Which libc function it is was not resolved: glibc
     does not export its memmove and memset, and no caller is in the chain.
- **C13b-P2.** The guest's own work, compiled code, is 17.3 % of the vCPU.

**S1, the boot matrix.** The four templates at 1 and 2 vCPUs, three repeats
each, to agent ready (`bench/run.py --suite boot`), the 1 vCPU column on
cores 20 to 23 and the 2 vCPU column on cores 24 to 27, side by side. This
card adds no row to `bench/history/aarch64.jsonl`: it changed no speed, and
its rows ran on a host that other cards and this card loaded, so they would
be a wrong base for the next speed card to compare with.

| Template | 1 vCPU, s (each repeat) | 2 vCPUs, s (each repeat) |
|---|---|---|
| alpine-3.23 | 113.6, 124.3, 98.7 | 108.2, 95.0, 88.3 |
| debian-13 | 76.8, 84.6, 80.5 | 54.8, 54.5, 54.1 |
| fedora-44 | 172.5, 160.5; 149.6, 157.1, emergency; emergency; emergency (C13b-S1) | 160.3, 160.4, 182.0 |
| ubuntu-24.04 | 193.7, 144.2, 188.6 | 123.0, 154.7, 242.0 |

- **C13b-S1. S1 does not hold for Fedora at one vCPU.** Of seven boots
  (a run of three cut short by the VM cap of the host after two repeats, a
  run of three, and two more runs that this card stopped after their first
  repeat), four reached agent ready in 149.6 to
  172.5 s and three went to emergency mode on the 90 s device timeout of
  systemd (`dev-disk-by-uuid`, once also `dev-zram0`), the failure of
  #1048 and J6f. In each of the three the rate of the vCPU fell from 170 to
  240 MIPS to 37 to 130 MIPS from about 80 s on, against 115 to 170 MIPS
  in the same phase of a good boot, and the guest then waited in emergency
  mode. The host
  had a load of 7 to 12 then: the boot that wrote the windows (68 copies of
  2 GiB of RAM), the window lockstep, the merge bar of this card, and the
  boots and builds of other cards, once a VM of another card pinned to the
  same cores 20 to 23. J8 had all three Fedora boots at one vCPU at agent
  ready in 148 to 169 s on a host at a load of 2 to 10. So Fedora at one
  vCPU reaches agent ready with no margin on a loaded host: the remaining
  speed is the three costs of C13b-P1.
- **C13b-S1a. Decision of the leader (2026-11-27): the card lands with this
  cell open.** Guest timeouts stay as they are (decision of the operator),
  so the fix is speed. J10 (entry and exit, 31.5 % of C13b-P1), J11
  (translation and the code cache, about 14 %) and J12 (the fast TLB, about
  12 %) work on the three costs, and a follow-up card measures Fedora 44 at
  one vCPU again, three repeats on S1's terms, after all three of them.
- **C13b-S2.** No serial log of the other 21 boots of the matrix has a line
  of emergency mode, a failed dependency, a timed-out job, an oops or a
  segfault, and each of them reached agent ready inside 600 s (the longest
  242.0 s). Repeats that the bench refused for
  want of a VM slot on the host (the cap of four counts the QEMU leaders of
  the lockstep too) were run again and are not in the table.
- **C13b-S3.** The Ubuntu boots of 190 to 242 s ran while the merge bar of
  this card built and tested on the same host.

**O4, the boot lockstep of Debian.** O4w of 3d (`just
tcg-a64-window-lockstep`). Debian 13 at one vCPU wrote 68 windows, one every
250 million instructions from 1e9 to 17.75e9, and reached agent ready in
124.9 s. The window lockstep, cores 16 to 19, the JIT on, a budget of 40
million instructions a window, compared 1,821,246,744 instructions in 3,410
s with no CPU difference: 769 million in 24 windows of the firmware and the
boot loader, 866 million in 33 windows of the kernel with 47,999 exceptions,
and 186 million in 11 windows of user space with 14,682 exceptions. 502 of
the exceptions were taken at a fetch. 39 windows ended at their budget, 28
at an access outside RAM and one at `WFI`. The boot and the run took 59
minutes, inside the two hours of the card.

- **C13b-O1. Two defects of the harness**, both found by the first windows
  and fixed: an instruction abort at the fetch of the next instruction has
  no record of its own in the stream of the leader, so the follower steps
  into it; and the plugin wrote the PC of an instruction as the address
  that QEMU translated its block at, plus the offset. One block of QEMU
  serves two virtual addresses of the same code (a shared library in two
  processes), and the record then named the address of the other process.
  The plugin now takes the PC register at the start of each block. With it
  the AAVMF run of K4 (J8f) went past 351,352,700 instructions, where the
  stream of the leader had stopped, sent the four keys of the boot menu,
  and had no CPU difference in the 469.8 million instructions until this
  card stopped it after 902 s. The O3 group `c1` gave no difference with
  the new plugin (29,023 instructions in 1,400 rounds).
- **C13b-O2. kvm-unit-tests** (`just tcg-a64-kvm-unit-tests`, the JIT on by
  default; `selftest-smp`, `gicv2-ipi`, `gicv2-mmio`, `gicv2-mmio-3p`,
  `gicv2-active` and `psci` at 4 vCPUs, `timer` at 1): 5 tests give the
  results of QEMU, and the two `gicv2-mmio` tests pass subtests that fail on
  QEMU, as in J7.
- **C13b-O3. What O4w does not prove** is in 3d O4w (W1 to W5): interrupts,
  devices and DMA, the instructions between the windows, and a defect of
  ours earlier in the boot that left a state that is consistent.

### K4, measured by card #1187

Helios, *measured*. `just tcg-a64-k4` (hv/README.md, "The K4 nightly
run") boots the `debian-13` template 13.20261001.0 with AAVMF 2026.08+ds-2
on QEMU 11.1.3 (`cortex-a53`, `-smp 1`, 2048 MiB, `-icount
shift=0,sleep=on`) with the plugin, and our whole `virt` machine follows its
stream with the JIT on. The leader has the disk and the agent port, and the
follower takes what their DMA wrote into RAM from the stream (RAM
adoptions). A plain QEMU of the same command line reaches agent ready at
18.14e9 instructions; with `sleep=off` the boot breaks (an idle CPU jumps
to its next timer while the disk is served in host time).

**The first nightly run.** The timer job `vmlab-k4-nightly` of the account
`vmlab`, 2026-11-28 06:30 to 09:53 AEST, commit `93bb0752`, `--resync 16`.
Results in `/home/vmlab/src/stc/k4/results/20261128-063018-93bb0752276b/`.
It ran 7,061,818,448 instructions in 12,061 s (0.59 million a second), all
of them compiled, and did not reach agent ready: exit code 1.

- **The first CPU difference**, after 6,807,101,923 instructions, at
  `0xbd49093c` (MMU off, EL1h): `MSR PMUSERENR_EL0, XZR` (`d51b9e1f`).
  The leader ran it, and our CPU took an Undefined Instruction exception
  (ours / leader: PC `0x469f2200` / `0xbd490940`, ESR_EL1 `0x2000000` /
  `0`, ELR_EL1 `0xbd49093c` / `0xbd490150`, and SPSR_EL1 and PSTATE.N
  with it). The instructions before it read `ID_AA64DFR0_EL1`, take
  PMUVer (bits 8 to 11) and skip the write when it is 0 or 15: the
  kernel's CPU setup after `MSR CPACR_EL1` and `MSR MDSCR_EL1`. Our
  `ID_AA64DFR0_EL1` is the leader's (no ID register on the allow-list),
  so our CPU says it has a PMU and does not have `PMUSERENR_EL0`. The fix
  is a card of its own: the register, or a PMUVer of 0.
- After the resync the run went on with no second difference. 30 of 1,179
  interrupts that the leader took were not pending in our GIC, all after
  the difference. RAM adoptions: 42,074,183 loads (44.6 MB in 8,160
  pages), 0 fetches. 5,141 device reads taken from the leader, with
  findings on 4 pages: `GICC_IAR` at `0x801000c` (61 reads, the first
  ours 27 and the leader's 1023), the PCI I/O window at `0x3eff0000`, and
  the ECAM pages of the leader's two virtio functions, which our machine
  does not have.
- **The end** was the leader's: it wrote nothing for 60 s, after the
  kernel's first lines on the serial port (both serial logs hold the same
  976 bytes). That run did not say whether its QEMU had exited or was
  waiting with an idle CPU, which `sleep=on` makes wait in host time. The
  run now says which, and K4 waits 900 s (`--silence 900`) before it gives
  up on a leader that still runs.

### G5 and D1, measured by card J9

Helios, 2026-11-28, *measured*, at commit `4af3439a` (`next` with J1 to J8,
the JIT on by default). Other cards ran builds and boots at the same time
(load average 3 to 9 of 32 threads), and the host-wide VM cap of the bench
made some runs wait for a slot. The rows are in
`bench/history/aarch64.jsonl` with the commit `4af3439a`. The rows of the
profiling runs below are not in the history: they ran a binary with frame
pointers and line tables.

The bench runs QEMU with `-cpu max` and vmlab-hv with its own set, the ID
registers of a `cortex-a53` (3d) with AES, SHA-1, SHA-256 and CRC32 and
without LSE. So the guest can choose other code on the two sides (the
atomics of the kernel, the string functions of glibc). The same Debian
image and the same commands run on both. P6 (card #1219) measures QEMU
with `-cpu cortex-a53` beside `-cpu max`: the CPU model explains none of
the gap, because QEMU is faster with `cortex-a53`.

**J9a. W1 again, on the JIT.** The sampler of W1 with three changes
(`measure/ipraw.c`): it samples only the vCPU threads (`IPCOMM=vcpu-`), it
writes a sample in no mapped object as compiled code, and it writes the
first return address in the binary of each sample's call chain, so that a
sample in libc is classed by its caller where the frame pointers allow.
`measure/ipclass.py` names compiled code by the perf map of the run
(`VMLAB_HV_JIT_PERF_MAP=1`) and has three new classes for the Rust side of
the JIT. Sources read for the sampler: the `perf_event_open(2)` manual
page (the layout of a sample with a call chain). No QEMU source was read
(X1 to X3). Debian 13 at one vCPU through the bench's full suite, cores 16 to
19, one run, samples cut at agent ready and at the ends of the two
workloads by the times of the bench log. CoreMark: three runs of a flat
image of 30,000 iterations (4.30e9 instructions each), cores 16 to 19.

| Class | Boot to agent ready | `sha256` | `xz` | CoreMark, flat |
|---|---|---|---|---|
| Samples | 70,379 | 7,994 | 6,997 | 4,172 |
| Compiled code: the blocks, the trampoline, and code the perf map does not name | 18.9 % | 4.4 % | 25.4 % | 99.9 % |
| Entering and leaving compiled code in the Rust loop (`Seat::prepare`, `execute`, `run_chained`, `Jit::current`, `Jit::link`) | 24.9 % | 4.3 % | 5.6 % | 0 % |
| Block lookup and the checks of the loop, with the libc calls made from it | 12.6 % | 1.8 % | 0.7 % | 0 % |
| Translation and compile (lift, lowering, emit, assembler), with the libc calls made from them | 10.5 % | 3.2 % | 0.2 % | 0 % |
| libc with no caller in the binary (by the offsets: `malloc`, `free`, `realloc`) | 8.7 % | 2.6 % | 0.2 % | 0 % |
| Memory: RAM behind a hit, the softmmu paths, page walks | 7.9 % | 3.9 % | 44.7 % | 0 % |
| The thunk and the pure calls | 3.8 % | 11.9 % | 20.1 % | 0 % |
| Helpers: FP, AdvSIMD, crypto | 3.2 % | 57.6 % | 0 % | 0 % |
| Register copies, the operation loop of the interpreter, system, devices, other | 9.4 % | 10.3 % | 3.1 % | 0.1 % |

- **J9a1. The boot is not in compiled code.** 18.9 % of the vCPU's time is
  in compiled blocks. The round trip to the Rust loop (the two rows after
  them) is 37.5 %. `Seat::prepare`, which stores the context and the budget
  before every entry, is 10.1 % alone. The counters of the boot row (17.0e9
  instructions): 2,878.6 million block runs (5.9 instructions a run), of
  which 2,362.7 million came through a linked jump (82 %), 318.9 million
  through the jump cache (11 %) and 197.0 million from the Rust loop
  (6.8 %). Of these 197.0 million, 90.5 million are misses of the jump
  cache and 22.5 million made a new link. The jump cache was emptied 1.10
  million times and 22.4 million links were unlinked. *Est.*: 37.5 % of the
  64.4 s of the boot row over 197.0 million round trips is about 120 ns a
  round trip. The basis of an explanation for `Seat::prepare`, not
  measured: its store of the budget is sequentially consistent (an
  `xchg`), on a cache line that the threads which raise the interrupt
  lines also write.
- **J9a2. Translation is a tenth of the boot.** 947,061 compiles in the
  boot (453 MB of code, 5.9 s in the compiler by its own counter, 6 drops
  of the 64 MiB region), as in J6d. With the heap calls that the call
  chains give to it, translation and compile are 10.5 %. libc with no
  caller in the binary is another 8.7 %: `malloc` and `free` without frame
  pointers hide their caller, so how much of it is translation is not
  known.
- **J9a3. `sha256` runs in the helpers.** The guest's `sha256sum` uses the
  SHA-256 instructions, which vmlab-hv's ID registers offer.
  `helpers::crypto` and the generic AdvSIMD evaluator (`simd::run`,
  `eval`, `same`, `lane`) are 57.6 %, and the pure calls that reach them
  another 11.9 %.
- **J9a4. `xz` runs in the miss path of the fast TLB.** `-9` searches a
  dictionary larger than the 1 MiB that 256 entries of 4 KiB reach
  (`tlb::ENTRIES`). The miss path (the thunk, `load`, `FastTlb::fill`,
  `fill_fast`, the lookup of the architectural TLB: the softmmu class and
  the thunk) is 62.4 %, page walks 0.3 %: the architectural TLB hits and
  the fast TLB does not. The counters:
  the boot alone missed 3.0 % of 4.18e9 inlined accesses, and a run of
  the full suite (26.0e9 instructions) 10.2 % of 6.83e9. The part after
  agent ready (the preparation, `sha256`, `xz` and the check) is then
  about 21.6 % (571.6 million of 2.64e9), from the difference of the two
  runs.
- **J9a5. CoreMark is all compiled code**: 99.9 % of the samples, none in
  the Rust loop, the thunk or translation. 1.68e9 block runs for 4.30e9
  instructions, 2.56 instructions a run, and its hottest blocks have 2 to
  5 instructions. What is left there is the code of each block: the budget
  check at its head and the registers that it reads and writes at its
  ends (H3, H10).
- **J9a6. Small for every workload:** exceptions, system registers, the
  timer and the interrupts (0.9 % of the boot), page walks (1.2 %), FP
  helpers (none visible: the helper samples are AdvSIMD and crypto), the
  exclusives (`load_reserved` 0.50 % and `compare_and_store` 0.42 % of the
  first boot profile at one vCPU, whole run).

**J9b. The rows against QEMU.** The flat images: cores 28 to 31, the median
of 3 with the range. The D2 suite on Debian 13: vmlab-hv on cores 20 to 23,
QEMU on cores 24 to 27, the median of 3 with the range. QEMU at one vCPU
ran beside vmlab-hv at one vCPU, QEMU at four vCPUs after the vmlab-hv
runs. The boot row of the boot suite ran alone after the full suite. "Of
QEMU" is QEMU's time over ours, or our MIPS over QEMU's.

| Workload | vCPUs | vmlab-hv, JIT | QEMU 11.1.3 TCG | Of QEMU |
|---|---|---|---|---|
| CoreMark mix, flat, MIPS | 1 | 2,024.8 (2,023.3 to 2,038.7) | 2,565.6 (2,522.0 to 2,591.5) | 79 % |
| Scalar loop, flat, MIPS | 1 | 2,040.4 (2,026.9 to 2,046.9) | 3,130.4 (3,118.9 to 3,176.9) | 65 % |
| Boot to agent ready, boot suite, s | 1 | 64.4 (64.2 to 73.0), 279.2 MIPS | 26.9 (26.7 to 28.4), full suite | 42 % |
| Boot to agent ready, full suite, s | 1 | 80.2 (70.9 to 81.6), 225.1 MIPS | 26.9 (26.7 to 28.4) | 34 % |
| `sha256_256M`, s | 1 | 9.76 (9.61 to 9.92) | 2.13 (2.05 to 2.16) | 22 % |
| `xz_9_32M`, s | 1 | 8.86 (8.61 to 9.02) | 2.78 (2.74 to 2.79) | 31 % |
| Boot to agent ready, full suite, s | 4 | 56.3 (55.0 to 61.7), 345.9 MIPS over the four vCPUs | 20.1 (20.1 to 20.7) | 36 % |
| `sha256_256M`, s | 4 | 7.43 (6.88 to 7.68) | 2.02 (2.02 to 2.04) | 27 % |
| `xz_9_32M`, s | 4 | 8.43 (8.39 to 9.16) | 2.72 (2.71 to 2.75) | 32 % |

- **J9b1. The interpreter share (H2b)** is zero for a missing form in every
  row: no block refused. At the budget (H2c): 53 blocks and 257
  instructions in the boot row at one vCPU, 1,398 blocks and 7,891
  instructions in the run at four vCPUs at its last report. No instruction
  of the flat images ran in the interpreter.
- **J9b2. The two boot rows at one vCPU differ by 16 s.** The full suite ran
  beside QEMU's runs and the boot suite alone. Both are in the history.
- **J9b3. Four vCPUs** make our boot 1.42 times faster than one vCPU (the
  full suite rows) and QEMU's 1.34 times. `sha256` and `xz` are one thread
  each, and run 1.3 and 1.05 times faster on our side with four vCPUs. The
  basis of an explanation, not measured: at one vCPU the same vCPU also
  serves the interrupts and the reads of the page cache. The waits of J7c
  and J7d took 1.6 s of CPU time in the four vCPU run (the counters at its
  last report).
- **J9b4. D1 is met by no row.** The nearest are CoreMark (79 %) and the
  boot at one vCPU (42 %).

**J9c. What comes next, from J9a.** The order is the expected gain on the
D2 suite. Each estimate is *est.*, with its basis.

| Code | Step | Measured share it attacks | Gain, est. | Decision |
|---|---|---|---|---|
| N1 | Fewer and cheaper round trips to the Rust loop | 37.5 % of a boot (J9a1) | A boot 1.3 to 1.5 times. Basis: half the round trips (the jump cache kept across a write of TTBR0 and TTBR1 when the ASID tells the spaces apart, and a miss served from the stub without the loop), each at half its cost. | Card J10 |
| N2 | Cheaper translation and compile | 10.5 % of a boot, and up to 8.7 % more in libc (J9a2) | A boot 1.1 to 1.2 times. Basis: no heap call per block in the lifter and the emitter, and fewer recompiles after a drop of the region. | Card J11 |
| N3 | The reach of the fast TLB | 62.4 % of `xz` (J9a4) | `xz` 1.4 to 1.8 times. A boot: little, its miss rate is 3 %. | Card J12. It measured that the misses of `xz` are accesses not aligned to their size, and not a lack of reach (J12b): N10. |
| N4 | Host-FPU fast paths and inlined AdvSIMD, with the crypto helpers | 69.5 % of `sha256` (J9a3), 3.2 % of a boot | `sha256` 2 to 3 times. Basis: the SHA-256 operations as direct helpers of their own, without the generic lane evaluator and the marshalling of the pure call. FP: no row of D2 has FP work, so the FP half of D11 waits for a workload that has it. | Card J13 (AdvSIMD and crypto only) |
| N5 | Superblocks: several blocks as one unit, with registers kept across the joins (H1) | 99.9 % of CoreMark in compiled code, 2.56 instructions a block run (J9a5) | CoreMark 1.2 to 1.4 times, which is 2,400 to 2,800 MIPS against QEMU's 2,566. A boot: at most its 18.9 % in compiled code. | Card J14 |
| N6 | A return stack for `RET` | The jump cache serves 11 % of the block runs of a boot, inline | At most 1 to 2 % of a boot. Basis: a hit is an index, two compares and a jump (H6). | Not now. N1 measures it again. |
| N7 | LSE (3d:G2) with host atomics | The exclusives: about 1 % of a boot at one vCPU (J9a6), 0.14 to 0.42 % of the instructions (J7g) | Small at one vCPU. At four vCPUs the spins of J7g. | Not now. A profile at four vCPUs after N1 decides it. |
| N8 | Cheaper exception entry | 0.9 % of a boot (J9a6) | Under 1 %. | Not a card. |
| N9 | A Cranelift tier for hot regions (Q1) | Compiled code: 18.9 % of a boot, 4.4 % of `sha256`, 25.4 % of `xz` | A boot at most 1.1 times even if that code were twice as fast. CoreMark: B1 measured 8 to 53 % on a block alone. | Not now. After J14, if CoreMark is still under QEMU. |

*Est.* after J10 to J14 together: a Debian boot at one vCPU of 36 to 45 s
(60 to 75 % of QEMU), CoreMark near QEMU, `sha256` 44 to 65 % and `xz` 44
to 57 % of QEMU. Basis: the gains of the table multiplied, each on the
measured rows of J9b. So R1 holds: the next cards do not reach D1 on the
boot or on the D2 workloads, and they do not show what would.

### J12, measured by card J12

Helios, 2026-11-28, *measured*. Debian 13 through the bench, one run of
each binary for the curve and three for the rows, cores 12 to 15. Other
cards ran builds and boots at the same time, with a load average of 4 to
78 of 32 threads, so the times of one run moved by up to a factor of two
(a boot of 65 to 155 s) and the curve gives no times but the counters. The
counters of the fast TLB are those of the JIT line of the log (one every
1e9 instructions of a vCPU). The window of `xz` is the JIT lines whose
`unix_ns` falls inside the time of `xz` in the bench log, so it holds 4e9
or 5e9 of its instructions. Sources read: none outside this repository. No
QEMU source was read (X1 to X3).

**J12a. The curve.** Each size is a build of the card branch with only
`tlb::ENTRIES` changed, and the flush of J12c.

| Entries | Four tables per vCPU | Boot: misses of the inlined accesses | Full suite: misses | `xz` window: misses | `xz`, s (one run) |
|---|---|---|---|---|---|
| 256 | 32 KiB | 3.11 % (136.8 M of 4.40e9) | 10.22 % (697.3 M of 6.82e9) | 32.0 % (500.4 M of 1.56e9) | 9.13 |
| 1,024 | 128 KiB | 2.58 % (114.3 M of 4.44e9) | 9.77 % (666.0 M of 6.82e9) | 32.1 % (400.4 M of 1.25e9) | 9.17 |
| 4,096 | 512 KiB | 2.52 % (111.4 M of 4.43e9) | 9.72 % (661.1 M of 6.80e9) | 32.0 % (399.9 M of 1.25e9) | 9.31 |
| 16,384 | 2 MiB | 2.47 % (107.5 M of 4.35e9) | 9.71 % (663.0 M of 6.83e9) | 32.0 % (499.7 M of 1.56e9) | 9.03 |
| 65,536 | 8 MiB | 2.49 % (109.7 M of 4.41e9) | 9.69 % (661.6 M of 6.83e9) | 31.7 % (495.1 M of 1.56e9) | 9.45 |

The size moves the miss rate of a boot from 3.1 % to 2.5 %, and 1,024
entries take 85 % of that step. It does not move the miss rate of `xz`.
No time of a boot moved beyond the noise, and `xz` ran 1 to 3 % slower at
1,024 than at 256 in an A/B of the same code (J12d3). `tlb::ENTRIES` stays
256.

**J12b. Why `xz` misses.** A build that counted each miss by its cause
in the thunk (commit `f149cabd`, 256 entries): not aligned to its size (a
pair: not aligned to 8 or in the last 8 bytes of its page), an empty entry,
or an entry of another page.

| Run | Misses | Not aligned | Empty | Another page |
|---|---|---|---|---|
| Full suite, 27.0e9 instructions | 725.2 M | 550.5 M (76 %) | 110.2 M (15 %) | 49.7 M (7 %) |
| `xz` window, 4e9 instructions | 402.5 M | 399.0 M (99.1 %) | 0.8 M | 2.7 M |
| `xz` window at 1,024 entries (`ae03e611`), 5e9 instructions | 500.4 M | 498.6 M (99.6 %) | 1.0 M | 0.8 M |
| Boot to agent ready at 1,024 entries (`ae03e611`), 18.0e9 instructions | 114.5 M | 26.2 M (23 %) | 76.5 M (67 %) | 4.4 M (4 %) |

So J9a4 named the wrong cause: `xz` hits the architectural TLB and has
the page in the fast TLB, and misses because the inlined lookup of H7
masks the bits below the size of the access, so that an access that is
not aligned to its size misses even inside its page. A third of the
inlined accesses of `xz` are such. A boot misses mostly on empty entries:
the places that the million flushes of J12c emptied. The count does not
say what the other 6 % of the misses of a boot are. The basis of an
explanation, not measured: aligned accesses whose Device alignment
(`Op::aux`, card S4) the inlined compare keeps. The count cost `xz` about 6 % (500
million calls of the thunk in 9 s, rows of J12d), so it is not in the
card's last commit.

**J12c. The cost of a flush.** A boot flushes the fast TLB about a million
times (0.83 to 0.98 million at one vCPU, 1.2 million in the full suite):
every write of `TTBR0` and `TTBR1` (a context switch) flushes it (H7b). A
flush that sweeps the four tables costs their size each time. The card
makes a flush clear the places filled since the last one, while they are at
most `ENTRIES / 4`, and sweep only past that; the search of the write
entries of a page that gets code (`drop_writes`, 7,200 to 8,700 a run) does
the same. Time in the flushes and those searches, a boot at one vCPU:

| Entries | The sweep of the tables (`next`) | The places filled (the card) |
|---|---|---|
| 256 | 244 ms | 70 ms |
| 1,024 | | 57 ms |
| 4,096 | 2,915 ms | 60 ms |
| 16,384 | | 79 ms |
| 65,536 | 54,760 ms | 92 ms |

**J12d. The rows, before and after.** Two pairs, each `next` (`2f8a7dc4`)
and the card side by side on cores 12 to 15, the flat rows on cores 28 to
31, the median of 3 with the range. Both after columns ran at 1,024
entries: the first pair's (`ae03e611`) with the count of J12b in its miss
path, the second's (`c54692c5`) without. The card's last code is that of
the second at 256 entries, which is the 256 column of the A/B (J12d3). The rows are in `bench/history/aarch64.jsonl` with the notes "card
J12". Three boots of the two pairs (two of `next`, one of `ae03e611`) did
not reach agent ready: the guest went idle in its apparmor profiles after
17e9 to 19e9 instructions and ran 1e9 instructions in the next 570 s,
while systemd restarted `systemd-udevd` and `systemd-journald`. They were
killed and run again, and are not in the rows (their logs are in the card's
folder on helios, `j12/hang*`). Both binaries did it, at a load average of
4 to 78.

| Workload | vCPUs | `next`, second pair | 1,024 entries, second pair | `next`, first pair | 1,024 entries with the count, first pair |
|---|---|---|---|---|---|
| Boot to agent ready, boot suite, s | 1 | 93.82 (61.87 to 97.55) | 60.52 (60.23 to 73.60) | 70.46 (68.46 to 76.87) | 81.02 (72.36 to 97.30) |
| Its misses of the fast TLB | 1 | 3.13 % | 2.40 % | 2.96 % | 2.49 % |
| Boot to agent ready, full suite, s | 1 | 70.04 (64.34 to 100.73) | 72.38 (60.33 to 73.39) | 72.39 (70.19 to 96.69) | 59.12 (59.07 to 68.41) |
| `sha256_256M`, s | 1 | 8.28 (7.92 to 8.54) | 9.04 (8.91 to 11.91) | 9.60 (8.45 to 9.71) | 7.78 (7.44 to 8.85) |
| `xz_9_32M`, s | 1 | 8.87 (8.86 to 9.90) | 9.39 (8.93 to 10.79) | 8.82 (8.79 to 9.18) | 9.34 (9.23 to 9.70) |
| Boot to agent ready, full suite, s | 4 | 56.52 (44.50 to 73.26) | 46.16 (44.31 to 52.27) | 48.27 (46.04 to 48.86) | 49.92 (48.32 to 50.14) |
| `sha256_256M`, s | 4 | 7.74 (7.18 to 7.79) | 7.58 (7.27 to 8.11) | 7.48 (7.36 to 7.62) | 8.03 (7.67 to 8.10) |
| `xz_9_32M`, s | 4 | 9.23 (8.70 to 16.46) | 9.43 (8.95 to 10.67) | 9.07 (8.97 to 9.12) | 9.94 (9.44 to 10.01) |
| CoreMark mix, flat, MIPS | 1 | 1,976.5 (1,945.9 to 2,016.6) | 1,971.8 (1,812.4 to 2,016.2) | 1,952.5 (1,933.2 to 1,956.9) | 1,920.4 (1,912.7 to 1,939.7) |
| Scalar loop, flat, MIPS | 1 | 2,009.7 (2,006.2 to 2,011.9) | 2,022.6 (2,021.9 to 2,022.7) | 2,000.8 (1,997.2 to 2,006.8) | 1,970.0 (1,955.6 to 1,970.4) |

- **J12d1. The interpreter share (H2b)** is zero for a missing form in
  every row. At the budget (H2c): 23 to 85 blocks a run at one vCPU and
  1,063 to 1,435 at four, on both sides. No instruction of the flat images
  ran in the interpreter.
- **J12d2. The boots are noise.** The same binary gave 44 to 101 s within
  one column. The miss rate of a boot fell from 3.0 to 3.1 % to 2.4 to
  2.5 % in both pairs, as in J12a.
- **J12d3. `xz` is not faster, and its medians are 2 to 10 % slower** in
  both pairs. In the first pair the count of J12b explains it: 500 million
  more calls of `miss_kind` in 9 s. In the second the ranges overlap.
  An A/B of the same code (`0cd87127`, the card's last code, with
  `ENTRIES` 256 and 1,024), one vCPU, full suite, interleaved, three
  repeats each:

  | Round | `xz` at 256, s | `xz` at 1,024, s | Misses of the run at 256 | At 1,024 |
  |---|---|---|---|---|
  | 1 | 8.89 (8.83 to 8.93) | 9.04 (9.01 to 9.17) | 10.26 % | 9.78 % |
  | 2 | 9.12 (9.11 to 18.31) | 9.18 (9.04 to 9.51) | 10.07 % | 9.77 % |

  The basis of an explanation, not measured: the pages that `xz` touches
  fill more of the larger tables, so its hits read more cache lines. So the
  size stays 256, and the card keeps the tables on the heap, the counters
  and the flush of J12c, which takes a boot's flushes from 244 ms to 88 to
  110 ms at 256 entries.
- **J12d4. The share of D1 (O1)**, over the QEMU rows of J9b. The card's
  code (the 256 column of the A/B, one vCPU): the boot of the full suite
  37 to 42 %, `xz` 30 to 31 %, `sha256` 24 to 26 %. At four vCPUs (1,024
  entries, second pair): the boot 44 %, `xz` 29 %, `sha256` 27 %. The
  flat rows, which miss the fast TLB 6 times a run: CoreMark 77 %, the loop
  65 %. Beyond the noise of J12d2, the card moves no row toward T3.

**J12e. What comes next.**

| Code | Step | Measured share it attacks | Gain, est. | Decision |
|---|---|---|---|---|
| N10 | Unaligned accesses through the fast TLB: the inlined lookup compares the page of the last byte of the access (`va + size - 1`) with the tag and keeps only the bits that `Op::aux` asks (Device memory, card S4), so an access that is not aligned and stays in its page hits. A pair the same. | 32 % of the inlined accesses of `xz` miss, 99.5 % of them not aligned (J12b), and the miss path is 62.4 % of `xz` (J9a4). 23 % of the misses of a boot. | `xz` 1.5 to 2.2 times. Basis: most of the 62.4 % goes, and what stays is the inlined hit. | A card in place of N3, before or beside J13. K1 for the load and store group, K2 with unaligned addresses, K3 on a Debian boot. |
| N11 | The fast TLB kept across a context switch: entries tagged with the ASID, or a table set per recent ASID, so that a write of `TTBR0` with a known ASID does not empty it (H7b) | 67 % of the misses of a boot are empty entries after about a million flushes (J12b, J12c); the misses are 2.6 % of its inlined accesses | A boot: a few per cent at most. Basis: the memory class of J9a is 7.9 % of a boot, and the misses are a part of it. | Not now. With the ASID work of J10 (the jump cache across a write of `TTBR`), which meets the same question. |

### N1, measured by card J10

What card J10 built:

- **J10a. The jump cache keeps its entries across a new address space.**
  The key of an entry holds the ASID beside the key of the context and the
  generation (`Jit::set_jump_space`, bits 32 to 47 of the key). A write of
  TTBR0 or TTBR1 that brings a new ASID and changes nothing else now keeps
  the cache, as the TLB keeps its tagged entries (`Mmu::jump_changes`). A
  new base under the same ASID, a TLBI and a change of a control register
  still empty it. A kernel without hardware PAN writes TTBR0 and the ASID
  of TTBR1 at every entry and every exit, so this is the change that most
  misses came from.
- **J10b. A miss of the jump cache is served without leaving compiled
  code.** The cold stub of a miss calls the thunk with `jit::JUMP`. The
  thunk returns the code of the block at the PC when the loop would run that
  code next without a step of its own: the TLB holds the page of the PC for
  a fetch, the block is in its entry of the cache for the same context, it
  was seen in this epoch, its code is current, K3 has no check of it left,
  and since the run started no store went into translated code and the MMU
  did not change. It fills the entry as the loop does, and the stub jumps
  to the code. Anything else returns 0, and the block leaves with `LOOKUP`
  as before. The interrupt lines, the mail and the timer are not read
  there, as a hit does not read them: a kick ends the run at the next block
  head (H10c). `VMLAB_HV_JIT_SERVE=0` turns it off.
- **J10c. `Seat::prepare` stores the budget with release order**, a `mov`,
  where it stored it sequentially consistent, an `xchg`. J7a allows it: a
  kick that lands before the store is lost in either order, and the owner
  reads its mail and its lines before `prepare` and nothing that a kicker
  writes after it. The seat is aligned to 128 bytes, on cache lines of its
  own.
- **J10d. The small functions of the round trip are inlined across
  crates** (`Jit::current`, `Jit::context`, `Jit::enter`, `Region::contains`
  and the reads of the seat). The release profile has no LTO, so they were
  calls.
- **J10e. Counts.** The JIT line of the debug log ends with the returns to
  the loop by reason (the misses served in code, a block that the loop
  ends itself, a block with nothing to chain to, the budget, a kick) and
  the changes of the address space that kept the cache. `bench/lib.py`
  reads them.

Proof, helios, 2026-11-28, *measured*. Before is `next` (`2f8a7dc4`),
after is `648891e6`. Other cards ran builds and boots at the same time
(load average 8 to 14 of 32 threads). The rows are in
`bench/history/aarch64.jsonl` with these two commits. The boot rows of
both sides are marked dirty: the flat rows of the same checkout were
written first.

**J10f. The returns to the loop by reason**, Debian 13 to agent ready at
one vCPU, the counts of the last JIT line of the boot (18.0e9 instructions
on both sides):

| Reason | Before | After |
|---|---|---|
| Returns to the loop (runs of compiled code entered) | 223.3 million | 131.2 million |
| A miss of the jump cache | 102.2 million | 12.0 million |
| A miss of the jump cache served in code (J10b) | none | 30.9 million |
| A first link of a jump (H5) | 27.7 million | 26.1 million |
| A block that the loop ends itself (H5c: `MSR`, `ERET`, `SVC`, a system instruction) | 93.4 million, with the two rows below (not counted apart before) | 88.3 million |
| A block with nothing to chain to | | 1.9 million |
| The budget at a block head, spent or kicked | | 2.9 million, of which 1,205 kicked |
| An exception or a store into translated code | 83,000 | 83,000 |
| Emptyings of the jump cache | 1.24 million | 0.30 million, and 0.93 million changes of the address space kept it |
| Hits of the jump cache inline | 341.8 million | 399.6 million |

The misses of the jump cache, served or not, fell from 102.2 million to
42.9 million (J10a), and the thunk served 72 % of those that are left
(J10b). The round trips fell by 41 %. At four vCPUs the last line of a
boot is that of one vCPU. Two secondary vCPUs at 3.0e9 instructions each:
62.9 million returns before (21.8 million misses), 51.0 million after
(8.5 million misses and 4.5 million served).

**J10g. The cost of one round trip**, the flat images with chaining off
(`VMLAB_HV_JIT_CHAIN=0`), so that every block returns to the loop: the
time less that of the same image with chaining on, over the runs entered.
Cores 28 to 31, the median of 5, the three builds in turn. "After with an
`xchg`" is the after build with the store of `prepare` sequentially
consistent again, to measure that store alone.

| Image | Before | After | After with an `xchg` |
|---|---|---|---|
| Scalar loop, 100.0 million round trips | 34.8 ns | 26.2 ns | 29.5 ns |
| CoreMark mix, 56.0 million round trips | 35.3 ns | 26.8 ns | 30.4 ns |

A round trip costs a quarter less. The store of `prepare` is 3.3 to 3.6
ns of it on one thread, the inlining and the alignment the rest. A boot
pays more for a round trip than this: J9a1 estimated 120 ns from the
profile. How much of `Seat::prepare` in that profile was the line shared
with other threads is not measured.

**J10h. The rows.** The boots: Debian 13 to agent ready, the boot suite.
The two sides ran one after the other repeat by repeat on cores 20 to 23
(one VM at a time), the median of 3 with the range. A first set ran the
three repeats of each side in a block, before then after, while the load
of the host fell.

| Workload | vCPUs | Before | After |
|---|---|---|---|
| Boot to agent ready, s, in turn | 1 | 102.4 (86.8 to 107.1), 176.2 MIPS | 84.2 (82.4 to 88.3), 216.1 MIPS |
| Boot to agent ready, s, in turn | 4 | 105.4 (83.1 to 118.9), 194.6 MIPS | 78.0 (61.0 to 90.0), 259.5 MIPS |
| Boot to agent ready, s, in a block | 1 | 86.4 (85.0 to 104.2), 209.6 MIPS | 64.2 (60.3 to 64.3), 281.9 MIPS |
| Boot to agent ready, s, in a block | 4 | 58.8 (54.3 to 60.9), 339.4 MIPS | 50.8 (50.4 to 64.6), 377.1 MIPS |
| Scalar loop, flat, MIPS, in turn, median of 5 | 1 | 1,970.5 (1,921.4 to 1,995.9) | 1,992.4 (1,916.0 to 2,002.5) |
| CoreMark mix, flat, MIPS, in turn, median of 5 | 1 | 1,978.7 (1,955.8 to 2,014.9) | 1,937.8 (1,718.2 to 1,981.4) |
| Scalar loop, flat, MIPS, bench rows | 1 | 1,889.7 | 1,834.3 |
| CoreMark mix, flat, MIPS, bench rows | 1 | 1,871.0 | 1,810.7 |

- **J10i. N1 holds in part.** The boot at one vCPU is 1.22 times faster in
  turn and 1.35 times in a block, against the 1.3 to 1.5 of the estimate.
  At four vCPUs 1.35 and 1.16 times. The round trips fell by 41 %, not by
  half, and each costs 25 % less on a flat image, not half. The flat rows
  move by less than the spread of the host: they make almost no round
  trips (the scalar loop enters compiled code 5 times a run).
- **J10j. The interpreter share (H2b)** is zero for a missing form in
  every row: no block refused.
- **J10k. K3** on a Debian 13 boot at two vCPUs with the after build,
  `VMLAB_HV_JIT_CHECK=1` and `VMLAB_HV_JIT_CHECK_RUNS=1000`: agent ready
  after 93.8 s, no difference. 160.8 million checked runs (778.9 million
  instructions) over both vCPUs at their last lines, with 11.7 million
  misses served in code between the checked runs.
- **J10l. K2, K6 and the stress tests of J7** run in `just ci::check`: the
  block differential, the stores into translated code with the JIT on, the
  chained pair and the store from a second CPU, and
  `a_cpu_in_chained_code_runs_the_code_that_another_cpu_stored` at 20,000
  rounds. The stress test also ran alone at 2,000,000 rounds
  (`VMLAB_HV_J7_ROUNDS=2000000`), beside the exclusives stress test of
  card C3: both passed, no stale execution.
- **J10m. What is left.** 67 % of the returns that are left are blocks
  that the loop ends itself (H5c), one every 204 instructions of a boot.
  The `MSR` of a table base and of the ASID at every entry to and exit
  from the kernel is among them. Serving those in code is a card of its
  own: each changes the state that the loop reads before the next block.

### J11, measured by card J11

Helios, 2026-11-28, *measured*. Before: `f0d5a25e`, which is `next`
(`2f8a7dc4`) with only the counters of this card. After: `33c67ec8`. The
merge bar ran on `85f8afcb`, which differs from it only in rustfmt and
clippy changes. Each side was built from a tree exported from its commit.
The boots ran on cores 20 to 23 and the flat images on cores 28 to 31.
Other cards ran builds and boots at the same time: the load average was
4.6 to 15.2 of 32 threads at the starts and the ends of the runs. The merge
bar of this card ran during the first after boots and the second before
boots. The last pair of boots ran side by side, before on cores 20 to 23
and after on cores 24 to 27, at a load average of 4.6 to 12.9.
The rows are in `bench/history/aarch64.jsonl` with the note "card J11".
No QEMU source was read (X1 to X3). No other source was read.

**J11a. The compiles of a boot by cause.** The new counters of the debug
log (`compiles: ... first, ... after a drop of the region, ... after an
invalidation, ... after an eviction`) are read at the last counter line
before agent ready. Each repeat of Debian 13 at one vCPU:

| At the line of | Before | After |
|---|---|---|
| 18.0e9 instructions (before: 6 boots, after: 4) | 1.088 to 1.100 million compiles: 457,165 to 472,073 the first time, 608,000 to 616,680 after a drop of the region, 13,870 to 14,015 after an invalidation or an epoch, none after an eviction. 7 drops of the region of 64 MiB | 0.923 to 0.966 million: 457,193 to 475,070 the first time, 443,863 to 477,752 after a drop of a part, 13,931 to 14,139 after an invalidation, none after an eviction. 23 or 24 drops of a part of 16 MiB |
| The same, compile time | 7.99 to 8.52 s (7.3 to 7.8 µs a compile) | 1.53 to 1.60 s (1.58 to 1.73 µs) |
| The same, translation time | 2.50 to 2.67 s for 471,035 to 486,088 blocks (5.1 to 5.5 µs a block) | 1.86 to 2.09 s for 471,332 to 489,031 blocks (3.8 to 4.4 µs) |
| 17.0e9 instructions, the side-by-side pair (before: 2 boots, after: 2) | 947,480 and 951,378 compiles, 501,467 and 503,317 after a drop; 5.73 and 5.76 s compiling (6.0 µs); 2.04 s translating (4.6 µs a block) | 802,212 and 793,286 compiles, 353,329 and 345,398 after a drop; 1.26 and 1.23 s compiling (1.6 µs); 1.59 s translating (3.5 µs) |

At four vCPUs (three boots each side, the four vCPUs summed at their last
lines): before 9.89 to 14.22 s compiling, 7.7 to 9.5 µs a compile; after
2.08 to 2.23 s, 1.7 to 1.9 µs.

- **J11a1. Most compiles were recompiles.** Before, 56 % of the compiles
  of a boot came after a drop of the region: 7 drops, each followed by
  about 87,000 compiles of blocks that the boot had compiled before.
  Blocks dropped from the block store and compiled again: none.
- **J11a2. The region drops a quarter now (H13c).** The recompiles after
  a drop fall by 21 to 28 % at 18.0e9 instructions, to 48 to 50 % of the
  compiles. The basis of an explanation, not measured: the code that a
  boot runs again is larger than three quarters of the region, so a part
  that is dropped still holds code that runs again.
- **J11a3. The size of the region stays 64 MiB.** After the change, a
  recompile costs 1.6 µs, so the 0.35 to 0.48 million recompiles after a
  drop cost 0.6 to 0.8 s of a boot of 58 to 86 s. Code that the boot
  compiles the first time is 0.22 GB at one vCPU (457,000 to 475,000
  blocks of 479 bytes), so a region that kept it all is 256 MiB, and the
  memfd keeps each page that it wrote: up to 256 MiB of host memory for
  each vCPU. *Est.*: that region would save at most the 0.6 to 0.8 s, 1 to
  1.4 % of a boot.

**J11b. The heap calls of a block** (`tests/alloc.rs` of
`vmlab-hv-tcg-aarch64`: 603 blocks translated, and compiled with the JIT,
on a CPU whose buffers grew on 603 blocks before; the heap calls of the
thread counted):

| | Before | After |
|---|---|---|
| A compile (the shape of the block, the emitter, the assembler, the code) | 117.6 a block | 0 |
| A translation (the lifter, the pruning, the lowering, the block) | 71.2 a block | 13.5 a block |

- **J11b1. What stays** is the lists that the pre-decoded block keeps (its
  operations, its frame, its leaves with their operations and outputs, its
  calls) and its box, each allocated once at its own size. The lifter
  fills the block of the translation before, the exits take their lists
  from those of the block before, the lowering, the pruning and the lists
  of `compile` are kept by the CPU (`Translator`), and the emitter and the
  assembler by the JIT (`emit::Scratch`). The forms of a lazy condition are
  a table made once (`flags::host_forms_of`).
- **J11b2. The test fails** when a compile makes a heap call, or when a
  translation of that program makes 16 or more a block.

**J11c. The rows.**

| Workload | Before | After |
|---|---|---|
| Debian 13 boot to agent ready, 1 vCPU, s, the side-by-side pair (median of 3) | 68.66 (62.53 to 80.27), 261.7 MIPS | 58.38 (57.25 to 64.23), 305.2 MIPS |
| The same, the runs one after the other | 88.37 (72.39 to 96.40), and 94.80 (90.56 to 119.10) beside the merge bar | 85.51 (76.24 to 86.47), beside the merge bar |
| Debian 13 boot to agent ready, 4 vCPUs, s | 60.40 (60.28 to 66.40), and 90.39 (88.55 to 133.10) beside the merge bar | 60.37 (58.83 to 70.17) |
| CoreMark mix, flat, MIPS (median of 3, two runs a side) | 1,839.7, 1,951.4 | 2,023.1, 1,989.0 |
| Scalar loop, flat, MIPS | 1,577.6 (1,362.0 to 1,748.0), 1,954.5 | 2,008.9, 1,982.6 |
| Instructions in the interpreter at the last counter line of each boot (H2b, H2c) | none for a missing form; at the budget 102 to 328 at 1 vCPU, 5,300 to 7,404 at 4 | none for a missing form; at the budget 136 to 225 at 1 vCPU, 5,650 to 6,770 at 4 |
| K3 on Debian 13 at 1 vCPU (`VMLAB_HV_JIT_CHECK=1`, `VMLAB_HV_JIT_CHECK_RUNS=1000`) | | Agent ready after 132.3 s, no difference, 121.2 million checked runs (581.7 million instructions) up to the counter line at 18.0e9 instructions |

- **J11c1. The boot at one vCPU is 1.18 times faster** in the pair that ran
  side by side, inside the estimate of N2 (1.1 to 1.2 times). The runs one
  after the other differ by less than the spread of the before side (24.0
  and 28.5 s), with the load of the host changing between them. The basis of an explanation: the
  pair saves 4.5 s of compiling and 0.5 s of translating of the 17.0e9
  instructions, and the 0.15 million fewer compiles also make fewer links
  and fewer misses of the jump cache.
- **J11c2. The flat images** compile a few blocks, and they run the same
  within their noise, as they should.
- **J11c3. K2** (`tests/jit.rs` of `vmlab-hv-tcg-aarch64`, the random blocks
  and the flag operands against the interpreter) passes on the after side.
  The JIT tests add one for the drop of a part: a jump into the dropped
  part goes back to its stub, and a jump between two parts that stay stays
  linked.
- **J11c4. Not done:** a profile of the boot as in J9a, so the share of
  translation and compile in the samples after the change, and how much of
  the 8.7 % of libc of J9a2 went with it, are not measured.

### J13, measured by card J13

Helios, 2026-11-28, *measured*, the JIT on (the default) for both
columns. Before: `2f8a7dc4` (`next`, whose hv code is that of `4af3439a`,
the commit of J9). After: `d28d07cc`, the code of this card. The D2 suite
on Debian 13, the median of 3 with the range: before on cores 20 to 23,
after on cores 24 to 27, side by side for most of the runs. Other cards ran
builds and boots at the same time (load average 6 to 20 at the starts of
the rows). The flat images: cores 28 to 31, one after the other. The rows
are in `bench/history/aarch64.jsonl` with the note `card J13`. "Of QEMU" is
QEMU's time of the J9 rows over ours.

What changed:

- **J13a. The crypto operations are fourteen helpers.** Each of the 3d set
  (`AESE` to `SHA256SU1`) is a pure helper of its own,
  `helpers::crypto::HELPERS`, on `(d, n, m)`, with no code of the operation
  to dispatch on. Compiled code calls each one with the six words of its
  three values in the argument registers of the System V convention and
  takes the result from RAX and RDX (`jit::Effect::registers`,
  `jit::RegisterFn`): no `pure_call`, no walk over the places of the call
  in Rust, no slice of arguments. The interpreter calls the same function
  through `HelperFn::Pure`.
- **J13b. Lane operations inline.** The integer `ADD`, `SUB`, `CMEQ` (of a
  register and of zero), `CMTST` and `REV16`, `REV32`, `REV64` of a vector
  of 64 or 128 bits, and `ADD` and `SUB` of D registers, are operations of
  the graph on words of 64 bits that carry nothing from one lane into the
  next (the top bit of each lane kept apart), which the emitter has inline
  forms for. Before, each was a call of `simd::eval`. The `sha256` loop
  runs `ADD` of 32-bit lanes and `REV32` of bytes beside the four SHA-256
  operations (its moves, `ORR`, were inline already), and the string
  functions of glibc and the kernel compare bytes with `CMEQ` and `CMTST`.
  Which AdvSIMD forms a boot runs, and how often, was not counted: the
  profile of J9 names the functions of the evaluator, not the forms.

| Workload | vCPUs | Before | After | Gain | After, of QEMU |
|---|---|---|---|---|---|
| `sha256_256M`, s | 1 | 10.59 (10.51 to 15.01) | 3.92 (3.69 to 4.29) | 2.7 times | 54 % |
| `sha256_256M`, s | 4 | 8.47 (7.64 to 8.50) | 2.11 (2.09 to 2.18) | 4.0 times | 96 % |
| `xz_9_32M`, s | 1 | 9.29 (9.07 to 15.70) | 9.29 (9.09 to 9.37) | none | 30 % |
| `xz_9_32M`, s | 4 | 9.37 (8.67 to 9.97) | 9.06 (8.82 to 9.12) | none: noise | 30 % |
| Boot to agent ready, full suite, s | 1 | 97.34 (90.71 to 132.21), 185.6 MIPS | 68.79 (66.13 to 74.76), 260.0 MIPS | see J13d | 39 % |
| Boot to agent ready, full suite, s | 4 | 60.46 (57.22 to 64.32), 330.0 MIPS | 48.26 (45.86 to 52.27), 395.9 MIPS | see J13d | 42 % |
| Boot to agent ready, boot suite, s | 1 | 80.38 (66.09 to 85.45), 225.0 MIPS | 73.00 (72.81 to 105.16), 245.1 MIPS | none: noise | 37 % |
| CoreMark mix, flat, MIPS | 1 | 1,963.0 (1,950.8 to 1,970.2) | 1,985.8 (1,984.7 to 2,002.6) | none: noise | 77 % |
| Scalar loop, flat, MIPS | 1 | 2,004.1 (1,998.5 to 2,011.0) | 2,021.1 (2,007.2 to 2,035.7) | none: noise | 65 % |

- **J13c. `sha256` is above bar T3** at both vCPU counts (O1 of Q4: at
  least 50 % of QEMU), and near QEMU at four vCPUs. The estimate of J9c
  was 2 to 3 times; one vCPU measured 2.7 and four 4.0. The two differ by
  1.9 times after, against 1.25 before. The basis of an explanation, not
  measured: as in J9b3, at one vCPU the same vCPU also serves the
  interrupts and the reads of the page cache, and that part did not get
  faster.
- **J13d. The boot rows.** The boot ran 3.2 % of its samples in the
  helpers of FP, AdvSIMD and crypto (J9a), so the change cannot make it 1.4
  times faster at one vCPU. The full-suite rows before ran beside the
  first `just ci::check` of this card and other cards' builds, and the
  boot-suite rows, which ran with less load, differ within their noise.
  The rows at four vCPUs are 1.25 times apart, which is more than their
  ranges; that the change gives it is not shown.
- **J13e. The interpreter share (H2b)** is zero for a missing form in every
  row, before and after: no block refused. At the budget (H2c): 145 to 305
  instructions a boot at one vCPU, 6,722 to 9,000 at four.
- **J13f. Boots that did not reach agent ready.** Four Debian boots of this
  card fell into emergency mode on the 90 s timeout of the device of
  `/boot/efi`: one of the before binary, two of the after binary and one
  of K3, each while the host's load average was 15 to 44. Each serial
  log shows the timeout and the emergency mode, and each vCPU had run 18.0e9
  instructions, those of a boot to agent ready, when it went idle. They are not in
  the rows: each was stopped and its row run again. J6f found the same
  timeout for Fedora.

### J14, measured by card J14

What card J14 built. No source was read for it: no QEMU source (X1 to X3)
and no code of another JIT.

- **J14a. A superblock is one block of the lifter** (`Builder::join`,
  `Cpu::translate`). When an instruction ends a block with a direct branch
  (`B`, `BL`, `B.cond`, `CBZ`, `CBNZ`, `TBZ`, `TBNZ`) and both of its targets
  are inside the page at or after the entry of the block, the lifter goes on
  at one target in the same block: the registers stay in the scalars of the
  graph across the join, and in host registers in the compiled code. An
  unconditional branch goes on at its target. A conditional branch goes on
  at its taken target when that is at or before the branch (a loop, which
  then runs as many turns as fit), else at the next instruction. The block
  keeps its limit of 64 instructions and stays in its page. A target before
  the entry is not joined: the code stamp of the block covers its entry to
  the end of its page.
- **J14b. The side exit.** A joined conditional branch puts a guard into the
  block. Where the branch goes the other way, the guard leaves through a
  side exit: its outputs are the registers after the branch, its next PC is
  the other target, and the instructions up to the branch are complete
  (`Leave::side`, `Halt::Branch`). The lifter computes the registers of a side
  exit on the main path, so it has no cold operations, and it makes at most 8
  (`SIDE_EXITS`). The interpreter leaves there as at the end of a block, with
  no last instruction to run.
- **J14c. In compiled code** a side exit is a stub of its own
  (`emit::Side`, `Emitter::side_exit`): it writes the outputs from where
  their words are, moves the PC, counts the instructions after it that the
  head took in `Context::refund`, and leaves through a jump that the owner
  links as it links an exit of the end (H5). `jit::SITES` is 10. The budget
  keeps what the head took, so the head of the next block in the one-block
  run of K3 leaves as before, and the owner counts `budget - left - refund`.
  A block that does not chain (`VMLAB_HV_JIT_CHAIN=0`) leaves a side exit
  through the thunk, as a guard does.
- **J14d. The precise state of H9 at a join.** An exit of a fault in a
  joined part has the PC of its instruction from the entry, which can be
  any place of the page, and the count of the instructions before it in the
  whole block. K2 and K3 compare both.
- **J14e. Switches and counts.** Superblocks are made while the JIT is on;
  `VMLAB_HV_JIT_SUPER=0` turns them off. The JIT line of the debug log ends
  with `superblocks: N joins, N side exits`, and the flat rows hold them.
- **J14f. A defect found and fixed.** The count of one run of compiled code
  is a `u32`, and a run of more instructions counted `u32::MAX` for them. A
  flat image of more than 2^32 instructions on one run lost the rest: the
  CoreMark image of 30,000 iterations is 7,362,447,048 instructions (the
  interpreter), and the JIT counted 4,296,404,139 (also in the long images
  of J9a5 and J10g). A run now takes at most `u32::MAX` instructions. The
  bench rows (245 and 300 million instructions) were not affected.

Proof, helios, 2026-11-28, *measured*. Before is `next` (`3336db1c`), after
is `29986b7a` (the later commits of the card change no code that runs). Each
side ran from a tree exported from its commit, with its own target
directory. Other cards ran builds and boots at the same time (load average 7
to 10 of 32 threads), and so did the merge bar of this card during the flat
rows and the first boots. The rows are in `bench/history/aarch64.jsonl`
with the note "card J14".

**J14g. The flat rows against QEMU.** The bench rows (`--backend jit`, the
images of 245 and 300 million instructions), cores 28 to 31, the median of
3, before, after and QEMU in turn, two runs:

| Workload | Before | After | QEMU 11.1.3 | After of QEMU |
|---|---|---|---|---|
| CoreMark mix, MIPS | 1,999.9 and 1,983.5 | 2,595.4 and 2,627.8 | 2,382.5 and 2,316.7 | 109 and 113 % |
| Scalar loop, MIPS | 2,014.9 and 1,983.2 | 8,931.8 and 8,928.1 | 2,993.0 and 2,999.3 | 298 % |

The long images (CoreMark of 30,000 iterations, the loop of 10^9), the
three builds in turn, the median of 5 with the range, MIPS from the
instruction counts of the interpreter:

| Image | Before | After | After, `VMLAB_HV_JIT_SUPER=0` |
|---|---|---|---|
| CoreMark | 2,016.6 (1,867.4 to 2,058.6) | 2,832.8 (2,692.2 to 2,858.5) | 2,002.4 (1,905.1 to 2,046.2) |
| Scalar loop | 2,005.4 (1,879.2 to 2,038.4) | 8,918.5 (7,036.3 to 9,037.8) | 1,994.9 (1,908.5 to 2,027.7) |

- **J14g1. N5 holds.** CoreMark is 1.30 to 1.32 times faster on the bench
  rows and 1.40 times on the long image, against the 1.2 to 1.4 of the
  estimate, and at 109 to 113 % of QEMU. The scalar loop (three
  instructions a turn) runs 21 turns in one block, 4.4 to 4.5 times faster.
  With the switch off the after build runs as before, so the gain is the
  superblocks.
- **J14g2. CoreMark meets its part of T3 (O1 of Q4)**: at least 100 % of
  QEMU.

**J14h. The boots.** Debian 13 to agent ready, the boot suite, one VM at a
time, before and after in turn, cores 20 to 23, one repeat each:

| vCPUs | Before, s | After, s |
|---|---|---|
| 1 | 93.95, 61.85, 76.24: median 76.24 (237.2 MIPS) | 62.93, 56.18, 79.01: median 62.93 (285.5 MIPS) |
| 4 | 73.84, 52.17, 39.11: median 52.17 (382.6 MIPS) | 54.73, 41.33, 42.15: median 42.15 (460.7 MIPS) |

The last JIT line of vCPU 0 at 18.0e9 instructions, at one vCPU (two boots
a side):

| | Before | After |
|---|---|---|
| Exits through a linked jump or the jump cache | 2.47 and 2.48 billion | 1.30 to 1.31 billion |
| Runs of compiled code entered | 129.6 and 132.4 million | 125.3 and 138.3 million |
| Blocks translated | 480,073 and 482,988 | 411,377 and 423,423 |
| Compiles, code | 0.97 and 0.98 million, 489 to 493 MB, 26 drops of a part | 1.18 to 1.24 million, 1.00 to 1.06 GB, 57 to 60 drops |
| Compile time, translation time | 1.55 to 1.59 s, 1.80 to 1.97 s | 3.05 to 3.17 s, 2.76 to 2.99 s |
| Joins, side exits | | 304,715 to 313,459, 282,920 to 290,943 |

- **J14h1. The boot moves by less than its spread.** The medians are 1.21
  times faster at one vCPU and 1.24 times at four, inside the spread of the
  before side (32.1 s and 34.7 s). The exits between blocks fall by 47 %, and
  what the boot pays for it is the code: twice the bytes, twice the drops of
  a part of the region (H13c), and 1.5 s more of compiling and 1 s more of
  translating. The basis of an explanation, not measured apart: a side
  exit writes every register that the block changed before it, and a loop
  of the kernel is compiled again for each of its entries.
- **J14h2. K3** on a Debian 13 boot at one vCPU with the after build,
  `VMLAB_HV_JIT_CHECK=1` and `VMLAB_HV_JIT_CHECK_RUNS=1000`: agent ready
  after 144.4 s, no difference, 117.1 million checked runs (853.2 million
  instructions) at the line of 18.0e9 instructions, with 292,521 joins and
  271,394 side exits.
- **J14h3. The interpreter share (H2b)** is zero for a missing form: no
  block refused.

**J14i. K2 and K1.**

- **J14i1. K2 with blocks that join** (`jitdiff::run_joins`, the test
  `superblocks_leave_what_the_interpreter_leaves`): the images of K2 with
  about one instruction in five replaced by a direct branch to another
  instruction of the image or to its end. The interpreter makes no
  superblock, so each round compares superblocks with blocks. Seed
  `0x3e0014`, 3,000 rounds: 21,420 joins and 10,532 side exits, no
  difference. The same rounds under K3 (1,000): no difference. The chained
  programs of J4 run with superblocks too (`tests/chain.rs`): the same
  registers and counts as the interpreter, and the store into a joined
  block drops its code.
- **J14i2. K1 for the branch group** (`just tcg-a64-lockstep branch 100000
  1`, `VMLAB_HV_JIT=1`): 668,709 instructions verified in 76,243 rounds, no
  difference. The lockstep runs blocks of one instruction, so it makes no
  superblock: it shows that the branch forms are the same as before.
- **J14j. What is left.** The boot pays for its superblocks in code (J14h1).
  A side exit that writes only the registers that the next block reads,
  or joins only where a link of H5 was made at run time, would make less.
  The boot rows of 1 and 4 vCPUs are far from QEMU (26.9 and 20.1 s, J9b).

### S1 for Fedora at one vCPU, measured by card #1189

The follow-up of C13b-S1a. Helios, 2026-11-28, *measured*, `next` at
`838c4ee9` (J10 to J14 merged, the JIT on by default), the release build.
Each boot is one run of `bench/run.py --backend vmlab-hv --arch aarch64
--vcpus 1 --repeats 1 --guest fedora-44 --suite boot --cpus 20-23`, the
host's load average sampled every 10 s. Set A ran as the host was, the
merge bar of this card beside boots 1 and 2. Set B ran with the load held at
8 or more: a controller added `dd` memory-streaming workers on CPUs 0 to 15
when the load fell under 8, but the builds and VMs of other cards held it
above that for most of the set, so the workers were idle there.

| Set, boot | Agent ready, s | Load average (1 min), min, mean, max | Boot MIPS |
|---|---|---|---|
| A1 | 158.95 | 6.35, 6.59, 7.00 | 191.7 |
| A2 | 174.60 | 4.91, 5.57, 5.96 | 173.9 |
| A3 | 132.31 | 4.33, 5.13, 7.00 | 228.4 |
| A4 | 136.47 | 4.04, 4.11, 4.33 | 221.7 |
| A5 | 125.46 | 3.36, 3.83, 4.23 | 240.5 |
| A6 | 122.56 | 3.01, 3.08, 3.33 | 245.2 |
| A7 | 122.67 | 2.94, 3.03, 3.09 | 242.6 |
| B1 | emergency mode | 6.91, 13.58, 33.68 | |
| B2 | emergency mode | 7.39, 14.02, 36.67 | |

- **S1F1. S1 holds at a load of 3 to 7.** Seven of seven boots reached agent
  ready in 122.6 to 174.6 s, median 132.3 s, with no line of emergency mode,
  a timed-out job or a failed dependency in their serial logs. J8 had 148 to
  169 s at a load of 2 to 10 and C13b's good boots 149.6 to 172.5 s. The
  boots at a load of 3 to 4 (A5 to A7, 122.6 to 125.5 s) are the gain of J10
  to J14.
- **S1F2. S1 does not hold at C13b's load and above.** Both boots of set B
  went to emergency mode on systemd's 90 s device timeout (`dev-zram0`,
  `dev-ttyAMA0` and a disk by UUID, then `/home`, `/boot`, `/boot/efi`,
  `/var` and `local-fs.target`), as the three failures of C13b-S1. Their mean
  load was 13.6 and 14.0, and other cards' builds took it to 34 and 37.
  Set B was stopped after two boots: the VM cap of the host (four project VM
  processes) stayed full with other cards' VMs for more than half an hour.
- **S1F3. The vCPU had a CPU all the time.** A sampler of `schedstat` of the
  `vcpu-0` thread of B1 and B2 every 5 s: the thread waited 0.6 s and 1.3 s
  in a run queue over 260 to 330 s of run time. The failure is not a vCPU
  thread that the host scheduler held off its CPU.
- **S1F4. The emulator did the same work.** Up to 17e9 guest instructions
  every boot entered compiled code 159.7 to 166.6 million times, compiled
  0.60 to 0.69 million blocks in 27 to 30 drops of the region and missed the
  fast TLB 200 to 206 million times in 3.92 to 3.97 billion accesses. No
  count of the failing boots is out of the range of the good ones by more
  than 12 %. So C13b-P1's three costs are not larger in a failing boot.
- **S1F5. The host core ran that work slower.** The time of a compile is
  host work alone, and it rose with the load: 2.43 to 2.50 µs a block at a
  load of 3 to 5 (A3 to A7), 2.68 and 2.77 µs at 5.6 and 6.6 (A1, A2), 3.59
  and 3.82 µs in B1 and B2, 1.5 times A7. The instruction rate of the guest
  fell the same way: B1 and B2 ran the phase from 30 to 62 s after the
  release at 65 to 116 MIPS against 140 to 260 MIPS in set A, and the late
  phase at 44 to 75 MIPS against 92 to 205. They reached 17e9 instructions
  at 95 s and 108 s against 53 to 64 s. CPUs 20 to 23, where the bench pins
  the VM, are the SMT siblings of CPUs 4 to 7 (cores 4 to 7), which the
  bench leaves to the rest of the host: in B2 the sampler saw CPUs 4 to 7 up
  to 47 % busy. The basis of an explanation, not measured apart: the
  sibling threads and the memory traffic of other work slow the core, and
  the boost clock of the host falls with the number of busy cores.
- **S1F6. What remains.** At a load of 14 a Fedora boot at one vCPU needs
  about 1.5 to 2 times the host time of a quiet one, and that is past the
  margin the 90 s device timeout leaves it. No single cost of C13b-P1 is
  the cause. The remaining fix is speed on every path, about 1.5 to 2 times
  at one vCPU, or a pin of the bench that keeps the SMT siblings of the VM's
  cores free, which would make the measure steady but would not change what
  a user's loaded host does.
- **S1F7. A defect of the boot loop of this card**, not of the bench: the
  outer `timeout` ended `bench/run.py` but not its `vmlab-hv`, so B1's VM
  stayed in emergency mode on CPUs 20 to 23 beside B2 for its first 12
  minutes. It used 2 to 5 % of a core there (`schedstat`). A reaper ended
  such VMs from then on.

### T3, measured by card #1204

Bar T3 of Q4 (O1): CoreMark at least 100 % of QEMU, and the Debian boot,
`sha256` and `xz` each at least 50 % of QEMU, at 1 and 4 vCPUs. Helios,
2026-11-28, *measured*, `next` at `ebdbfd08` (J10 to J14 merged, the JIT on
by default), the release build. QEMU 11.1.3 is a black box: no QEMU source
was read (X1 to X3), and no other source. The rows are in
`bench/history/aarch64.jsonl` with the note "card #1204 bar T3". They are
marked dirty: the checkout differed from `ebdbfd08` only by that file. The
host load is the load average (1 min) sampled every 10 s from the launch of
a VM to its last result. Other cards ran builds and VMs at the same time.
A percentage of QEMU is QEMU's time over vmlab-hv's time, and for the flat
rows vmlab-hv's MIPS over QEMU's.

**T3a. The flat rows**, `--backend jit` and QEMU on `flat-a64`, cores 28 to
31, the median of 3, the two sides in turn, two runs, load 5 to 6:

| Workload | vmlab-hv JIT, MIPS | QEMU, MIPS | Of QEMU |
|---|---|---|---|
| CoreMark mix | 2,636.6 and 2,641.1 | 2,480.2 and 2,298.2 | 106 and 115 % |
| Scalar loop | 8,942 and 9,096 | 3,212 and 2,888 | 278 and 315 % |

**T3b. The D2 suite**, Debian 13 (`--suite full`), cores 20 to 23, the
median of 3. Round 2 ran one repeat of each side in turn, one VM at a time,
so both sides saw the same host:

| Row | vCPUs | vmlab-hv, s (the 3 runs) | QEMU, s (the 3 runs) | Of QEMU | Load, min to max | T3 |
|---|---|---|---|---|---|---|
| Boot to agent ready | 1 | 73.50 (73.50, 77.50, 60.36) | 32.32 (33.83, 32.24, 32.32) | 44 % | 6.3 to 12.7 | not met |
| `sha256_256M` | 1 | 3.07 (3.07, 3.96, 2.48) | 2.01 (2.00, 2.01, 2.04) | 65 % | 6.3 to 12.7 | met |
| `xz_9_32M` | 1 | 8.59 (8.59, 8.61, 8.58) | 2.70 (2.70, 2.75, 2.69) | 31 % | 6.3 to 12.7 | not met |
| Boot to agent ready | 4 | 52.28 (46.48, 61.75, 52.28) | 22.70 (22.70, 20.31, 24.37) | 43 % | 6.1 to 15.6 | not met |
| `sha256_256M` | 4 | 2.28 (2.12, 2.42, 2.28) | 2.00 (2.00, 1.95, 2.09) | 88 % | 6.1 to 15.6 | met |
| `xz_9_32M` | 4 | 9.16 (9.16, 9.38, 8.64) | 2.63 (2.68, 2.63, 2.60) | 29 % | 6.1 to 15.6 | not met |

Round 1 ran the three repeats of each side in a block, vmlab-hv on cores 20
to 23 and then QEMU on cores 24 to 27. It gives the same verdicts: the boot
at 43 and 41 %, `sha256` at 82 and 101 %, `xz` at 31 and 31 %. One repeat of
each side has a boot over 80 s (vmlab-hv 134.6 s, QEMU 100.3 and 81.3 s)
while other work took the load to 51, 20 and 23. The medians do not use
them. The boot suite alone (`--suite boot`, vmlab-hv only, load 9.6 to 18.9)
gave 71.05 s at one vCPU and 54.20 s at four, 45 and 42 % of the QEMU boots
of round 2.

- **T3c. The verdicts.** CoreMark meets T3, at 106 and 115 %. `sha256`
  meets it at 65 % at one vCPU and 88 % at four (J13). The boot misses it
  at 44 and 43 %: it needs 1.14 and 1.15 times. `xz` misses it at 31 and
  29 %: it needs 1.6 and 1.7 times. Against the estimates of J9c, CoreMark
  and `sha256` reached them, the boot is under its 60 to 75 %, and `xz` is
  where J9b measured it (31 and 32 %), because N10 is not built.

**T3d. The profiles** of the two rows that miss, the W1 build (line tables
and frame pointers) of the same commit with `VMLAB_HV_JIT_PERF_MAP=1`, one
full suite at each vCPU count on cores 20 to 23 (load 12 to 15 at the
start), every vCPU thread sampled by `measure/ipraw.c`, the windows of the
boot and of `xz` cut from the bench log and classified by
`measure/ipclass.py`. The counters are from the JIT lines of the same runs
and of the boot suite rows.

| Share of the samples | Boot, 1 vCPU | Boot, 4 vCPUs | `xz`, 1 vCPU | `xz`, 4 vCPUs |
|---|---|---|---|---|
| Samples | 58,717 | 95,078 | 8,991 | 9,453 |
| Compiled code: the blocks | 25.1 % | 17.0 % | 24.6 % | 25.9 % |
| Round trips: entering and leaving, the lookup and the checks of the loop, their library calls, the trampoline, the register copies | 27.2 % | 30.1 % | 7.2 % | 10.2 % |
| The softmmu (TLB lookup, load and store paths) and the thunk with the pure calls | 9.6 % | 11.9 % | 56.8 % | 53.0 % |
| RAM behind a TLB hit (`GuestBus`) and the page walk | 6.0 % | 7.8 % | 2.5 % | 2.0 % |
| Translation and compile, with their library calls | 10.4 % | 10.8 % | 1.6 % | 1.6 % |
| Devices and the VMM, with their library calls | 8.9 % | 8.2 % | 3.9 % | 3.7 % |
| Fast TLB misses over accesses in the window | 3.6 % | 2.6 % | 32.2 % | 32.2 % |

- **T3d1. `xz` is the miss path of the fast TLB.** 53 to 57 % of `xz` is
  the thunk and the softmmu behind it: the thunk 16.8 %, `FastTlb::fill` 12.2 %, the 8-byte
  `load` 9.6 % and its closure 4.2 %, `Side::fill_fast` 5.8 %, `lookup`
  3.3 %, `hit_host` 2.2 % at one vCPU. One inlined access in three misses,
  as in J12b (32 %), where 99.5 % of the misses were accesses not aligned
  to their size. This is N10, which J12 proposed and which is not built.
- **T3d2. The boot is the round trips first.** 27 % at one vCPU and 30 %
  at four. The boot suite row at one vCPU (17.0e9 instructions at its last
  JIT line) entered compiled code 113.7 million times: 80.0 million returns
  at a block that the loop ends itself (70 %, H5c, J10m), 7.1 million at
  the budget, 4.1 million with nothing to chain to, and 28.2 million misses
  of the jump cache served in code.
- **T3d3. The boot compiles each block about three times.** 1.06 million
  compiles at one vCPU: 0.37 million the first time, 0.67 million after a
  drop of a part of the region (64 %), 12,000 after an invalidation; 51
  drops of a part, 903 MB of code, 2.69 s of compiling and 2.78 s of
  translating. The region is 64 MB a CPU (`REGION_BYTES`) in 4 parts, and
  J14 doubled the code of a boot (J14h1). Translation and compile are 10 to
  11 % of the boot.
- **T3d4. At four vCPUs the TLBI broadcast waits.** `Side::broadcast` is
  3.1 % and `Shootdown::take` 1.2 % of the samples, and vCPU 0 counted 2.4
  to 3.1 s of waiting for the other CPUs (`wait_ms`) in a boot of 46 to
  62 s. At one vCPU none.
- **T3d5. The memory path of the boot** behind a hit of the Rust TLB is 6
  and 8 %: the bounds, the region and the copy of `GuestBus` (`sync.rs`,
  with `raw_mutex` 1.2 % at four vCPUs). Not drafted: it is under the
  costs above and needs a profile of its own.

**T3e. Draft cards** for the rows that miss, for the lead to file. The
estimates are *est.*, from the shares above.

| Draft | Title | What | Measured share | Estimate |
|---|---|---|---|---|
| T3-D1 | aarch64 3e: unaligned accesses hit the fast TLB (N10) | The inlined lookup compares the page of the last byte of the access (`va + size - 1`) with the tag, so an access that is not aligned and stays in its page hits, and the same for a pair. K1 for the load and store group, K2 with unaligned addresses, K3 on a Debian boot, the `xz` rows at 1 and 4 vCPUs against QEMU. | 53 to 57 % of `xz` in the miss path, 32 % of its accesses miss (T3d1). 23 % of the misses of a boot (J12b). | `xz` 1.5 to 2.2 times (J12 basis): 47 to 69 % of QEMU at one vCPU, 43 to 63 % at four. The upper half of that meets T3. A boot: 1 to 2 %. |
| T3-D2 | aarch64 3e: serve in compiled code the blocks that the loop ends itself | The returns of H5c (`MSR` of the table bases and the ASID at each kernel entry and exit, `ERET`, `SVC`, the system instructions): count them by instruction first, then end the block in a call that does the change of state and returns the next block's code as J10b does, for the kinds that make most returns. K2, K3 on a Debian boot at 1 and 2 vCPUs, the stress tests of J7, the boot rows against QEMU. | 70 % of the returns of a boot (80.0 million of 113.7 million), round trips 27 to 30 % of a boot (T3d2). | A boot 1.1 to 1.25 times if half to all of those returns stay in code. Basis: 70 % of the round-trip share, at 27 to 30 %. That is 48 to 55 % of QEMU: about at T3. |
| T3-D3 | aarch64 3e: size the code region for superblocks | `REGION_BYTES` from a measured curve of the compiles after a drop and the boot time against the size (64, 128, 256, 512 MB a CPU), with the memory a 4-vCPU VM then maps, as J12 did for the TLB. | 64 % of the compiles of a boot are after a drop of a part, and translation and compile are 10 to 11 % of a boot (T3d3). | A boot 1.03 to 1.07 times. Basis: at most 64 % of the 10 to 11 %. |
| T3-D4 | aarch64 3e: a cheaper TLBI broadcast at four vCPUs | Measure the broadcasts of a boot by kind and the wait of each, then post the invalidations that allow it without waiting for every CPU (the next block head of each CPU takes them), keeping the guarantees of J7 for the code pages. The stress tests of J7, K3 at 2 vCPUs, the boot rows at 4 vCPUs. | 4.3 % of the samples of a boot at four vCPUs, 2.4 to 3.1 s of waiting on vCPU 0 (T3d4). | A boot at four vCPUs 1.03 to 1.06 times. None at one vCPU. |

- **T3f. What reaches T3.** `xz` needs T3-D1, and the estimate puts it
  at or near the bar. The boot needs 1.14 and 1.15 times: T3-D2 alone is
  about there, and T3-D3 and T3-D4 add to it. The spread of the boot rows
  (60.4 to 77.5 s at one vCPU in round 2) is as large as that gain, so the
  verdict on the boot after these cards needs more than three runs or a
  quieter host.

### T3-D3, measured by card #1210

Helios, 2026-11-28, *measured*. One release build of `vmlab-hv` per size
from `next` at `ecdda53f` (J10 to J14, without T3-D2, which is not merged),
with only `REGION_BYTES` changed. Debian 13, `--suite boot --repeats 1`,
the reserved-core pin of #1205 (no `--cpus`), the sizes in turn, one VM of
this card at a time. The curve ran three rounds of the four sizes at each
vCPU count, then an A/B five rounds of 64 and 256 MiB. Other cards ran
builds and VMs at the same time: the load average at the start of a boot
was 5 to 22, and other work kept 2.4 to 11.4 CPUs busy (`other_busy_cpus`).
One boot at 512 MiB, one vCPU, went to emergency mode on systemd's 90 s
device timeout while the host had 24 to 36 % I/O wait and three VMs of
three cards booted at once (S1F2). It was ended and is not counted. The
rows are in `bench/history/aarch64.jsonl` with the note "card #1210
T3-D3". The counters are from the last JIT line of each vCPU (17e9 or
18e9 instructions of vCPU 0), summed over the vCPUs. The memory is the
peak of `RssShmem` and `VmRSS` of the VM process, sampled every 2 s.
`RssShmem` counts each page of the memfd twice, once in each view
(H13b), so the host memory of the region is half of it. Sources read:
none outside this repository. No QEMU source was read (X1 to X3).

**T3-D3a. The curve**, the median over the boots of each size (64 and
256 MiB: the eight boots of the curve and the A/B):

| vCPUs | MiB a CPU | Boots | Drops of a part | Compiles after a drop | Compile, ms | Translation, ms | Region in host memory, MiB | Peak `VmRSS`, MiB |
|---|---|---|---|---|---|---|---|---|
| 1 | 64 | 8 | 50.5 | 668,119 | 2,912 | 2,882 | 64 | 1,110 to 1,157 |
| 1 | 128 | 3 | 12 | 204,286 | 1,690 | 3,155 | 128 | 1,265 to 1,280 |
| 1 | 256 | 8 | 1.5 | 15,488 | 1,188 | 2,930 | 256 | 1,503 to 1,535 |
| 1 | 512 | 2 | 0 | 0 | 1,179 | 2,983 | 304 to 320 | 1,598 to 1,665 |
| 4 | 64 | 8 | 48 | 439,219 | 3,267 | 5,431 | 256 | 2,201 to 2,278 |
| 4 | 128 | 3 | 6 | 56,565 | 2,209 | 5,342 | 512 | 2,710 to 2,746 |
| 4 | 256 | 8 | 0 | 0 | 2,083 | 5,413 | 654 to 739 | 3,002 to 3,339 |
| 4 | 512 | 3 | 0 | 0 | 2,263 | 5,982 | 652 to 690 | 2,991 to 3,139 |

The first compiles are 0.37 to 0.41 million at one vCPU and 0.70 to 0.81
million at four (each vCPU compiles its own copy, H13a), at every size.
The code that a boot compiles the first time is 0.30 to 0.33 GB at one
vCPU (the bytes of code at 512 MiB), and 0.59 to 0.69 GB over four vCPUs.

**T3-D3b. The rows, before and after.** The boot to agent ready, s, the
boots whose cores were chosen free (`chosen: free`):

| vCPUs | 64 MiB (before) | 256 MiB (after) | Before over after |
|---|---|---|---|
| 1 | 68.51 (8: 54.95 to 128.42) | 62.41 (7: 52.21 to 80.37) | 1.10 |
| 4 | 40.43 (6: 40.17 to 46.80) | 40.13 (4: 38.28 to 42.87) | 1.01 |

With the boots on loaded cores too, the medians are 68.51 and 63.54 s at
one vCPU (1.08) and 41.17 and 42.38 s at four (0.97), where four boots of
the A/B at four vCPUs took 70 to 224 s at a load of 10 to 22. In the five
pairs of the A/B at one vCPU the 256 MiB boot was faster in three, by 3.7
to 8.6 s, and slower in two, by 10.1 and 12.0 s.

- **T3-D3c. The compiles after a drop go, the translations stay.** At 256
  MiB a boot drops a part once or twice at one vCPU and never at four. The
  compile time falls by 1.7 s at one vCPU (2,912 to 1,188 ms) and by 1.2 s
  summed over four vCPUs. The translation time does not move: the
  translations of each boot are exactly its first compiles plus the
  compiles after an invalidation, because the block store keeps a block's
  translation when its code is dropped. So the basis of the draft, 64 % of
  translation and compile, counted the translation that a drop never
  repeats. The bound is the compile share alone: 1.7 s of a boot of 55 to
  68 s at one vCPU, 2.5 to 3 %, and at four vCPUs about 0.3 s of a 40 s
  boot (1.2 s over four threads), under 1 %.
- **T3-D3d. The boot rows do not resolve the gain.** The medians say 1.10
  times at one vCPU and 1.01 at four, but the spread of the boots at one
  vCPU (52 to 128 s) is ten times the 1.7 s that the counters bound, and
  the pairs of the A/B split three to two. The estimate of the draft, 1.03
  to 1.07, is measured at its lower end for one vCPU by the counters and
  not by the times, and not reached at four vCPUs.
- **T3-D3e. The size is 256 MiB.** 128 MiB leaves 0.2 million compiles
  after a drop at one vCPU. 512 MiB removes the last 15,000 at one vCPU
  (about 40 ms) and changes nothing at four, but lets a VM that runs longer
  than a boot keep up to 512 MiB of host memory a vCPU, 2 GiB for four.
  At 256 MiB a 4-vCPU boot keeps 0.65 to 0.74 GiB of region, 0.4 to 0.5
  GiB more than at 64 MiB, and at most 1 GiB. `REGION_BYTES` is 256 MiB
  (H13b).
- **Beside the region**, each JIT, so each vCPU, holds the table that numbers
  the address spaces of the jump cache (`JumpSpaces`, card #2990): 2^17
  numbers of 4 bytes, 512 KiB. That is the bound: an optimised build gets
  the table as zero pages, and a page of 4 KiB takes host memory once one of
  its 1,024 numbers is written (*measured*: 4 KiB for a new table, and the
  whole 512 KiB in a build without optimisation). riscv64 takes the same
  crate and the same table, and uses the half of its 16-bit ASIDs.

**T3-D3f. Superblocks for warm blocks only** (the lead's review proposal
V5: form superblocks only for warm blocks before growing the region).
Helios, 2026-11-28, *measured*, the same base and bench as above, the six
variants below in turn, three rounds at one vCPU and then at four. The
warm-only rule is a prototype for this measurement and is not merged: a
block is translated without joins, counts its entries from the loop
(`run_block_within`), and after `VMLAB_HV_JIT_SUPER_WARM` entries is
translated again with joins, the jumps to its old code unlinked. The
count is of entries from the loop because the loop is where a block is
looked up; runs that arrive through a linked jump or the jump cache do not
pass it. Superblocks off is `VMLAB_HV_JIT_SUPER=0` on the 64 MiB build.
The rows are in `bench/history/aarch64.jsonl` with the note "card #1210
T3-D3 review round 1". The counters, the median of three boots, summed
over the vCPUs:

| vCPUs | Variant | Code written, GB | Drops of a part | Compiles after a drop | First compiles | Made warm | Joins | Compile, s | Translation, s | Region in host memory, MiB |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | J14, 64 MiB | 1.02 | 58 | 786,387 | 405,953 | | 307,867 | 3.20 | 2.96 | 64 |
| 1 | Warm after 4, 64 MiB | 0.43 | 22 | 391,496 | 438,184 | 1,653 | 2,146 | 1.35 | 1.67 | 64 |
| 1 | Warm after 32, 64 MiB | 0.48 | 25 | 474,927 | 454,522 | 479 | 675 | 1.57 | 1.92 | 64 |
| 1 | Superblocks off, 64 MiB | 0.42 | 22 | 386,677 | 433,667 | | 0 | 1.34 | 1.67 | 64 |
| 1 | J14, 256 MiB | 0.32 | 1 | 8,768 | 392,439 | | 299,532 | 1.15 | 2.83 | 256 |
| 1 | Warm after 4, 256 MiB | 0.22 | 0 | 0 | 435,494 | 1,569 | 2,213 | 0.78 | 1.67 | 234 |
| 4 | J14, 64 MiB | 1.07 | 51 | 452,948 | 752,727 | | 640,952 | 3.32 | 5.55 | 256 |
| 4 | Warm after 4, 64 MiB | 0.65 | 25 | 325,211 | 893,580 | 8,859 | 11,300 | 2.14 | 3.94 | 256 |
| 4 | Warm after 32, 64 MiB | 0.61 | 23 | 274,430 | 875,883 | 2,479 | 3,161 | 1.99 | 3.51 | 256 |
| 4 | Superblocks off, 64 MiB | 0.62 | 23 | 294,547 | 894,337 | | 0 | 1.97 | 3.73 | 256 |
| 4 | J14, 256 MiB | 0.63 | 0 | 0 | 752,247 | | 634,267 | 2.17 | 5.70 | 657 |
| 4 | Warm after 4, 256 MiB | 0.48 | 0 | 0 | 899,802 | 8,615 | 11,224 | 1.67 | 3.91 | 494 |

The boot to agent ready, s, each variant's three boots in round order:

| vCPUs | J14, 64 MiB | Warm after 4, 64 MiB | Warm after 32, 64 MiB | Off, 64 MiB | J14, 256 MiB | Warm after 4, 256 MiB |
|---|---|---|---|---|---|---|
| 1 | 61.29, 65.48, 104.46 | 156.52, 136.28, 61.38 | 121.66, 86.59, 119.03 | 50.89, 96.40, 61.98 | 49.89, 128.81, 62.60 | 50.28, 60.22, 58.16 |
| 4 | 39.06, 42.07, 40.29 | 41.34, 56.15, 118.85 | 85.09, 53.19, 54.71 | 56.39, 112.30, 40.61 | 141.33, 44.67, 36.58 | 121.69, 106.87, 40.52 |

The load average at the start of a boot was 5.5 to 21.7, and other work
kept 2.1 to 8.6 CPUs busy. All six boots over 80 s at four vCPUs and four
of the eight at one used less than the VM's own CPU on its reserved cores
(`reserved_busy_cpus` 1.44 to 1.93 at four, 0.45 to 0.70 at one, against
2.0 to 3.6 and 0.80 to 1.17 in the other boots): the VM waited for the
host, as in the I/O stall above.

- **T3-D3g. Made warm from the loop, almost no block joins.** The rule
  made 0.4 % of the blocks warm at one vCPU (1,653 of 438,184) and 1 % at
  four. A hot block runs through linked jumps and the jump cache, so it
  seldom comes back to the loop to be counted. Every counter of warm after
  4 is within 10 % of superblocks off, and of warm after 32 within 25 %, so
  this rule is about the same as superblocks off. A rule that finds the hot blocks needs a count of the
  runs in compiled code, for example a counter in the block head, which
  costs every run. That is a change of the code that J14 emits, outside
  this card's size question. Not built here.
- **T3-D3h. What superblocks cost in code, against what they save.** Off at
  64 MiB, a boot writes 0.42 GB of code instead of 1.02 GB, drops a part 22
  times instead of 58, and spends 1.34 s compiling and 1.67 s translating
  instead of 3.20 s and 2.96 s. That is 3.1 s less host work at one vCPU.
  J14 at 256 MiB spends 1.15 s and 2.83 s, so superblocks for every block
  cost about 1 s of translation even when nothing is dropped. What they
  save is outside these counters: J14h1 measured 47 % fewer exits between
  blocks. The boot times above do not tell the variants apart. The spread
  of one variant (50 to 129 s at one vCPU, 37 to 141 s at four) is many
  times the 1 to 3 s of host work between them.
- **T3-D3i. The region size stands.** The size and the superblock rule are
  separate. With superblocks for every block, as `next` makes them, 64 MiB
  drops a part 51 to 58 times in a boot and 256 MiB once at most (T3-D3a).
  With superblocks off or warm-only, 64 MiB still drops a part 22 to 25
  times and recompiles 0.27 to 0.47 million blocks, and 256 MiB drops none
  while keeping 234 MiB of region at one vCPU and 494 MiB over four. So
  256 MiB is the size under either rule. Whether superblocks should be made
  only for warm blocks needs the count in compiled code of T3-D3g and a
  quieter host than this one, which gave each variant boots up to 2.5
  times apart.

### Cold stubs in their own area, measured by card #1222

The proposal (thread 1 post 42): put the cold stubs of each block (side
exits, slow paths, the stubs of exits that chain) in an area of the code
region apart from the hot code, so that hot code is denser and the region
drops less often. Estimate: the boot 2 to 4 % faster. Two layouts were
built and measured, and neither is merged.

- **T3-Sa. What was built.** `Asm::finish_apart` places the cold section
  of a block at another address than its hot one. *Part-wide*
  (`1de8546b`): in each part of the region the hot code grows up from the
  start and the stubs grow down from the end, and the part is full where
  they meet, so a block's stubs are up to 64 MiB from its hot code.
  *Windowed* (`49381c8a`): the same inside windows of `WINDOW` bytes of a
  part, one window after another, so a block's stubs are within a window
  of its hot code (64 KiB, and 4 KiB in a build with only the constant
  changed). In both, a block's stubs are in the part of its hot code and
  are dropped with it. The unit tests of the crate and of
  `vmlab-hv-tcg-aarch64` passed on both. The commits stay in the history of
  the branch `card-1222`, and its last commit reverts them.

Helios, 2026-11-28, *measured*. One release build of `vmlab-hv` per
layout: `next` at `15098fc0` (before), part-wide, windowed at 64 KiB and
at 4 KiB. Debian 13, `--suite boot --repeats 1`, the reserved-core pin of
#1205 (no `--cpus`), the layouts in turn with the order changed each round,
one VM of this card at a time. Round 1: before and part-wide, three rounds
at 1 and 4 vCPUs. Round 2: the four layouts, three rounds at 1 and 4
vCPUs. Round 3: before, part-wide and windowed at 64 KiB, three rounds at
1 vCPU. The load average at the start of a boot was 4.4 to 15.3, and other
work kept 2.9 to 9.5 CPUs busy (`other_busy_cpus`). The rows are in
`bench/history/aarch64.jsonl` with the note "card #1222 cold stubs". The
counters are summed over the vCPUs. No QEMU source was read.

**T3-Sb. The boot to agent ready**, s, the median of the boots (the boots
on cores chosen free in brackets), with the drops of a part and the code
written:

| vCPUs | Layout | Boots | Median | Range | Free cores | Drops of a part | Code written, MB |
|---|---|---|---|---|---|---|---|
| 1 | Before (`next`) | 9 | 38.37 | 36.47 to 42.79 | 38.37 (9) | 0 | 198 to 216 |
| 1 | Part-wide | 9 | 43.10 | 36.50 to 53.68 | 41.76 (7) | 0 | 198 to 216 |
| 1 | Windowed, 64 KiB | 6 | 40.76 | 37.21 to 46.17 | 40.76 (6) | 0 | 197 to 217 |
| 1 | Windowed, 4 KiB | 3 | 44.29 | 37.89 to 45.44 | 41.09 (2) | 0 | 197 to 213 |
| 4 | Before (`next`) | 6 | 32.32 | 28.87 to 37.26 | 32.21 (5) | 0 | 104 to 161 |
| 4 | Part-wide | 6 | 33.48 | 30.34 to 57.40 | 31.72 (4) | 0 | 103 to 147 |
| 4 | Windowed, 64 KiB | 3 | 32.74 | 29.40 to 50.38 | 39.89 (2) | 0 | 92 to 143 |
| 4 | Windowed, 4 KiB | 3 | 30.38 | 29.35 to 30.68 | 30.38 (3) | 0 | 91 to 137 |

The replay check (K3, `VMLAB_HV_JIT_CHECK_RUNS=1000`) on the part-wide
build, a Debian 13 boot at 2 vCPUs: agent ready at 71.1 s, 29,039,031 and
28,493,919 blocks checked on vCPU 0 and 1, no difference.

- **T3-Sc. No drop to save.** Since T3-D3 a part is 64 MiB (256 MiB a
  CPU), and no boot of any layout dropped a part, nor compiled a block
  again after a drop. The layout does not change the bytes of code, only
  where they are (the stubs are aligned to 4 bytes instead of following
  the hot code). So the second half of the proposal has nothing to act on.
- **T3-Sd. At one vCPU the apart layouts are not faster.** In the rounds,
  where each layout ran beside before, the part-wide boot was slower than
  the boot of before in 8 of 9 pairs, and the windowed boot at 64 KiB in 5
  of 6. The medians are 1.12 times (part-wide) and 1.06 times (64 KiB)
  those of before. The 4 KiB window ran three boots, slower than before in
  two. The one-vCPU boot writes the same 198 to 216 MB of code in every
  layout, so these boots do the same work. A likely cause: a superblock's
  side exits are in its cold section (J14), and many of them run often, so
  a block whose exit runs through a stub far away touches a second page,
  and hot code that is denser does not pay for it.
- **T3-Se. At four vCPUs the rows do not tell the layouts apart.** The code
  written varies from 91 to 161 MB between boots of one layout, so the
  boots do different work, and the range of a layout (up to 29 to 57 s)
  covers the others.
- **T3-Sf. Not merged.** The proposal assumed drops that T3-D3 removed, and
  the hot code that it makes denser did not make the one-vCPU boot faster.
  A stub layout that keeps the side exits that run with the hot code, and
  moves only the stubs that seldom run (the call of a miss, the stub of a
  chain exit that is linked), needs a count of how often each stub runs,
  which the JIT does not keep. Not built here.

### T3-D2, measured by card #1209

What card #1209 built:

- **T3-D2a. The end of a block that the loop ends itself calls the thunk.**
  A block whose last instruction is one that the loop runs (H5c) writes its
  outputs and the PC of that instruction as before, then calls the thunk
  with `jit::TERMINAL` (`Chain::terminal`). The thunk returns 0, and the
  block leaves with `DONE` as before; or `jit::TRAPPED`, when it ran the
  instruction and the run cannot go on; or the code of the next block, which
  the block jumps to. The call keeps no host register: every output is
  written, as at the call of `jit::JUMP` (J10b).
- **T3-D2b. What the thunk runs** (`serve_terminal`): what `Cpu::trap` runs
  for each kind, through the functions that the loop runs too
  (`access_register`, `pstate`, `operation`), but not what needs the loop: an
  unknown word and a register that a machine claims through its hooks, `HVC`
  and `SMC`, `WFI`, a write of a timer register (`Cpu::timer_written`), and
  a register that the CPU notes as missing. Those leave with `DONE`. An
  exception and an exception return settle the caches first in the loop
  (`Cpu::settle`): every kind runs only where that would start no new epoch,
  that is no store went into translated code and the write generation of the
  memory moved by the stores of this CPU alone. `Cpu::exceptions` and
  `Cpu::taken` move as in the loop.
- **T3-D2c. Going on** (`serve_next`): what the loop does before the next
  block, then the block as `serve_jump` finds it, in the context of the state
  now. The thunk takes the mail of the CPU, and leaves after a store into
  translated code, with an interrupt that is pending and not masked (the
  lines of a machine read again), with the illegal state, and when the owner
  asked the run to leave. A change of the translation empties the jump cache
  or moves its address space as `execute` does before a run
  (`Jit::clear_jumps_shared`, `Jit::set_jump_space_shared`, the generation
  of the context of the run), and the thunk serves misses of the jump cache
  again after it. The tables of the fast TLB are set again for the level of
  the new context, and the write table again once no exclusive mark is set.
- **T3-D2d. The register accesses read the system counter only when the
  register reads it** (`counted`): the loop and the thunk read the host clock
  and made a division of 128 bits at every `MRS` and `MSR`, also of `SP_EL0`
  and `DAIF`. That was about 4 % of the samples of a boot (*est.*, T3-D2g).
- **T3-D2e. Counts and the switch.** The JIT line of the debug log ends with
  the last instructions served in code, those served after which the run
  left, and both counts for each of 15 kinds (`TERMINAL_KIND_NAMES`).
  `bench/lib.py` reads the first two. `VMLAB_HV_JIT_TERMINAL=0` turns the
  serving off.

Proof, helios, 2026-11-28, *measured*. Before is `next` (`ecdda53f`), after
is `3366bd11`. One release build of each, in a tree and a target directory of
its own. QEMU 11.1.3 is a black box (X1 to X3). No source but this
repository's was read. The boot rows are the boot suite of Debian 13 to agent
ready, before, after and QEMU in turn, one VM at a time, with the reserved
cores of #1205 (`bench/run.py` without `--cpus`). The rows are in
`bench/history/aarch64.jsonl` with the note "card #1209 T3-D2". Other cards
ran builds and boots at the same time.

**T3-D2f. The last instructions by kind.** The boot of the after build with
the serving off (`VMLAB_HV_JIT_TERMINAL=0`, 66.2 s), the counts of its last
JIT line (17.0e9 instructions), and the last JIT line of the boot of the
after build in round 1 (18.0e9 instructions):

| Kind | Off: returns to the loop | After: served in code | After: returns to the loop |
|---|---|---|---|
| `MRS` of a register that is not a stored word | 45,680,118 | 44,564,158 | 1,862,458 |
| `DC ZVA` | 23,487,616 | 26,109,161 | 13,544 |
| `MSR` of another register | 6,309,760 | 6,875,973 | 195,148 |
| `MSR` of a PSTATE field (`DAIFSet`, `DAIFClr`, `SPSel`) | 3,548,418 | 3,744,063 | 204,946 |
| Another `SYS` (cache operations, `AT`) | 2,846,267 | 2,899,491 | 2,097 |
| `MSR TTBR1_EL1` | 830,717 | 910,099 | 22,742 |
| `ERET` | 426,940 | 396,544 | 80,923 |
| `SVC` | 331,047 | 352,846 | 14,252 |
| `TLBI` | 231,205 | 239,925 | 7,301 |
| `MSR TTBR0_EL1` | 26,255 | 24,317 | 2,186 |
| `WFI` | 586 | none | 661 |
| `HVC`, `SMC`, an unknown word | 8 | none | 8 |
| Another exception, `WFE`, `CLREX` | none | none | none |
| All | 83,718,937 (17.0e9 instructions) | 86,116,577 (18.0e9) | 2,406,266, of which 2,295,227 ran in the thunk |

The draft expected the writes of the table bases first. They are 1 % of these
returns. 55 % are `MRS` of a register that is not a stored word: `SP_EL0`,
the `current` of a Linux kernel, and `DAIF`, which every
`local_irq_save` reads (*est.*: the kinds of register are not counted apart).
28 % are `DC ZVA`, one every 64 bytes that the kernel zeroes.

**T3-D2g. Why the round trips did not fall by their share.** The profile of
one boot of each side at one vCPU, the W1 builds with `measure/ipraw.c` and
`measure/ipclass.py` as T3d (64.4 s before, 65.1 s after):

| Share of the samples | Before | After |
|---|---|---|
| Samples | 58,349 | 59,441 |
| Compiled code (anonymous memory) | 26.4 % | 27.9 % |
| Entering and leaving compiled code in the Rust loop | 16.1 % | 11.0 % |
| The block lookup and the checks of the loop | 8.7 % | 11.1 % |
| The thunk and the pure calls (with `serve_terminal` 1.2 % and `serve_next` 1.3 %) | 5.3 % | 6.5 % |
| Library calls from the vCPU loop (*est.*: the host clock of `Clock::count`, inlined there) | 4.8 % | 0.6 % |
| Runs of compiled code entered (the last JIT line, 17.0e9 instructions) | 115.0 million | 37.9 million |

The loop's two classes fell from 24.8 % to 22.1 % while the runs fell by
two thirds. A return at a block that the loop ends itself is the cheap kind:
the loop runs the instruction and enters the next block, which is cached, in
about 23 ns (2.7 % of 65 s over the 77 million runs that went), as J10g
measured on the flat images (26 ns). Serving it in code costs about as much:
21 ns (2.5 % for 78.4 million). The 37.9 million runs that are left carry the
cost of the round-trip share: a first link (12.5 million, with the hash map
of the incoming jumps), a miss of the jump cache that the thunk does not
serve (10.5 million), the budget (8.6 million), a block with nothing to chain
to (4.1 million) and a last instruction after which the run left (2.0
million). The basis of the draft, 70 % of the returns at 27 to 30 % of a boot,
counted every return at the average cost. The first build lost 5 to 15 % of
boot MIPS: the thunk takes the write table of the fast TLB away at an
exclusive load until the run ends, and runs now go on for up to 4,096
instructions, so the fast TLB misses rose from 151 to 276 million. T3-D2c
sets the tables again at every served instruction (153 million).

**T3-D2h. The rows.** The boot to agent ready in seconds, with the load
average at the start and the busy CPUs beside the reserved ones:

| Round | vCPUs | Before, s (load) | After, s (load) | QEMU, s (load) |
|---|---|---|---|---|
| 1 | 1 | 74.91 (10.5) | 64.65 (13.8) | 32.24 (11.9) |
| 1 | 4 | 37.54 (12.4) | 36.25 (10.7) | 17.65 (10.2) |
| 2 | 1 | 84.61 (9.3) | 53.53 (16.2) | 56.35 (12.1) |
| 2 | 4 | 42.49 (22.7) | 72.85 (17.5) | 18.34 (17.9) |
| 3 | 1 | 60.91 (15.0) | 70.79 (11.3) | emergency mode, stopped |
| 3 | 4 | 40.42 (7.0) | 40.30 (7.9) | 20.15 (7.8) |
| 4 | 1 | 52.93 (8.9) | hung (T3-D2l), stopped | not run |
| 4 | 4 | 77.60 (11.1) | 63.02 (19.7) | not run |
| 5 | 1 | 100.58 (13.1) | 133.92 (11.6) | not run |
| 5 | 4 | 40.22 (11.9) | 38.66 (9.1) | not run |
| 6 | 1 | 92.17 (8.2) | 60.39 (15.3) | not run |
| 6 | 4 | 94.84 (12.2) | 40.74 (19.1) | not run |
| Median | 1 | 79.76, 226.7 MIPS | 64.65, 281.1 MIPS | 44.30 |
| Median | 4 | 41.46, 464.7 MIPS | 40.52, 481.8 MIPS | 18.34 |

The load is the load average (1 min) at the start of the row. The CPUs busy
beside the reserved ones were 1.8 to 10.5 of 26 to 28, and the reserved
cores were the VM's own in every row (0.6 to 1.6 busy for one vCPU, 1.9 to
2.8 for four). Rounds 4 to 6 ran without QEMU. The rows of each side spread by a
factor of 1.9 to 2.5 while the host load moved.

- **T3-D2i. The verdict.** The estimate of 1.1 to 1.25 times does not hold, for the
  reason of T3-D2g. The medians of the rows give 1.23 times at one vCPU and
  1.02 at four, but the ratio of the two sides within a round goes from 0.75
  to 1.58 at one vCPU and from 0.58 to 2.33 at four, so the rows do not
  decide it. The measurements with less noise put the gain at 0 to 4 %: the
  profile pair of T3-D2g (64.4 s before, 65.1 s after), two pairs of single
  boots at one vCPU in turn (271.5 and 269.0 MIPS with `03a77392`, before
  T3-D2d; 130.8 and 138.0 MIPS with `3366bd11`, on a host that ran both at
  half speed), and the account of T3-D2g, in which the loop's share fell by
  2.7 points and the serving took 2.5. The boot stays where T3c measured it:
  T3 for the boot is not reached by this card. Against the QEMU rows of this
  card (32.2 s at one vCPU in round 1, 18.3 s at four), the medians are 50 %
  and 45 % of QEMU after and 40 % and 44 % before, inside the spread.
- **T3-D2j. K3** on a Debian 13 boot with the after build,
  `VMLAB_HV_JIT_CHECK=1` and `VMLAB_HV_JIT_CHECK_RUNS=1000`: agent ready after 321.9 s at one vCPU,
  121.6 million checked runs (882.8 million instructions) at its last JIT
  line, 78.5 million last instructions served in code between them, no
  difference; agent ready after 94.8 s at two vCPUs (the first try hung as
  T3-D2l says), 70.0 and 58.9 million checked runs (511.9 and 431.9 million
  instructions) on vCPU 0 and 1 at their last lines, 44.7 and 23.5 million
  served, no difference.
- **T3-D2k. K2, K6 and the stress tests of J7** run in `just ci::check`
  (two new tests: a system call, a table base write, an `MRS` of the counter
  and an `ERET` at every round give the interpreter's state with the serving
  on and off; an interrupt that a served `MSR DAIFClr` unmasks is taken by the
  loop at the instruction after it). `a_cpu_in_chained_code_runs_the_code_that_another_cpu_stored`
  also ran alone at 2,000,000 rounds (`VMLAB_HV_J7_ROUNDS=2000000`) with
  the after build: passed, no stale execution. `just ci::check` exits 0 on
  `3366bd11`. `exec::tests::a_machine_cpu_leaves_its_loop_when_its_timer_is_due`
  failed once in a run of the crate's tests at a load average of 14, and
  passed three times alone: it runs a loop with no last instruction to serve
  and bounds it by host time.
- **T3-D2l. Boots that hang.** Four boots of the day stopped at the
  `apparmor_parser` stage of the Debian 13 guest with the vCPU threads asleep
  and no serial output after it: one on QEMU at one vCPU, one of `next` in
  card #1208, and two of this card's build (the build with the serving off,
  and K3 at two vCPUs). A watchdog stopped them, and their rows ran again.
  Not measured further: QEMU hangs there too.
- **T3-D2m. What is left.** The round trips are now the 40 million returns
  of T3-D2g, and T3-D3 is about the first links after a drop of the region.
  The last instructions themselves stay: 55 % of them are an `MRS` of
  `SP_EL0` or `DAIF` that ends its block, which the lifter could read inside
  the block as it reads a stored word (R10), and 28 % are `DC ZVA`, which
  could be an inline store of 64 bytes over the fast TLB. Neither is
  drafted here: their share of a boot is not measured.

### T3-D1, measured by card #1208

N10 of J12e, drafted as T3-D1 in T3e. Helios, 2026-11-28, *measured*.
Before: vmlab-hv of `next` at `ecdda53f`. After: the card at `faf0ea2e`,
whose later commits change tests and this document only. A release build
of each in its own tree and target directory, the firmware of J12. QEMU
11.1.3 is a black box: no QEMU source was read (X1 to X3). Sources read:
this document, `bench/README.md` and the code of the crates
`vmlab-hv-tcg-jit` and `vmlab-hv-tcg-aarch64`.

- **N10a. The lookup.** The inlined sequence takes the entry at the place
  of the page of the first byte and compares the page of the last byte,
  `(va + size - 1) & !0xfff`, with the tag (`emit.rs`, `access`). That is
  one `add` more than the mask of before for an access of 2 to 8 bytes,
  and a pair loses its separate check of the last 8 bytes of a page. An
  access that crosses into the next page misses: the page of its last byte
  has another place, so no tag at the place of the first page equals it,
  also where the address wraps at 2^64. `FastTlb::lookup` is the same rule
  for the tests.
- **N10b. Device memory, not as the draft says.** The draft keeps the bits
  of `Op::aux` in the compare. In a block lifted without `Context::strict`
  (the MMU on and SCTLR_EL1.A clear) the lifter puts into `Op::aux` the
  Device alignment of every access of 2 bytes or more, and that is the size
  of the access (`device_alignment`). Kept in the compare, it makes every
  access that is not aligned miss as before, and the card gains nothing.
  So the emitter reads no alignment bits (the constant `ALIGNMENT` is now
  `OWNER`: bits that only the owner's thunk reads), and `Side::fill_fast`
  gives a Device page no entry while the MMU is on and SCTLR_EL1.A is
  clear: the Rust paths check its alignment, as before. With the MMU off
  or SCTLR_EL1.A set, every block is strict and its guards check at least
  the Device alignment before the access, so Device pages fill as before
  and the flat images (the MMU off, all data Device memory) keep their
  hits. A change of either bit flushes the TLB (`Mmu::sync`). The cost: a
  page of RAM that the guest maps as Device memory with the MMU on takes
  the thunk at every access. Linux maps RAM as Normal memory.

**N10c. The `xz` rows**, the D2 suite (`--suite full`), Debian 13, the
reserved-core pin of card #1205 (no `--cpus`), one repeat a side in turn
(before, after, QEMU), one VM of this card at a time. The rows are in
`bench/history/aarch64.jsonl` with the notes "card #1208 T3-D1". The
median of the samples, the samples in round order. A percentage of QEMU is
QEMU's time over vmlab-hv's time.

| Row | vCPUs | Before, s | After, s | QEMU, s | After over before | Before, of QEMU | After, of QEMU | T3 |
|---|---|---|---|---|---|---|---|---|
| `xz_9_32M` | 1 | 8.81 (9.21, 8.56, 8.81) | 3.29 (3.76, 3.32, 3.13, 3.26) | 2.86 (3.11, 2.82, 2.76, 2.89) | 2.68 times | 32 % | 87 % | met |
| `xz_9_32M` | 4 | 9.01 (9.01, 9.55, 8.58) | 3.26 (3.26, 3.47, 3.03) | 2.81 (2.75, 2.88, 2.81) | 2.76 times | 31 % | 86 % | met |

- **N10c1. Above the estimate.** T3e estimated 1.5 to 2.2 times, 47 to
  69 % of QEMU at one vCPU and 43 to 63 % at four. The fast TLB misses of
  the `xz` window (the counts of every vCPU around the run of `xz`, from
  the JIT lines of the kept runs): before 30.0, 27.0 and 27.1 % of the
  inlined accesses at one vCPU and 24.6, 26.6 and 30.9 % at four, after
  0.4 to 1.1 % at one vCPU and 0.9 to 1.7 % at four. The miss path was
  53 to 57 % of `xz` (T3d1), and almost all of it goes.
- **N10c2. The host.** Round 1 at one vCPU ran beside the merge bar of
  this card and a K1 lockstep of an earlier start of the card's script:
  load average 13.6 to 16.9, the pin `loaded`. Rounds 2 to 4 at one vCPU:
  load average 6.6 to 13.4, the pins `free`, 0.6 to 1.5 busy CPUs on the
  reserved threads and 5.4 to 7.9 of the other 28. At four vCPUs: load
  average 6.8 to 19.8, five of nine pins `loaded` (too few free cores),
  1.6 to 3.7 busy CPUs reserved, 5.6 to 7.7 of the other 22. The verdict
  does not depend on round 1: rounds 2 to 4 alone give `xz` medians of
  3.26 s after, 2.82 s for QEMU (87 %) and 8.69 s before (two samples).
- **N10c3. A boot that hung.** The before boot of round 2 at one vCPU went
  idle in its apparmor profiles 363 s into the guest and waited 25 minutes
  for the agent: the hang that J12d saw on both binaries. It was killed,
  and a fourth round at one vCPU, all three sides, took its place.
- **N10c4. The other rows of the same runs** move within their noise, as
  T3e estimated (a boot 1 to 2 %):

  | Row | vCPUs | Before, s | After, s | QEMU, s |
  |---|---|---|---|---|
  | Boot to agent ready | 1 | 69.96 (124.73, 69.96, 66.45) | 68.25 (88.28, 69.43, 61.19, 67.07) | 35.97 (90.30, 30.34, 28.29, 41.60) |
  | `sha256_256M` | 1 | 3.44 (4.21, 3.44, 3.44) | 3.15 (7.62, 2.85, 2.81, 3.45) | 2.13 (2.92, 2.13, 2.12, 2.12) |
  | Boot to agent ready | 4 | 52.26 (52.26, 46.12, 178.11) | 47.13 (47.13, 52.55, 44.35) | 20.18 (18.16, 54.46, 20.18) |
  | `sha256_256M` | 4 | 2.10 (2.10, 2.05, 2.44) | 2.10 (2.13, 2.10, 1.95) | 2.11 (2.05, 2.16, 2.11) |

  The fast TLB of a boot: the K3 boot below missed 96.9 million of 4.18e9
  inlined accesses (2.3 %) at its line of 18.0e9 instructions, against
  2.96 to 3.13 % for `next` at the same size in J12d. That is the 23 % of
  the misses of a boot that J12b counted as not aligned.
- **N10c5. The interpreter share (H2b)** is zero for a missing form in
  every row: no block refused. At the budget: 50 to 222 blocks a run at
  one vCPU and 1,587 to 2,186 at four, on both sides.

**N10d. The proofs.**

- **N10d1. K2 with unaligned addresses.** The block differential of the
  emitter's loads and stores (`inlined_loads_and_stores_leave_what_the_interpreter_leaves`,
  seed `0x3e0003`, 3,000 rounds) draws addresses that are not aligned to
  their size, that cross a page and that are outside the memory, and pairs
  at any offset in their page. It now also asks for logged hits at
  addresses that are not aligned. The aarch64 K2 (`a64_jitdiff`, in
  `just ci::check`) runs with the MMU off, where every block is strict.
  Unit tests: `tlb.rs` (every byte of an access in the page, a pair, the
  wrap at 2^64), the emitter's hit and miss tests, and `tests/fasttlb.rs`
  on a CPU with the MMU on: a load that is not aligned hits after its
  first miss, a store across two mapped pages misses every time and writes
  4 bytes in each, and a Device page fills nothing while a load there that
  is not aligned takes the alignment fault.
- **N10d2. K1 for the loads and stores** (`VMLAB_HV_JIT=1`, release):
  `just tcg-a64-lockstep loadstore 100000 1`, 5,227,965 instructions
  verified in 2,980,846 rounds, no difference, 604,544 rounds ended by an
  access not aligned to its size on both sides (the MMU off). `just
  tcg-a64-lockstep c8 100000 1`, the MMU on: 4,403,165 instructions in
  1,155 rounds, no difference.
- **N10d3. K3 on a Debian boot** (`VMLAB_HV_JIT_CHECK=1`,
  `VMLAB_HV_JIT_CHECK_RUNS=1000`, one vCPU, the after binary): agent ready
  after 168.5 s, no difference, 120.4 million checked blocks (875.8 million
  instructions) at the line of 18.0e9 instructions.
- **N10e. T3 after this card.** `xz` meets T3 at 87 and 86 % of QEMU.
  CoreMark and `sha256` met it in T3c. The boot is left (T3-D2 to T3-D4).

### T3-D4, measured by card #1211

Helios, 2026-11-28, *measured*, the release build, the boot suite
(`--suite boot`, Debian 13) with the pin of card #1205 (whole cores, the
SMT siblings inside the pin: two cores at one vCPU, five at four). Before
is `4a6d4e6b`, `next` at `9c76ac07` with only the counters below added.
After is `eff69836`. The rows are in `bench/history/aarch64.jsonl` with
the note "card #1211 T3-D4", each repeat with its host load. Other cards
ran builds and VMs at the same time. No QEMU source was read (X1).

- **T3-D4a. The counters.** Each CPU counts its broadcasts by kind (a
  `TLBI ... IS` of everything, of a page, of an ASID; a code page of H11c;
  code mail of J7c), how many found another CPU to wait for, how many
  waited longer than 100 us, the time, and the longest wait
  (`exec::BroadcastWaits`). The `GuestBus` of each CPU times its device
  accesses. A line `vcpu N: broadcasts: ...` follows each JIT line of the
  log.
- **T3-D4b. The broadcasts of a boot at four vCPUs**, before, at a host
  load of 13 to 22: vCPU 0 posts 110,000 to 119,000 TLBIs of a page and the
  others 19,000 to 31,000 each; 13,000 to 21,000 of them per CPU wait, about
  4 us each, 55 to 119 ms a CPU. Code pages: 3,200 to 6,200 per CPU, 13 to
  24 ms. TLBIs of everything and of an ASID, and code mail: under 5 ms a
  CPU. vCPU 0 waited 96 to 146 ms in a boot, not the 2.4 to 3.1 s of T3d4,
  and the CPU code is the same as at `ebdbfd08`. The difference is the pin:
  T3 ran four vCPUs on four logical CPUs (20 to 23) whose siblings other
  work used, with the threads of the VMM on the same four.
- **T3-D4c. The long waits are device accesses.** One boot of the before
  set had one CPU wait 1.63 s for 16 code pages. A boot at a host load of
  16 to 86 (the counters of the device accesses added, stopped before
  agent ready): device accesses of 1.2 to 3.5 s on the vCPU threads, 8 to
  13 a CPU over 1 ms, and broadcast waits of up to 3.06 s, the length of
  the longest device access. A CPU inside a device access was inside its
  run loop, so every CPU that posted waited for the device. At a load of 6
  to 10 the longest device access is 5 ms.
- **T3-D4d. What was built.** A CPU leaves its run loop for the time of a
  device access of a block (`Memory::read_device` and `write_device`, the
  `Quiesce` that `shootdown::Away` is), as a CPU in `WFI` is out of it, and
  takes its mail when the device returns, before the block uses a
  translation again; the thunk then ends a chained run as after a wait of
  J7c. It holds no translation that it uses while the device runs, so the
  guarantee of the TLBI after its `DSB ISH`, and those of H11c and J7c for
  code, stay. Only an access inside one page leaves: the second page of an
  access over two was translated before the first was read. Pairs,
  exclusives, page walks and the accesses of the Rust loop (`DC ZVA`, `AT`)
  stay in the loop. The mailboxes are on cache lines of their own
  (`Shootdown::take` reads one before each block, and another CPU writes
  its own at every run).
- **T3-D4e. Posting TLBIs without a wait was not built.** The TLBIs of a
  page that wait cost 0.1 to 0.2 s a CPU in a boot of 40 to 50 s, 0.1 to
  0.3 %. A wait deferred to the next `DSB` needs `DSB` to leave compiled
  code when a wait is owed, for that share.
- **T3-D4f. The proof.**

| Proof | Result |
|---|---|
| A unit test: a device posts a TLBI from CPU 0 while it serves a load of CPU 1, in the interpreter and in compiled code (`a_cpu_inside_a_device_access_is_not_waited_for_and_takes_its_mail_after`) | CPU 0 finds no CPU to wait for, and CPU 1 has taken the mail when its run ends, with no block head after the load. Not run against the old path: there CPU 1 stays in its loop through the plain `read`, and CPU 0 finds it. |
| The stress tests of J7 at 10 million rounds | Both pass at `VMLAB_HV_J7_ROUNDS=10000000`, the release build (`a_cpu_in_chained_code_runs_the_code_that_another_cpu_stored` and `two_cpus_count_under_a_spinlock_and_with_exclusives_and_lose_nothing`, 27.5 s together). |
| K3 on a Debian 13 boot at 2 vCPUs (`VMLAB_HV_JIT_CHECK=1`, `VMLAB_HV_JIT_CHECK_RUNS=1000`) | Agent ready after 122.3 s at a load of 10 to 13, no difference: 130.3 million checked runs (957.2 million instructions) over both vCPUs up to their last JIT lines, at 12.0e9 and 6.0e9 instructions, with 316,178 device accesses of the block paths. |

The rows, two rounds of each side in turn (before, after, before, after),
the median of 3, s:

| Row | Before 1 | After 1 | Before 2 | After 2 |
|---|---|---|---|---|
| Boot to agent ready, 1 vCPU | 77.50 (65.03, 77.50, 112.19) | 54.89 (53.82, 54.89, 58.56) | 66.05 (61.37, 66.05, 70.85) | 68.28 (68.28, 64.88, 72.17) |
| Boot to agent ready, 4 vCPUs | 82.08 (82.08, 48.86, 105.86) | 48.21 (48.96, 46.67, 48.21) | 44.19 (44.19, 44.25, 42.42) | 41.41 (42.49, 41.39, 41.41) |
| Boot MIPS, 4 vCPUs | 242.2 | 399.4 | 442.4 | 467.3 |
| Load (1 min) at the starts, 4 vCPUs | 15.3 to 22.2 | 5.8 to 7.8 | 7.5 to 9.0 | 7.0 to 7.3 |
| Busy CPUs on the reserved cores, 4 vCPUs | 2.90 to 4.91 | 2.82 to 2.88 | 3.26 to 3.44 | 2.27 to 2.29 |

- **T3-D4g. The verdict.** The estimate of T3-D4 (a boot at four vCPUs
  1.03 to 1.06 times) does not hold as a gain of the change: with the pin
  of #1205 the broadcasts wait 0.1 to 0.2 s a CPU in a boot, and at a load
  of 6 to 10 the change has nothing to remove. The pairs at that load give
  0.92 (after 1 to before 2) and 1.07 (before 2 to after 2) at four vCPUs,
  and the one-vCPU rows, which the change does not touch, move as much
  (0.83 and 1.03): that is the noise of the host. Before 1 ran at a load
  of 15 to 22 and is not comparable. What the change removes is the wait
  for a device on a loaded host: seconds a boot in T3-D4c, where a broadcast
  waited as long as the slowest device access of another CPU.

### V2, measured by card #1216

Proposal V2 of the review (thread 1, posts 28 and 33): three low-risk
changes, each estimated at 1.03 to 1.07 times, each measured on its own.

- **V2a. What was built.**
  - *ThinLTO* (`84a73772`): `[profile.release] lto = "thin"` in the root
    `Cargo.toml`, which had no release profile. The merge bar builds no
    release binary, so `just ci::check` does not change. A release build
    of `vmlab-hv` took 44 s without it and 49 s with it on helios.
  - *The write table after an exclusive* (`743c268d`): the thunk took the
    write table of the fast TLB away when an operation left an exclusive
    mark, and only the next run gave it back. Now the thunk gives it back
    as soon as an operation ends the mark (an exclusive store, `CLREX`),
    so the plain stores after an `LDXR`/`STXR` pair in the same chained run
    hit the table again. `fill_fast` fills no write entry while a mark is
    set, so the table is the one the next run would take. A replay of K3
    and a run with memory through the thunk keep the empty table. The test
    `the_store_after_an_exclusive_store_takes_the_write_table_again_in_the_same_run`
    (`tests/fasttlb.rs`) fails on `6c78c278` (two misses for one) and passes
    with the change. A run that goes on past an `ERET` or an exception
    (`serve_next`, card T3-D2) moves that table to the new level with the
    others (`ab6ca7d2`, found in review): kept at the level the run started
    at, EL0 stored through EL1's entries after an exclusive store, and EL1
    skipped PAN through EL0's. The test
    `after_an_eret_in_the_run_the_store_after_an_exclusive_store_takes_the_table_of_el0`
    fails without that line (the store of EL0 to a page of EL1 does not
    fault) and passes with it.
  - *Word copies in `GuestBus`* (`e5b64d8c`): an access of RAM that is not
    1, 2, 4 or 8 bytes at its own alignment (a pair, a 16-byte access, an
    access that is not aligned) was copied one byte at a time. It now moves
    in the largest of 8, 4, 2 and 1 bytes that the host address is aligned
    to and that fits, so every 8-byte element of an aligned pair is one host
    access. Unit tests: every offset 0 to 23 and every length 0 to 47 against
    the bytes, and the choice of the size. The flat images run on
    `FlatMemory` and do not reach this path.
- **V2b. How it was measured.** Helios, 2026-11-28, *measured*, the
  release build, the pin of card #1205. Base is `next` at `6c78c278`. Each
  variant is base with one of the three commits and nothing else, built in
  its own tree and target directory. A round runs the full suite (`--suite
  full`: boot, `sha256`, `xz`, Debian 13, 1 and 4 vCPUs, three repeats) and
  the flat rows (`--backend jit`, three repeats) of each variant in turn:
  round 1 base, ThinLTO, write table, words, round 2 the reverse, round 3
  the order of round 1, and round 4 base again. Other cards ran builds and VMs
  at the same time. The load is the 1-minute load average at the starts of
  the repeats (32 logical CPUs). The rows are in `bench/history/aarch64.jsonl`
  with the note "card #1216 V2", the variant and the round, each repeat
  with its host load. The rows of a variant are marked dirty with the
  commit `6c78c278`, as the picked commit has no commit of its own there.
  The flat rows of base are dirty by the history file alone. CoreMark is the
  flat image, one CPU: there is no CoreMark row at four vCPUs. No QEMU
  source was read (X1).
- **V2c. A hang that is not of this card.** Two boots stopped before agent
  ready and the bench gave up on that configuration: round 1 of the word
  copies at one vCPU, and round 3 of base at one vCPU, which has none of
  the three changes. Both ran 17 billion instructions in about 135 s, as a
  good boot does, then one billion in the next 400 to 840 s. The serial log
  of the base boot stops at 142 s of guest time, in the AppArmor profile
  loads. The same timeout is in an older bench log on helios
  (`b1143-before`). Those two configurations have no rows.

The rows, the median of three per round, s (CoreMark: s for 1,000
iterations), with the load at the starts:

| Row | Base | ThinLTO | Write table | Words |
|---|---|---|---|---|
| Boot, 1 vCPU | 64.44 (7-12), 49.55 (3-5), 56.26 (5-11) | 125.67 (14-17), 60.28 (8-13), 48.90 (4-7) | 53.78 (5-9), 48.23 (4-6), 72.30 (5-9) | hang, 52.72 (4-6), 50.76 (4-8) |
| Boot, 4 vCPUs | 98.73 (14-21), 41.36 (3-7), 40.83 (7-10) | 40.48 (11-14), 36.32 (5-8), 37.51 (5-6) | 36.49 (3-6), 49.25 (3-12), 41.82 (8-9) | 36.64 (6-7), 36.25 (4-5) |
| `sha256`, 1 vCPU | 3.27, 2.23, 2.40 | 2.43, 1.91, 2.44 | 2.30, 2.32, 2.33 | 2.34, 2.26 |
| `sha256`, 4 vCPUs | 2.16, 1.89, 1.93 | 1.91, 1.88, 1.93 | 1.88, 1.87, 1.97 | 1.94, 1.89 |
| `xz`, 1 vCPU | 9.54, 8.73, 9.02 | 8.84, 8.90, 8.77 | 8.84, 8.71, 8.84 | 8.71, 8.74 |
| `xz`, 4 vCPUs | 9.03, 8.41, 8.56 | 8.54, 8.58, 8.58 | 8.91, 8.54, 8.97 | 8.66, 8.68 |
| CoreMark, 1 CPU | 0.0916, 0.0887, 0.0919, 0.0910 | 0.0918, 0.0899, 0.0879 | 0.0909, 0.0900, 0.0939 | 0.0933, 0.0913, 0.0883 |

The fastest repeat of each build, over all rounds, s:

| Row | Base | ThinLTO | Write table | Words |
|---|---|---|---|---|
| Boot, 1 vCPU | 49.21 | 48.65 | 48.19 | 48.44 |
| Boot, 4 vCPUs | 36.37 | 36.24 | 36.22 | 36.16 |
| `sha256`, 1 vCPU | 2.20 | 1.81 | 1.84 | 1.86 |
| `sha256`, 4 vCPUs | 1.83 | 1.87 | 1.84 | 1.88 |
| `xz`, 1 vCPU | 8.70 | 8.51 | 8.58 | 8.52 |
| `xz`, 4 vCPUs | 8.37 | 8.40 | 8.47 | 8.48 |
| CoreMark, 1 CPU | 0.0885 | 0.0874 | 0.0886 | 0.0882 |

- **V2d. K3 (J2).** A Debian 13 boot at two vCPUs on the build of
  `09daf8a5` (all three changes), `VMLAB_HV_JIT_CHECK=1`,
  `VMLAB_HV_JIT_CHECK_RUNS=1000`, at a load of 7 to 16: agent ready after
  113.3 s, no difference, 135.95 million checked runs (996.9 million
  instructions) over both vCPUs up to their last JIT lines, at 12.0e9 and
  6.0e9 instructions. Again on the build of `ab6ca7d2`, the fix of the
  level above (its code is that of `4006acb8`), at a load of 6 to 15:
  agent ready after 52.4 s, no difference, 58.12 million checked runs
  (425.9 million instructions), at 13.0e9 and 5.0e9 instructions. A first
  try of that boot stopped in the AppArmor profile loads (V2c) and was
  ended.
- **V2e. The verdict.** None of the three estimates (1.03 to 1.07 times)
  shows above the noise of the host. The fastest repeats of the four
  builds are within 1 % of each other on the boot at both vCPU counts and
  on `xz` at four, and within 2.2 % on `xz` at one vCPU and on CoreMark,
  where no build is ahead in every round. The medians at four vCPUs seem to favour ThinLTO and
  the words (36 to 38 s against 41 s for base in its quiet rounds), but
  base reaches 36.4 s in its fastest repeat as well: the difference is in
  the slow repeats, which the load gives. `sha256` at one vCPU spreads
  1.8 to 4.8 s inside one build. The changes are kept: the write table
  fixes a run that wrote through the thunk without a reason, the words
  make each element of a pair one host access, and ThinLTO costs 5 s of
  a release build. A verdict at the 1 to 3 % level needs a host that runs
  nothing else.

### V3, measured by card #1217: fewer slice exits

Helios, 2026-11-28, *measured*, the release build, the full suite
(`--suite full`, Debian 13: boot, `sha256`, `xz`) and the flat images,
with the pin of card #1205. Before is `e13c8daa` (`next`). After is
`39758d3c`, whose code is that of the card. The rows are in
`bench/history/aarch64.jsonl` with the note "card #1217", each with its
host load. Other cards ran builds and VMs at the same time, and the
check of this card ran during round 1. No QEMU source was read (X1).

- **V3a. What was built.** A CPU of a machine ran each run of compiled
  code for at most `CHAIN_SLICE`, 4,096 instructions, and each slice of
  its vCPU loop (`SLICE` of `emulated.rs`) for 65,536. A line that rises,
  mail and a pause already kick the run (H10c), and the loop already left
  at the deadline of the timer (card C13), so the short runs served only
  the clock check and a lost kick. Now a run of compiled code gets half of
  the instructions that the measured speed of the CPU runs up to the
  deadline of its timer, at least 4,096 (the old slice, and every run
  before a speed is measured) and at most 65,536 (`chain_budget`); without
  a deadline it gets 65,536, which bounds only a lost kick. The speed is
  instructions per tick of the counter, measured at each clock read of the
  loop, a quarter of the way to each new measure (`learn_rate`). The loop
  reads the clock after each run of compiled code as before, and leaves at
  the deadline. `SLICE` is 1 << 20; a slice still ends at the deadline,
  after a write of a timer register and at a kick, and with the boot
  windows of C13b on it ends where the next window is due. `Cpu::run` gave
  the mailbox of the CPU its seat under a `Mutex` at every run; it now
  gives it only when the seat or the mailboxes changed.
  Sources read: `exec.rs` and `shootdown.rs` of this crate, `seat.rs` of
  `vmlab-hv-tcg-jit`, `emulated.rs` and `windows.rs` of `vmlab-hv-vmm`;
  no code of another JIT and no QEMU source.
- **V3b. The returns at the budget.** From the last JIT line of each vCPU
  of every kept run (boot and both workloads, 17 to 28e9 instructions a
  run): 348,000 to 372,000 returns at the budget per 1e9 instructions
  before, 21,600 to 25,900 after, at 1 and at 4 vCPUs. The runs entered
  per 1e9 instructions fall by about the same count. The kicked returns
  are unchanged: 45 to 88 per 1e9 at one vCPU, 3,559 to 4,157 at four.
- **V3c. The kicks and the timer at the seam.** Unit tests: a machine CPU
  in chained code with a budget of 300 million leaves its loop at the
  deadline of its timer, and has measured its speed; an IRQ line that
  another thread raises ends a chained run whose budget does not end; a
  post on new mailboxes kicks the seat of the CPU; at the vCPU seam
  (`emulated_tests.rs`), an SPI raised while the vCPU spins in compiled
  code with no timer armed is taken inside the slice of 1 << 20. The
  timer test of C13 had a deadline 20 us away, which passed before the
  run began in 1 of 30 runs on `next` at this load, so that the CPU had no
  deadline; it is 200 us away now and passed 30 of 30.
- **V3d. K3** on a Debian 13 boot at 2 vCPUs (`VMLAB_HV_JIT_CHECK=1`,
  `VMLAB_HV_JIT_CHECK_RUNS=1000`), the after build: agent ready after
  88.6 s at a load of 7.8 to 11.0, no difference: 60.5 and 50.8 million
  checked runs (443.5 and 373.8 million instructions) on vCPU 0 and 1 up
  to their last JIT lines, at 14.0e9 and 5.0e9 instructions.
- **V3e. One boot of the after side fell into emergency mode**: repeat 3
  of the 1-vCPU set of round 1, at a host load of 15 to 27, on systemd's
  90 s device timeout of `/boot/efi`, with the guest kernel at 112 s when
  AppArmor loaded. That set has no row; round 2 measured the pair again.
  None of the other 11 after boots (12 with that of K3) and none of the 12
  before boots did.
  It is the load symptom of J2a, J4e and J5d, and the after boots were
  faster at both vCPU counts.

The rows, the median of 3 (the samples in brackets), s, and the share of
QEMU's speed from the baseline in each row. Round 2 has the 1-vCPU pair,
rounds 1 and 3 the 4-vCPU pairs:

| Row | Before | After | After / before | After, % of QEMU |
|---|---|---|---|---|
| Boot to agent ready, 1 vCPU, round 2 | 56.19 (56.19, 60.29, 54.81) | 48.82 (94.76, 48.82, 48.51) | 1.15 | 66 % |
| `sha256`, 1 vCPU, round 2 | 2.20 (2.00, 2.20, 2.65) | 2.13 (1.83, 2.13, 2.20) | 1.03 | 96 % |
| `xz`, 1 vCPU, round 2 | 8.95 (9.08, 8.95, 8.92) | 8.45 (8.45, 8.59, 8.37) | 1.06 | 32 % |
| Boot MIPS, 1 vCPU, round 2 | 320.9 | 368.5 | 1.15 | |
| Load (1 min) at the start, round 2 | 5.5 | 9.4 | | |
| Boot to agent ready, 4 vCPUs, round 1 | 38.17 (73.45, 38.17, 37.63) | 34.72 (36.18, 34.72, 34.64) | 1.10 | 70 % |
| `sha256`, 4 vCPUs, round 1 | 1.97 (1.97, 2.06, 1.97) | 2.01 (2.01, 2.11, 1.91) | 0.98 | 104 % |
| `xz`, 4 vCPUs, round 1 | 8.79 (8.82, 8.73, 8.79) | 8.57 (8.65, 8.57, 8.51) | 1.03 | 30 % |
| Boot MIPS, 4 vCPUs, round 1 | 500.5 | 554.9 | 1.11 | |
| Load (1 min) at the start, round 1 | 15.7 | 11.4 | | |
| Boot to agent ready, 4 vCPUs, round 3 | 38.46 (41.61, 37.81, 38.46) | 36.22 (36.13, 36.76, 36.22) | 1.06 | 67 % |
| `sha256`, 4 vCPUs, round 3 | 2.02 (2.09, 2.02, 1.98) | 1.91 (1.84, 1.91, 1.96) | 1.06 | 109 % |
| `xz`, 4 vCPUs, round 3 | 8.93 (8.93, 9.34, 8.69) | 8.42 (8.29, 8.42, 8.48) | 1.06 | 31 % |
| Boot MIPS, 4 vCPUs, round 3 | 497.1 | 534.8 | 1.08 | |
| Load (1 min) at the start, round 3 | 4.0 | 8.6 | | |
| CoreMark mix, flat, 1 CPU, MIPS | 2,652 (2,550, 2,662, 2,652) | 2,753 (2,753, 2,756, 2,742) | 1.04 | |
| Scalar loop, flat, 1 CPU, MIPS | 9,057 (9,057, 9,073, 8,949) | 9,398 (9,451, 9,358, 9,398) | 1.04 | |

- **V3f. The verdict.** The proposal estimated `xz` 1.05 to 1.12 times
  and the boot 1.04 to 1.08 times. Measured: `xz` 1.03 to 1.06 times, the
  boot 1.06 to 1.15 times (the 1.15 of one vCPU with an after sample at a
  higher load beside it), `sha256` 0.98 to 1.06 times, inside its spread.
  The returns at the budget fall 16 times (V3b). The flat images run on a
  CPU without lines, whose budget the change does not touch: their 4 %
  is the host. The bench has no CoreMark row at four vCPUs: CoreMark runs
  only as a flat image on one CPU. No bar applies (Q4, the answer of
  2026-11-28); the rows are recorded against QEMU as above.

### P6, measured by card #1219

Helios, 2026-11-28, *measured*. QEMU 11.1.3 TCG with three CPU models
(`bench/run.py --qemu-cpu`): `max` (vmlab's argv, the baseline of every
row above), `cortex-a53` (an Armv8.0 CPU, the model whose ID registers
vmlab-hv presents, 3d), and `max,pauth=off` (`max` without pointer
authentication, to split the difference). Debian 13 template
13.20261001.0, AAVMF 2026.08+ds-2 (`guest/fetch-firmware.sh`), the pin of
card #1205 (whole cores, their SMT siblings reserved). The models ran in
turn: round 1 (commit `f052f7b4`) is the full suite in the order max, a53,
a53, max at each vCPU count; round 2 (`f9e3c2a5`) is the boot suite in the
order max, a53, max without PAuth, max without PAuth, a53, max, and the flat
images in turn at 10 repeats. Each VM run had 3 repeats. Round 1 ran at a
load average of 5 to 20 of 32 threads (14 to 20 in its first run), and
round 2 at 4 to 10. The
rows hold the load of each repeat (0.5 to 2.2 busy CPUs on the reserved
cores, 2.1 to 9.8 on the others). The rows are in `bench/history/aarch64.jsonl`
with the note "card #1219 P6". No QEMU source was read (X1). The guest's
view, from its kernel log: `max` gives the kernel PAN, LSE, BTI, address
and generic authentication (the IMP DEF algorithm) and 34 other "CPU
features" lines. `max,pauth=off` gives the same list without the two
authentication lines. `cortex-a53` gives CRC32, 32-bit EL0 and EL1, and
erratum 845719.

The medians of all repeats of both rounds, with the range. The vmlab-hv
column is the newest row of the same suite, not run beside these: N10c
"after" for the D2 suite, J14's row (`ebdbfd08`) for the flat images.
"Of QEMU" is QEMU's time over ours, or our MIPS over QEMU's.

| Row | vCPUs | Repeats a model | QEMU `max` | QEMU `cortex-a53` | QEMU `max,pauth=off` | `max` over `cortex-a53` | vmlab-hv | Of QEMU `max` | Of QEMU `cortex-a53` |
|---|---|---|---|---|---|---|---|---|---|
| Boot to agent ready, s | 1 | 12, 6 without PAuth | 28.29 (26.48 to 76.25) | 24.23 (21.67 to 56.29) | 23.64 (22.12 to 24.79) | 1.17 times | 68.25 | 41 % | 36 % |
| Boot to agent ready, s | 4 | 12, 6 without PAuth | 17.97 (17.41 to 23.11) | 16.22 (16.17 to 22.01) | 16.68 (16.16 to 37.96) | 1.11 times | 47.13 | 38 % | 34 % |
| `sha256_256M`, s | 1 | 6 | 2.14 (2.10 to 2.19) | 2.04 (2.00 to 2.45) | | 1.05 times | 3.15 | 68 % | 65 % |
| `sha256_256M`, s | 4 | 6 | 2.08 (2.05 to 2.14) | 2.05 (1.97 to 2.13) | | 1.02 times | 2.10 | 99 % | 97 % |
| `xz_9_32M`, s | 1 | 6 | 2.82 (2.78 to 2.87) | 2.73 (2.64 to 2.93) | | 1.03 times | 3.29 | 86 % | 83 % |
| `xz_9_32M`, s | 4 | 6 | 2.80 (2.73 to 2.86) | 2.76 (2.64 to 2.83) | | 1.02 times | 3.26 | 86 % | 84 % |
| CoreMark mix, flat, MIPS | 1 | 26, 20 without PAuth | 2,424.5 (2,299 to 2,552) | 2,584.5 (2,345 to 2,830) | 2,460.0 (2,346 to 2,598) | 1.07 times | 2,641.1 | 109 % | 102 % |
| Scalar loop, flat, MIPS | 1 | 26, 20 without PAuth | 3,031.5 (2,770 to 3,221) | 3,198.0 (2,948 to 3,379) | 3,013.0 (2,856 to 3,173) | 1.05 times | 9,096.2 | 300 % | 284 % |

- **P6a. The CPU model explains none of the gap.** The card assumed that
  `-cpu max` lets the guest choose faster code on QEMU. The measurement is
  the opposite: QEMU runs every row faster with `cortex-a53`. Compared like
  for like, the gap is larger: the boot at one vCPU is 44.0 s behind
  instead of 40.0 s (36 % of QEMU instead of 41 %), at four vCPUs 30.9 s
  instead of 29.2 s (34 % instead of 38 %). `sha256` and `xz` lose 1 to 3
  points, and CoreMark goes from 109 % to 102 %.
- **P6b. On the boot, the difference is pointer authentication.** Without
  PAuth, `max` boots in 23.64 s at one vCPU and 16.68 s at four, within 3 %
  of `cortex-a53`, with PAN, LSE, BTI and the rest of `max` still on. So
  the 4.1 s and 1.7 s go with PAuth. The basis of an explanation, not
  measured: they are the cost of the guest's `PAC*` and `AUT*`
  instructions in QEMU's emulation. Our ID registers offer no PAuth, so our
  guest does not run them.
- **P6c. The flat images run the same code on every model** (`-march=armv8-a`,
  no PAuth, no LSE), and QEMU is still 5 to 7 % faster with `cortex-a53`.
  `max,pauth=off` is as slow as `max` there. What in QEMU costs that time
  is not known (X1: no source read).
- **P6d. For V8 (PAN and LSE).** This measurement does not say what PAN and
  LSE would gain or cost on vmlab-hv. It says that on QEMU a guest with
  PAN, LSE and the rest of `max`, without PAuth, boots within 3 % of a
  `cortex-a53` guest. So the QEMU rows give no reason to expect a gain from
  offering them, and the decision needs a measurement on our side (N7 is
  the profile at four vCPUs).
- **P6e. A guest-side stall in some boots, on more than one model.** 4 of
  the 60 boots took 37.96 to 76.25 s (two `max`, one `cortex-a53`, one
  `max,pauth=off`). In those the guest's own clock advances 16.4 to 42.8 s
  between the flush of `systemd-journald` and the first AppArmor profile.
  In the other 56 boots those two lines are 1.3 to 7.2 s apart. So the
  guest waits there, and the medians above are not moved by it. Round 1's
  first `max` run at one vCPU had two such boots, at the highest load.
- **P6f. The baseline does not change.** The rows above against QEMU keep
  `max`. `bench-check` and `bench-report` keep each model apart, and a
  vmlab-hv row's `qemu_baseline` comes from `max` (or `cortex-a53` for the
  flat images, as before).

### P1 to P5, measured by card #1212

The costs that T3d named and did not draft, profiled after T3-D1 to T3-D4.
Helios, 2026-11-28, *measured*, `next` at `13ea856e` (T3-D1 to T3-D4, V3
and P6 merged); the tree of the card differs from it by the tools of
`measure/` only. A W1 build of `vmlab-hv` (line tables, frame pointers),
`VMLAB_HV_JIT_PERF_MAP=1`, Debian 13 (`--suite full --repeats 1`), the
reserved cores of #1205 (no `--cpus`). Two runs a vCPU count, one VM of
this card at a time: run 1 at a load average of 4.9 to 6.3 (4.5 and 5.0
busy CPUs beside the reserved ones), run 2 at 8.2 to 10.8 (5.7 and 4.8).
Other cards ran builds and VMs at the same time. The W1 build boots in
48.65 and 52.26 s at one vCPU (370 and 350 MIPS) and in 32.24 and 36.92 s
at four; `sha256_256M` took 3.21 and 3.24 s at one vCPU. The rows of these
runs are not in `bench/history/aarch64.jsonl`: the build is not the release
build. No QEMU source was read (X1 to X3), and no source outside this
repository.

**The method.** `measure/ipstack.c` samples every thread of the VM at
1000 Hz in windows of 5 s, from the launch to the end of the suite, with
the call chain over frame pointers and, new in this card, the first 8
words at the stack pointer and the time of each sample (`IPSTACK_WORDS`).
`measure/ipcost.py` cuts the window of a workload by the sample times, the
boot from the release of the CPUs to agent ready, `sha256_256M` the part
of its run that the second-resolution bench log puts inside it for certain
(2.21 and 2.24 s of 3.21 and 3.24 s). It classes the leaf of each sample of
the vCPU threads as `measure/ipclass.py` does, with two corrections that
this card made in `ipclass.py`:

- **P2a. The classes matched the generic arguments of a function.** A
  function of the JIT over `GuestBus`, such as `serve_jump`,
  `serve_terminal`, `effect` and `store_exclusive_locked`, has
  `vmlab_hv_vmm` in its name, and fell into "devices and the VMM". On run
  1 at one vCPU that was 5.6 % of the boot under the old classes, and 0.1 %
  is code of a device. `ipclass.py` now classes the name without its
  generic arguments, and puts the serving of T3-D2 under the thunk. The 8.9
  and 8.2 % of T3d are most likely the same error: T3d ran before T3-D2,
  and `effect`, `store_pair` and the exclusive paths over `GuestBus` were
  there.
- A leaf in libc is named by the function of libc's `.eh_frame` that holds
  it, and charged to its caller: the first stack word that returns into
  the binary or into compiled code (P3).

A share is of the samples of the vCPU threads in user space. Kernel time
(a vCPU thread asleep in `WFI`, a futex) is not sampled.

**The classes**, run 1 and run 2:

| Share of the vCPU samples | Boot, 1 vCPU | Boot, 4 vCPUs | `sha256`, 1 vCPU |
|---|---|---|---|
| Samples | 42,346 and 46,192 | 66,582 and 81,277 | 2,179 and 2,240 |
| Compiled code: the blocks | 30.5 and 29.9 % | 21.3 and 21.1 % | 21.8 and 20.7 % |
| The thunk, the pure calls and the serving of T3-D2 | 11.3 and 11.4 % | 8.5 and 8.6 % | 8.4 and 7.4 % |
| Entering and leaving compiled code in the Rust loop | 10.2 and 10.1 % | 17.7 and 18.3 % | 5.0 and 6.7 % |
| The block lookup and the checks of the loop | 10.2 and 10.7 % | 12.0 and 12.8 % | 4.0 and 5.4 % |
| P1: RAM behind a TLB hit (`GuestBus`) | 6.4 and 6.2 % | 5.8 and 5.2 % | 18.3 and 17.4 % |
| The softmmu | 4.9 and 5.1 % | 5.5 and 5.5 % | 5.4 and 6.0 % |
| Translation and compile | 5.4 and 5.1 % | 7.4 and 6.9 % | 2.7 and 2.4 % |
| P3: libc, every leaf | 4.9 and 4.9 % | 6.0 and 6.0 % | 3.3 and 2.4 % |
| Helpers: FP, vector, crypto | 2.5 and 2.3 % | 1.6 and 1.4 % | 18.3 and 20.2 % |
| System: exceptions, system registers, the GIC, the timer | 1.5 and 1.5 % | 1.2 and 1.1 % | 0.4 % |
| P2: devices and the VMM on the vCPU threads | 0.1 and 0.1 % | 0.1 and 0.1 % | 0.2 and 0.0 % |
| P2: all other threads, against the vCPU samples | 0.8 and 0.9 % | 0.4 and 0.4 % | 1.0 and 0.5 % |
| Other in the binary | 6.8 and 7.3 % | 8.9 and 8.7 % | 5.8 and 5.1 % |

- **P1a. RAM behind a TLB hit is mostly a reference count.** `GuestBus`
  clones its `Arc<Shared>` at every `write`, `load_reserved`,
  `store_conditional` and `compare_and_store` (`guest_bus.rs`, the first
  line of each) and drops it at the end: a locked increment and a locked
  decrement per access, on one counter that the `GuestBus` of every vCPU
  shares. The samples of those two instructions (the leaf in `sync.rs` of
  `Arc::clone` and `Arc::drop`, the line in `guest_bus.rs` around it) are
  4.4 and 4.4 % of the boot at one vCPU, 3.7 and 3.1 % at four, and 16.4
  and 15.7 % of `sha256`. The basis of an explanation, not measured apart:
  a locked instruction waits for the store buffer, so the drop also holds
  the cost of the stores of the copy before it, and at four vCPUs the
  counter's cache line moves between the cores. The bounds, the region
  lookup and the copy are the rest: 2.0 and 1.8 % at one vCPU, 1.0 % at
  four.
- **P1b. The mutex at four vCPUs** is the transaction lock of
  `load_reserved` (`guest_bus.rs`, the `serialize` lock of its second
  line): 1.1 and 0.9 % of the boot, `RawMutex::lock_slow` 0.8 % of it. At
  one vCPU none.
- **P2b. Devices and the VMM are 1 % of a boot.** 0.1 % on the vCPU
  threads, and the other threads (`machine-events`, `diagnostic-check`,
  `disk0-queues`, `control-serve`, `virtio-console`) 0.4 to 0.9 % beside
  them. The 9 % of T3d was most likely P2a.
- **P3a. The libc leaves with no frame below them are malloc and free, not
  memmove and memset.** At one vCPU (run 1; run 2 within 0.1): `_int_free`
  1.7 %, 1.6 of it under `Jit::unlink_all`; `_int_malloc` 1.3 %, whose
  caller is not in the first 8 stack words; the slow path of `malloc` 0.8 %,
  0.5 of it under `RawVec::finish_grow` of the translation; memmove 0.7 %,
  under `Cpu::run` and the loop; memset 0.1 %. At four vCPUs `_int_free`
  2.0 and 2.2 % (1.9 under `unlink_all`), memmove 1.2 %, `_int_malloc` 1.1
  %, the slow path 1.0 %. glibc exports none of these names: memmove and
  memset are the functions that glibc selects for this CPU, which
  `measure/libcsyms.c` finds with `dlsym`; `_int_free` is the function
  that only `free` and `realloc` call, `_int_malloc` the one with the
  10,000-turn limit of the unsorted bin (`0x2710`), and the slow path the
  one that `malloc` and `free` call and that calls `_int_malloc`, read in
  the disassembly of this host's libc (glibc 2.44, build id `141aba5f`).
  C13b's 8.4 % was measured before J11 and T3-D3 cut the compiles.
- **P4a. `sha256` at one vCPU** is three costs of about a fifth each. The
  SHA-256 helpers, 26.3 % with their callers (`sha256_rounds` 18.3 %,
  called from `in_registers`, which compiled code calls directly, J13).
  8-byte stores that leave compiled code for the general path: 21.4 % of
  the samples are under `store` called by `effect` from the thunk, 16.3 %
  under `Side::store`, `write_at` and `GuestBus::write`, and 15.6 % of
  that is the leaf of P1a. And compiled code, 21.8 % (two blocks of the
  loop of `sha256sum` 11.6 %). The rest is the loop and the round trips
  (about 15 %), the softmmu (5.4 %), libc and translation (5 %). The basis
  of an explanation, not measured: the stores are the kernel's
  `copy_to_user`, which writes the file into the buffer of `sha256sum`
  with unprivileged 8-byte stores (`STTR`); 256 MiB is 33.6 million of
  them, about 15 ns each at 16 % of 3.2 s. The shortcut of `store` fills
  the fast TLB for a privileged store only, and most of these stores (16.3
  of the 21.4 %) miss both shortcuts of `store` as well.
- **P5a. Exclusives and spins at four vCPUs are small now.** With their
  callers, `load_reserved` is 2.6 and 2.2 % of the boot and
  `store_exclusive` 1.8 and 1.5 % (`compare_and_store` 0.6 and 0.5 % of
  it). At one vCPU they are 1.2 and 1.1 % and 1.5 and 1.4 %. P1b is
  inside them. The waits of J7c, J7d and T3-D4 (`Side::take_mail`,
  `Side::broadcast`, `Shootdown::take`) are 1.5 and 1.6 %. The JIT lines
  at the end of the suite count 7.5 to 9.9 million exclusive loads and 3.8
  to 5.7 million exclusive stores a vCPU, against 18 to 21 million of each
  at one vCPU: about 15 million loads over the four vCPUs that a store
  does not follow, the spins of J7g, under 0.1 % of the instructions. Each
  vCPU waited 98 to 186 ms for the others in the whole run, against 2.6 to
  8.2 s of J7g, and the broadcasts of a page waited 78 to 81 ms a vCPU in
  run 1.
- **P5b. Not drafted, for the lead:** entering and leaving compiled code
  is 17.7 and 18.3 % of the boot at four vCPUs against 10.1 and 10.2 % at
  one, the leaf at the return from compiled code in `execute`
  (`exec.rs`, after `counts.exit`) 7.6 % of it. It is none of P1 to P5.

**Draft cards**, for the lead to file. The estimates are
*est.*, from the shares above.

| Draft | Title | What | Measured share | Estimate |
|---|---|---|---|---|
| P1-D | aarch64 3e: guest memory accesses without a reference count | `GuestBus` borrows its shared state in `write`, `load_reserved`, `store_conditional` and `compare_and_store` and in any other per-access path, where it clones the `Arc` today, so that an access has no locked instruction and the vCPUs share no counter. The stress tests of J7 and C3, K2, K6, the boot rows at 1 and 4 vCPUs, the `sha256` rows, and the profile of this section again. | 4.4 % of a boot at one vCPU, 3.1 to 3.7 % at four, 15.7 to 16.4 % of `sha256` (P1a). | A boot 1.02 to 1.05 times. `sha256` 1.05 to 1.2 times: the leaf also holds the drain of the stores before it, so the gain is between the two locked instructions alone and the whole share. |
| P2-D | none | No card: devices and the VMM are 1 % of a boot (P2b). The error in the classes is fixed by this card (P2a). | 0.5 to 1.0 % | none |
| P3-D | aarch64 3e: no heap calls in unlinking and in the rest of the translation | Count the heap calls of a boot by caller (J11's test for the translation), then: `Jit::unlink_all` keeps the vectors of the incoming sites and empties them, and the vectors that the translation still grows (`finish_grow`) are kept by the CPU, as J11 did for the lifter. K2, K3 on a Debian boot, the boot rows. | libc 4.9 % of a boot at one vCPU and 6.0 % at four, of which malloc and free 4.1 and 4.5 % (P3a). | A boot 1.02 to 1.04 times. |
| P4-D1 | aarch64 3e: unprivileged stores and loads without the general path | First count the stores of a `sha256` run that reach `Side::store`, by the condition of `store` that sent them there (no `hit_host`, an exclusive mark, `maybe_code`, an unprivileged access). Then serve the cause in compiled code or in the shortcut of `store`, for example a fast TLB for `STTR` and `LDTR` with the user's rights. K1 for the load and store group with `LDTR` and `STTR`, K2, K3, the `sha256` rows at 1 and 4 vCPUs. | 21.4 % of `sha256` under the thunk's `store`, 16.3 % in the general path (P4a), which holds most of P1-D's share in `sha256`. | `sha256` 1.1 to 1.25 times, with P1-D: at most 1.27 times, the whole 21.4 %. A boot: not measured (the kernel copies to user space in a boot too). |
| P4-D2 | aarch64 3e: the SHA-256 instructions on the host's SHA extension | `SHA256H`, `SHA256H2`, `SHA256SU0` and `SHA256SU1` as helpers over the x86 SHA instructions (`sha256rnds2`, `sha256msg1`, `sha256msg2`) where the host CPU has them, the helpers of J13 otherwise. K1 for the crypto group with the JIT on, on both helpers, and the `sha256` rows. | 26.3 % of `sha256` at one vCPU in the helpers and their callers (P4a). | `sha256` 1.15 to 1.25 times, if the helpers cost a quarter to a half of today. |
| P5-D | aarch64 3e: exclusive loads without the transaction lock | `load_reserved` takes the transaction lock only where the store that it pairs with needs it, the generation read of `reservation_generation` without the lock otherwise, keeping the guarantees of C3 and J7. The stress tests of J7 and C3, kvm-unit-tests at 4 vCPUs, the boot rows at 4 vCPUs. | 0.9 to 1.1 % of a boot at four vCPUs in the lock; the exclusives 3.7 to 4.4 % and the waits 1.5 to 1.6 % (P1b, P5a). | A boot at four vCPUs 1.01 to 1.02 times. None at one vCPU. The lowest of these drafts. |

- **The order.** For `sha256`, P4-D1 and P1-D share most of a
  fifth, and P4-D2 another fifth: together they put it at about 80 to 100 %
  of QEMU (*est.*, from 65 to 68 % today, T3b and P6). For the boot, P1-D and P3-D
  are 2 to 5 % each, and the larger costs stay those of T3d2 and P5b: the
  round trips and the loop.

### E1213, measured by card #1213: emitter quality

Helios, 2026-11-28, *measured*, the release build, the full suite
(`--suite full`, Debian 13: boot, `sha256`, `xz`) and the flat images,
with the reserved-core pin of card #1205 (no `--cpus`). Before is
`8db638ea` (`next`). After is `5c302745`, whose code is that of the card.
Each side in a clone of its own with its own target directory, the full
suite run from the after tree with `--hv-bin` of each side in turn, one
VM at a time, three rounds of one run a side at each vCPU count. The rows
are in `bench/history/aarch64.jsonl` with the note "card #1213", each
with its host load. Other cards ran builds and VMs at the same time. No
QEMU source was read (X1). Sources read: this document, `bench/README.md`,
the code of `vmlab-hv-tcg-jit` and of `exec.rs` and `state.rs` of
`vmlab-hv-tcg-aarch64`, and volume 2 of the Intel manual for `lea` and
its SIB byte; no code of Cranelift or of another JIT.

- **E1213a. What was built** (`emit.rs`; Cranelift is not used, as Q1
  and B1 say).
  - *Results in their registers.* An operation of one word computed its
    result in RAX and moved it to the register that the allocator gave
    its word. It now computes it in that register: the register of its
    first operand where nothing reads that operand later (of its second,
    for a commutative operation, where only that one is free), else a new
    one with a copy of the operand. A comparison writes AL and keeps RAX.
    A load of one word loads straight into the register of its result.
  - *Folded addresses.* An `Add` of 64 bits whose result only the address
    of one inline load or store reads, not its leave, and whose operands
    no operation between them writes, is not emitted. The access computes
    its address with one `lea`: a base and a displacement of 32 bits, or a
    base and an index through a SIB byte (`Asm::lea`, `Asm::lea_index`,
    tested against `llvm-mc`). A stub that the thunk follows (a miss, a
    store into a watched page, a logged access) puts the address into the
    word of the frame first. The check of the last byte of the page is a
    `lea` too, in place of a `mov` and an `add`.
  - *Dead stores to guest registers.* Each output of one word wrote 0 to
    the high half of its 16-byte slot at every exit. A new field
    `Shape::narrow` names the slots that hold one word, whose high half
    is 0 in every state (aarch64: every slot but V0 to V31,
    `state::slot::NARROW`); an output of one word to one of them makes no
    store to the high half. A snapshot whose narrow slot has a high half is
    refused at restore, so the invariant holds for a loaded state too.
  - *Side exits from registers* (J14). The stub of a side exit put every
    output word into the frame and copied it to the state through RAX. It
    now writes each one straight from its register, its constant or its
    slot, as the end of the block does, and only an input that an output
    would write over goes through the frame (`write_state`).
  - Not built: R14 stays the frame, the statistics counters of the block
    head (`accesses`, `chained`, `hits`) stay, and the budget stays in the
    context. The counters are read by the JIT lines and by tests of
    `chain.rs` and `emulated_tests.rs`, and the budget in a register needs
    the kick proof of J7a again; each is a card of its own.
- **E1213b. Code size and compile time**, from the last JIT line of every
  vCPU of the twelve suite runs: 909 to 942 bytes of code per compiled
  block before, 741 to 774 after (18 % less). The compile time per block
  (the compile time of the JIT lines over the blocks compiled) was 2,884
  to 3,147 ns before (median 2,950) and 3,076 to 3,321 ns after (median
  3,180): the pass of `folds` and the register choice add about 8 %.
  Cranelift took 24 to 160 us a block (B1, B3).
- **E1213c. Proofs.** K2: the random blocks of `tests.rs`, with loads and
  stores whose address an `Add` computes in every form (a base and a
  displacement in either order, small, large and past 32 bits, a base and
  an index, the sum or the base read by the leave), hit, miss, logged and
  watched, against the interpreter (`access_rounds`); one defect that it
  found on the way, a `Concat` of a word with itself computed in the
  register that it read later, is fixed. A unit test for the narrow slots.
  K3 on a Debian 13 boot at 1 vCPU (`VMLAB_HV_JIT_CHECK=1`,
  `VMLAB_HV_JIT_CHECK_RUNS=1000`, the after build): agent ready after
  62.3 s at a load of 6.9, no difference, 38.8 million blocks (283.9
  million instructions) checked of 18.0e9 instructions. K1 with
  `VMLAB_HV_JIT=1`, 100,000 per class, seed 1, no difference: `c1`
  1,439,552 instructions, `loadstore` 5,227,939, `c8` (the MMU on)
  4,403,165, `branch` 668,709.
- **E1213d. The verdict.** The card estimated the boot at most 1.1 times,
  the lead 1.02 to 1.04 times for the boot and 1.05 to 1.10 times for
  CoreMark. Measured: the flat CoreMark mix 1.10 times and the scalar loop
  1.21 times, `xz` 1.15 times at one vCPU and 1.07 at four, the boot 1.00
  times at one vCPU and 1.02 at four (boot MIPS 1.00 and 1.03), `sha256`
  inside its spread (one sample of each side at 3.3 s). The boot gains
  least because compiled code is a minority of it. No bar applies (Q4).

The rows, the median of 3 (the samples in brackets, in round order), s,
and the share of QEMU's speed from the baseline in each row:

| Row | Before | After | After / before | After, % of QEMU |
|---|---|---|---|---|
| Boot to agent ready, 1 vCPU | 44.31 (44.31, 44.24, 50.21) | 44.33 (40.35, 44.33, 54.63) | 1.00 | 94 % |
| `sha256`, 1 vCPU | 2.10 (2.10, 1.79, 3.30) | 2.32 (2.21, 3.29, 2.32) | 0.91 | 91 % |
| `xz`, 1 vCPU | 2.52 (2.52, 2.43, 2.76) | 2.20 (2.18, 2.84, 2.20) | 1.15 | 131 % |
| Boot MIPS, 1 vCPU | 407.3 (409.2, 407.3, 358.0) | 408.7 (450.4, 408.7, 329.0) | 1.00 | |
| Load (1 min) at the starts, 1 vCPU | 5.2, 5.6, 10.1 | 5.0, 5.0, 8.0 | | |
| Boot to agent ready, 4 vCPUs | 32.94 (32.94, 32.30, 36.28) | 32.22 (32.18, 46.92, 32.22) | 1.02 | 63 % |
| `sha256`, 4 vCPUs | 1.79 (1.79, 1.79, 2.06) | 1.77 (1.74, 6.51, 1.77) | 1.01 | 119 % |
| `xz`, 4 vCPUs | 2.59 (2.67, 2.52, 2.59) | 2.42 (2.15, 5.04, 2.42) | 1.07 | 116 % |
| Boot MIPS, 4 vCPUs | 579.9 (579.9, 598.1, 533.4) | 599.6 (599.6, 414.7, 605.5) | 1.03 | |
| Load (1 min) at the starts, 4 vCPUs | 6.2, 10.5, 7.9 | 5.7, 8.3, 8.0 | | |
| CoreMark mix, flat, 1 CPU, MIPS | 2,763 (2,758, 2,766, 2,763) | 3,046 (2,927, 3,046, 3,067) | 1.10 | |
| Scalar loop, flat, 1 CPU, MIPS | 9,544 (9,602, 9,544, 9,511) | 11,566 (11,471, 11,566, 11,682) | 1.21 | |

The QEMU baselines are those of the history (card #1208): boot 41.6 and
20.18 s, `sha256` 2.12 and 2.11 s, `xz` 2.89 and 2.81 s.


### V6, measured by card #1218

Proposal V6 of the review (thread 1, posts 28 and 33): keep the fast TLB
across a context switch, tagged by ASID or split by `TTBR0` and `TTBR1`
(N11 of J12e). Helios, 2026-11-28, *measured*, the release build, the full
suite (`--suite full`, Debian 13) and the flat rows, with the pin of card
#1205. Before is `next` at `c89d95f1`. After is `e8cc0281`. Each side ran
in a clone of its own, one VM at a time, the sides in turn. The rows are in
`bench/history/aarch64.jsonl` with the note "card #1218 V6", each repeat
with its host load. The flat rows of each run are marked dirty: the rows
of the VM were written into the same checkout first. Other cards ran builds
and VMs at the same time. No QEMU source was read (X1).

- **V6a. The global entries only: little.** A first build (`c63f069a`)
  kept the entries of global mappings across a new ASID and dropped the
  others. In two rounds against `next` at one vCPU, the flushes of the
  fast TLB in a run fell from 3.55 million to 5,800, its misses did not
  fall beyond the noise (269.7 and 305.8 million, 1.32 and 1.48 % of the
  inlined accesses, against 280.5 and 275.0 million, 1.36 and 1.34 %), and
  the time of the flushes rose from 251 to 254 ms to 585 to 594 ms: once the
  kept places pass `TRACKED`, every drop sweeps the four tables. The guest
  kernel has few global entries. It maps itself non-global, as Linux does
  under KPTI, which it turns on for a CPU that does not report CSV3
  (`ID_AA64PFR0_EL1` resets to `0x11` here). That is an inference from the
  counts, not read in the guest log. Under KPTI the kernel's entries carry
  an ASID of their own, and each entry and exit of the kernel changes the
  ASID. The rows of V6a are in the history with the note "card #1218 V6a".
- **V6b. What was built.** The fast TLB keeps `SETS` = 4 sets of its four
  tables (`tlb::FastTlb::switch`), one for each of the last four ASIDs, 32
  KiB each, and compiled code reads the set of the ASID of now. A new ASID
  takes the set that the ASID kept, or the set used longest ago with only
  its global entries. `Mmu::sync` switches the set at a new ASID, and
  flushes nothing. Only an `MSR` changes the ASID, and an `MSR` of a
  system register ends its block (`Trap::Msr`): the thunk's next block
  (`serve_next`, card T3-D2) and every run read the tables again, so no
  inlined access runs between a switch and the new tables. 4 was not
  measured against 2 or 8: KPTI gives a process two ASIDs, one for its
  kernel half, so 4 keeps two processes.
- **V6c. TLBI semantics.** `TLBI VMALLE1` and every change of `TCR`,
  `SCTLR`, `MAIR` or the PA size drop every set. A TLBI by address drops
  its place in every set, without the ASID: more than must go, as before.
  `TLBI ASIDE1` drops the entries of that ASID that are not global, in the
  set that holds them, also while another ASID runs; before, it dropped
  everything. A new table base under the same ASID drops the entries of
  that ASID that are not global, which is more than the TLB drops. A set
  holds only the global entries and those of its ASID, and every
  invalidation reaches every set, so a kept set holds no entry that the
  architectural TLB dropped.
- **V6d. The counts.** The fast TLB counts the switches to a kept set and
  to a taken one (`kept`, `taken`) and the drops of the entries that are
  not global (`local_drops`). They are not in the JIT line of the debug
  log, whose format `bench/lib.py` reads.
- **V6e. The proof.**

| Proof | Result |
|---|---|
| Unit tests of the sets (`a_switch_keeps_the_set_of_each_space_used_last`, `a_drop_of_a_space_keeps_its_global_entries_only`) and of the ASIDs in the MMU (`the_fast_tlb_keeps_the_entries_of_each_asid_used_last`) | Pass. A switch back finds the entries, every invalidation reaches the sets of other ASIDs, a TLBI by ASID drops only what it names, eight bits of it unless `TCR.AS`. |
| Compiled code, two processes that map one address to two pages (`compiled_code_reads_the_entries_of_its_asid_and_keeps_those_of_the_last`) | Each load after an `MSR` of `TTBR0_EL1` reads the page of its ASID, the load after the switch back hits the set that ASID 1 kept (2 misses in the first run, none in the second). The cases of `every_flush_of_the_tlb_empties_the_fast_tlb` for a TLBI by ASID now name the ASID: another ASID keeps the entry. |
| K3 on a Debian 13 boot at 2 vCPUs (`VMLAB_HV_JIT_CHECK=1`, `VMLAB_HV_JIT_CHECK_RUNS=1000`) | Agent ready after 46.3 s at a load of 4.3, no difference: 53.4 million checked runs (388.0 million instructions) over both vCPUs up to their last JIT lines, at 12.0e9 and 5.0e9 instructions. |

The rows, the median of 3, in the order they ran (after, before, before,
after). s, but MIPS for the boot MIPS. The flat CoreMark mix is in s too
(lower is better), one vCPU:

| Row | After 3 | Before 3 | Before 4 | After 4 | QEMU |
|---|---|---|---|---|---|
| Boot to agent ready, 1 vCPU | 36.34 | 41.07 | 37.72 | 38.05 | 28.32 |
| Boot to agent ready, 4 vCPUs | 28.78 | 40.53 | 29.33 | 26.50 | 17.51 |
| Boot MIPS, 1 vCPU | 500.4 | 438.1 | 476.6 | 471.8 | |
| Boot MIPS, 4 vCPUs | 667.9 | 475.7 | 654.6 | 725.1 | |
| `sha256`, 1 vCPU | 2.08 | 1.83 | 2.16 | 2.12 | 2.12 |
| `sha256`, 4 vCPUs | 1.71 | 1.81 | 1.78 | 1.67 | 2.12 |
| `xz`, 1 vCPU | 2.28 | 2.26 | 2.23 | 2.25 | 2.79 |
| `xz`, 4 vCPUs | 2.24 | 2.26 | 2.35 | 2.23 | 2.80 |
| CoreMark, flat, 1 vCPU | 0.0814 | 0.0835 | 0.0830 | 0.0802 | 0.0973 |
| Fast TLB misses, 1 vCPU, of the inlined accesses | 0.90 % | 1.33 % | 1.34 % | 0.89 % | |
| Fast TLB misses, 4 vCPUs | 0.73 % | 1.15 % | 1.20 % | 0.92 % | |
| Load (1 min) at the starts, 1 vCPU | 5.3 to 7.6 | 5.8 to 6.4 | 7.7 to 10.8 | 5.7 to 7.3 | |
| Load (1 min) at the starts, 4 vCPUs | 5.6 to 7.2 | 6.4 to 12.8 | 6.5 to 6.7 | 4.6 to 4.8 | |
| Busy CPUs on the reserved cores, 4 vCPUs | 1.94 to 2.08 | 2.33 to 2.98 | 2.76 to 2.99 | 1.84 to 1.94 | |

The misses are those of the last JIT report of each run: at one vCPU 183.2
and 181.7 million against 272.6 and 273.9 million in 78.0e9 instructions,
with 297 flushes against 3.5 million, and 170 to 180 ms of flushes and
drops against 241 ms.

- **V6f. The verdict.** The change removes a third of the misses of the
  fast TLB at one vCPU, and a quarter to a third at four: about half of the
  misses that J12b found on entries emptied by a flush. The boot rows move
  by less than the noise of the host at one vCPU (0.88 in the third pair,
  1.01 in the fourth) and by 0.90 at four vCPUs in the fourth pair, the
  pair at the closest load (before 3 at four vCPUs had a repeat of 57.7
  s). That is the gain that N11 estimated, a few per cent at most.
  `sha256`, `xz` and CoreMark do not change beyond the noise: a workload
  inside one process changes its ASID only at the kernel's entries and
  exits, and the flat images run with the MMU off. Of QEMU, from the after
  rows: the boot at 74 to 78 % at one vCPU and 61 to 66 % at four. Q4 has
  its answer (no strict bar), so these are recorded, not gated.

### P1-D, measured by card #1220: guest memory accesses without a reference count

Helios, 2026-11-28, *measured*, the release build of `vmlab-hv`, the full
suite (`--suite full`, Debian 13 template 13.20261001.0: boot, `sha256`,
`xz`), 3 repeats a run, the pin of card #1205, the firmware of card #1217.
Before is `bbfcffda` (`next`). After is `94a64d28`, whose code is that of
the card. Three rounds, each a run of each side at 1 and at 4 vCPUs: the
order before, after in rounds 1 and 2, after, before in round 3. The rows
are in `bench/history/aarch64.jsonl` with the note "card #1220 P5", each
with its host load. Other cards ran builds and VMs at the same time: a load
average of 6.1 to 15.0 at the starts, 0.6 to 3.9 busy CPUs on the reserved
cores and 4.0 to 10.6 on the others; 3 of the 12 runs chose their cores
`loaded`. No QEMU source was read (X1).

- **P1-Da. What was built.** `Shared` serves the per-access paths itself
  (`ram`, `is_rom`, `touches_ram`, `read`, `write`,
  `reservation_generation`, `device_read`, `device_write`). `GuestBus::split`
  borrows `&Shared` beside a `Tally`, the mutable borrows of its own counts
  (`own`, `ended`, `device`), so `write`, `write_device`, `load_reserved`,
  `store_conditional`, `watch_code` and `compare_and_store` take no
  reference on the `Arc` and drop none. `transaction_lock` still clones the
  inner `Arc` of the lock: it is the return type of the `Memory` trait, and
  only the exclusive paths call it. Sources read: `guest_bus.rs` and the
  callers of `Memory` in `exec.rs` and in `vmlab-hv-tcg`.
- **P1-Db. Tests.** No behaviour changed and no test was added. The
  existing tests, those of `guest_bus.rs` and `emulated_tests.rs` among
  them, pass in `just ci::check` (5,272 passed, 0 failed).
- **P1-Dc. The verdict.** The card estimated 1 to 3 % at four vCPUs, and
  P1a a boot 1.02 to 1.05 times and `sha256` 1.05 to 1.2 times. Measured,
  the median of the 9 samples of each side: the boot 0.96 times at one vCPU
  and 0.98 times at four, `sha256` 1.08 and 1.01 times, `xz` 1.04 and 1.01
  times. Each difference is smaller than the spread of the runs of one side
  at this load (boot samples 36 to 72 s at one vCPU and 28 to 43 s at four,
  in both sides), so this host at this load shows no gain and no loss. The
  profile of P1 was not taken again. No bar applies (Q4).

The rows, the median of 3 (the samples in brackets), s, and the load
average (1 min) at the start of the run:

| Row | Round | Before | After | Load before, after |
|---|---|---|---|---|
| Boot to agent ready, 1 vCPU | 1 | 50.95 (56.40, 37.19, 50.95) | 40.34 (72.21, 36.29, 40.34) | 10.8, 13.7 |
| Boot to agent ready, 1 vCPU | 2 | 38.47 (40.18, 38.26, 38.47) | 42.07 (42.07, 42.94, 41.73) | 6.9, 6.1 |
| Boot to agent ready, 1 vCPU | 3 | 40.63 (40.76, 40.63, 39.12) | 40.24 (40.24, 42.45, 37.76) | 9.3, 15.0 |
| `sha256`, 1 vCPU, rounds 1 to 3 | | 2.16, 2.15, 2.30 | 2.25, 2.00, 1.96 | |
| `xz`, 1 vCPU, rounds 1 to 3 | | 2.39, 2.22, 2.36 | 2.30, 2.24, 2.23 | |
| Boot MIPS, 1 vCPU, rounds 1 to 3 | | 353.5, 466.2, 441.6 | 453.1, 427.1, 453.3 | |
| Boot to agent ready, 4 vCPUs | 1 | 29.17 (28.87, 29.17, 30.53) | 28.42 (29.55, 28.42, 28.27) | 10.0, 9.6 |
| Boot to agent ready, 4 vCPUs | 2 | 29.21 (29.05, 29.21, 42.63) | 40.14 (40.14, 28.57, 40.37) | 7.0, 11.7 |
| Boot to agent ready, 4 vCPUs | 3 | 29.54 (29.54, 28.26, 29.57) | 32.22 (32.22, 41.21, 29.76) | 9.9, 11.1 |
| `sha256`, 4 vCPUs, rounds 1 to 3 | | 1.82, 1.81, 1.79 | 1.79, 1.85, 1.83 | |
| `xz`, 4 vCPUs, rounds 1 to 3 | | 2.32, 2.31, 2.31 | 2.30, 2.28, 2.27 | |
| Boot MIPS, 4 vCPUs, rounds 1 to 3 | | 662.7, 664.8, 654.5 | 678.4, 500.5, 621.5 | |

### Exclusives without the lock, measured by card #1232

Operator decision, 2026-11-28 (thread 1, post 66, option O1): the exclusive
loads and stores of a machine take no lock of the machine, and the ABA case
is accepted. Helios, 2026-11-28, *measured*. Before is `e4bf61c5` (`next`),
after is `008597aa`, whose code is that of the card. One worktree and one
target directory a side, release builds, Debian 13 `--suite boot`, the
reserved-core pin of card #1205 (no `--cpus`), the sides in turn, one VM at
a time, eight rounds of one boot a side at each vCPU count. Other cards ran
builds and VMs at the same time: the load average at the start of a boot
was 7.2 to 23.7, and other work kept 3.6 to 13.1 CPUs busy
(`other_busy_cpus`). The rows are in `bench/history/aarch64.jsonl` with the
note "card #1232", each with its host load. Sources read: this document,
3d DESIGN.md U1 and U3, `VERIFICATION.md` of `vmlab-hv-tcg-aarch64`, the code
of `exec.rs`, `memory.rs` of `vmlab-hv-tcg` and `guest_bus.rs` of
`vmlab-hv-vmm`. No QEMU source was read (X1 to X3).

- **X1232a. What changed.** Before, an exclusive load (`load_reserved`), an
  exclusive store, and every store of a CPU while it held a mark took the
  transaction lock of the machine (a `ReentrantMutex` that every stamped
  write of a machine with more than one CPU also takes). An exclusive store
  read the memory under the lock, compared it with the value of the load,
  checked the write generation of the granules of the load, and then made a
  compare and exchange of the host. Now none of the three takes the lock.
  The load reads the generation and then the bytes: a stamped write moves
  its stamp after its bytes, so a write that the read may have seen fails
  the store. The store checks the generation and makes one compare and
  exchange of the host (`lock cmpxchg`, `cmpxchg16b` for a pair) against
  the value of the load, at the size of the store. `compare_and_store`
  takes the lock itself only where the host has no exchange for the access
  (a ROM, the bus, a host without `cmpxchg16b`), where every write takes it
  too. The monitor is kept as before: an exception keeps the mark, an
  exception return and `CLREX` end it, a context switch of the guest is an
  exception and its return.
- **X1232b. The accepted difference (ABA).** The check of the generation
  and the exchange are two steps. A write of another CPU that leaves the
  reserved bytes as they were makes the store succeed: a straight write
  (card S3) at any time after the load, as before, and now also a stamped
  write (a device, or a write into a page of translated code) that lands
  between the check and the exchange. The architecture fails an exclusive
  store after any write of another observer to the reserved granule; vmlab-hv
  does not when the value changed and changed back. QEMU's exclusive store,
  a compare and exchange, behaves the same way as seen from the guest. A
  lock-free algorithm that relies on the
  monitor to see an A-B-A of a pointer (a guest that uses `LDXR`/`STXR` for
  a lock-free stack without a counter) can therefore lose an update. Linux
  uses the exclusives for counters, spin locks and `cmpxchg`, where the
  value decides and ABA is harmless. This is a known difference, the same
  as U3 of 3d ("exact failure of exclusive accesses").
- **X1232c. One vCPU.** With one CPU, `GuestBus` has no transaction lock
  (`serialize` is false), so before the card no lock was taken there
  either. The estimate of 2 to 3 % at one vCPU had no lock to remove; what
  changed at one vCPU is one read of the memory less in each exclusive
  store.
- **X1232d. Tests.** `four_cpus_count_under_a_spinlock_and_with_exclusives_and_lose_nothing`
  (the stress test of card C3 at four CPUs, the old one at two still runs)
  and `four_cpus_count_with_exclusive_words_and_pairs_to_the_exact_count`
  (four CPUs count 200,000 times each with `LDAXR`/`STLXR` on a 64-bit word
  and with `LDXP`/`STXP` on a pair) give the exact counts on the
  interpreter and with the JIT and chaining. The three multi-CPU tests
  passed 50 of 50 runs in a loop on helios.
- **X1232e. The replay check (J2).** K3 on a Debian 13 boot at two vCPUs
  on the after build (`VMLAB_HV_JIT_CHECK=1`, `VMLAB_HV_JIT_CHECK_RUNS=1000`,
  `--timeout-scale 4`): agent ready after 54.1 s, no difference. vCPU 0
  checked 28.9 million blocks (209.1 million instructions), vCPU 1 28.0
  million blocks (206.1 million instructions).

**X1232f. The boot rows**, seconds to agent ready, each round before then
after, and the median over the eight rounds:

| vCPUs | Side | Rounds 1 to 8 | Median | Fastest | Boot MIPS, median |
|---|---|---|---|---|---|
| 1 | before | 44.5, 37.8, 45.6, 44.5, 89.6, 51.1, 36.7, 34.6 | 44.5 | 34.6 | 409.5 |
| 1 | after | 40.2, 42.3, 50.3, 36.3, 104.4, 58.6, 36.2, 42.5 | 42.4 | 36.2 | 425.2 |
| 4 | before | 28.6, 37.1, 54.2, 30.6, 84.7, 40.9, 30.9, 44.6 | 39.0 | 28.6 | 507.1 |
| 4 | after | 29.1, 36.3, 31.1, 34.4, 33.5, 30.9, 32.3, 65.3 | 32.9 | 29.1 | 601.9 |

- **X1232g. Verdict.** The medians are 1.05 times at one vCPU and 1.18
  times at four, but the after side was faster in only 3 of the 8 pairs at
  one vCPU and 4 of 8 at four, and the fastest boot of each side is within
  2 s of the other. The spread of the host (28.6 to 84.7 s for the same
  build) is larger than the 3 to 6 % that the card estimated, so these rows
  neither confirm nor refute it. The 1.05 at one vCPU is noise, as X1232c
  explains. The share of the lock (0.9 to 1.1 % of a boot at four vCPUs,
  P5a) is gone by construction.
- **X1232h. The exclusives at four vCPUs**, summed over the vCPUs, median
  of the eight boots: exclusive stores 2.98 million before and 2.94 million
  after, exclusive loads 6.04 million before and 9.91 million after. The
  extra loads are the spins of a waiter (`LDAXR` until a lock is free, J7g),
  which now spins without taking the lock and so runs more of them in the
  same wait.

### F6, measured by card #1284: entering and leaving compiled code

F6 of card #1212 (P5b above): entering and leaving compiled code was 17.7
and 18.3 % of a boot at four vCPUs against 10.1 and 10.2 % at one. Helios,
2026-11-29, *measured*. Before is `7210445f`, `next` at `9dcf46d5` with only
the counters of F6a added. After is `c0918da8`, whose code is that of the
card (the commit after it formats a test). One clone and one target
directory a side, the reserved-core pin of card #1205 (no `--cpus`), one VM
at a time, the full suite (`--suite full`, Debian 13) run from the before
tree with `--hv-bin` of each side. Other cards ran builds and VMs at the
same time: the load average at the start of a run was 9.9 to 26.3, and
other work kept 5.3 to 11.2 CPUs busy (`other_busy_cpus`). The rows are in
`bench/history/aarch64.jsonl` with the note "card #1284". No QEMU source
was read (X1). Sources read: this document, the code of `exec.rs`, `mmu.rs`
and `seat.rs`, `lib.rs` of `vmlab-hv-tcg-jit`, `memory.rs` of
`vmlab-hv-tcg`, `guest_bus.rs` and `emulated.rs` of `vmlab-hv-vmm`, and
`bench/lib.py`.

- **F6a. The counters.** The JIT line ends with why compiled code unlinked
  its jumps: new epochs after a store of the CPU into its code (with code
  mail and a translation that a write raced), new epochs after another
  write moved the memory, unlinks for blocks dropped from the caches, and
  the last instructions that the thunk left to the loop because the loop
  would start a new epoch there (`JitCounts::epochs_written`,
  `epochs_moved`, `unlinks_dropped`, `terminal_epoch`). `bench/lib.py`
  reads them.
- **F6b. Why it grows with the vCPU count.** It is not a shared cache line
  on the entry. A vCPU of four entered compiled code once in 159 to 301
  instructions against once in 830 to 839 at one vCPU. The entries came
  from the epochs. `Cpu::settle` (at
  each exception and exception return the loop takes, and at each run)
  started a new epoch, which unlinks every jump and empties the jump cache,
  whenever the write generation of the memory had moved by more than the
  writes of the CPU. The generation is one counter of the machine, and it
  moves at every write of a device into RAM, at every write of any CPU to a
  device (`device_write`), and at every stamped write of another CPU. At
  four vCPUs each vCPU started 18,000 to 26,000 such epochs in a boot
  (3,437 to 3,551 at one vCPU, from the disk), each unlinking about 500
  jumps: 11.2 to 14.5 million unlinks, and as many returns to the loop to link
  them again (`unlinked`), plus the jump cache misses after each empty
  cache. The thunk serves the last instruction of a block only where the
  loop would start no epoch (T3-D2), and checked the same generation: 3.1
  to 8.3 million of the returns at a block that the loop ends were the
  thunk refusing for that reason. A boot at one vCPU had 0.21 to 0.23
  million of them.
- **F6c. What was built.** A memory whose CPUs keep their code under watch
  words (`GuestBus` with straight writes, card S3) counts the writes of any
  CPU or device that made a watch word even (`Memory::code_ends`). A block
  whose stamp holds has an odd word, so the first write that changes its
  bytes moves that count. `Cpu::settle` and `serve_terminal` start an epoch
  when the count moved, or the CPU wrote into its own code, and no longer
  for a write into a page without code or a write to a device. A memory
  without the count (the test memories, a host without the barrier) keeps
  the generation. The count moves after the page stamps of its write: a
  CPU that sees it move and starts an epoch finds the new stamp in
  `usable` (the first build counted before the stamps, `c0918da8` fixes
  that). A block with no stamp at all (code outside RAM) ends its epoch
  after its run, as a block whose translation a write raced does.
- **F6d. The counts**, from the last JIT line of the boot rows (one vCPU of
  the machine at four vCPUs):

| Count | 1 vCPU, before | 1 vCPU, after | 4 vCPUs, before | 4 vCPUs, after |
|---|---|---|---|---|
| Instructions per run of compiled code | 830 to 839 | 1,386 to 1,480 | 159 to 301 | 734 to 1,578 |
| Epochs after another write | 3,437 to 3,551 | 0 | 18,133 to 25,870 | 60 to 111 |
| Epochs after a store into code | 2,547 to 2,784 | 2,548 to 2,791 | 767 to 1,040 | 607 to 2,945 |
| Links made, each unlinked again | 13.6 to 14.2 million | 6.9 to 7.4 million | 11.2 to 14.5 million | 2.9 to 3.5 million |
| Terminals left to an epoch | 0.21 to 0.23 million | 0 | 3.1 to 8.3 million | 15,426 to 34,949 |

- **F6e. The shares.** The W1 builds of both sides (line tables, frame
  pointers), `VMLAB_HV_JIT_PERF_MAP=1`, sampled and classed as P1 to P5
  were, one full suite a side and vCPU count. The boot window is from the
  release of the CPUs to agent ready, `sha256` the part of its run that the
  log puts inside it for certain:

| Share of the vCPU samples | Boot, 1 vCPU | Boot, 4 vCPUs | `sha256`, 1 vCPU | `sha256`, 4 vCPUs |
|---|---|---|---|---|
| Entering and leaving compiled code, before | 11.4 % | 18.9 % | 9.5 % | 1.1 % |
| Entering and leaving compiled code, after | 6.2 % (+0.9 % libc under it) | 7.5 % (+0.8 %) | 1.6 % (+0.4 %) | 0.1 % (+0.1 %) |
| The thunk, the pure calls and the serving, before | 11.0 % | 8.3 % | 11.7 % | 11.7 % |
| The thunk, the pure calls and the serving, after | 19.5 % | 14.2 % | 14.9 % | 11.8 % |
| The block lookup and the checks of the loop, before | 11.8 % | 14.3 % | 8.2 % | 1.6 % |
| The block lookup and the checks of the loop, after | 10.8 % | 10.9 % | 4.6 % | 1.5 % |
| Compiled code: the blocks, before | 27.9 % | 19.5 % | 21.4 % | |
| Compiled code: the blocks, after | 30.9 % | 25.8 % | 21.5 % | |
| vCPU samples in the window, before | 37,960 | 55,639 | 2,640 | 810 |
| vCPU samples in the window, after | 41,065 | 43,313 | 1,892 | 821 |

  The serving grew because the thunk now serves the last instructions and
  jump cache misses that went to the loop before (`serve_terminal` 5.0 %
  of the boot at four vCPUs, `serve_jump` 3.1 %). The samples count the
  user time of the vCPU threads in the window: at four vCPUs the boot took
  22 % less of it. The one-vCPU boot after took 119.1 s of wall time
  against 45.1 s before, with 8 % more samples: its vCPU thread ran on a
  loaded host and waited for a CPU. The before W1 builds of card #1212 gave
  10.1 and 10.2 % at one vCPU and 17.7 and 18.3 % at four.
- **F6f. The proof.**

| Proof | Result |
|---|---|
| `a_write_that_ends_no_code_keeps_the_links_of_compiled_code` (`emulated_tests.rs`): two CPUs on `GuestBus`, a device writes RAM without code and the other CPU writes to a device, then the device writes the function that the loop calls | No epoch and no unlink for the first two writes, one epoch and the new code for the last. Not run against the before code, whose first two writes start an epoch at the next run. |
| `a_store_moves_the_stamps_only_where_a_cpu_holds_code` | `code_ends` moves for a store into watched code, a straight write that found the word odd and a device write into watched code, and not for a store into a page without code, a write to a device or a device write into a page without code. |
| The stress tests of J7 at 10 million rounds, and the new test | `a_cpu_in_chained_code_runs_the_code_that_another_cpu_stored`, `two_cpus_count_under_a_spinlock_and_with_exclusives_and_lose_nothing` and the new test pass at `VMLAB_HV_J7_ROUNDS=10000000`, the release build (37.0 s together). |
| K3 on a Debian 13 boot at 2 vCPUs (`VMLAB_HV_JIT_CHECK=1`, `VMLAB_HV_JIT_CHECK_RUNS=1000`, `--timeout-scale 4`), the after build | Agent ready after 44.3 s at a load of 11.0, no difference: vCPU 0 checked 29.7 million blocks (216.6 million instructions) at 12.0e9 instructions, vCPU 1 21.9 million (160.6 million) at 6.0e9. |

**F6g. The rows**, three rounds, the order of the sides turned each round
(before then after, after then before, before then after), s:

| Row | Before 1, 2, 3 | Median | After 1, 2, 3 | Median |
|---|---|---|---|---|
| Boot to agent ready, 1 vCPU | 40.28, 54.63, 36.21 | 40.28 | 38.72, 77.73, 33.03 | 38.72 |
| Boot to agent ready, 4 vCPUs | 46.11, 28.43, 35.05 | 35.05 | 29.28, 30.91, 28.34 | 29.28 |
| Boot MIPS, 4 vCPUs | 438.1, 682.1, 568.3 | 568.3 | 673.1, 631.5, 691.2 | 673.1 |
| `sha256_256M`, 1 vCPU | 2.01, 2.27, 2.24 | 2.24 | 2.29, 2.68, 2.09 | 2.29 |
| `sha256_256M`, 4 vCPUs | 1.70, 1.90, 1.72 | 1.72 | 1.66, 1.91, 1.91 | 1.91 |
| Load (1 min) at the start, 1 vCPU | 9.9, 26.3, 14.7 | | 16.3, 11.7, 12.3 | |
| Load (1 min) at the start, 4 vCPUs | 10.6, 17.0, 12.7 | | 12.5, 17.3, 9.9 | |

- **F6h. Verdict.** The cause of the growth is removed: the epochs that
  writes of other CPUs and devices started are 60 to 111 a vCPU from 18,133
  to 25,870, a vCPU of four runs 3 to 5 times as many instructions per
  entry, and entering and leaving compiled code is 7.5 % of a boot at four
  vCPUs against 6.2 % at one (18.9 and 11.4 % before). The time moved
  partly into the thunk, which now serves what it refused. The wall-clock
  rows do not separate the sides on this host: the medians are 1.20 times
  at four vCPUs and 1.04 at one, the after side's three boots at four vCPUs
  sit within 28.3 to 30.9 s while the before side's spread is 28.4 to 46.1
  s, and the fastest boots of the sides are within 0.1 s. `sha256` moves inside
  the noise. The user time of the vCPU threads of a boot at four vCPUs is
  22 % lower (F6e).
- **F6i. Left, not drafted.** The unlinks that stay are 2.9 to 3.5
  million a vCPU at four vCPUs and 6.9 to 7.4 million at one. Most come
  from blocks dropped from the caches (`unlinks_dropped`, 8,389 to 8,482 a
  boot at one vCPU, each unlinking every jump because a dropped
  block does not say which jumps reach it) and from the CPU's stores into
  its own code (2,500 to 2,900 epochs). Unlinking only the jumps into the
  dropped block (`Jit::unlink_to`) would remove most of the first.

### P3-D, measured by card #1282: no heap calls in unlinking and in the translation

Helios, 2026-11-29, *measured*. Before is `9dcf46d5` (`next`), after is
`b75f5a9f`, whose code is that of the card. One worktree and one target
directory a side under `b1282`, release builds of `vmlab-hv`, Debian 13
(template 13.20261001.0) `--suite boot`, the firmware of cards #1220 and #1232, the
reserved-core pin of card #1205 (no `--cpus`), the sides in turn, one VM at
a time, four rounds of one boot a side at 1 and at 4 vCPUs. Other cards ran
builds and VMs at the same time: a load average of 4.4 to 8.6 at the start
of a boot, and other work kept 2.1 to 5.7 CPUs busy (`other_busy_cpus`).
The rows are in `bench/history/aarch64.jsonl` with the note "card #1282",
each with its host load. Sources read: this document, the code of
`exec.rs`, `lift/builder.rs` and `tests/alloc.rs` of
`vmlab-hv-tcg-aarch64` and `lib.rs` of `vmlab-hv-tcg-jit`. No QEMU source
was read (X1 to X3).

- **P3-Da. The heap calls by caller.** A test with an allocator that took
  a stack trace at each heap call, on the program of J11b (603 blocks, the
  buffers grown on a first run), not kept in the tree. A translation made
  13.5 heap calls a block: 4.5 in `compile_with`, most of them the list of
  the outputs of an exit, made for every load, store and guard and dropped
  where the exit had its leave already; 5.0 for the cold path of each leave
  (`split_off` of its operations and a copy of its inputs); 0.5 in
  `require_aligned`, the list of the aligned addresses of an instruction,
  which the lifter made new for every block and grew (`finish_grow`); the
  rest the lists of the block and its box. With chaining, `Jit::link` made
  one heap call for each block that it linked to (a new list of incoming
  jumps), and `Jit::unlink_all` freed every list, at every epoch: 9.2 to
  11.9 million links in a boot at one vCPU.
- **P3-Db. What changed.** `Jit` keeps the lists of incoming jumps that
  `unlink_all`, `unlink_to`, `drop_code` and `set_memory` empty in a spare
  list, and `link` takes one from there: the spare lists and those in use
  are never more than `incoming` held at once. A leave holds ranges of
  three lists of the block (`leave_ops`, `leave_inputs`,
  `leave_outputs`), not three lists of its own. The arguments and the
  results of a helper call are held in place (`Inline`, at most 8 and 2:
  the lifter makes calls of one result). The outputs of an exit are made
  only where a list takes them. The lifter's list of aligned addresses
  goes back to its `Spare` with the lists of the exits.
- **P3-Dc. Tests.** `tests/alloc.rs`: a translation of the J11b program
  makes 5.5 heap calls a block (bound 8, was 16), all of them the lists of
  the block and its box, and a compile still none.
  `linking_again_after_unlinking_makes_no_heap_call`: after the run of the
  program and one run that links again, a run that starts a new epoch
  undoes every link and links the blocks again with no heap call and no
  free, three times. K2 (`tests/jit.rs`) and the JIT tests pass
  (`cargo test --release -p vmlab-hv-tcg-jit -p vmlab-hv-tcg-aarch64`), and
  `just ci::check` exits 0 on `b75f5a9f`.
- **P3-Dd. The replay check (J2).** K3 on a Debian 13 boot at one vCPU on
  the after build (`VMLAB_HV_JIT_CHECK=1`, `VMLAB_HV_JIT_CHECK_RUNS=1000`,
  `--timeout-scale 4`, load average 5.7 at the start): agent ready after
  56.6 s, no difference, 38.2 million checked blocks (278.1 million
  instructions) up to the counter line at 18.0e9 instructions.

**P3-De. The boot rows**, seconds to agent ready and boot MIPS, each round
before then after, the median over the four rounds, and the load average
(1 min) at the start of each boot:

| vCPUs | Side | Seconds, rounds 1 to 4 | Median | MIPS, rounds 1 to 4 | Median | Load |
|---|---|---|---|---|---|---|
| 1 | before | 33.42, 32.71, 34.44, 38.42 | 33.93 | 538.0, 548.6, 522.1, 467.1 | 530.1 | 8.6, 6.2, 6.8, 6.2 |
| 1 | after | 33.32, 32.33, 32.21, 32.33 | 32.33 | 542.7, 562.4, 563.2, 563.3 | 562.8 | 7.5, 5.4, 5.8, 5.8 |
| 4 | before | 26.08, 28.29, 25.93, 25.81 | 26.00 | 750.0, 704.4, 746.5, 754.8 | 748.3 | 6.7, 4.8, 5.4, 4.7 |
| 4 | after | 25.43, 28.82, 28.16, 25.91 | 27.04 | 766.6, 678.3, 706.4, 750.5 | 728.5 | 6.1, 5.9, 5.4, 4.4 |

- **P3-Df. Verdict.** At one vCPU the boot is 1.05 times faster in the
  median of the seconds and 1.06 times in the median of the MIPS, and the
  after side had the higher MIPS in each of the four pairs: inside the
  estimate of 1.02 to 1.04 times plus the spread of one side (the before
  MIPS run from 467 to 549). At four vCPUs the medians are 0.96 times in
  seconds and 0.97 times in MIPS, the after side faster in one pair of
  four, and the spread of one side (25.4 to 28.8 s) is larger than the
  difference: these rows show no gain and no loss there. The time of
  translating did not move measurably: 6.6 and 6.7 µs a block before and
  after at one vCPU (`translation_ms` over `translations`). Every after
  boot at one vCPU reached the counter line at 18.0e9 instructions before
  agent ready and every before boot only the one at 17.0e9, so the counts
  of the JIT lines (translations 272,000 before against 292,000 to 299,000
  after) cover different spans. The profile of P1 to P5 was not taken
  again, so the share of malloc and free after the card is not measured.
- **P3-Dg. Not done.** A translation still makes one heap call for each
  list of the block that it makes and one for its box, 5.5 a block of the
  J11b program; no heap call per block would need the lists of a block in
  one allocation, or an arena. A compile of a block with a helper that
  takes its arguments in registers (J13) makes two (`register_call`).

### P4-D1, measured by card #1221: `LDTR` and `STTR` inline

P4-D1 of card #1212 (above): the unprivileged stores and loads of the
kernel's copies to and from user space left compiled code for the general
path, 21.4 % of `sha256` under the thunk's `store`. Helios, 2026-11-29,
*measured*, the release build, Debian 13, the pin of card #1205 (no
`--cpus`). Before is `next` at `ee610d56`. After is `4a7fc26b`, whose code
is that of the card. One VM of this card at a time, the sides in turn.
Other cards ran builds and VMs at the same time: a load average of 8.1 to
17.9 at the starts, 5.4 to 9.3 busy CPUs beside the reserved ones. The rows
are in `bench/history/aarch64.jsonl` with the note "card #1221", each with
its host load. No QEMU source was read (X1).

- **P4-D1a. What was built.** The context of compiled code holds the read
  and the write table of EL0 beside those of the level of the block
  (`Context::user_reads`, `user_writes`). An access whose `aux` has
  `emit::USER_ACCESS` looks up those, with the same inline sequence; aarch64
  sets it for `LDTR` and `STTR`, which went through the thunk before
  (`THUNK_ACCESS`). The check of the rights of EL0 is the table: the thunk
  fills an EL0 entry only after an access that the TLB found with the
  permission of EL0 (`Side::fill_fast` with the level of the access), as
  for an access of EL0 itself. The CPU model has neither PAN nor UAO, so an
  unprivileged access is always one of EL0. While an exclusive mark is
  set, the write table of EL0 is the empty table too, and it comes back
  with the other one. At EL0 the two pairs of tables are the same.
- **P4-D1b. The rows.** Seconds; each value is one repeat.

| Row | Before | After |
|---|---|---|
| Boot to agent ready, 1 vCPU | 40.19, 32.84, 36.62, 48.53, 36.69 (median 36.69) | 38.35, 34.73, 44.72, 38.63, 33.81 (median 38.35) |
| Boot to agent ready, 4 vCPUs | 24.28, 24.61, 24.76, 24.47 (median 24.54) | 38.03, 25.05, 25.95, 24.65 (median 25.50) |
| `sha256_256M`, 1 vCPU | 2.30, 2.07, 2.20 (median 2.20) | 2.49, 1.93, 1.57 (median 1.93) |
| `sha256_256M`, 4 vCPUs | 1.80, 1.77 | 1.49, 1.57 |
| `xz_9_32M`, 1 vCPU | 2.29, 2.24, 2.33 | 2.27, 2.48, 2.27 |

- **P4-D1c. What the rows say.** The boot does not move beyond the noise
  of a loaded host: the 2 to 5 % of the estimate is smaller than the spread
  of one side (32.84 to 48.53 s at one vCPU), and the after median is the
  larger by 4.5 %. The 38.03 s at four vCPUs is one slow repeat. The share
  of a boot's accesses that miss the fast TLB is unchanged (1.00 % on both
  sides, the last JIT line of the boot rows at one vCPU). `sha256` is
  faster: 1.14 times at one vCPU by the medians and 1.17 times at four by
  the means, inside the 1.1 to 1.25 times of P4-D1, with a spread at one
  vCPU as large as the gain. The inlined accesses of a full run rose from
  0.262 and 0.260 to 0.267 and 0.268 per instruction (the last JIT line of
  each run at one vCPU, 26.0e9 instructions): the copies to user space now
  run in compiled code.
- **P4-D1d. Proof.** The JIT unit test
  `an_access_with_the_rights_of_the_lower_level_looks_up_the_user_tables`
  (the emitter reads the EL0 tables for `USER_ACCESS` and only then), the
  fast TLB tests `an_unprivileged_access_of_el1_fills_the_tables_of_el0_and_then_hits`
  and `an_unprivileged_access_does_not_hit_the_entries_of_el1` (a page of
  EL1 alone and a page that EL0 may only read fault as EL0 though EL1's
  entries hold them), K2 in `ci::check`, and K3 on a Debian boot at two
  vCPUs: agent ready in 44.67 s, 27.07 million blocks checked, no
  difference.

### P4-D2, measured by card #1283: the SHA-256 instructions on the host's SHA extension

Helios, 2026-11-29, *measured*. Before is `3186950c` (`next`), after is
`159071f9`, whose code is that of the card (a later commit of the card
changed its formatting only). One worktree and one target directory a side
under `b1283`, release builds of `vmlab-hv`, Debian 13 (template
13.20261001.0) `--suite full` (boot, `sha256`, `xz`), the firmware of card
#1282, the reserved-core pin of card #1205 (no `--cpus`), one VM at a time,
the full suite run from the after tree with `--hv-bin` of each side, five
rounds of one run a side at 1 and 4 vCPUs, the order of the sides turned
each round. Other cards ran builds and VMs at the same time: a load average
of 8.1 to 17.4 at the start of a run. The rows are in
`bench/history/aarch64.jsonl` with the note "card #1283", each with its host
load; their `commit` is set to the commit of the binary, because both sides
ran from the after tree. Sources read: this document, the code of
`helpers/crypto.rs`, `helpers/mod.rs` and `exec.rs` of `vmlab-hv-tcg-aarch64`
and `lib.rs` of `vmlab-hv-tcg-jit`, volume 2 of the Intel manual for
`SHA256RNDS2`, `SHA256MSG1` and `SHA256MSG2`, and the documentation of
`std::arch` for their intrinsics. No QEMU source was read (X1 to X3).

- **P4-D2a. What changed.** `helpers::crypto::native` computes the four
  SHA-256 operations with the x86 SHA instructions: `SHA256H` and
  `SHA256H2` are two `sha256rnds2` of two rounds each, the lanes of `a` to
  `d` and `e` to `h` moved into the `A B E F` and `C D G H` order of the
  instruction and back with one shuffle and one unpack each; `SHA256SU0` is
  one `sha256msg1`; `SHA256SU1` is one `sha256msg2` after adding the words 1
  to 3 of `n` and 0 of `m` (one `palignr`). `in_registers_of`, which gives
  compiled code the function that it calls with the words in registers
  (J13), hands out these four where the host has the SHA extension and
  SSSE3 (`is_x86_feature_detected!`, checked once), and the helpers of J13
  otherwise. `VMLAB_HV_JIT_SHA=0`, `off` or `false` keeps the helpers of J13
  on a host that has the extension (the switch for a bisect). The
  interpreter calls the helpers of J13 always, so K2 and K3 compare the two
  on a host with the extension.
- **P4-D2b. Tests.**
  `the_sha256_operations_on_the_host_extension_give_what_crypto_gives`
  (`helpers/crypto.rs`): 20,000 inputs an operation (64 of them built from
  0, 1, `u64::MAX` and the top bit of each word, the rest from a fixed
  xorshift), through the function that compiled code calls, the extension's
  and the J13 one, against `crypto`. On a host without the extension it
  checks the J13 functions and says so. The crypto test of `exec.rs`
  (interpreter and JIT against `crypto`) and `just ci::check` pass (exit 0).
- **P4-D2c. K1 for the crypto group with the JIT on**
  (`VMLAB_HV_JIT=1 just tcg-a64-lockstep crypto 100000 1`, the after
  build): with the extension, 700,320 instructions verified in 58,360
  rounds, no difference, `SHA256H` 49,989 times, `SHA256H2` 50,043,
  `SHA256SU0` 49,962 and `SHA256SU1` 50,126. With `VMLAB_HV_JIT_SHA=0` (the
  helpers of J13): the same counts, no difference.
- **P4-D2d. The replay check (J2).** K3 on the after build
  (`VMLAB_HV_JIT_CHECK=1`, `VMLAB_HV_JIT_CHECK_RUNS=1000`, `--timeout-scale
  4`, one vCPU). The boot suite (load average 16.3 at the start): agent ready
  after 148.3 s, no difference, 36.9 million checked blocks (269.3 million
  instructions) up to the counter line at 18.0e9 instructions. The full
  suite, so that the blocks of the loop of `sha256sum` are checked against
  the interpreter too (load average 11.0): agent ready after 60.7 s,
  `sha256_256M` 2.47 s, no difference,
  43.3 million checked blocks (321.5 million instructions) at the last
  counter line, 26.0e9 instructions. The digest of `sha256_256M`
  (`a6d72ac7...`) is the same in all 21 runs of the suite of this card,
  before, after and K3.

**P4-D2e. The rows**, seconds, rounds 1 to 5, and the load average (1 min)
at the start of each run of the suite:

| Workload | vCPUs | Side | Rounds 1 to 5 | Median | Load |
|---|---|---|---|---|---|
| `sha256_256M`, s | 1 | before | 1.85, 2.08, 2.07, 2.27, 1.72 | 2.07 | 11.9, 8.4, 8.9, 12.1, 11.1 |
| `sha256_256M`, s | 1 | after | 1.61, 1.17, 2.95, 1.57, 1.18 | 1.57 | 10.8, 9.4, 12.1, 17.4, 11.1 |
| `sha256_256M`, s | 4 | before | 1.77, 1.83, 1.88, 2.16, 1.81 | 1.83 | 11.5, 8.2, 9.9, 10.9, 10.6 |
| `sha256_256M`, s | 4 | after | 1.14, 1.18, 1.23, 1.18, 1.17 | 1.18 | 9.7, 8.1, 17.2, 13.1, 10.4 |
| Boot to agent ready, s | 1 | before | 36.28, 32.65, 34.62, 36.27, 34.44 | 34.62 (517.8 MIPS) | as `sha256` |
| Boot to agent ready, s | 1 | after | 34.07, 32.36, 44.75, 36.60, 33.84 | 34.07 (527.0 MIPS) | as `sha256` |
| Boot to agent ready, s | 4 | before | 26.52, 24.57, 29.11, 24.85, 24.53 | 24.85 (778.6 MIPS) | as `sha256` |
| Boot to agent ready, s | 4 | after | 25.39, 24.97, 32.64, 24.45, 24.27 | 24.97 (774.4 MIPS) | as `sha256` |
| `xz_9_32M`, s | 1 | before | 2.32, 2.30, 4.88, 2.59, 2.24 | 2.32 | as `sha256` |
| `xz_9_32M`, s | 1 | after | 2.25, 2.46, 2.65, 2.32, 2.31 | 2.32 | as `sha256` |
| `xz_9_32M`, s | 4 | before | 2.33, 2.36, 2.40, 2.24, 2.34 | 2.34 | as `sha256` |
| `xz_9_32M`, s | 4 | after | 2.28, 2.39, 2.83, 2.55, 2.34 | 2.39 | as `sha256` |

- **P4-D2f. Verdict.** `sha256` is 1.32 times faster at one vCPU in the
  median (after faster in four pairs of five) and 1.55 times at four (after
  faster in all five, its spread 1.14 to 1.23 s against 1.77 to 2.16 s):
  above the estimate of 1.15 to 1.25 times. The slow after run at one vCPU
  (2.95 s, round 3) ran while a `just ci::check` of this card started on
  the same host; rounds 4 and 5 were added for it. Against QEMU's 2.01 and
  2.00 s of T3c (not measured again) the after medians are 128 and 169 % of
  QEMU. The boot and `xz` do not move beyond their spread, as expected: the
  card changes only the four SHA-256 operations. The basis of an
  explanation for the larger gain at four vCPUs, not measured: as in J13c,
  at one vCPU the same vCPU also serves the interrupts and the reads of the
  page cache, which this card does not make faster. The profile of P1 to
  P5 was not taken again, so the share of the helpers after the card is
  not measured.

## 8. The cards

The order is the number. "With" names the cards that can run at the same
time. Every card:

- ends with `just ci::check` at exit 0, keeps X1 to X3 and lists the sources
  that it read,
- adds rows to `hv/bench/history/aarch64.jsonl`, before and after, three
  repeats, pinned: the flat CoreMark mix, the scalar loop, and the boot MIPS
  row of card #1142 (Debian, one vCPU), each with the count of blocks and
  instructions that ran in the interpreter (H2b),
- runs K1 for the instruction groups whose emitter forms it touches and K2,
  and from J2 on K3 for a Debian boot to the login prompt.

| Card | Title | What to do | Proof | After | With |
|---|---|---|---|---|---|
| J1 | JIT path end to end: an x86-64 emitter for the pure operations, behind a switch | The crate `vmlab-hv-tcg-jit` (H15): the assembler with its encodings tested against `llvm-mc`, the code region with the mapping of Q3, the trampoline (H4), the one-pass allocator with a spill (H3), emitter forms for the one-word operations of `block::Code`, guards and exits with the stubs of H9. Loads, stores, 16-byte accesses, generic operations and helper calls call the existing Rust functions of `exec` through one thunk. The block form moves to `vmlab-hv-tcg-ir`. `Compiled` gets its code address, the Rust loop enters it, a block with an unknown form runs in the interpreter (H2b). `VMLAB_HV_JIT` selects it, off by default. The budget check of H10 at the block head. K2 as a test and a recipe. The bench backend and its rows. | K1: the integer and branch groups of 3d cards C1 and C2, 100,000 instructions per format class, no difference. K2: one million random blocks, no difference, the seed in the report. CoreMark's checksums. Measured MIPS for CoreMark, the loop and a Debian boot, and the share of instructions in the interpreter. | #1048 merged | none |
| J2 | The replay check and the proof tools | K3 behind `VMLAB_HV_JIT_CHECK`. The perf map (H13e). A counter set in the debug log: blocks compiled, bytes, compile time, fallbacks, exits by kind. K6's tests moved under both runners. | A Debian boot to the login prompt under K3 without a difference. A seeded defect in the emitter (a test-only switch that flips one form) is caught by K2 and by K3. | J1 | J3, J4 |
| J3 | The inlined softmmu | The fast TLB (H7): its tables in the CPU context, the fill in the Rust load and store paths, the flushes of H7b, the write table rule of H11a for one vCPU, the inlined sequences for loads and stores of 1, 2, 4 and 8 bytes, the miss stub. H7e settled. | Unit tests of each rule H7a and H7b. K1 for the load and store group with the MMU on (the streams of 3d card C8). K6 with the JIT on. The rows, with the TLB hit rate. | J1 | J2, J4 |
| J4 | Chaining and the jump cache | H5, H6, H13c: patchable exits, the incoming list, unlinking, the jump cache with its clears, the full flush when the region is full. A switch that turns chaining off. | Tests: a chained pair is unlinked by a store into the target, a TLBI sends a cross-page branch through the lookup, and a context change is never chained. kvm-unit-tests `timer`, `gic` and `selftest` with the JIT on give the results of the interpreter. The rows, with the share of exits that are chained, hit the jump cache, or reach the Rust loop. | J1 | J2, J3 |
| J5 | Flags as host flags | H8a to H8c on the lazy record of card #1142. | K1 for every flag-setting and flag-reading format class. K2 with boundary operands. The rows. | J1, #1142 merged | J3, J4, J6 |
| J6 | The remaining forms | Emitter forms for two-word values, 16-byte and pair accesses, and a direct System V call for each helper kind (H12), until no block of a boot runs in the interpreter for a missing form. Optional and measured: the eager write-back of H3. | The fallback count of the Debian and Fedora boots is zero. K1 for the FP, AdvSIMD and system groups with the JIT on. K3 on a Debian boot. The rows. | J3 | J4, J5 |
| J7 | More than one vCPU | H11c, the kick through the budget from another thread (H10c), the TLBI broadcast with the fast TLB and the jump cache. The share of exclusives in the profile at 2 and 4 vCPUs. | A stress test: two threads, one stores into code that the other runs in a chained loop, 10 million rounds, no stale execution. The exclusives stress test of 3d card C3 with the JIT on. kvm-unit-tests at 4 vCPUs. The boot rows at 2 and 4 vCPUs. | J3, J4 | J5, J6 |
| J8 | Bar T1, and the JIT on by default | K7: the snapshot, reset and debug port tests of card C14 with the JIT on. K4 for Debian from reset to agent ready, started as the nightly run. The S1 matrix. `VMLAB_HV_JIT` on by default for aarch64. `bench-check` gates the JIT rows. VERIFICATION.md. | T1: the four templates at 1 and 2 vCPUs, three runs each, agent ready, no emergency mode, boot MIPS of Debian at least 150. The S1 snapshot tests. K4 without a CPU difference, or its first difference fixed. | J5, J6, J7 | none |
| J9 | Measure against D1 and plan the rest | The profile of W1 again on the JIT (boot and CoreMark, with the perf map), the D2 suite (`sha256`, `xz`) at 1 and 4 vCPUs against QEMU, and a design update with measured rows in place of G5: which of superblocks, a return stack, host-FPU fast paths, inlined AdvSIMD, LSE, cheaper exception entry, and a Cranelift tier for hot regions come next, as cards. | The numbers in the history and in this document. The answer to Q15 of the MAP proposed to the operator. | J8 | none |
| J10 | Fewer and cheaper round trips to the Rust loop (N1) | Count the returns to the Rust loop by reason (a jump cache miss, a first link, an exit that H5c does not link, the budget, an exception) and measure the cost of one round trip and of `Seat::prepare`. Then: the jump cache kept across a write of TTBR0 and TTBR1 where the ASID tells the address spaces apart (H6 clears it today), a miss of the jump cache served by a call from the stub that returns the host address without leaving compiled code, and `Seat::prepare` without a sequentially consistent store where the kick protocol of J7a allows it. | The returns per boot by reason, before and after. K2, K3 on a Debian boot, K6, the stress tests of J7. The rows. | J9 | J12, J13 |
| J11 | Cheaper translation and compile (N2) | Count the compiles of a boot by cause (the first time, after a drop of the region, after an invalidation or an epoch). No heap allocation per block in the lifter, the lowering and the emitter (buffers kept by the CPU). The size of the region from that count, or a drop of only the older part (H13c). | The compiles and the compile time per boot, before and after. K2, K3 on a Debian boot. The rows. | J9 | J12, J13 |
| J12 | The reach of the fast TLB (N3) | `tlb::ENTRIES` from a measured curve of the miss rate of `xz` and of a boot against the size, with the cost of a flush (H7b) at each size. | The miss rates and the `xz` rows at 1 and 4 vCPUs, before and after. The unit tests of H7a and H7b at the new size. K2. | J9 | J10, J11, J13 |
| J13 | AdvSIMD and crypto without the generic evaluator (N4) | The SHA-256 operations (`SHA256H`, `SHA256H2`, `SHA256SU0`, `SHA256SU1`) and the AdvSIMD forms that the profile of a boot and of `sha256` names, as direct helpers or inline forms, called without the marshalling of the pure call. | K1 for the AdvSIMD and crypto groups with the JIT on. K2, K3 on a Debian boot. The `sha256` rows at 1 and 4 vCPUs. | J9 | J10, J11, J12 |
| J14 | Superblocks (N5) | Several blocks compiled as one unit with registers kept across the joins, for the targets that a block reaches through a linked jump inside its page, with the exits and the precise state of H9 at each join. | CoreMark and the loop against QEMU. K2 with blocks that join. K1 for the branch groups. K3 on a Debian boot. The rows. | J10 | none |

J1 is small enough to prove the path: one crate, the emitter forms for the
operations that are 80 % of what a block holds, no softmmu, no chaining, and
the two proofs that every later card uses. It gives a measured MIPS number on
CoreMark and on a boot, which replaces the estimate of G1.

Side by side: after J1, three agents can work at once (J2, J3, J4). J5 waits
for card #1142. J6 and J7 follow J3 and J4.

## Questions for the operator

Operator answers, 2026-11-27, on card #1145 (questions 6, 7 and 8). Each
takes the recommendation, so the design above stands as written. The question
texts on the card quote the first spike run (Cranelift 0.123.23: 25 to 160 µs,
6 to 54 %, 39 crates). This document holds the run on Cranelift 0.138.0.

- **Q1. The back end: OUR OWN EMITTER.** The JIT of aarch64 and, through the
  shared crate, of riscv64 (Y1) is our own x86-64 emitter (O3). Cranelift
  stays possible later as a tier for hot regions if card J9 asks for it. The
  options not taken: Cranelift as D5 said, with a tiering card before J1, and
  both from the start.
- **Q2. When the JIT is on by default: AT T1.** D1 stays the tracked bar, and
  card J9 measures it and plans the rest. The option not taken: only when D1
  is met. Card C13 of 3d and the switch of vmlab to vmlab-hv for aarch64
  (3d:P4) wait for T1.
- **Q3. Memory rights of compiled code: THE DOUBLE MAPPING.** A `memfd`
  mapped twice, one view readable and writable for the emitter and one view
  readable and executable for the vCPU (H13d). The option not taken: one
  mapping with read, write and execute.

Proposed by card J9 (Q15 of the MAP), answered for Q4 below:

- **Q4. How D1 is treated.** Measured (J9b): CoreMark at 79 % of QEMU's
  speed, the Debian boot at 34 to 42 % at one vCPU and 36 % at four,
  `sha256` at 22 and 27 %, `xz` at 31 and 32 %. *Est.* after J10 to J14
  (J9c): the boot at 60 to 75 %, CoreMark near 100 %, `sha256` and `xz` at
  44 to 65 %. No card in view reaches D1 on the boot or on the D2
  workloads.
  - **O1 (recommended).** D1 stays the tracked target: `bench-report`
    gives each row as a percentage of QEMU, at 1 and 4 vCPUs, and the
    design records it at every card. It is not a gate of 3e. 3e closes at
    a measured bar T3 after J10 to J14: CoreMark at least 100 % of QEMU,
    and every row of the D2 suite (the boot, `sha256`, `xz`) at least 50 %
    of QEMU at 1 and 4 vCPUs. The estimates of J9c put the boot above
    that bar, and CoreMark, `sha256` and `xz` about at it. D1 is decided
    again with the rows of T3.
  - Measured by card #1204 (T3 above): CoreMark at 106 and 115 %, `sha256`
    at 65 and 88 %, the boot at 44 and 43 %, `xz` at 31 and 29 %. T3 is met
    by CoreMark and `sha256` and not by the boot and `xz` (T3c).
  - **O2.** D1 as written: phase 3 is not finished until every row is at
    least 100 %. Cards after J14 (N6 to N9 and others) without an
    estimate that they reach it.
  - **O3.** D1 for CPU work only (CoreMark, `sha256`, `xz`), and a boot
    bar of its own (for example at most twice QEMU's time).
  - **Operator answer, 2026-11-28 (thread 1, post 32): NO STRICT BAR.**
    No percentage of QEMU gates 3e: neither D1 nor T3 is a bar that a card
    or the phase must meet. The rows stay measured against QEMU and
    recorded as above.

## How to measure again

On helios, in a card folder, as the account `vmlab`:

```sh
# E1: the flat images (appends to bench/history/aarch64.jsonl of the checkout)
python3 bench/run.py --backend qemu --arch aarch64 --vcpus 1 --repeats 3 --guest flat-a64 --cpus 28-31
python3 bench/run.py --backend interpreter --arch aarch64 --vcpus 1 --repeats 3 --cpus 28-31

# B1: the spike
cd hv/docs/plans/phase-3e-aarch64-jit/measure/jitspike
cargo build --release && taskset -c 28-31 target/release/jitspike 30000000

# W1: a binary with line tables and frame pointers
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only RUSTFLAGS="-C force-frame-pointers=yes" \
  cargo build --release -p vmlab-hv
cargo build --release -p vmlab-hv-tcg-aarch64 --example a64_bench   # the same flags
# the sampler: bench/ipsample.c with one more line in resolve(), which writes
# "<dso index> <offset>" of every sample to the file named by $IPRAW
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 \
  --guest debian-13 --suite boot --keep --cpus 12-15 --hv-bin <binary> &
IPRAW=raw-<t>.txt ipraw <pid of vmlab-hv> 10        # every 15 s of the boot
python3 measure/ipclass.py <binary> raw-*.txt --top 30
```

J9, on a checkout of the commit with the firmware of
`guest/fetch-firmware.sh aarch64` in `VMLAB_HV_FIRMWARE_DIR_AARCH64`:

```sh
# J9b: the D2 suite and the boot row, both sides, and the flat rows
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1,4 --repeats 3 --guest debian-13 --suite full --cpus 20-23
python3 bench/run.py --backend qemu --arch aarch64 --vcpus 1,4 --repeats 3 --guest debian-13 --suite full --cpus 24-27
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 3 --guest debian-13 --suite boot --cpus 20-23
python3 bench/run.py --backend jit --arch aarch64 --vcpus 1 --repeats 3 --cpus 28-31
python3 bench/run.py --backend qemu --arch aarch64 --vcpus 1 --repeats 3 --guest flat-a64 --cpus 28-31

# J9a: the profiling build of W1, the sampler of this directory, the perf map
cc -O2 -o ipraw measure/ipraw.c
VMLAB_HV_JIT_PERF_MAP=1 python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 \
  --guest debian-13 --suite full --keep --cpus 16-19 --hv-bin <binary> &
IPCOMM=vcpu- IPRAW=raw.txt ipraw <pid of vmlab-hv> 3600     # the whole run, until the VM ends
cp /tmp/perf-<pid>.map perf.map
python3 measure/ipclass.py <binary> raw.txt@perf.map --top 40 --window <from> <to>   # unix seconds of the bench log
# CoreMark: a long image (micro_a64.build_coremark(30000)) under a64_bench with
# VMLAB_HV_JIT=1 VMLAB_HV_JIT_PERF_MAP=1, sampled the same way, one map per run

# J11: the heap calls of a translation and of a compile, then the compiles by
# cause, read from the last JIT line of each kept run (stderr.log of bench/run)
cargo test --release -p vmlab-hv-tcg-aarch64 --test alloc -- --nocapture
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1,4 --repeats 3 --guest debian-13 --suite boot --keep --cpus 20-23
grep -o "compiles: .*" bench/run/*/stderr.log
# K3 on a boot
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv --arch aarch64 \
  --vcpus 1 --repeats 1 --guest debian-13 --suite boot --keep --cpus 20-23 --timeout-scale 4
```

J10, the same firmware, one checkout and one release build of each side
(`CARGO_TARGET_DIR` of its own):

```sh
# J10h: the boot rows, the two sides in turn, one VM at a time (each side in its checkout)
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 \
  --suite boot --keep --hv-bin <side>/release/vmlab-hv --cpus 20-23    # before, after, before, ...
# J10f: the returns by reason are in the JIT lines of the kept stderr.log, and in env.jit_reports
# of each row
# J10g: the cost of a round trip, each image with chaining on and off, the builds in turn
VMLAB_HV_JIT=1 VMLAB_HV_JIT_CHAIN=0 taskset -c 28-31 <side>/release/examples/a64_bench <image> 4000000000
# J10k: K3 on a Debian boot at two vCPUs
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv \
  --arch aarch64 --vcpus 2 --repeats 1 --guest debian-13 --suite boot --timeout-scale 3 --cpus 24-27
```

J12, the same checkout and firmware:

```sh
# J12a: one vmlab-hv per size, each through the full suite and the boot suite
sed -i 's/^pub const ENTRIES: usize = [0-9]*;/pub const ENTRIES: usize = 4096;/' \
  hv/crates/vmlab-hv-tcg-jit/src/tlb.rs
cargo build --release -p vmlab-hv && cp <target>/release/vmlab-hv vmlab-hv-4096
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 \
  --suite full --cpus 12-15 --hv-bin vmlab-hv-4096        # then --suite boot
# the counters: the last "fast TLB:" of bench/run/<run>/stderr.log; for xz, the JIT
# lines whose unix_ns is inside the end time and the length of xz_9_32M in the bench log
# J12b: the same on a build of commit f149cabd (the misses by cause)
# J12d: as J9b, with --hv-bin of next and of the card, side by side, without QEMU
```

J14, the same firmware, one exported tree and one target directory a side:

```sh
# J14g: the flat rows, before, after and QEMU in turn
python3 bench/run.py --backend jit --arch aarch64 --vcpus 1 --repeats 3 --cpus 28-31        # in each tree
python3 bench/run.py --backend qemu --arch aarch64 --vcpus 1 --repeats 3 --guest flat-a64 --cpus 28-31
# the long images: micro_a64.build_coremark(30000) and build_loop(1000000000), each build in turn,
# and the after build with VMLAB_HV_JIT_SUPER=0; MIPS from the counts of VMLAB_HV_JIT=0
VMLAB_HV_JIT=1 taskset -c 28-31 <side>/release/examples/a64_bench <image> 20000000000
# J14h: the boots in turn, one VM at a time, then K3
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 \
  --suite boot --keep --hv-bin <side>/release/vmlab-hv --cpus 20-23   # and --vcpus 4
grep -o "superblocks: .*" bench/run/*/stderr.log
# J14i: K2 with joins, K1 for the branch group
cargo test --release -p vmlab-hv-tcg-aarch64 --test jit -- superblocks
VMLAB_HV_JIT=1 just tcg-a64-lockstep branch 100000 1
```

Card #1216 (V2), one tree and one target directory for each variant: base,
and base with one commit picked without a commit (`git cherry-pick -n`):

```sh
cargo build --release -p vmlab-hv            # in each tree, its CARGO_TARGET_DIR
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1,4 --repeats 3 --guest debian-13 \
  --suite full --keep --hv-bin <variant>/vmlab-hv     # the variants in turn, a round each order
python3 bench/run.py --backend jit --arch aarch64 --vcpus 1 --repeats 3     # in each tree
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv \
  --arch aarch64 --vcpus 2 --repeats 1 --guest debian-13 --suite boot --keep --timeout-scale 3
```

P6 (card #1219), the models in turn, the pin of #1205 (no `--cpus` for the
VM rows), with the firmware of `guest/fetch-firmware.sh aarch64`:

```sh
export VMLAB_HV_FIRMWARE_DIR_AARCH64=$PWD/../guest/dist/firmware/aarch64
python3 bench/run.py --backend qemu --arch aarch64 --vcpus 1 --repeats 3 --qemu-cpu max    # then cortex-a53, ...
python3 bench/run.py --backend qemu --arch aarch64 --vcpus 4 --repeats 3 --suite boot --qemu-cpu max,pauth=off
python3 bench/run.py --backend qemu --arch aarch64 --guest flat-a64 --vcpus 1 --repeats 10 \
  --cpus "$(python3 -c 'import sys; sys.path.insert(0, "bench"); import lib; print(lib.reserve_cores(1)[0])')" \
  --qemu-cpu cortex-a53
# the guest's features: grep "CPU features" in serial.log of a run kept with --keep
```

T3-D2, one tree and one target directory a side, the bench run from the after tree with the
reserved cores of #1205 (no `--cpus`):

```sh
# T3-D2h: the boot rows, before, after and QEMU in turn, one VM at a time; the rows of the
# before build carry the commit of the after tree, and are set to that of next by hand
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 \
  --suite boot --keep --hv-bin <side>/release/vmlab-hv          # and --vcpus 4, and --backend qemu
# T3-D2f: the last instructions by kind, served and returned, in the last JIT line of a kept run;
# the serving off for the counts of before
grep -o "terminals: .*" bench/run/<run>/stderr.log | tail -1
VMLAB_HV_JIT_TERMINAL=0 python3 bench/run.py ... --hv-bin <after>/release/vmlab-hv
# T3-D2g: the W1 build of each side and one boot each, sampled as J9a, classified by ipclass.py
# T3-D2j: K3 at one and two vCPUs
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv \
  --arch aarch64 --vcpus 2 --repeats 1 --guest debian-13 --suite boot --timeout-scale 4 --hv-bin <after>
```

Card #1213, the same firmware, one clone and one target directory a side, the bench run
from the after tree with the reserved cores of #1205 (no `--cpus`):

```sh
# E1213: the flat rows in each tree, then the full suite, before and after in turn, three rounds
python3 bench/run.py --backend jit --arch aarch64 --vcpus 1 --repeats 3      # in each tree
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 \
  --suite full --keep --hv-bin <side>/target/release/vmlab-hv          # and --vcpus 4
# bytes and compile time per block: "bytes of code" and "ms of compiling" over "blocks compiled"
# in the last JIT line of every vCPU, or code_bytes and compile_ms in env.jit_reports of each row
# K2, K1 and K3
cargo test --release -p vmlab-hv-tcg-jit
VMLAB_HV_JIT=1 just tcg-a64-lockstep c1 100000 1          # and loadstore, c8, branch
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv --arch aarch64 \
  --vcpus 1 --repeats 1 --guest debian-13 --suite boot --keep --timeout-scale 4 --hv-bin <after>
```

T3-D1 (card #1208), the same firmware, one tree and one target directory a side:

```sh
# N10c: the full suite, before, after and QEMU in turn, one repeat each, three rounds a vCPU count,
# the reserved-core pin of #1205 (no --cpus), run from the tree of the card
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 \
  --suite full --keep --hv-bin <side>/release/vmlab-hv          # before, after, then:
python3 bench/run.py --backend qemu --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 --suite full
# the xz window: the "fast TLB:" counts of every vCPU in the kept stderr.log, at the JIT lines
# around [end - secs, end] of the "xz_9_32M: <s>s" line of the bench log
# N10d: K1 and K3
VMLAB_HV_JIT=1 just tcg-a64-lockstep loadstore 100000 1
VMLAB_HV_JIT=1 just tcg-a64-lockstep c8 100000 1
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv --arch aarch64 \
  --vcpus 1 --repeats 1 --guest debian-13 --suite boot --keep --timeout-scale 4 --hv-bin <after>
```

P1 to P5 (card #1212), a W1 build of the commit, the firmware of J12, the reserved cores of
#1205 (no `--cpus`), one VM at a time:

```sh
cc -O2 -o ipstack measure/ipstack.c && cc -O2 -o libcsyms measure/libcsyms.c && ./libcsyms > libc-names.txt
# and one line "<address in libc, hex> <name>" for each malloc internal, read in the disassembly
VMLAB_HV_JIT_PERF_MAP=1 python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 \
  --guest debian-13 --suite full --keep --hv-bin <W1 binary> &                     # and --vcpus 4
while kill -0 <pid of vmlab-hv>; do IPSTACK_WORDS=8 ./ipstack <pid> 5 out/w-$(date +%s); done
cp /tmp/perf-<pid>.map out/perf.map
python3 measure/ipcost.py <W1 binary> out --perf-map out/perf.map --libc-names libc-names.txt \
  --window <from> <to> --top 40                       # unix seconds, fractions allowed
python3 measure/ipcost.py ... --callers 'Side>::write_at'          # who calls a function
```

Card #1218 (V6), one clone and one target directory a side, the firmware of
`guest/fetch-firmware.sh aarch64`, the reserved cores of #1205 (no `--cpus`):

```sh
# V6: the full suite and the flat rows in each clone, the sides in turn, a round each order
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1,4 --repeats 3 --guest debian-13 \
  --suite full --keep --hv-bin <side>/release/vmlab-hv
python3 bench/run.py --backend jit --arch aarch64 --vcpus 1 --repeats 3
# the misses: tlb_accesses and tlb_misses in env.jit_reports of the boot rows
# V6e: the unit tests, and K3 at 2 vCPUs
cargo test --release -p vmlab-hv-tcg-jit tlb
cargo test --release -p vmlab-hv-tcg-aarch64 --lib fast_tlb && cargo test --release -p vmlab-hv-tcg-aarch64 --test fasttlb
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv --arch aarch64 \
  --vcpus 2 --repeats 1 --guest debian-13 --suite boot --keep --timeout-scale 4 --hv-bin <after>
```

The boot MIPS of E2 are the differences of the instruction counter that the
vCPU writes to the debug log (`set_log_filter` with
`vmlab_hv_vmm::vcpu::emulated=debug`), as card #1048 read them. Every VM ran
under a memory cap, and the bench refuses a third VM on the host.

Card #1232, one worktree and one target directory a side, the firmware of
J12, the reserved cores of #1205 (no `--cpus`), one VM at a time:

```sh
# X1232f: the boot rows, before and after in turn, eight rounds of one boot a side
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 \
  --suite boot --keep --hv-bin <side>/release/vmlab-hv          # and --vcpus 4
# X1232h: exclusive_loads and exclusive_stores in env.jit_reports of each boot_mips row
# X1232d and X1232e: the tests and K3 at two vCPUs
cargo test --release -p vmlab-hv-vmm --lib -- cpus_count an_exclusive
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv --arch aarch64 \
  --vcpus 2 --repeats 1 --guest debian-13 --suite boot --keep --timeout-scale 4 --hv-bin <after>
```

Card #1284 (F6), one clone and one target directory a side, release and W1
builds of each, the firmware of J12, the reserved cores of #1205 (no
`--cpus`), one VM at a time, every run from the before tree:

```sh
# F6g: the rows, three rounds, the order of the sides turned each round
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1,4 --repeats 1 --guest debian-13 \
  --suite full --keep --hv-bin <side>/release/vmlab-hv
# F6d: epochs_written, epochs_moved, unlinks_dropped, terminal_epoch, entered and links
#      in env.jit_reports of each boot row
# F6e: the profile of P1 to P5 with the W1 build of each side, --vcpus 1 and 4, --suite full
# F6f: the tests, the stress tests of J7 and K3 at two vCPUs
cargo test --release -p vmlab-hv-vmm --lib -- a_write_that_ends_no_code a_store_moves_the_stamps
VMLAB_HV_J7_ROUNDS=10000000 cargo test --release -p vmlab-hv-vmm --lib -- \
  a_cpu_in_chained_code_runs_the_code_that_another_cpu_stored two_cpus_count_under_a_spinlock
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv --arch aarch64 \
  --vcpus 2 --repeats 1 --guest debian-13 --suite boot --keep --timeout-scale 4 --hv-bin <after>
```

Card #1282 (P3-D), one worktree and one target directory a side under `b1282`, the firmware
of cards #1220 and #1232, the reserved cores of #1205 (no `--cpus`), one VM at a time:

```sh
# P3-De: the boot rows, before and after in turn, four rounds of one boot a side
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 \
  --suite boot --keep --hv-bin <side>/release/vmlab-hv          # and --vcpus 4
# P3-Dc and P3-Dd: the heap calls, K2, and K3 at one vCPU
cargo test -p vmlab-hv-tcg-aarch64 --test alloc -- --nocapture
cargo test --release -p vmlab-hv-tcg-jit -p vmlab-hv-tcg-aarch64
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv --arch aarch64 \
  --vcpus 1 --repeats 1 --guest debian-13 --suite boot --keep --timeout-scale 4 --hv-bin <after>
```

Card #1221 (P4-D1), the pin of #1205, one release build of each side, the
firmware of `guest/fetch-firmware.sh aarch64` with its CODE image:

```sh
export VMLAB_HV_FIRMWARE_DIR_AARCH64=<firmware>
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 \
  --suite boot --keep --hv-bin <side>/vmlab-hv      # before, after, after, before; then --vcpus 4
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 \
  --suite full --keep --hv-bin <side>/vmlab-hv      # the same order; sha256_256M is in the full suite
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv \
  --arch aarch64 --vcpus 2 --repeats 1 --guest debian-13 --suite boot --keep --timeout-scale 3 \
  --hv-bin <after>/vmlab-hv
```

Card #1283 (P4-D2), one worktree and one target directory a side under `b1283`, the firmware
of card #1282, the reserved cores of #1205 (no `--cpus`), one VM at a time, every run from the
after tree:

```sh
# P4-D2e: the rows, five rounds, the order of the sides turned each round
python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1,4 --repeats 1 --guest debian-13 \
  --suite full --keep --hv-bin <side>/release/vmlab-hv
# P4-D2b to P4-D2d: the tests, K1 on both helpers, and K3 at one vCPU on the boot and the full suite
cargo test --release -p vmlab-hv-tcg-aarch64 --lib -- crypto
VMLAB_HV_JIT=1 just tcg-a64-lockstep crypto 100000 1
VMLAB_HV_JIT=1 VMLAB_HV_JIT_SHA=0 just tcg-a64-lockstep crypto 100000 1
VMLAB_HV_JIT_CHECK=1 VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv --arch aarch64 \
  --vcpus 1 --repeats 1 --guest debian-13 --suite boot --keep --timeout-scale 4 --hv-bin <after>
# and the same with --suite full
```

# Verification of the riscv64 core, cards C1 (#1251), C2 (#1256), C3 (#1257), C4 (#1276), C6 (#1322), C7 (#1338), C8 (#1323), C8b (#1339), C9 (#1384), C10 (#1385), C11 (#1401), C12 (#1406) and the display (#1442)

Card C3 (F and D) follows the part of C2, and card C4 (privilege, the CSRs,
PMP and translation) is the last part of this file.

The proof of row C1 of `hv/docs/plans/phase-3b-riscv64/DESIGN.md`: the
decoder against the Sail decoder, O1 for the integer group against the Sail
C model, the test suites, and the speed of the model and of the loop. All
numbers come from helios (Ryzen 9 9950X) on 2026-11-28, under the load of
other cards.

## What C1 holds

- `decode.rs` and `compressed.rs`: the opcode map of all of G2 (RV64GC,
  Zicsr, Zifencei, Zihintpause, Zba, Zbb, Zbs and the privileged
  instructions), 16-bit instructions expanded to their 32-bit form.
- `state.rs` and `lift/builder.rs`: the integer registers as slots of the
  typed IR, `x0` a constant, exits with their write-back.
- `lift/`: RV64I arithmetic, M, Zba, Zbb, Zbs, the jumps and branches, all
  pure IR, and the plain loads and stores of a flat address space (a
  misaligned store across a 16-byte granule is split as the model splits
  it).
- `exec.rs`: the run loop of C1. A block (at most 64 instructions, one
  page, an instruction across a page alone) is lifted, pruned, lowered into
  the block form of `vmlab-hv-tcg-ir` and run. M-mode only. `ecall`,
  `ebreak`, an Illegal encoding and every instruction of G2 that C1 does
  not run (CSR, `mret`, `sret`, `wfi`, `sfence.vma`, A, F, D) stop the
  loop at that instruction. Translations are checked against the code
  stamps of the memory, and a store ends its block.
- `oracle/`: the core behind the `StepCpu` seam, the stream generator, the
  regression corpus, and `oracle/rv64-3b.json` (below).

## The oracle configuration

`oracle/rv64-3b.json` is the configuration of the pinned sail-riscv model
(`fc074f99`) for G2, made by `scripts/oracle-config.py` from the model's own
`config/rv64d_v128_e64.json`: privileged ISA 1.12; `medeleg` delegatable
bits `0xb3ff` and `mideleg` `0x222` (no H, no Sscofpmf); V `Disabled`; on: M,
A, F, D, C (Zca, Zcd), B (Zba, Zbb, Zbs), S, U, Zicntr, Zicsr, Zifencei,
Zihintpause, Zihpm, Sv39, Sv48, Svbare, Svade and the properties that add no
instruction (Zic64b, Ziccamoa, Ziccamoc, Ziccif, Zicclsm, Ziccrse, Ssccptr,
Sscounterenw, Ssstrict, Sstvala, Sstvecd); every other extension off (the
script prints the list: H, Zicbo*, Zicfilp, Zicfiss, Zicond, Zihintntl,
Zimop, Zabha, Zacas, Zawrs, Zfa, Zfh, Zfhmin, Zfbfmin, Zcb, Zcmop, Zbc,
Zbk*, Zk*, Zv*, Sdtrig, Sscofpmf, Sstc, Svadu, Svinval, Svnapot, Svpbmt,
Svvptc, Sv57, Smstateen, Ssstateen, Ssqosid and the H family). The adapter
library is built by `just tcg-lockstep-oracle-build`, which needed two
fixes to `crates/vmlab-hv-lockstep/scripts/build-oracle.py` for the CMake of
the toolchain image (no `output` key in `compile_commands.json`) and an
`--opt` flag (the measurements below use `-O2`).

## G2b: the decoder against the Sail decoder

The oracle is the generated Sail decoder of 3a (`ext_decode`,
`ext_decode_compressed`), run by the 3a interpreter. `tests/common/sail.rs`
maps each Sail AST to the instruction that `decode.rs` must give; a
constructor outside G2 must decode as Illegal. Three constructors of
extensions outside G2 name encodings that G2 holds as HINTs and map to
them: `NTL`, `C_NTL` (an `add` to `x0`), `LPAD` (an `auipc` to `x0`) and
`ZICBOP` (an `ori` to `x0`).

- `tests/decode_sail.rs`, in `just ci::check`: every one of the 49,152
  16-bit words, and the fixed 32-bit set (every mnemonic of G2 with its
  operand fields empty, full, one field full, and four random fills; every
  major opcode and funct3 with funct7 0, 1, 0x20, 0x7f and a random one;
  1,000 random words): no difference.
- The decoder test found five differences while it was written, each fixed
  in `decode.rs`: the rs2 field of a CSR instruction and of a fence is
  not an operand, and `fence.tso` needs `x0` in rd and rs1 (else it is a
  plain `fence`).
- `just tcg-rv64-decode-sweep` (`fields=true`): every combination of
  opcode, funct3, funct7 and the rs2 field, 1,048,576 32-bit words, with rd
  and rs1 varied: no difference.

## O1: the integer group against the Sail C model

`just tcg-rv64-lockstep group=integer per_form=100000 seed=1`: streams of
512 instructions, 16-bit and 32-bit mixed (one 16-bit form for each of
nineteen shares of a quarter of the stream), boundary values in the
registers and immediates, every branch and jump forward inside the stream,
compared after every instruction: the PC, `x1` to `x31`, the privilege,
`mcycle`, `minstret` and the ordered physical writes.

- seed 1: 29,212 streams, 13,496,237 instructions, no difference, 299.5 s.
  Every one of the 112 forms (94 mnemonics of 32 bits, 18 forms of 16 bits)
  ran at least 100,000 times: the least were `sh2add` 100,011 and `xor`
  100,002; `c.jalr` (c.jr and c.jalr) 332,671.
- seed 2, 2,000 per form: 7,480 streams, 3,457,205 instructions, no
  difference.
- The executed encodings of the three boots (M2), recorded again for this
  card with `measure/probe.py` and the plugin of 1242 on QEMU 11.1.3, the
  CPU of M2, one vCPU, to agent ready (Debian 13: 258,511 distinct
  encodings, 23.62e9 instructions; Fedora 42: 295,696, 35.67e9; Ubuntu
  24.04: 318,193, 37.45e9): 595,962 distinct encodings together, of which
  430,766 are in the integer group (190,186 straight-line, run in streams
  of 400 from random registers; 240,580 jumps and branches, each one step
  from random registers) and 165,196 are outside it (loads, stores, A, F,
  D, system). `rv64_lockstep --encodings ... --seed 3`: 430,766
  instructions in lockstep, no difference, 185.3 s. 81 forms of the group
  occur in the boots. The 31 mnemonics of the group that no boot executed
  (`andn`, `orn`, `xnor`, `max`, `maxu`, `min`, `minu`, `rol`, `ror`,
  `rolw`, `rorw`, `sext.b`, `sext.h`, `zext.h`, the six `sh*add` forms,
  `slli.uw`, the eight Zbs instructions, `mulhsu` and `fence.tso`) are
  covered by the streams above.

`oracle/corpus.txt` holds 48 streams (seed 7, 400 instructions each) with
the state the Sail C model ended in. `tests/corpus.rs` replays them in
`just ci::check` and checks that the corpus holds every mnemonic of the
group and the 16-bit forms. `tests/lockstep_model.rs` runs four streams in
lockstep against the model as the 3a interpreter runs it, live in
`just ci::check`.

## The test suites

`just tcg-rv64-corpus` builds riscv-tests (`3df703cd`) rv64ui, rv64um and
rv64uc under `corpus/env/riscv_test.h` (no CSR, no trap, the end through
`tohost`) and riscv-arch-test (`eb66181d`) I, M, C and B (Zba, Zbb, Zbs)
without a trap handler, under `corpus/arch/model_test.h`, and runs each in
lockstep against the Sail C model until it writes `tohost`.

- 206 ELFs, 206 pass, 636,458 instructions in lockstep, no difference.
- Not built, 16: 12 tests of Zcb and 3 of Zbc (not in G2), and C
  `cebreak-01` (it needs the trap handler and the model's string output,
  card C4).
- The arch-test assertion macro is empty: the generated tests of the B
  group carry placeholder values in it (`andn-01` expects 0x1 where the
  result is 0xff..fe), and the suite at this commit ships no reference
  signatures. The check of an arch test is the lockstep against the Sail
  model, the model its references come from.
- `rv64ui-ma_data` found the one semantic difference of the run: the model
  makes a misaligned store across a 16-byte granule as aligned pieces, each
  its own physical write. `exec.rs` now does the same, and the test passes.
  Card C2 owns the misaligned cases in full.

## Speed

`examples/rv64_speed.rs` under `scripts/pinned.py`, the reserved-core pin
of card #1205 (`bench/lib.py` `reserve_cores(1)`): cores [15, 31] and
[14, 30], `chosen: loaded` (no two cores were free; busy 0.17 to 0.41 at
the choice), `reserved_busy_cpus` 2.55, `other_busy_cpus` 16.02 of 28. One
run, so read it as an upper bound on the time.

| Side | Workload | Instructions | Time | Speed |
|---|---|---|---|---|
| Sail C model (`-O2`) | three-instruction loop | 3,000,000 | 22.89 s | 0.131 MIPS |
| Sail C model (`-O2`) | 2,000 integer streams | 923,687 | 12.82 s | 0.072 MIPS |
| Run loop of C1 | three-instruction loop | 60,000,000 | 0.778 s | 77.1 MIPS |
| Run loop of C1 | 2,000 integer streams, each run once | 923,687 | 0.715 s | 1.3 MIPS |

- The lockstep runs both sides and compares the state after every step:
  45,064 steps/s in the 100,000-per-form run. The Sail model is the cost,
  so a run of 13.5 million instructions takes five minutes, and the
  merge bar replays the stored corpus instead (R9).
- The streams run once each, so their speed is that of the translation. The
  loop speed is the block form's interpreter over this loop's lookup and
  stamp check of each block; the fast paths are card C8's.
- No path that existed before C1 changed (the new crate is used by nothing
  yet, and `build-oracle.py` is a tool), so there is no before and after
  of an existing bench row.

## Sources

L1 (the `ast` clauses and the configuration of the pinned sail-riscv), L2
(the opcode tables and the instruction descriptions of the RISC-V
Instruction Set Manual, volumes I and II), L6 and L7 (built at test time,
never committed). Not read: QEMU (X1), Unicorn or any GPL emulator (X2).
QEMU ran only as a program, for the boot encodings of M2.

# Card C2 (#1256): loads, stores and the A extension

The proof of row C2: O1 for the memory group with the physical writes
compared, `rv64ua`, and the stress test of `lr`, `sc` and the AMOs on two
threads over `SharedMemory`. All numbers come from helios on 2026-11-29
(AEST), under the load of other cards.

## What C2 holds

- `exec.rs`: an instruction of A ends its block (`Stop::Atomic`, which the
  loop never returns) and runs in the loop as one step (G9). `lr` reads
  through `Memory::load_reserved` and keeps the generation it returns. `sc`
  matches the reservation by its set of 8 bytes (`reservation_set_size_exp`
  3, `require_exact_reservation_addr` false), stores through
  `Memory::store_conditional`, gives 0 or 1, and ends the reservation. An
  AMO is one `compare_and_store`, again until no write came between its read
  and it. A store or an AMO of the hart keeps its reservation
  (`invalidate_on_same_hart_store` false): an intact reservation takes the
  new generation under the memory's transaction lock. A write of another
  hart into the granules ends it.
- The order of the model (L1: `STORECON`, `vmem_write_addr`): the alignment
  first, so a misaligned `lr` is a load access fault and a misaligned `sc`
  or AMO a store/AMO access fault (`misaligned.lrsc` and the `amo` of the
  RAM region of `rv64-3b.json`), then the reservation. C2 has no trap entry:
  the fault stops the loop at the instruction with its address, as a refused
  access does. The trap is card C4's.
- Misaligned loads and stores as the model makes them in bare mode: a store
  inside a granule of 16 bytes is one write, one across a granule is aligned
  pieces in increasing order (C1's `store`, now checked in full by the
  streams). `vmem_write_addr` splits an access at a page only under
  translation (`is_vmem_active`), which card C4 must add.
- `fence`, `fence.tso` and `pause` change nothing: the loop makes each
  access as one call in program order. `fence.i` ends its block, and the
  code stamps decide whether a translation is still valid.

## A fix to the Sail C oracle

The adapter of `vmlab-hv-lockstep` (`native/oracle.cpp`) ran the model on
the default `PlatformInterface`, whose `match_reservation` is always false:
every `sc` of the model failed, and the first memory stream diverged at its
first `sc` that should succeed. The adapter now holds the reservation as
the C emulator of sail-riscv does (`ModelImpl` of
`c_emulator/riscv_model_impl.cpp`, read in the toolchain image), configured
from `platform.reservation` of the configuration. The library was rebuilt
with `just tcg-lockstep-oracle-build`. The C1 runs did not touch it (the
integer group has no `sc`).

## O1: the memory group against the Sail C model

`just tcg-rv64-lockstep group=memory per_form=100000 seed=1`
(`stream::Group::Memory`): streams of 512 accesses. Each access follows an
`auipc`/`addi` pair that points it into a data window of 256 random bytes
after the code, aligned to 16; plain loads and stores at any offset half of
the time, `lr`, `sc` and the AMOs aligned. Three in four `lr` have an `sc`
one to three items later: at the address of the `lr` (most), at another
word of its set, or at another set. A `fence.i` item stores a new `addi`
into the next instruction slot with `sw` and runs it. One in four accesses
is 16-bit: `c.lw`, `c.ld`, `c.sw`, `c.sd` and the four `sp` forms, each its
own form in the counts. Compared after every instruction: the PC, `x1` to
`x31`, the privilege, `mcycle`, `minstret` and the ordered physical writes.

- seed 1: 9,966 streams, 15,109,544 instructions, no difference, 320.2 s
  (47,182 lockstep steps/s). Every form ran at least 100,000 times: the
  least were `lhu` 100,006 and `amomind` 100,046; the 16-bit forms 154,055
  (`c.sd`) to 155,251 (`c.sw`); `sc.d` 172,880, `sc.w` 173,452.
- seed 2, 2,000 per form: 207 streams, 314,028 instructions, no difference.
- What the streams hold, counted on the core over 2,000 of them: 25,721
  `sc` that stored and 43,835 that failed; 165,732 misaligned loads and
  stores, 55,545 of them across a granule of 16.
- The executed encodings of the three boots (C1's list, 595,962 distinct
  encodings): 163,971 are in the memory group. `rv64_lockstep --group memory
  --encodings ... --seed 3` runs each as one step from random registers,
  its base register pointing it into a data window (an `sc` after an `lr x0`
  of its address, two steps): 164,379 instructions, no difference, 126.5 s.
  No boot encoding of the group has `x0` as its base. The seven mnemonics
  of the group that no boot executed (`amomin.w`, `amomax.w`, `amomin.d`,
  `amomax.d`, `amominu.w`, `amominu.d` and `fence.tso`) are covered by the
  streams above.

`oracle/corpus-memory.txt` holds 40 streams (seed 7, 100 accesses each,
11,782 instructions) with the state the Sail C model ended in and its 2,786
ordered writes (a `writes` line, new in the corpus format). `tests/corpus.rs`
replays them in `just ci::check`, compares the writes, and checks that the
corpus holds every mnemonic of the group and the eight 16-bit forms.
`tests/lockstep_model.rs` runs four memory streams live against the 3a
interpreter in `just ci::check` (`Group::MemoryExact`: the 3a interpreter
matches a reservation by its exact address, so these streams have no `sc` to
another word of the set).

## The test suites

`just tcg-rv64-corpus` now builds rv64ua of riscv-tests and A of
riscv-arch-test too. 243 ELFs, 243 pass, 662,962 instructions in lockstep
against the Sail C model, no difference. New in C2: rv64ua 19 of 19
(`lrsc` 6,207 instructions in lockstep, the AMO tests 29 to 44 each) and
riscv-arch-test A 18 of 18 (1,094 instructions each). The 16 not built are
C1's.

## The stress test

`tests/atomics.rs`, in `just ci::check`: two harts on two threads over one
`SharedMemory`, each 20,000 times an `amoadd.d` on one counter, an `lr.d`/
`sc.d` loop on a second, a spinlock of `amoswap.w` around a plain `ld`,
`addi`, `sd` on a third, and an `amoor.w` of its own bit. Every counter ends
at 40,000, the lock free and the bits 3. The same file tests the rules of
the reservation that a lockstep of one hart cannot show (a write of another
hart ends it) and the access fault of a misaligned `lr`, `sc` and AMO.

## Speed

`examples/rv64_speed.rs` under `scripts/pinned.py`, before (the merge base
`529bb9b0` of `next`) and after, two runs each, alternating. Pin: cores
[15, 31] and [14, 30], `chosen: free`, `reserved_busy_cpus` 1.00 to 1.03,
`other_busy_cpus` 5.6 to 6.6 of 28.

| Workload | Before | After |
|---|---|---|
| Run loop, three-instruction loop (60,000,000) | 90.8, 87.9 MIPS | 89.3, 90.1 MIPS |
| Run loop, 2,000 integer streams (923,687) | 1.4, 1.4 MIPS | 1.4, 1.4 MIPS |
| Run loop, load, store and AMO loop (12,000,000) | none | 34.6, 35.2 MIPS |
| Run loop, 2,000 memory streams (3,031,990) | none | 3.0, 3.1 MIPS |
| Sail C model, loop (3,000,000) | 0.157, 0.161 MIPS | 0.159, 0.161 MIPS |
| Sail C model, integer streams | 0.085, 0.086 MIPS | 0.087, 0.087 MIPS |

The integer rows did not change. The memory loop ends a block at its store
and at its AMO, so it runs at a third of the integer loop; the fast paths
and the AMOs as direct helper calls are card C8's (G8d).

## Left to later cards

- C4: the trap entry for the access faults above (and its `mtval`), the
  page split of a misaligned access under translation, `MPRV`.
- C8: the AMOs, `lr` and `sc` as direct calls of compiled code in place of a
  block end, and the stress test with the JIT on.
- The reservation generation of a memory that hands out host pages
  (`vcpu/guest_bus.rs`) is that memory's own; C6 runs this core on it.

## Sources

L1 (sail-riscv: the `LOADRES`, `STORECON` and `AMO` clauses of `execute`,
`vmem_read_addr` and `vmem_write_addr` in the IR of 3a, and
`c_emulator/riscv_model_impl.cpp` and `riscv_platform_if.cpp` in the
toolchain image) and L2 (volume I, the A extension). riscv-tests rv64ua and
riscv-arch-test A (L6, L7) were built at test time and not committed. Not
read: QEMU (X1), Unicorn or any GPL emulator (X2).

# Card C3 (#1257): F and D

The proof of row C3 of the design: O1 for the FP group with `fcsr` and
`mstatus` compared, in all five rounding modes, `rv64uf` and `rv64ud`, and
riscv-arch-test for F and D. All numbers come from helios on 2026-11-28,
under the load of other cards.

## What C3 holds

- `state.rs`: `f0` to `f31` (raw, a single NaN-boxed), `fcsr` (`frm` and
  `fflags`) and `mstatus` as register slots 32 to 65 of the blocks, so the
  lifters read and write them as they do the integer registers. `mstatus`
  is one stored value that the core of C3 only reads and sets FS and SD in.
  Its reset value is the model's (SXL and UXL of RV64, FS Off).
- `helpers/fp.rs`: one pure helper for every SoftFloat operation (the
  RISC-V specialisation that `vmlab-hv-tcg` vendors and the Sail model of
  3a calls, picked by the index of the model's `riscv_*` name, which
  `vmlab-hv-tcg` now exports), and `fmin`/`fmax` and `fclass` as the model
  writes them. The rounding mode is an argument and the flags are bits of
  the result (G3c).
- `lift/fp.rs`: the lifters of all of F and D, the compressed FP loads and
  stores (`c.fld`, `c.fsd`, `c.fldsp`, `c.fsdsp`, expanded to `fld` and
  `fsd`), and `csrrw`, `csrrs`, `csrrc` and their immediate forms on
  `fflags`, `frm` and `fcsr`, which end their block (G3d). The accrual of
  the flags and FS are pure IR: FS becomes Dirty on a write of an FP
  register, on an accrual that changes `fflags` (the `Fflags_Dirty_Precise`
  policy of `rv64-3b.json`), and on every write of an FP CSR, as the
  model's `dirty_fd_context` does (R7). Two guards stop at the instruction
  with Illegal: FS Off (checked once per block, because nothing inside a
  block can turn it off), and the dynamic rounding mode with a reserved
  `frm`.
- `exec.rs`: the block form's `Call` and `Guard` operations in the loop.
- `oracle/`: the FP group of the stream generator (below), the FP state in
  the `StepCpu` seam, the FP fields of the regression corpus, and the
  rounding modes counted on the path of each stream.

What C3 leaves to C4: the trap entry (an FP instruction while FS is Off,
and a reserved `frm` under the dynamic mode, stop the loop as Illegal
instead of trapping), CSR accesses to `mstatus` itself, and the CSR store
that `mstatus` and `fcsr` move into.

## O1: the FP group against the Sail C model

The streams (`oracle::stream::fp_stream`): 512 instructions of F and D,
one in eight a compressed load or store and one in twelve an access of
`fflags`, `frm` or `fcsr`; every rounding mode field (the five modes and
the dynamic one) at random; the FP registers and a data window of 1 KiB
after the code filled with boundary values of singles and doubles (zeros,
infinities, quiet and signalling NaNs, subnormals, the greatest finite,
the powers of two at the integer bounds), boxed singles and singles under
a wrong box; `frm` one of the five modes and FS Initial, Clean or Dirty at
the start. No CSR access leaves a reserved value in `frm`. Compared after
every instruction: the PC, `x1` to `x31`, `f0` to `f31`, `fflags`, `frm`,
`fcsr`, `mstatus`, `mcycle`, `minstret` and the ordered physical writes.

- `just tcg-rv64-lockstep group=fp per_form=100000 seed=1`: 22,538 streams,
  11,699,174 instructions, no difference, 426.3 s. Every one of the 70
  forms (62 mnemonics of F and D, the six CSR forms, `c.fld` and `c.fsd`)
  ran at least 100,000 times, the least `flw` 145,807; `c.fld` 721,376 and `c.fsd` 720,399.
  The rounding modes, in the field: RNE 884,391, RTZ 884,100, RDN 883,516,
  RUP 883,862, RMM 885,057; dynamic under `frm`: RNE 446,360, RTZ 114,492,
  RDN 114,693, RUP 100,006, RMM 107,383.
- seed 2, 2,000 per form: 478 streams, 248,207 instructions, no
  difference.
- The executed encodings of the three boots (the list of C1, M2): 856 are
  in the FP group, each run one step from random registers, FP registers
  and `fcsr` with FS on, the base register of a load or a store set so that
  the access lands in the image: no difference. They are 39 forms: the
  boots execute D far more than F (`fld` 197, `fsd` 118, `c.fsd` 100,
  `c.fld` 86), and no `fsqrt`, fused multiply-add of F, `fmax`, `fsgnjn` or
  `fclass`; those are covered by the streams above.

`oracle/corpus-fp.txt` holds 48 streams of seed 1 with the state the Sail C
model ended in, the FP registers, `fcsr` and `mstatus` included, and the
model's ordered writes (the corpus format of C2). It was made again after
the merge of C2, with the adapter library built from the merged source:
the same 48 streams, and seed 2 (248,207 instructions) and the 856 boot
encodings again without a difference.
`tests/corpus.rs` replays them in `just ci::check` (48 cases, 24,921
instructions, 71 forms) and checks that they hold every form of the group.
`tests/lockstep_model.rs` runs four FP streams in lockstep against the
model as the 3a interpreter runs it, live in `just ci::check`. The model
of 3a, built with more extensions, agrees on all of them.

No difference was found while this card was written: the first lockstep
run of the group, 121,522 instructions, had none. The two sides share
SoftFloat 3e with the RISC-V specialisation, so the lockstep tests the
lifters, the NaN boxing, FS and `fcsr`, and not SoftFloat itself.

## The test suites

`just tcg-rv64-corpus` builds and runs `rv64uf` and `rv64ud` of
riscv-tests under `corpus/env/riscv_test.h`, whose `RVTEST_RV64UF` now
does nothing, and riscv-arch-test F and D from copies of their sources
without `RVTEST_FP_ENABLE()`. Both set FS with a CSR access to `mstatus`,
which is C4's; the lockstep starts every ELF with FS Initial and `fcsr`
zero instead, and compares `fflags`, `frm`, `fcsr` and `mstatus` after each
instruction.

- 274 ELFs, 274 pass, 663,675 instructions in lockstep, no difference. The
  68 of C3: `rv64uf` 11 (1,702 instructions), `rv64ud` 12 (2,706),
  riscv-arch-test F 18 (9,610) and D 27 (13,199).
- riscv-arch-test at `eb66181d` has in `rv64i_m/F` and `rv64i_m/D` only the
  instructions that RV64 adds (`fcvt.l`, `fcvt.lu`, the conversions from
  64-bit integers, `fmv.x.d`, `fmv.d.x`). The tests of the other F and D
  instructions are under `rv32i_m` with RV32 signatures and are not built.

## Speed

`examples/rv64_speed.rs` under `scripts/pinned.py` (the reserved-core pin
of #1205), three runs each of the base commit (`10042c7e`) and of C3,
alternating, the host busy with 7.6 to 12.4 other CPUs. The pin was
`free` in four runs and `loaded` in two (before 3, after 2):

| Workload | Before (3 runs) | After (3 runs) |
|---|---|---|
| Core, three-instruction loop | 79.8, 76.0, 81.1 MIPS | 85.3, 86.7, 91.3 MIPS |
| Core, 2,000 integer streams, each once | 1.3, 1.4, 1.4 MIPS | 1.3, 1.4, 1.4 MIPS |
| Core, 2,000 FP streams, each once | (none) | 0.4, 0.5, 0.5 MIPS |
| Sail C model, FP streams | (none) | 0.044, 0.046, 0.046 MIPS |

The integer paths did not slow down: the new slots are inputs of a block
only where it reads them. The FP streams run once each, so their speed is
that of the translation, with a helper call for every operation.

## Sources

L1 (`fext_insts.sail`, `dext_insts.sail`, `fdext_regs.sail`,
`fdext_control.sail`, `zcd_insts.sail`, `float_classify.sail`,
`softfloat_interface.sail` and `mstatus` in `sys_regs.sail` of the pinned
sail-riscv), L2 (volume I, the F and D extensions and Zicsr; volume II,
`mstatus`), L6 and L7 (built at test time, never committed), L9 (the
vendored SoftFloat, unchanged). Not read: QEMU (X1), Unicorn or any GPL
emulator (X2).

## What C5 holds

Card #1277. A flat backend of `bench/` for the new core beside the two of
3a (`interpreter`, `interpreter-specialized`): `interpreter-block`
(`bench/micro_rv64.py`), which runs the flat images of `bench/rv64` on
the run loop of this crate, the interpreter of the block form, through
`examples/rv64_flat.rs`. The images and the workload keys are those of
QEMU's flat rows, so `just bench-report` sets the two side by side. The
QEMU baseline of the three templates is in the same history.

- `rv64_flat` loads the image at 0x80000000 in 16 MiB of RAM and runs it in
  M-mode from its first word. A run ends with the image's HTIF exit store
  to `tohost`: CoreMark's image stops at the `ecall` after it, and the loop
  image is given its exact count as the budget. A run that ends otherwise,
  or with an exit code other than 0, fails.
- CoreMark's own checksums: `bench/rv64/coremark.c` returns non-zero unless
  the list, matrix and state CRCs are 0xe714, 0x1fd7 and 0x8e3a and the
  error count is 0, and the image stores that as its exit code. All six
  CoreMark runs of the new core below exited with 0, as did every QEMU run
  (QEMU fails a non-zero exit in `micro.measure_qemu`).
- The count of the loop is the known 30,000,008 on every run. CoreMark
  retires 304,258,501 instructions on every run (the 3a count, 304,258,499,
  stops at the store; this one includes the two instructions to the
  `ecall`).
- The flat QEMU rows take their instruction count from this core now. The
  3a `interpreter-specialized` count of CoreMark ran for more than 20
  minutes on helios without an end (6 s in its October row), so it was
  stopped and not used. Why the 3a path is that slow now is not looked at
  here.
- `--qemu-cpu` takes a riscv64 VM template (`bench/run.py`), and `lib.qemu_cpu`
  keeps the rows of each riscv64 model apart, as it does for aarch64: `max`
  stays the baseline of a template, `rv64` that of `flat-rv64gc`.
- The QEMU flat rows and `interpreter-block` take the bench's reserved
  whole core (`lib.reserve_cores`, card #1205), and each row of the new
  core records the host load of each repeat.

### Flat rows (pinned, measured)

helios, pin 14-15,30-31 (`chosen: free`), 2026-11-29. Three repeats for
the new core, 15 for QEMU (`micro.FLAT_QEMU_MIN_REPEATS`), QEMU 11.1.3 on
`spike` with `-cpu rv64`, its startup median (31.2 ms) taken off each wall.
Other busy CPUs during the new core's repeats: 3.6 to 10.4 of 28.

| Workload | New core, 07:35 (median) | New core, 08:46 (median) | QEMU, 07:58 (median) | QEMU, Oct (`E2`) |
|---|---|---|---|---|
| CoreMark, 1,000 iterations | 3.346 s, 90.9 MIPS | 3.396 s, 89.6 MIPS | 0.0876 s, 3,475 MIPS | 4,082 MIPS |
| Scalar loop, 30,000,008 | 0.368 s, 81.5 MIPS | 0.385 s, 77.9 MIPS | 1.8 ms (spread 9.7 ms) | 6,346 MIPS |

- CoreMark on the interpreter of the block form is 38 times slower than
  QEMU's TCG today (3,475 MIPS against 90), and 45 times against the 4,082
  of E2. It is 1.8 times the 51 MIPS of the 3a interpreter of the Sail IR.
- QEMU runs the loop in about 2 ms, below the jitter of its own 31 ms
  startup: its net median is not a measurement (two of 15 repeats were
  negative in the run before). Against E2's 6,346 MIPS the loop is about 80
  times slower. A QEMU loop row needs more iterations than the 3a key allows.
- Both rows are far from D1. The fast paths are card C8's (the JIT forms).

### QEMU baseline of the three templates (pinned, measured)

`bench/run.py --backend qemu --arch riscv64 --suite boot --vcpus 1,2
--repeats 3 --qemu-cpu CPU --guest G`, boot to agent ready, a fresh
overlay per repeat, QEMU 11.1.3, vmlab's argv, EDK2 of the host, pinned by
`lib.reserve_cores`. The CPU of M2 is
`rv64,h=off,zbc=off,zfa=off,zawrs=off,zicbom=off,zicbop=off,zicboz=off,sstc=off,svadu=off,svvptc=off,zihintntl=off,sv57=off,sdtrig=off`.
Median (spread) of three repeats, seconds. The pin was `free` for ten rows
and `loaded` for two (fedora-42 on M2 at 2 vCPUs, ubuntu-24.04 on `max` at
1 vCPU). Other busy CPUs: 3.8 to 11.4 of 28.

| Template | CPU of M2, 1 vCPU | CPU of M2, 2 vCPUs | `max`, 1 vCPU | `max`, 2 vCPUs |
|---|---|---|---|---|
| debian-13 | 25.20 (3.36) | 20.21 (2.58) | 49.19 (7.98) | 36.31 (0.84) |
| fedora-42 | 54.85 (3.74) | 41.53 (4.95) | 102.41 (18.33) | 72.37 (9.56) |
| ubuntu-24.04 | 53.01 (22.10) | 36.33 (3.64) | 74.60 (5.54) | 56.29 (11.66) |

- M3a holds with three repeats taken in the same load: `max` takes 1.95,
  1.87 and 1.41 times as long as the CPU of M2 at one vCPU, and 1.80, 1.74
  and 1.55 times at two. The faster column, the CPU of M2, is the yardstick.
- Debian on `max` at one vCPU (49.19 s) is within the noise of its October
  row (52.36 s); `bench-check` finds no regression.
- One ubuntu-24.04 repeat on the CPU of M2 at one vCPU took 71.2 s against
  49.1 and 53.0: the spread of that row is that repeat.

### Sources

No source of the table L was read for this card. CoreMark is the pinned
revision that the bench already used. QEMU ran as a program only (X1), and
no GPL emulator was used (X2).

# Card C4 (#1276): privilege, the CSRs, PMP and translation

The proof of row C4 of the design: O1 for the privileged group (O1, step
5), `rv64mi` and `rv64si`, a row and a test for each of the 104 CSRs that
the boots touch, and the unit tests of the TLB rules. All numbers come from
helios on 2026-11-29 (AEST), under the load of other cards.

## What C4 holds

- `csr.rs`: one table of every CSR of the hart (`TABLE`: number, name,
  access rule), the storage of the machine and supervisor CSRs (`Csrs`),
  and reads and writes as the model's `read_CSR` and `write_CSR` make them
  under `rv64-3b.json`: the WARL masks of `mstatus` (MPP 2 becomes U, SD
  from FS), `sstatus`, `sie` and `sip` as views of the machine registers
  through `mideleg`, `mideleg` 0x222 and `medeleg` 0xb3ff, `mtvec` and
  `stvec` (a reserved mode keeps the old mode), `mcause` and `scause` (a
  code that the hart cannot raise keeps the old value; `scause` takes every
  code up to 31), `xepc` without bit 0, `satp` (Bare, Sv39 and Sv48; Sv57
  and Sv32 leave it as it was), PMP (16 entries, a locked entry and the
  address below a locked TOR stay, W without R clears R, W and X), the
  counter enables, `mcountinhibit` (TM read-only zero), the 29 HPM
  counters and events (they hold what is written and count nothing), and
  `menvcfg` and `senvcfg` (FIOM alone). The access rule of `check_CSR`:
  the privilege bits of the number, the read-only bits against a write,
  the counter enables, FS for the FP CSRs, and TVM for `satp` in S-mode.
- `trap.rs`: the target of an exception (`medeleg`, never below the mode
  it is raised in), the interrupt that is taken (`mideleg`, the global
  enables of the model's `getPendingSet`, the order MEI, MSI, MTI, SEI,
  SSI, STI), the entry into M or S (vectored for interrupts), `mret` and
  `sret` (TSR, MPRV cleared below M), and `Lines`: the interrupt inputs as
  levels (MSIP, MTIP, MEIP, SEIP and the platform's SSIP) and the clock
  that `time` reads. MSIP and MTIP are copied into the stored `mip` at the
  start of each step; MEIP, SEIP and SSIP of the platform are added at the
  dispatch and at a read by an instruction, as on the model, and are not
  stored (the model's CSR snapshot of `mip` leaves them out).
- `pmp.rs`: the check of an access (a partial match refuses, M is bound by
  locked entries only, no match allows M alone) and the rights of a whole
  page for the fill of a TLB entry, or none when the entries split the page.
- `mmu.rs`: the walk of Sv39 and Sv48 with the level count as data (a
  non-canonical address, V clear, W without R, a bit of 63 to 54 set, A,
  D or U in a pointer, a misaligned superpage: a page fault; a PTE read
  that PMP at S-mode or the memory refuses: an access fault of the
  access), the permission of a leaf (U, SUM never for a fetch, MXR, A and D
  as Svade asks: a page fault when one is clear), and two TLBs of
  `vmlab-hv-tcg` (E3c): M-mode, and S and U together. An entry keeps the
  leaf flags and the PMP rights of its physical page, so a change of mode,
  `SUM`, `MXR` or `MPRV` flushes nothing; an entry made in Bare serves only
  in Bare. A PMP write flushes both TLBs; `sfence.vma` drops every entry,
  those of an address (the whole mapping that holds it), or those of an
  ASID that are not global; a write of `satp` flushes nothing, as on the
  model. In front of the TLB, the last translation of each kind of access
  until the next flush. PMP for a misaligned access that the model splits
  is checked piece by piece, and the fault names the first refused piece.
- `exec.rs`: every fetch, load, store and AMO is translated (`MPRV` with
  MPP for loads, stores and AMOs, the model's `effectivePrivilege`); an
  access that crosses a page under translation is two accesses, the first
  written before the second is translated; a fetch that crosses a page
  translates its second half for its own page, alone in its block (R6);
  blocks are found by their virtual and physical PC and are not kept
  across a page boundary or on a page that PMP splits. The traps are taken
  (`Exit::Trap` returns them instead under `trap_exits`, for flat
  programs). CSR accesses other than the FP ones, `mret`, `sret`, `wfi` and
  `sfence.vma` end their block and run in Rust (G3d); `time` too, for now
  (C8 makes it a helper, G7c). `wfi` with no enabled interrupt pending is
  `Exit::Wait`, and the hart retires it when one is pending, as the model
  leaves its wait. `mcycle` counts every step of the model (a trap, an
  interrupt and a step of a wait included), `minstret` every retired
  instruction, both under `mcountinhibit`; a write of `minstret` does not
  count its own instruction, a write of `mcycle` does. Unknown is loud
  (G3e): an encoding outside G2 and a CSR without a row trap and are kept
  in `Cpu::unknown` for the VMM's log.
- The A extension in C4's order: a misaligned `lr` or `sc` faults before
  its translation, a misaligned AMO after it (the `amo` of the RAM region);
  an `sc` without a reservation still faults outside RAM.

## Two changes to `rv64-3b.json`

`scripts/oracle-config.py` now writes `mutable_misa` false for every
extension (a write of `misa` changes nothing, as QEMU's `misa` without
`misa-w`) and `mstatus.vs_legal_states` `ExtContext_Off` (VS read-only
zero: no V, as QEMU without V). The model's default left VS writable. The
earlier corpora replay unchanged: they compare neither.

## The model decides (R3)

Choices that the specification leaves open and that the core takes from the
model, for the boot lockstep of C7 to list where QEMU differs: A and D are
Svade (a page fault, no hardware update); `mip` as a CSR snapshot leaves
out MEIP and the platform's SEIP and SSIP (an instruction's read of `mip`
and `sip` has them); `wfi` in M and S waits also under TW (the model checks
TW only when a wait times out, which never happens in a lockstep); a
misaligned load or store is split at the 16-byte granule and checked by PMP
piece by piece; `misa` is RV64 with A, B, C, D, F, I, M, S, U
(0x800000000014112f); `mvendorid`, `marchid`, `mimpid`, `mhartid` and
`mconfigptr` read zero.

## The stream generator of the privileged group

`oracle::privileged`: a stream is a chain of 24 items. Each item has a setup
in M-mode that writes a random configuration (`mtvec` at the next setup,
vectored or not, `stvec` at a stub of `ebreak`, `satp` with one of an Sv39
and an Sv48 tree that map the same addresses alike or Bare or a refused
mode, PMP entries, `medeleg` and `mideleg`, `mie`, `mip`, the timer through
the CLINT, the interrupt generator of the model's platform, the counter
enables, `mstatus`) and leaves with `mret` into its body in M, S or U. A
body starts with one of the 13 forms of the group, each as often (the six
CSR forms on any CSR number of the table, the probes of the boots and
numbers that no CSR has, `ecall`, `ebreak`, `c.ebreak`, `mret`, `sret`,
`wfi`, `sfence.vma`), then up to five more of them, loads, stores and AMOs
through a data window across two pages that the trees map in either
order or not at all, through a 2 MiB mapping and a misaligned one, at
addresses outside the memory map, and illegal words; it ends with `ecall`.
The code pages are user pages or not, some without X or A, some at copies
in other physical pages, one sometimes unmapped, and bodies start just
before a page boundary so that 32-bit instructions cross it. Interrupts
come from both sides at the same step: the timer of the CLINT (armed a few
steps into a body that waits) and the levels of the interrupt generator,
which `oracle::Platform` keeps for this core as the model keeps them.

What a stream keeps away from, and why, is in the head of the module: no
access reaches RAM outside the image (the model would read outside it), the
page tables never change, every PMP and `satp` write is followed by
`sfence.vma` (the model's TLB keeps translations that PMP now refuses, or
of the old tree, until the fence, as the architecture allows), no PMP entry
is locked, the CSRs that hold an address take whole values of the stream,
and a body never sets MPP to M or SPP to S. Each of these was found as a
divergence or a stream that does not end while the generator was written;
the core differences found are below.

## O1: the privileged group against the Sail C model

Compared after every step: the PC, `x1` to `x31`, `f0` to `f31`, the
privilege, the ordered physical writes, and 50 CSRs (`PRIVILEGED_CSRS`:
the FP CSRs, every supervisor and machine CSR with a write clause in the
model, `pmpcfg0`, `pmpcfg2`, `pmpaddr0` to `pmpaddr15`, `mcycle`,
`minstret`, `mhpmevent3`, `mhpmcounter3`). The adapter of the oracle now
accepts that set (`native/oracle.cpp`) and reads only the CSRs that the
initial state of a run names (`sail.rs`).

- `just tcg-rv64-lockstep privileged 100000 1` (core and generator of
  `0e36a7e3`): 126,472 streams, 115,207,377 steps, no difference, 2,942.5 s
  (39,152 lockstep steps/s). Every form of the group ran at least 100,000
  times: `wfi` 100,000 (a run ends when the last form reaches the count),
  `csrrwi` 108,245, `csrrsi` 108,686, `c.ebreak` 112,879, `sret` 130,104,
  `ecall` 159,603, `ebreak` 524,301, `csrrs` 1,170,853, `sfence.vma`
  2,219,403, `csrrci` 3,143,889, `mret` 3,161,078, `csrrc` 3,166,775,
  `csrrw` 21,379,333. On the same path: 1,908,067 steps that took a trap
  without an instruction (an interrupt, a fetch fault), 764,815 steps of a
  wait in `wfi`, 14,158,074 `ld` and 2,467,295 `sd` (the constants and the
  timer of the setups, and the accesses of the bodies), the other loads,
  stores and AMOs of the bodies 1,290 to 1,468 each.
- Seed 5, 10,000 per form, the core of `2488f8ca` (the last change to the
  core; `67966494` only formats it): 12,740 streams, 11,612,339 steps, no
  difference. Seed 4, 5,000 per form (`1fd245e3`): 5,844,612 steps, no
  difference.

Differences found and fixed in the core while the runs were made: a
misaligned AMO is translated before it faults; `satp` traps in S-mode under
TVM; an `sc` without a reservation faults outside RAM; PMP checks a
misaligned access piece by piece, and an AMO whole; a write of `satp`
flushes no TLB entry (an entry made in Bare serves only in Bare); the
initial state of a run names each CSR as it reads after the writes of a
reset.

The executed encodings of the three boots (M2), recorded again for this
card with `measure/probe.py` and the plugin of 1242 on QEMU 11.1.3, the
CPU of M2, one vCPU, to agent ready (Debian 13: 23.96e9 instructions, agent
ready at 40 s; Fedora 42: 35.69e9, 78 s; Ubuntu 24.04: 40.98e9, 70 s):
595,513 distinct encodings, of which 382 are in the privileged group (every
SYSTEM instruction but the FP CSR accesses of C3: `csrrs` 164, `csrrw` 136,
`csrrc` 25, `csrrci` 25, `sfence.vma` 14, `csrrwi` 9, `csrrsi` 4, and one
each of `ecall`, `ebreak`, `mret`, `sret` and `wfi`). `rv64_lockstep
--group privileged --encodings ...` runs each one step in M, S and U from
random registers and random legal CSRs, PMP open and `satp` Bare: seeds 100
to 139, 45,840 steps, no difference. No boot executes `c.ebreak`; the
streams above cover it.

`oracle/corpus-privileged.txt` holds 48 streams of seed 7 (24 items each)
by their seed, with the state and the writes of the Sail C model at their
end: the image of 128 KiB is made again by the generator, so a change of
the generator needs a new corpus. `tests/corpus.rs` replays them in `just
ci::check` and checks that they run every form of the group.

## The CSR table

`tests/csrs.rs`, in `just ci::check`:

- Each of the 104 CSRs of the measured list has its row, with its name,
  or none: `sstateen0`, `stimecmp`, `scountovf`, `mstateen0`, `mcyclecfg`,
  `tselect`, `mtopi` and `pmpaddr16` have no row and trap, as on the model
  with Smstateen, Sstc, Sscofpmf, Smcntrpmf, Sdtrig and AIA off and 16 PMP
  entries.
- The probes of `oracle/csrs.txt` (`just tcg-rv64-csr-probe`), each made in
  lockstep against the Sail C model with every CSR of `PRIVILEGED_CSRS`
  compared after each step, and replayed: all 4096 CSR numbers read in M,
  S and U, with every counter enabled and with none (5 probes, 43,912 to
  45,032 steps, 3,953 to 4,093 traps each), and every row and every probe
  number written with four patterns, read back and restored, in M, S and U
  (3 probes, 8,736 to 18,784 steps). No difference.
- An access of a CSR without a row, and an encoding outside G2, trap and
  are kept once for the log.

## The test suites

`just tcg-rv64-corpus` builds `rv64mi` and `rv64si` of riscv-tests under
their own environment (`env/p`, from a copy whose two handlers come from a
macro, because the assembler of clang refuses the weak handler that a test
makes global), and runs every ELF in lockstep against the Sail C model with
every CSR of `PRIVILEGED_CSRS` compared. 334 ELFs, 334 pass, 694,056
instructions in lockstep, no difference. New in C4: `rv64mi` 16 of 17
(`breakpoint` is left out: it writes `tselect`, which traps on this hart,
no Sdtrig by G2, and the model fails it the same way), `rv64si` 7 of 7.

## The unit tests of the TLB rules

`mmu.rs`: a walk fills and a hit needs no walk; a change of ASID flushes
nothing, `sfence.vma` by ASID keeps the global entries, by address it
drops every ASID's entry; a stale entry stays until `sfence.vma`; SUM, MXR,
user pages and the accessed and dirty bits; MPRV takes the translation of
MPP; superpages (one entry per 4 KiB page used, `sfence.vma` of an address
drops the whole mapping), a misaligned superpage and a non-canonical
address; PMP at the fill and the flush of a PMP write, the PTE reads under
PMP; a change between Bare and Sv39 takes effect at once. `pmp.rs` and
`trap.rs` have their own.

## Speed

`examples/rv64_speed.rs` under `scripts/pinned.py` (the reserved-core pin
of #1205), three runs each of the merge base (`2835aad5`, built from an
archive of that commit in the work folder) and of C4, alternating. The pin
was `free` in four runs and `loaded` in two (base 3, C4 2); the host was
busy with 6.9 to 9.6 other CPUs of 28.

| Workload | Before (3 runs) | After (3 runs) |
|---|---|---|
| Core, three-instruction loop (60,000,000) | 84.0, 85.2, 87.8 MIPS | 117.7, 115.4, 116.3 MIPS |
| Core, 2,000 integer streams, each once | 1.4, 1.4, 1.4 MIPS | 1.3, 1.4, 1.4 MIPS |
| Core, 2,000 FP streams, each once | 0.5, 0.5, 0.5 MIPS | 0.5, 0.5, 0.5 MIPS |
| Core, load, store and AMO loop (12,000,000) | 33.9, 35.2, 34.6 MIPS | 38.0, 39.5, 37.8 MIPS |
| Core, 2,000 memory streams, each once | 2.8, 3.0, 2.9 MIPS | 2.8, 2.9, 2.9 MIPS |
| Sail C model, loop | 0.154, 0.147, 0.153 MIPS | 0.152, 0.158, 0.153 MIPS |

C4 adds work to every block (the translation of the PC, the look at the
interrupt lines) and to every access (the translation and PMP). The first
measurement of C4, before two changes, gave 64.6 to 65.8 MIPS on the loop
and 27.3 MIPS on the memory loop: the block store's SipHash of its wider
key was most of the cost. A multiply-and-fold hasher for the block keys,
the last translation of each kind of access in front of the TLB, and a
quick test that no enabled interrupt is pending made the loops faster than
before. The streams run once each, so their speed is that of the
translation, which did not change.

## Left to later cards

- C8: `time` as a helper without a block end (G7c), the fast TLB of the JIT
  from these entries (G8b), the context key of a block.
- C6 and C7: the CLINT and the PLIC drive `Lines`; the clock of `time` comes
  from the CLINT; the VMM logs `Cpu::unknown` and halts on `Exit::Wait`.

## Sources

L1 (sail-riscv at `fc074f99`, read in the toolchain image: `sys_regs.sail`,
`interrupt_regs.sail`, `counters.sail`, `sys_control.sail`,
`sys_exceptions.sail`, `zicsr_insts.sail`, `base_insts.sail`, `step.sail`,
`fetch.sail`, `vmem.sail`, `vmem_pte.sail`, `vmem_tlb.sail`, `vmem_ptw.sail`,
`vmem_utils.sail`, `mem.sail`, `pma.sail`, `split_access_utils.sail`,
`pmp_regs.sail`, `pmp_control.sail`, `platform.sail` for the CLINT,
`simple_interrupt_generator.sail`, `zaamo_insts.sail`, and
`c_emulator/riscv_model_impl.cpp` for the HPM events) and L2 (volume II).
riscv-tests `rv64mi` and `rv64si` (L6) were built at test time and not
committed. Not read: QEMU (X1), Unicorn or any GPL emulator (X2). QEMU ran
only as a program, for the boot encodings of M2.

# Card C6 (#1322): the riscv64 core behind the vCPU seam, and the devices of `virt`

The proof of row C6 of the design: the KVM and aarch64 tests of the hv
workspace unchanged, the qtest recordings of O4 replayed on each new device
model, two PCI functions on one INTx line through the PLIC (R4), and a test
VM of one emulated hart that writes to the UART. All numbers come from
helios on 2026-11-29.

## What C6 holds

- `vmlab-hv-vmm/src/vcpu/emulated/riscv64.rs`: `Rv64Vcpu`, a hart of this
  crate on the `GuestBus` of the VMM behind `VcpuBackend` (E3e). It has no
  hypercall exit (E3m): SBI is OpenSBI's in the guest. `wfi` with nothing
  enabled pending is `Exit::Halt`; the wait ends at a line, a kick or the
  deadline of the hart's CLINT timer. The four inputs of G4 are `IrqLine`s
  (`Rv64Vcpu::lines`). `VcpuState` has a `Riscv64` variant.
- Two small changes to this crate: `Lines::set_clock`, so that `time` reads
  `mtime` of the CLINT at the moment of the read (G7a, G7c: a CSR read, no
  block end added), and `Csrs::mhartid`, which `mhartid` reads and the
  vCPU sets to its index (it read zero before; the model's single hart is
  0, so the lockstep is unchanged).
- `vmlab-hv-devices/src/riscv/`: the PLIC (V2a), the CLINT with the clock
  of the guest (V2b), the goldfish RTC (V2c), the SiFive test device
  (V2d), the existing 16550 mapped on eight bytes of MMIO (V2e), and the
  empty virtio-mmio slots (V2f). No machine yet: that is C7.

## O4: the qtest recordings

`scripts/riscv-virt-devices-oracle.py` records QEMU 11.1.3 into
`docs/hwref/riscv-virt-devices-oracle.json`, and
`vmlab-hv-devices/src/riscv_virt_oracle.rs` replays each run and compares
every read, every intercepted line level and edge, every byte the UART sent
and what the test device asked of the machine. Under `accel=qtest` the
riscv64 `virt` machine has no CLINT and its PLIC has an M-mode context only,
so the CLINT and PLIC runs use `accel=tcg` with the vCPUs stopped (`-S`,
`-bios none`, two harts), where the virtual clock stands still.

| Run | Accel | Lines intercepted | Steps |
|---|---|---|---|
| `uart` | qtest | PLIC inputs (source 10) | 176 |
| `rtc` | qtest | PLIC inputs (source 11) | 152 |
| `test` | qtest | none, QMP events | 31 |
| `virtio-mmio` | qtest | none | 236 |
| `clint-swi` | tcg, `-S` | ACLINT software interrupt outputs | 46 |
| `clint-mtimer` | tcg, `-S` | ACLINT timer outputs | 66 |
| `plic` | tcg, `-S` | PLIC outputs | 326 |
| `plic-contexts` | tcg, `-S` | PLIC outputs | 51 |

All eight replay without a difference. One kind of read is compared with
something else than its recorded value: QEMU's `msip` register reads the
interrupt bit of the hart's CPU, which the interception keeps clear, so it
recorded zero; the replay compares it with the recorded level of the hart's
line.

What the recordings pinned that a reader of the documents would not guess,
and which the models follow:

- PLIC: a source is pending at each assert of its input, also one while
  the input is already high (run `plic-contexts`, review round 1). A
  falling input keeps the pending bit, and a completion does not make a
  source that is still high pending again: only the next assert does. A write of an enable register changes no
  output until the next priority, threshold, input, claim or completion.
  The enable bit of source 0 holds what is written.
- CLINT: a timer line is looked at only after its `mtimecmp` or `mtime` has
  been written; after a reset both read zero and the line stays low.
  Accesses of 1 and 2 bytes read zero and write nothing.
- 16550 over MMIO: an access is cut into naturally aligned parts, each
  reaching the one register at its offset; MCR reads 0x08 after a reset; in
  loopback MSR reads the pins of MCR with no delta bit and no modem status
  interrupt, and the host's lines after it. A write of THR while the
  transmit interrupt is pending lowers the line and raises it again.
  `serial.rs` now follows the last two for every machine; its unit test of
  the loopback deltas, which followed the data sheet, follows QEMU now.
- goldfish RTC: a read of the low half of the time keeps the high half for
  0x04; a write of 0x08 starts the alarm and fires at once when the time
  has passed.

## R4: two PCI functions on one INTx line

`two_pci_functions_share_one_intx_line_through_the_plic`: two virtio-pci
transports with MSI-X off, each with its own handle of PLIC source 33
(`Plic::input`), raise configuration interrupts. The source's level is high
while either function's is, and a lowering by one function does not drop
the line while the other holds it. Each change of a handle that leaves the
line high is an assert and makes the source pending, as QEMU's PCI layer
drives the PLIC input again at every change of the count of functions that
hold a line, and QEMU's PLIC pends at every assert (recorded). The test
runs the race of Linux's order on a shared line (claim, each handler,
complete) in which A raises again while B holds the line and B is lowered
while A holds it: A's second interrupt is delivered after the completion.

Round 1 of the review found that the first model pended only when the first
handle rose, so that race left the line high with nothing pending and hung
every function on it. The `plic` run had never asserted a high input again,
so it could not tell the two apart; the run `plic-contexts` now does, and
QEMU pends at each assert.

## The test VM

`vmlab-hv-vmm/src/vcpu/emulated_riscv64_tests.rs`: one `Rv64Vcpu` on its
vCPU thread, 2 MiB of RAM at 0x80000000, and the CLINT, the PLIC, the UART
and the test device at their `virt` addresses. Each guest ends the machine
itself through the test device, and the tests wait for that with no time
limit.

| Test | What the guest does |
|---|---|
| `one_emulated_hart_writes_to_the_uart_and_powers_off` | writes `mhartid` and a message to the UART, powers off |
| `the_uart_interrupts_the_hart_through_the_plic` | the UART's transmit interrupt on source 10, MEIP, the handler claims 10 |
| `the_clint_timer_wakes_a_halted_hart` | `mtimecmp` 1 ms ahead, `wfi`, woken by MTIP |
| `the_software_interrupt_of_the_clint_reaches_the_hart` | `msip`, MSIP taken |
| `the_test_device_resets_and_fails_the_machine` | a reset request, then a failure with code 42 |

The first run of the timer test hung: the wait of the vCPU asked the core's
`wakes`, which reads MSIP and MTIP from the stored `mip` of the last step,
so a timer that rose during `wfi` was never seen. The backend takes MSIP and
MTIP from the lines, as the next step of the core does.

## Speed

The core's loop did not change, apart from the `time` read. `bench/run.py
--backend interpreter-block --arch riscv64 --vcpus 1 --repeats 3` on the
merge base (`73fa841e`) and on this card (`a74e3ec9`), each built from an
archive in the work folder, alternating twice, pinned by
`lib.reserve_cores` (#1205: 14-15,30-31, `free` in all eight rows); other
busy CPUs 1.9 to 6.3 of 28. The rows are in `bench/history/riscv64.jsonl`.

| Workload | Before (median MIPS) | After (median MIPS) |
|---|---|---|
| Scalar loop, 30,000,008 | 119.7, 121.4 | 118.5, 118.6 |
| CoreMark, 1,000 iterations | 114.1, 114.9 | 114.4, 113.7 |

The difference is within the spread of the rows. The speed of a hart on the
`GuestBus` of the VMM, with device accesses on the bus, was not measured:
the test VM's programs are a few hundred instructions.

## Left to later cards

- C7: the `virt` machine around these devices: the map, the INTx swizzle
  onto PLIC 32 to 35, the reset ROM, the clock that the CLINT, the RTC and
  the UART share, and acting on the test device. The vCPU drives the CLINT
  timer at slice ends and in `wfi`; a timer line that rises while the hart
  runs is seen at the end of the slice (2^18 steps), not at its deadline.
- C9: the state of the hart and of these devices in a snapshot (none of the
  new devices implements `Snapshot` yet), a reset in place, and the debug
  port for riscv64 registers, which refuses them now.

## Sources

No document of a device was read for this card: every register of the six
devices is pinned by probes of QEMU 11.1.3 as a running program (L10), and
by its `info mtree` and `info qtree` for the map and the PLIC's
parameters; L12 had no text to check. L1 and L2 were not read beyond what
C4 read. No QEMU source was read (X1 covers the core; the device rule of
`hv/AGENTS.md` allowed reading device source, which was not needed). No GPL
emulator was used (X2).

# Card C7 (#1338): the `virt` machine, OpenSBI and EDK2, and the window boot lockstep

The proof of row C7 of the design: S1, the OpenSBI banner and EDK2 on the
serial log; the device tree diff of O4; a Debian kernel that reaches its
first user process; and O3, windows of that boot against QEMU. All numbers
come from helios on 2026-11-30.

## What C7 holds

- `vmlab-hv-vmm/src/riscv_virt.rs` and its modules: the machine of V1 and
  V3 behind `builder::build` for `arch = riscv64`. The map of M1; the
  harts of C6 at the reset vector; the PLIC (two contexts per hart), the
  CLINT as the clock of `time`, the goldfish RTC, the test device (a
  power-off, a reset in place, a failure with its code, acted on at the
  write), the 16550 over MMIO on the serial log and an optional `com1`
  socket, the eight empty virtio-mmio slots, fw_cfg over MMIO, the two
  flash banks of 32 MiB (the code as ROM, the variables as a CFI bank whose
  query now says 32 MiB: `CfiFlash::open_sized`), and the PCI host with its
  ECAM, whose virtio-blk, virtio-net and virtio-serial functions take INTx
  of their slot on PLIC 32 to 35, each function its own handle of the
  source (R4). There is no MSI controller. What 3b does not present (V4)
  is refused by name; snapshots and the debug port refuse a riscv64
  machine until C9.
- `riscv_virt/rom.rs`: the reset ROM. `a0` the hart, `a1` the tree, `a2`
  the `fw_dynamic_info` record of version 2 (next stage `0x20000000` in
  S-mode, boot hart 0), then a jump to OpenSBI at `0x80000000`.
- `riscv_virt/tree.rs`: the tree of QEMU node for node, with the approved
  differences of V1 and G2.
- `riscv_virt/fw_cfg.rs`: the numeric items and the five files of QEMU
  with `acpi=off`.
- `vmlab-hv-proto`: `FirmwareKind::RiscvVirt` and the `sbi` path of
  `Boot::Firmware` (F4). The firmware of the tests is the pair of F5.
- The window boot lockstep of O3: `plugin/rv64lock.c`, `oracle/window.rs`
  (the window text, the prelude, the stream and the follower), the example
  `rv64_window_lockstep`, `VMLAB_HV_RV64_WINDOWS` in the vCPU, and `just
  tcg-rv64-window-lockstep`.
- `VMLAB_HV_RV64_TRAPS`: the vCPU steps one instruction at a time and logs
  each trap, and at a page fault the walk and the last 48 PCs. It found the
  bug below.

## What QEMU puts in place (measured)

`scripts/riscv-virt-machine-probe.py` starts QEMU 11.1.3 with vmlab's
firmware argv and the CPU of M2, stopped, and reads through qtest the
reset ROM, the tree in RAM and every fw_cfg item, at 64, 1024, 2048, 3072,
4096 and 8192 MiB and one and two harts
(`docs/hwref/riscv-virt-machine.json`). Three unit tests compare ours with
every run:

- The ROM is the same 32 words. The tree goes at the last 2 MiB boundary
  below the end of RAM that leaves room for it (`0x83e00000` for 64 MiB,
  `0xffe00000` for 2 GiB, `0x27fe00000` for 8 GiB): there is no 3 GiB cap.
- fw_cfg: `bios-geometry` and `bootorder` empty, `etc/boot-fail-wait`
  all ones, and SMBIOS 3.0 (types 1, 3, 4, 16, 17, 19, 32, 127) whose bytes
  depend on the RAM and the count of harts only, with the checksum of the
  entry point left zero. The same bytes.
- O4, the tree: the same nodes and properties after the approved
  differences are taken out, which are the ISA strings (QEMU's hart names
  twelve `sh*` and `ss*` and `zic64b`, `ziccamoa`, `ziccif`, `zicclsm`,
  `ziccrse`, `za64rs` that add no instruction), the `riscv,pmu` node, and
  the random `rng-seed`. The MMU type is `riscv,sv48` on both. Phandles are
  QEMU's: the harts from the last, each with its controller, then the PLIC
  and the test device.

## S1

`vmlab-hv-tests/tests/s1_riscv64.rs`, through the control socket:

| Test | What it waits for | Time |
|---|---|---|
| `opensbi_and_edk2_reach_the_front_page_on_the_riscv64_virt_machine` | the OpenSBI v1.8.1 banner with the next stage `0x20000000` in S-mode, `RISC-V EDK2 firmware version 2.7`, `BdsDxe: Press any key`, then a key on the `com1` socket and EDK2's front page | banner 0.5 s, EDK2 5.0 s, `BdsDxe` 11.0 s, front page 13.0 s |
| `a_debian_kernel_reaches_its_first_user_process_on_the_riscv64_virt_machine` | `debian-13` (13.20261001.0): grub's `Loading Linux 6.12.111+deb13-riscv64`, the initramfs (the first user process) with its `GROWROOT:` line, and systemd from the root file system | grub 12.6 s, initrd 17.1 s, `GROWROOT` 92.6 s, systemd 117.6 s |

By hand, outside the test, the first boot of the template (with the host
otherwise quiet) went on to systemd's `debian login:` on ttyS0 in under
600 s. The boot of the windows, with a QEMU of the lockstep, a bench and a
build beside it, went to emergency mode instead: systemd timed out after
90 s waiting for the partition of `/boot/efi` (kernel time about 91 s at its
generators in both boots). Whether that is speed, which C8 brings, or an
interrupt lost on the shared INTx line (R4), is left to C10, which owns
the boots to agent ready; the test ends at systemd for that reason.

The Debian build of `RISCV_VIRT` (EDK2 2026.08) that F5 takes has no
internal shell: on QEMU its boot manager lists no boot option either, and a
key opens the front page. So the "UEFI shell" of the row is the front page
here; the shell comes with the EDK2 build of F1 (C11). The leader accepted
the front page in place of the shell for this proof (#1338 worklog,
2026-11-29). Both tests skip
without their inputs and are not in `ci::check` (`vmlab_ci_no_host_assets`).
They passed on `ceb83571` with the release binary (`VMLAB_HV_BIN`), 2 of 2,
in 130.7 s.

## The bug that the boot found

The first boot faulted in EDK2 after 440,810,585 instructions: an
instruction page fault at `0xff2eda80`, in memory that EDK2 had freed and
filled with `0xaf`. The windows around it showed no CPU difference, and the
trap trace showed why: the hart ran `auipc t1, 0` and then the `jr` after
it as a two-byte instruction. EDK2 had loaded `SmbiosPlatformDxe` over code
that it had run and freed, and the hart ran stale blocks over the new
bytes.

The riscv64 translator never made the page's watch word odd
(`Memory::watch_code`, the protocol of card S3). `GuestBus` lets a hart
write a page with no watched code straight, without a stamp, so the store
that put the new code there moved no stamp, and the old block passed its
check. `exec.rs` now takes the watch, then the stamp, then reads the code,
and keeps the stamp only if the watch held, as the aarch64 core does. The
flat memories of C1 to C5 stamp every write, which is why no earlier test
saw it. `a_store_into_code_that_the_hart_ran_is_seen_at_the_next_call`
writes a function, calls it, writes it again and calls it, on `GuestBus`.

## O3: windows of the Debian boot

Two boots of our machine wrote windows (`VMLAB_HV_RV64_WINDOWS`), and
`rv64_window_lockstep` followed each against QEMU 11.1.3 with the CPU of
M2, at most 20,000,000 instructions a window. No window ended at a CPU
difference.

The Debian boot (`debian-13`, windows every 400,000,000 instructions from
300,000,000; RAM files 1.3 GB with holes):

| Window | Instructions before | PC | Where | Compared | End |
|---|---|---|---|---|---|
| 0 | 300,000,000 | `0x20005560` | EDK2 PEI, in the flash | 0 | starts outside RAM |
| 1 | 700,000,000 | `0x831b8e42` | EDK2 DXE | 20,000,000 | budget |
| 2 | 1,100,000,000 | `0xfe99b042` | grub | 206,716 | the I/O window of the PCI host (`0x3000010`) |
| 3 | 1,500,000,000 | `0xfe99b068` | grub | 22,722 | the same |
| 4 | 1,900,000,000 | `0xfe99b054` | grub | 365,585 | the same |
| 5 | 2,300,000,000 | `0xfe99b068` | grub | 177,405 | the same |
| 6 | 2,700,000,000 | `0xffffffff80135576` | Linux | 20,000,000 | budget |
| 7 | 3,100,000,000 | `0xffffffff804a16fe` | Linux | 20,000,000 | budget, 428 `time` reads adopted |
| 8 | 3,500,000,000 | `0xffffffff80a5e7ec` | Linux | 20,000,000 | budget |
| 9 | 3,900,000,000 | `0xffffffff80536226` | Linux | 20,000,000 | budget |
| 10 | 4,300,000,000 | `0xffffffff80a5e7f4` | Linux | 20,000,000 | budget |

120,772,428 instructions compared. The boot went to systemd's emergency
mode after window 10 (below), so it wrote no more windows. Ten windows of
the first EDK2 boot, every 200,000 instructions from 439,000,000, compared
2,442,446 more, each up to a 16550 or fw_cfg access, all in EDK2 DXE.

The prelude writes only the hardware counters 3 to 18 that QEMU's hart
has (a write of a higher one traps there), stops the leader's CLINT timer
(`mtimecmp` of hart 0 at all ones), and puts back the last 2 MiB of RAM,
where QEMU writes its own tree. The follower adopts the reads of `time`,
the counters, `mip`, `sip` and `misa`, and compares `mcounteren` and
`scounteren` on the counters that QEMU has.

Differences from QEMU that the windows and the boot showed, each a choice
of the model (R3) or of G2: 29 hardware counters against 16 (OpenSBI
prints `MHPM Info: 29`); `misa` with B (`rv64imafdcb` in OpenSBI's
banner); `medeleg` without bit 18 (`0xb109` against QEMU's `0x4b109`).

## The JIT replay check on the boot

The leader asked for the replay check of O2 (`VMLAB_HV_JIT_CHECK=1`) on
the boot of this card once C8 (#1323) is in `next`. C8 came into `next`
while C7 was in review and is merged into this branch.

The first checked boot stopped in OpenSBI, in the first block that reads
`time`: `slot 10: compiled 0x3e91e, interpreted 0x3e920`. The compiled run
and its replay on the interpreter each read the CLINT's clock, which ran on
between the two reads, so the check reported a difference that is not a
defect of the JIT forms. `Lines::hold` now holds `time` at one value from
the start of a checked run to the end of its replay, and lets it run again
after (`exec/jit.rs`, `trap.rs`). With the check off, nothing changes but
one relaxed load per read of `time`.
`the_replay_check_holds_on_a_clock_that_runs` checks a loop that reads a
clock that moves at every read, with the check on.

Then the `debian-13` boot of S1, with the JIT on (the default) and
`VMLAB_HV_JIT_CHECK=1`, ran from the reset through OpenSBI, EDK2, grub,
the kernel and its initramfs to systemd (85 s to systemd's first line,
against 117.6 s on the interpreter in S1) and was paused there over the
control socket. The pause log of the hart: 5,071,563,385 instructions,
3,974,427 translated blocks, 1,808,563 compiled, 27,717,386 runs of
compiled code, 2,535,145 replay checks, and no difference.

## Speed

`bench/run.py --backend interpreter-block --arch riscv64 --vcpus 1
--repeats 3` on the merge base (`5a1c298d`) and on this card (`f435e81e`),
each built from an archive in the work folder, alternating twice, pinned by
`lib.reserve_cores` (#1205: 6-7,22-23 `loaded` for the first base row,
14-15,30-31 `free` for the others), while a boot of the windows ran beside
it. The rows are in `bench/history/riscv64.jsonl`.

| Workload | Before (median MIPS) | After (median MIPS) |
|---|---|---|
| Scalar loop, 30,000,008 | 119.3, 117.8 | 120.5, 121.9 |
| CoreMark, 1,000 iterations | 114.7, 112.8 | 111.6, 112.4 |

The watch costs one call per translation. The difference is within the
spread of the rows.

## Left to later cards

- C9: snapshots and the debug port, which refuse a riscv64 machine now.
- C10: two harts, the whole Debian boot under O3, Fedora and Ubuntu.
- C11: the EDK2 build of F1, which can carry the shell.

## Sources

L10: the reset ROM, the tree, the fw_cfg items and the behaviour of a
running QEMU 11.1.3, and its plugin stream. L2: the encodings of the ROM
and of the prelude. No QEMU source was read (X1), no GPL emulator was used
(X2). OpenSBI and EDK2 ran as binaries of the host.

# Card C8 (#1323): the JIT forms for riscv64

The row of DESIGN.md section 10: G8, the block differential and the replay
check of O2, the JIT on by default.

## What C8 holds

- `exec/jit.rs`: the JIT forms. A block of the store is compiled by the
  emitter of `vmlab-hv-tcg-jit` from the block form that the interpreter
  runs (G8a): its inputs, the outputs of its last exit, the words of every
  other exit as a leave of the emitter, and its next PC. A branch to a
  constant target, or a constant next PC, becomes a distance from the entry
  (new words and a select at the end of the compiled copy of the block),
  so that the emitter links an exit to a target in its page (G8c). A block
  that ends at an instruction that the loop runs (a CSR access, `mret`,
  `sret`, `wfi`, `sfence.vma`, an AMO, `lr`, `sc`, `ecall`, `ebreak`) ends at
  a fixed PC and leaves, and the loop runs that instruction. A guard that
  fails and an access that faults leave through the thunk, and the loop
  writes the registers of that exit back from the frame of the block.
- The context key of a block (`context_key`): the mode, the translation mode
  of `satp`, and whether the mode may read `time`. The ASID of `satp` is the
  address space of the jump cache, so the blocks of a kernel serve every
  process. The block store is keyed by it too. SUM, MXR and MPRV are not in
  it: compiled code makes an access through the thunk with the state of
  now, or inline over a fast TLB that is dropped when they change. FS is not
  in it: the lifted code reads it from `mstatus` (R7). This is narrower than
  the list of G8a, which names SUM, MXR, MPRV and FS too; the reason is that
  no compiled form depends on them.
- The fast TLB (G8b): the loads and stores of 1 to 8 bytes are inline where
  the memory hands out host pages (`FlatMemory`, the guest memory of a
  machine). An entry is filled after the thunk made the access through the
  TLB of `mmu` and PMP, for a page that PMP gives one answer, with the
  watch word of the page for a write entry. The whole fast TLB is dropped
  when the epoch of `mmu` moves (every flush, `sfence.vma` and PMP write),
  when `satp` changes, and when the data privilege, SUM or MXR of a level
  changes. A write entry serves no store while the hart holds a
  reservation, so its own stores keep it through the memory.
- Chaining and the jump cache (G8c): a linked jump inside the page, the
  jump cache by the virtual PC and the context key in the address space of
  the ASID, and a miss that the thunk serves from the block store when the
  block is compiled and its stamp holds (3e card J10). A block may start at
  any even address. A block that ends at `fence.i` goes to no block itself.
  A change of `satp` under the same ASID, and every move of the epoch of
  `mmu`, empty the jump cache.
- The code mark (G8f): `Memory::code_ends`, else `Memory::ended_code` of a
  memory with watch words (each translated page is watched, from before its
  stamp to after its bytes are read), else the write generation. A store
  that moves it, or that changes the interrupt lines, kicks the run, which
  leaves at its next block head; the next run unlinks every block and
  empties the jump cache. A run is at most 16,384 instructions, so a line
  that a device raises from another thread waits at most that long.
- The helpers are direct calls of compiled code (G8d): the FP helpers and
  `time`. `time`, where `mcounteren` and `scounteren` allow it, is the
  helper `helpers::TIME` that reads the clock of `Lines` and does not end
  its block (G7c). The AMOs, `lr` and `sc` stay block ends: they run in the
  loop as one step, as C2 made them.
- `exec/check.rs`: the replay check of O2 behind `VMLAB_HV_JIT_CHECK=1`
  (`Cpu::set_jit_check`). The first two runs of every compiled block run
  that block alone, every access through the thunk and into a log; the
  interpreter then runs the block from the same registers, TLBs and
  reservation over the log. A difference of the exit, a register, the PC,
  the exception or the writes panics.
- `oracle/differential.rs`: the block differential of O2, and the example
  `rv64_differential` that runs it at scale.
- The JIT is on by default; `VMLAB_HV_JIT=0` turns it off (`Cpu::set_jit`).
  `Rv64::with_jit` and `lockstep_stream_with` run the lockstep with either.
  `Cpu::jit_counts` gives the counts, which `rv64_flat` prints.

- The JIT is on by default for riscv64, the decision of the row ("on by
  default when O2 passes"): the differential and the replay check below
  pass. `VMLAB_HV_JIT=0` (or `off`, `false`) turns it off for every hart of
  the process, and `Cpu::set_jit(false)` for one; the vCPU of C6
  (`Rv64Vcpu`) takes the default, so its test VMs run with the JIT on in
  `just ci::check`.
- `time` in compiled code reads through the `Lines` of the hart, so a clock
  that the machine gives (`Lines::set_clock`, card C6, merged into this
  branch after the first run) is read at the moment of the read, as in the
  interpreter (`time_reads_the_clock_that_the_machine_gave`).

What C8 did not do, as the leader decided (hand-off of 2026-11-29):

- G8f's move of the guest-free parts of the aarch64 loop behind a trait in
  `vmlab-hv-tcg`. The riscv64 loop of compiled code is still a copy: a
  second loop over the guest-free pieces that `vmlab-hv-tcg-jit` already
  holds (the region, linking, the jump cache, the fast TLB, the kick of the
  seat), about 1,000 lines in `exec/jit.rs`, where R1 estimated 3,000 for a
  second loop. The move, and the removal of the copy, is the follow-up card
  "3b C8b", filed after this one. The aarch64 core is unchanged: no file of
  `vmlab-hv-tcg-aarch64` or of `vmlab-hv-tcg-jit` changed, so its K1 to K3
  run unchanged in `just ci::check`, and its bench rows were not taken
  again.
- The replay check on the boot of C7 moves to C7: C7 boots its `virt`
  machine with `VMLAB_HV_JIT_CHECK=1`. The switch is built and tested here.
- O1 with the JIT on against the Sail C model at scale stays outside `just
  ci::check`, as section O1 of the design says. The merge bar replays the
  committed corpora with the JIT on and off (below). Helios had no built
  oracle library for this card. When it is built (`just
  tcg-lockstep-oracle-build`, a dependency of each recipe), C10 runs, from
  `hv/`, with the JIT on (the default):

  ```
  just tcg-rv64-lockstep group=integer per_form=100000 seed=1
  just tcg-rv64-lockstep group=memory per_form=100000 seed=1
  just tcg-rv64-lockstep group=fp per_form=100000 seed=1
  just tcg-rv64-lockstep group=privileged per_form=100000 seed=1
  just tcg-rv64-csr-probe
  just tcg-rv64-corpus
  ```

  and the same lines with `VMLAB_HV_JIT=0` in front for the interpreter.
  `tcg-rv64-csr-probe` rewrites `oracle/csrs.txt`: a run with the JIT on
  must leave it unchanged (`git diff --exit-code`).
- Superblocks (3e:J14), the perf map, and the seat's kick from another
  thread for a line that rises.

## O2: the block differential

`tests/jit.rs` and the example `rv64_differential`: a random stream of
each group on two harts of the same state over two copies of its memory,
one with the JIT forms and one with the interpreter, in runs of 97 steps
(odd, so that runs end inside blocks), compared after each run: the whole
state, the reservation, the wait, the unknown encodings and every byte of
the memory. The integer, memory and FP streams run over a `FlatMemory`, so
the compiled side's loads and stores are inline. The privileged streams run
on the platform of the model (`OracleMemory`, the CLINT and the interrupt
generator driven between runs on both sides) and then again over a
`FlatMemory`, which puts the fast TLB under Sv39 and Sv48.

`cargo run --release -p vmlab-hv-tcg-rv64 --example rv64_differential
1000000` on helios, seeds from 210567168:

| Group | Streams | Blocks compiled | Runs | Steps | Inline accesses |
|---|---|---|---|---|---|
| Integer (120 instructions) | 3,882 | 250,010 | 277,209 | 3,012,432 | 0 |
| Memory (80) | 1,833 | 250,071 | 255,570 | 889,005 | 36,143 |
| FP (120) | 3,535 | 250,006 | 274,751 | 2,743,160 | 34,173 |
| Privileged (60 items, platform and flat) | 582 | 250,393 | 250,393 | 451,632 | 16,168 |
| Total | 9,832 | 1,000,480 | 1,057,923 | 7,096,229 | 86,484 |

No difference, 7.8 s, at commit `d33786cd`. The integer streams make no
loads or stores. In `just
ci::check`, `the_block_differential_holds_for_every_group` runs 1,040
streams, 104,877 compiled blocks, 9,981 of their accesses inline (1,069
under translation).

A seeded defect (`Cpu::seed_jit_defect`, an `add` that subtracts) is caught
by the differential and by the replay check
(`the_differential_catches_a_defect_of_the_jit`,
`the_replay_check_catches_a_defect_of_the_jit`).

## O1 with the JIT on

- `tests/lockstep_model.rs`: the integer, memory and FP streams in lockstep
  against the interpreted Sail model, each stream on the interpreter and
  then with the JIT on (a step is a compiled block of one instruction).
- `tests/corpus.rs` and `tests/csrs.rs`: every case of the four corpora of
  the Sail C model (integer, memory, FP, privileged) and every CSR probe,
  replayed on both (`corpus::replay` runs `replay_with` twice).
- `tests/atomics.rs`: the stress test of C2, two harts on two threads over
  `SharedMemory`, 20,000 iterations each of `amoadd.d`, an `lr`/`sc`
  increment, a spinlock of `amoswap.w` around a plain load and store, and
  `amoor.w`, on the interpreter and with the JIT on: no lost update.

## The replay check

`the_replay_check_holds_on_every_group_and_on_the_programs_above`: 80
streams of the four groups and a loop, every compiled block replayed twice.
On helios the flat images ran under `VMLAB_HV_JIT_CHECK=1` with exit code 0
and their counts: the loop (30,000,008 instructions, 8 blocks) and
CoreMark (304,258,501 instructions, 483 blocks).

## Directed tests

`tests/jit.rs`: a store into code and `fence.i` run the new code; `time`
read twice in one block (one translation to the `ecall`), refused in S-mode
with `mcounteren.TM` clear and read with it set; a loop that runs chained
and stops at an exact budget inside a block; a miss of the jump cache served
from the block store after each `sfence.vma`; the fast TLB that follows a
new PTE after `sfence.vma` in S-mode under Sv39.

## Speed

`bench/run.py --backend interpreter-block|jit --arch riscv64 --vcpus 1
--repeats 3`, the pin of #1205 (`14-15,30-31`, chosen `free` after the
`13,15,29,31` of the before rows), other busy CPUs 2.0 to 3.8 of 28. Before:
`next` at `73fa841e`; after: this card's commit `cee762eb`. MIPS of each
repeat:

| Workload | Before, interpreter | After, interpreter | After, JIT |
|---|---|---|---|
| Scalar loop, 30,000,008 | 118.1, 119.5, 120.9 | 118.1, 118.4, 118.5 | 3,591.7, 3,570.0, 3,579.0 |
| CoreMark, 1,000 iterations | 113.7, 113.0, 113.5 | 112.3, 112.9, 112.2 | 2,523.5, 2,498.0, 2,510.0 |

The JIT runs CoreMark 22 times faster than the interpreter, at 72 % of the
3,475 MIPS of QEMU's TCG measured by C5 (0.0876 s against 0.1212 s), and
the loop 30 times faster. The interpreter is about 1 % slower than before
on both rows (medians 113.5 to 112.3 and 119.5 to 118.4), within the
spread of a single set of repeats; the likely cost is the context key that
each block lookup now computes. The rows are in `bench/history/
riscv64.jsonl`.

## Sources

None beyond the design, the documentation of `vmlab-hv-tcg-jit` and the
files of this crate. Not read: QEMU (X1), Unicorn or any GPL emulator (X2),
or the code of another JIT.

# Card C8b (#1339): the guest-free run loop behind a trait

G8f and R1 of DESIGN.md: the parts of the aarch64 loop of compiled code that
know no guest are in `vmlab_hv_tcg::run`, aarch64 their first user and this
crate the second, and the copy of that loop that C8 wrote in `exec/jit.rs`
is gone. All numbers come from helios on 2026-11-30, at the commit
`dcb2e365` beside `45221e40` (`next`).

## What C8b holds

- `run::enter` makes the run of compiled code: the context on the stack
  (a hart has no seat), the code entered, what the run left read back, and
  the exit as a `run::Exit`. `run_compiled` keeps what is riscv64's: the
  slots in and out, the fast TLB tables, the leave of a block through its
  exit `LEAVE + n` with its write-back, and a `Stop`.
- `run::Links` holds the link that an exit leaves for the next block, which
  was `Forms::pending`. It is made only under the code mark and the
  `Mmu::epoch` of the exit, which the copy did not ask (`settle` dropped the
  link on a new code mark, and nothing on a new epoch), and a miss of the
  jump cache now leaves its target to fill too, as aarch64's does.
- `run::Store` is `Current`, the block of the key whose stamp holds with
  its compiled form, and `serve` asks `run::serve` for its code.
- `run::Block` is `Compiled`, and `run::check_due` counts the runs of a
  block that the replay check compares (`CHECK_RUNS`).

## The proof

- O2, the block differential: `cargo run --release -p vmlab-hv-tcg-rv64
  --example rv64_differential 1000000`, the seeds of C8, no difference in
  7.9 s, with the counts of C8 to the block: 9,832 streams, 1,000,480
  blocks compiled, 1,057,923 runs, 7,096,229 steps, 86,484 inline
  accesses.
- The replay check: the tests of C8 (`tests/jit.rs`) pass, and the flat
  images ran under `VMLAB_HV_JIT_CHECK=1` with exit code 0: the loop (8
  blocks, 9 checked runs) and CoreMark (483 blocks, 834 checked runs). On
  the `debian-13` boot of C7 (the bench, the JIT on,
  `VMLAB_HV_JIT_CHECK=1`) the hart ran through OpenSBI, EDK2, grub and the
  kernel into systemd and was paused over the control socket after
  21,262,357,622 instructions: 4,898,026 translated blocks, 2,380,311
  compiled, 46,201,081 runs of compiled code, 3,400,536 replay checks and no
  difference. systemd had gone to emergency mode on the 90 s timeout of
  `/boot/efi`: a boot under the check is that slow, and C7 stopped at
  systemd for the same reason.
- O1 with the JIT on: `tests/lockstep_model.rs`, `tests/corpus.rs`,
  `tests/csrs.rs` and `tests/atomics.rs` pass (`cargo test --release` of
  this crate, and `just ci::check`).

## Speed

`python3 bench/run.py --backend jit --arch riscv64 --vcpus 1 --repeats 5
--guest flat-rv64gc --cpus 16-19`, before and after in their own
worktrees, medians of five in seconds:

| Workload | Before | After | Spread before / after |
|---|---|---|---|
| `scalar_loop_30000000_warm` | 0.00806 | 0.00821 | 0.00009 / 0.00014 |
| `coremark_algorithms_1000_warm` | 0.11683 | 0.11634 | 0.0064 / 0.0058 |

CoreMark is as fast as before. The loop was 1.9 % slower, past the spread
of one set of five on a host with a load of 8 to 15, so both ran again
interleaved (before, after, three times, five repeats each, the same pin):

| Workload | Before, sets | After, sets | Before / after, of 15 |
|---|---|---|---|
| `scalar_loop_30000000_warm` | 0.00791, 0.00787, 0.00794 | 0.00791, 0.00789, 0.00791 | 0.00791 / 0.00791 |
| `coremark_algorithms_1000_warm` | 0.11457, 0.11401, 0.11469 | 0.11327, 0.11417, 0.11321 | 0.11438 / 0.11349 |

The loop is as fast as before and CoreMark 0.8 % faster: the 1.9 % of the
first set was the host.

## Sources

None beyond the design, `vmlab-hv-tcg-jit`, the aarch64 loop and this
crate. Not read: QEMU (X1), Unicorn or any GPL emulator (X2), or the code
of another JIT.

# Card C9 (#1384): snapshots, reset and the debug port

The proof of row C9 of DESIGN.md section 10: O6 on the riscv64 `virt`
machine with the JIT on (its default). All numbers come from helios on
2026-11-29.

## What C9 holds

- `vmlab-hv-vmm/src/riscv_virt/snapshot.rs`: the sections of the machine
  in the snapshot format of E3h. Each hart (`riscv-virt/hart<n>`) is a
  versioned record of its whole state, field by field: `x`, `pc`, the
  mode, `mcycle`, `minstret`, `f`, `fcsr`, `mstatus` and every field of
  `Csrs` but `mhartid`, which is the place of the hart. A record that the
  hart cannot be in is refused: another version, another register file, a
  mode of 2, `x0` not zero, an odd `pc`, an `mstatus` that
  `legalize_mstatus` changes, a `satp` mode other than Bare, Sv39 or Sv48.
  Then the clock of the machine (`riscv-virt/clock`), the host bridge,
  and the devices: the PLIC (`riscv-plic`: its registers and the level of
  every device's handle of every source), the CLINT (`riscv-clint`: the
  offset of `mtime` from the clock, and `msip`, `mtimecmp` and whether the
  timer is armed for each hart), the goldfish RTC (`riscv-goldfish-rtc`),
  the 16550 (`uart`, the state of `Serial`), fw_cfg and the variables bank.
  The test device holds nothing between two accesses. The virtio functions,
  the BARs and RAM take the common path of `snapshot.rs`.
- The order of a restore: the clock first, so that `mtime` and the RTC read
  the time of the save; then the PLIC with the levels of the handles, so
  that a device that drives its handle again as it restores asserts
  nothing that it held at the save (the PLIC pends at each assert, C6);
  then the devices, which drive the lines of the harts again; then the
  harts. `Rv64Vcpu::set_state` drops the blocks, the TLBs, the fast TLB,
  every link of compiled code and the jump cache (D13).
- A guest reset in place is the one of C7 (the test device, `reset` of
  `riscv_virt.rs`); C9 adds no other path to it.
- The debug port (`vmlab-hv-vmm/src/debug/riscv64.rs`): status, pause, a
  step of one instruction on the thread of the request, the registers as
  the new `DebugResponse::Riscv64Registers` (`x`, `pc`, the mode, `f`, the
  CSRs by name as an M-mode read gives them, the retired instructions),
  `SetRegisters` of `x1` to `x31`, `pc`, `f0` to `f31`, `privilege` and any
  writable CSR (written as a guest write in M-mode makes it), memory by
  physical address and by virtual address through the walk of the hart's
  page tables, continue and detach. Breakpoints and the x86 register
  write are refused as on the aarch64 machine. `vmlab debug` prints the new
  response. This is a change of a shared interface: `vmlab-hv-proto`
  gains the struct and the variant.

## O6

`vmlab-hv-tests/tests/s1_riscv64.rs`,
`the_riscv64_virt_machine_answers_after_a_snapshot_load_a_reset_and_an_offline_snapshot`,
through the control socket of `vmlab-hv`, with the host's EDK2 and QEMU's
OpenSBI (F5) and an empty qcow2 disk that holds the machine state:

1. The firmware reaches EDK2's boot manager prompt (9.8 s). An online
   snapshot is saved there, and the machine runs on.
2. A key on the 16550 opens EDK2's front page. The snapshot is loaded: the
   machine is back at the prompt, running, and a key opens the front page
   again, 4.6 s after the load.
3. A guest reset in place: the hart, paused on the debug port, is put into
   M-mode with MIE and MPRV clear at a program written to RAM by the
   debug port, which stores 0x7777 to the test device. OpenSBI prints its
   banner again in the same process, EDK2 reaches the prompt, and a key
   opens the front page.
4. An offline snapshot: with the machine stopped, the disk takes an
   internal snapshot and has it applied (`vmlab_disk::ops`, as vmlab does
   while a machine is down). The next start reaches the prompt and answers
   a key. A load of the offline snapshot over the control socket refuses
   (it carries no machine state), and the refused load restores the
   rollback checkpoint that it took first: a second online save and load
   of the riscv64 machine, after which the guest still answers.

The run passed in 37.3 s. The agent of a template answers on riscv64 only
from card C10 on (O5), so the 16550 and EDK2 stand in for it here. The
same steps with the agent belong to C10's boots.

Below the control socket, in `riscv_virt/tests.rs`, on the JIT and on the
interpreter: a hart that arms its CLINT timer, gives PLIC source 10 a
priority and counts in RAM and in `mscratch` is saved paused, runs on
100,000 counts, and is loaded. RAM, the record of the hart and the bytes of
every device section are those of the save, the TLBs are empty, the run
state is the save's, and the hart counts on from there, on compiled code
again with the JIT. A load of a name that no disk has, and of a deleted
snapshot, changes nothing. The debug port test pauses the hart, reads it,
steps it, writes `t1` between the load and the store of the count and sees
the count and `mscratch` follow, reads the count by virtual address, writes
`mepc` (bit 0 dropped), and detaches with a resume. Unit tests: the hart
record round trip and its refusals, and the register names of the debug
port.

## Speed

C9 changes no code of the core: `vmlab-hv-tcg-rv64` and `vmlab-hv-tcg-jit`
are the same before and after. `bench/run.py --backend jit --arch riscv64
--vcpus 1 --repeats 3`, before (`next` at `d569fcda`) and after (this
card), each from an archive in the work folder, alternating twice, pinned
by `lib.reserve_cores` (#1205: `13,15,29,31`, chosen `free`). Medians in
MIPS:

| Workload | Before | After |
|---|---|---|
| Scalar loop, 30,000,008 | 3,529.0, 3,499.6 | 3,510.1, 3,475.1 |
| CoreMark, 1,000 iterations | 2,490.8, 2,473.8 | 2,483.2, 2,483.1 |

The difference is within the spread of the rows. An archive has no git
commit, so these rows are not appended to `bench/history/riscv64.jsonl`.

## Left to later cards

- C10: the agent of the three templates, and with it O6's agent answers on
  a booted Linux.
- vmlab's side of riscv64 snapshots (C11): the selection of vmlab-hv for
  riscv64 and its refusals.

## Sources

None: the hart record is the state of this crate, field by field, and the
devices are those of C6. No QEMU source was read (X1), no GPL emulator was
used (X2).

# Card C10 (#1385): the three templates to agent ready

The proof of row C10 of the design: O5, the 18 boots; O3 over the whole
Debian boot; the hwref diff of O4; and the rows of the boot, `sha256` and
`xz` against QEMU at 1 and 4 vCPUs. All numbers come from helios on
2026-11-30, under the load of other cards (a host load of 4 to 30, and the
host-wide limit of four project VMs that the bench keeps).

## What the boots missed

Three defects, each found by a boot that failed, and none of them in the
devices or the machine.

- **F1. A fence of stores before loads was no fence.** The lifter took
  every `fence` as nothing, on the ground of G9 that the host orders more
  strongly than RVWMO. An x86 host does not order a store before a later
  load: the store waits in the store buffer. Linux's virtio ring needs that
  order (`virtio_mb`, `fence rw,rw`, between its store of the avail index
  and its load of the device's event index), and the device thread runs on
  another host CPU. A missed event left a request unkicked or a completion
  without its interrupt, until the next interrupt of the device took it.
  Fedora 42 went to emergency mode with its mounts of `/boot`, `/home` and
  `/var` taking 45 to 80 s of guest time and the hart idle 70 % of the
  time, and the Debian boots of C7 timed out on the device of `/boot/efi`
  the same way. A `fence` whose predecessor set has W and whose successor
  set has R now ends its block, and the loop runs a full fence of the host
  (`lift::orders_store_load`, `Cpu::system`). The other fences and
  `fence.tso` stay inside the block. Test:
  `a_fence_of_stores_before_loads_is_a_step_of_the_loop_and_the_others_are_not`.
- **F2. An `sc` overwrote the store of another hart.** An `sc` checked only
  that no stamped write reached its granules since its `lr`. A store of
  another hart into a page without translated code goes straight into RAM
  and moves no stamp (card S3), so the `sc` succeeded over it. At two
  vCPUs a ticket lock lost an update: one hart spun in `_raw_spin_lock`
  (called from `rcu_report_qs_rdp`) on a lock that nobody held, and the
  kernel reported a hard lockup at 24 s, on the interpreter too. An `sc` of
  its own `lr` (the same address and size) is now the host's compare and
  exchange against the value that the `lr` read, which the hart's own
  stores keep current (`own_write`), after the check of the stamps: the
  store-exclusive of aarch64 (card #1232), with the same accepted ABA case.
  Test: `a_store_of_the_other_hart_after_lr_fails_the_sc_on_a_bus_of_two_harts`.
- **F3. The windows of a boot stopped at Linux's PMU driver.** The windows
  of O3 and the pause line counted `minstret`, which Linux's SBI PMU driver
  inhibits early in the boot (`mcountinhibit.IR`), so C7's windows ended at
  4.3e9 instructions and no window followed 6.3e9. `Cpu::executed` counts
  every retired instruction whatever `mcountinhibit` says. Test:
  `the_steps_of_the_hart_count_on_while_minstret_is_inhibited`.

The unknown-is-loud log (G3e) names, on every boot, eight CSRs that
OpenSBI 1.8.1 probes and that P2 does not have: `0x10c` (`sstateen0`),
`0x14d` (`stimecmp`, Sstc), `0x30c` (`mstateen0`), `0x321` (`mcyclecfg`),
`0x3c0` (`pmpaddr16`), `0x7a0` (`tselect`), `0xda0` (`scountovf`) and
`0xfb0` (`mtopi`). Each takes the Illegal Instruction exception, as on
QEMU's CPU of M2, and OpenSBI goes on. No encoding outside G2 was logged
by any boot.

The pause line of a hart now names its PC, its mode, `mstatus` and `ra`:
it found F2.

## O5: the 18 boots

`bench/run.py --backend vmlab-hv --arch riscv64 --vcpus 1,2 --repeats 3
--suite boot --timeout-scale 0.33334` (600 s to agent ready), each boot on a
fresh overlay of the template, under the memory cap of the bench (24 GiB,
no swap), with the JIT on (the default). The time is from the spawn of
`vmlab-hv` to the answered handshake of the agent on `vmlab.agent.0`, the
readiness of vmlab. The binary was built at `b569bdf0` (F1 and F2). The
rows are in `bench/history/riscv64.jsonl`.

| Template | vCPUs | Runs (s) | Median (s) |
|---|---|---|---|
| debian-13 | 1 | 65.2, 70.8, 54.1 | 65.2 |
| debian-13 | 2 | 39.1, 42.2, 41.4 | 41.4 |
| fedora-42 | 1 | 126.8, 221.4, 140.7 | 140.7 |
| fedora-42 | 2 | 90.8, 96.3, 168.3 | 96.3 |
| ubuntu-24.04 | 1 | 134.9, 128.4, 124.7 | 128.4 |
| ubuntu-24.04 | 2 | 80.3, 76.3, 86.5 | 80.3 |

All 18 reached agent ready, the slowest in 221.4 s, and no serial log of
them has emergency mode. Every boot ran while other cards held up to four
VMs and builds on the host; the spread of Fedora is that load. The agent
saw two harts at 2 vCPUs (`nproc`). The margin of M4: the slowest boot used
37 % of the 600 s of `VM_READY_TIMEOUT`, the slowest median 23 %.

`s1_riscv64.rs` gained the same proof at the seam S1, outside `ci::check`
(`vmlab_ci_no_host_assets`): `debian_reaches_agent_ready_on_the_riscv64_virt_machine`
and the two of Fedora and Ubuntu, each given its template
(`VMLAB_HV_TEST_RISCV_DEBIAN`, `_FEDORA`, `_UBUNTU`) and the count of harts
(`VMLAB_HV_TEST_RISCV_VCPUS`), wait without a time limit for the agent,
ask it for `uname -m` and `nproc`, and refuse emergency mode in the serial
log. The bench boots above are the measurement.

## O3 over the whole Debian boot

A boot of `debian-13` at one vCPU (binary `1490701e`) wrote a window every
1,000,000,000 instructions from 300,000,000 to agent ready (88 s, 22
windows, the last at 21.3e9 instructions, which is near QEMU's 23.85e9 of
M2), and `rv64_window_lockstep` followed each against QEMU 11.1.3 with the
CPU of M2, at most 20,000,000 instructions a window, at `a21f8179` and its
two follow-ups.

| Window | Instructions before | Where | Compared | End |
|---|---|---|---|---|
| 0 | 0.3e9 | EDK2 PEI, in the flash | 0 | starts outside RAM |
| 1 | 1.3e9 | EDK2 DXE | 20,000,000 | budget |
| 2 | 2.3e9 | EDK2 | 20,000,000 | budget |
| 3 | 3.3e9 | grub | 356,953 | the I/O window of the PCI host |
| 4 | 4.3e9 | grub | 465,580 | the same |
| 5 to 9 | 5.3e9 to 9.3e9 | Linux | 20,000,000 each | budget |
| 10 | 10.3e9 | Linux | 1,470,252 | a device |
| 11 | 11.3e9 | OpenSBI | 182 | an interrupt of the leader |
| 12 | 12.3e9 | user | 2,848,379 | a device |
| 13 | 13.3e9 | Linux | 20,000,000 | budget |
| 14 | 14.3e9 | Linux | 6,928,483 | a device |
| 15 | 15.3e9 | user | 16,219,594 | a device |
| 16 to 19 | 16.3e9 to 19.3e9 | Linux and user | 20,000,000 each | budget |
| 20 | 20.3e9 | Linux | 5,049,281 | a device |
| 21 | 21.3e9 | Linux | 1,592,844 | a device |

274,931,548 instructions compared, no difference. 483 reads of `time` were
adopted from the leader.

The first run of the follower showed a difference in 5 windows, always the
same: after an `sret` to a user page whose leaf PTE is zero, QEMU's next
record is the first instruction of the trap handler with an instruction
page fault at that page, and ours is the user PC. QEMU's plugin reports the
fetch fault of an instruction as the handler's first instruction; our
follower takes that fault at its next step. The follower now takes it there
and compares again (47 such faults in the 22 windows). To find this, a
difference where the leader took a page fault names the leaf that the page
table holds for its address and the last writes of `satp` and `sfence.vma`
(`oracle/window.rs`); with the JIT off the difference was the same.

## O4: the hwref diff of a booted Debian

`scripts/hwref/riscv_boot.py` boots `debian-13` on QEMU (the CPU of M2, the
xHCI and the tablet of vmlab's argv taken out, which 3b does not present)
and on vmlab-hv (the PCI slots that QEMU gives: the serial port at 1, the
disk at 2), asks each agent for its kernel, its PCI functions, the
interrupts, `/proc/cpuinfo`, the log lines of SBI, the ISA, the timer and
the harts, and the compatibles of the device tree, takes out counts,
times and process numbers, and compares
(`approved-differences-riscv.json`). The answers are in
`docs/hwref/riscv-boot/`.

The three PCI functions (host bridge, virtio-serial, virtio-blk, with their
IDs, classes, INTx and drivers), the 14 lines of `/proc/interrupts` and the
ISA strings are the same. 5 lines differ, all approved: `marchid` (0x2a on
QEMU, 0 here, Q2), the `riscv,pmu` node (Q2), and the counters of the SBI
PMU (18 hardware counters on QEMU, 31 here: the 29 of the model, R3).

## The rows against QEMU

`bench/run.py --arch riscv64 --guest debian-13 --vcpus 1,4 --repeats 3`,
the full suite, on vmlab-hv (`1490701e`, JIT on) and on QEMU 11.1.3 with
the CPU of M2 (`--qemu-cpu`), recorded without a gate (3e Q4). The window
lockstep ran beside the vmlab-hv rows. Medians in seconds:

| Workload | vCPUs | vmlab-hv | QEMU, CPU of M2 | Ratio |
|---|---|---|---|---|
| boot_to_agent_ready | 1 | 66.0 | 31.0 | 2.1 |
| sha256_256M | 1 | 5.63 | 3.05 | 1.8 |
| xz_9_32M | 1 | 10.27 | 7.09 | 1.4 |
| boot_to_agent_ready | 4 | 36.3 | 16.9 | 2.1 |
| sha256_256M | 4 | 5.63 | 2.86 | 2.0 |
| xz_9_32M | 4 | 9.58 | 6.99 | 1.4 |

The digest of `sha256` and the round trip of `xz` held on every repeat.
`bench/run.py` gained the description of a riscv64 template on vmlab-hv:
the `virt` machine, `riscv_virt` firmware and the OpenSBI of F5
(`lib.RISCV_SBI`), and `env.jit` in its rows.

## Speed of the core

`bench/run.py --backend interpreter-block|jit --arch riscv64 --vcpus 1
--repeats 3`, built from archives of the merge base (`d569fcda`) and of
this card (`a9ce1e7c`) in the work folder, alternating twice, pinned by
`lib.reserve_cores` (#1205: 14-15,30-31 `free`, the last pair of the card's
JIT rows on 9,15,25,31 `loaded`). MIPS of each repeat:

| Workload | Before | After |
|---|---|---|
| Scalar loop, interpreter | 116.7, 116.6, 115.8; 116.9, 117.6, 119.0 | 109.5, 117.8, 116.3; 118.1, 111.5, 118.1 |
| CoreMark, interpreter | 109.5, 109.7, 110.0; 109.0, 108.8, 109.1 | 109.5, 109.5, 110.3; 110.4, 100.1, 102.8 |
| Scalar loop, JIT | 3502.6, 3483.7, 3482.1; 3442.5, 3437.0, 3483.4 | 3495.3, 3511.6, 3527.7; 3567.2, 3574.5, 3554.7 |
| CoreMark, JIT | 2473.0, 2482.5, 2476.4; 2497.6, 2466.5, 2414.4 | 2581.4, 2492.6, 2464.4; 2529.7, 2541.4, 2529.5 |

No change beyond the spread: neither program runs a `fence rw,rw` or an
`sc`, and the count of `Cpu::executed` is one add at retirement.

## Carried over from C7 and C8

- The loaded-host Debian boot of C7 that went to emergency mode after 90 s
  waiting for the partition of `/boot/efi`: F1. One boot of this card with
  F1 and before F2 (one vCPU, a probe run) timed out the same way; no boot
  after F2 did (34 boots of the three templates, 9 of them at one vCPU of
  Debian). Its cause is not shown: at one hart F2 changes nothing that this
  card could see, so it may come back (R4 names the INTx path under load).
- The Sail C-model lockstep with the JIT on (the commands of the C8 part),
  with the oracle library of card #1257 (`card-1257/oracle2` on helios):
  the integer group 29,212 streams and 13,496,237 instructions, the memory
  group 9,966 streams and 15,109,544 instructions, the FP group 22,538
  streams and 11,699,174 instructions (every rounding mode at least 100,000
  times), each with every form at least 100,000 times, no difference (seed
  1; 290.5 s, 272.1 s and 464.6 s). That library predates C4's adapter and
  stops the privileged group at its first CSR, so the privileged group and
  the CSR probe ran with a library built from this branch. The privileged
  group (seed 1) was stopped when every form had run at least 20,000 times
  (25,200 streams, 22,964,048 steps, the least `wfi` with 20,057, no
  difference); its 100,000 per form of C4 take about 100 minutes on the
  loaded host. `rv64_csr_probe` with the JIT on: 8 probes, no difference,
  and `oracle/csrs.txt` unchanged (`cmp`).

## Left to later cards

- C11: the bundled EDK2 and OpenSBI, the selection of vmlab-hv for riscv64,
  and the PCI slots of vmlab's description (the bench lets vmlab-hv place
  the functions; `riscv_boot.py` gives QEMU's).
- Phase 3c: the speed. A boot is about 2.1 times QEMU's time on the CPU of
  M2; a first profile of a fork-and-exec loop on Debian spent its time in
  the interpreter before a block is compiled, in the thunk of compiled
  accesses and in translation, because a block is keyed by its virtual PC
  and a library mapped at another address in each process is translated
  again.
- The aarch64 core lifts `DMB` as nothing too (`lift/system.rs`); a
  barrier of stores before loads there has the same exposure as F1 on an
  x86 host. Not changed here. (Fixed by card #1522: its section in the
  aarch64 `VERIFICATION.md`.)

## Sources

L2 (the RVWMO memory model and `fence`, the A extension's `lr` and `sc`),
L10 (QEMU 11.1.3 as a running program, its plugin stream and its guest's
answers). The x86 store buffer: the Intel SDM, volume 3, "Memory Ordering".
No QEMU source was read (X1), no GPL emulator was used (X2).

# Card C11 (#1401): the vmlab side

The proof of row C11 of the design: the firmware bundle gives the same bytes
twice, the unit tests of the selection, the refusals and the description,
and a riscv64 lab that comes up with `vmlab up` on vmlab-hv next to one that
is refused at `up` by name. All numbers come from helios on 2026-11-30.

## What C11 holds

- **F1.** `guest/build-riscv-virt.sh` builds `RISCV_VIRT_CODE.fd` and
  `RISCV_VIRT_VARS.fd` (32 MiB each) from the edk2 source that
  `build-ovmf.sh` pins, with Debian's `RISCV64_FLAGS`, `-DBUILD_SHELL=TRUE`,
  vmlab's vendor and version PCDs, `guest/logo/Logo.bmp`, seeded stack
  cookies and `-ffile-prefix-map` (`guest/riscv-virt/reproducible-source-path.patch`),
  by Bootlin's GCC 14.3 (`scripts/guest-toolchains.sh riscv64`, a new last
  layer of `build/Dockerfile`; Ubuntu's `gcc-riscv64-linux-gnu` conflicts
  with `gcc-multilib`). The EDK2 build carries the UEFI shell: it is the
  platform's default, said on the command line, and the script refuses a
  build without `Shell.efi`. This answers C7's F3: Debian's binary also
  has the shell compiled in, and a VM with a bootable disk never reaches it.
- **F2.** `guest/fetch-firmware.sh riscv64` takes `fw_dynamic.bin` from
  Debian's `opensbi` 1.8.1-1 (sha256 `fc7a5de7…`), the version QEMU 11.1.3
  loads, from snapshot.debian.org once the pool has dropped it.
- **F3.** `firmware/riscv64/` holds the three images, `VERSION`,
  `BUILDINFO` and `COPYRIGHT` (Debian's `copyright` of `opensbi` and then of
  `edk2`, under a heading each). `guest/package.sh` builds and requires it.
  `firmware::Sources::sbi` finds OpenSBI as the EDK2 pair is found: the
  host config's `firmware_dir`, the bundle, then the host's.
- **H1, H4.** `emulated_guest` is true for riscv64: automatic selection
  puts every riscv64 VM on vmlab-hv with no fallback, an existing QEMU
  identity moves at the next start (`QemuMigration`), and `hypervisor =
  "qemu"` stays a troubleshooting setting.
- **H2.** `riscv_virt_hardware_refusals` in `src/config/hypervisor.rs`, the
  one list read by validation and the lab daemon, refuses the list of V4
  plus secure boot and more than 14 GiB, each in a sentence that names
  riscv64. A display device the profile names is left out
  (`emulated_display_left_out`), and the VM is headless.
- **H3.** `describe::riscv_virt`: `riscv_virt` firmware with `sbi`, the
  agent's virtio-serial at slot 1, the disks, the CD-ROMs as read-only
  virtio-blk, then the NICs (stream or TAP queues without vhost-net), as
  QEMU's argv places them.
- **H5, H6.** The firmware lookup, `install.sh`, the PRD (§5.2, §22, §22.7),
  the manual, `CLAUDE.md`, `docs/agents/qemu-removal-remaining.md` and
  `examples/riscv64-ubuntu`. vmlab has no `vmlab doctor` verb, so there was
  nothing to change there.

## The same bytes twice

`build/run.sh bash guest/build-firmware.sh riscv64` in the image
`vmlab-build-b1401` (this branch's `build/Dockerfile`), twice, each from an
empty `firmware/riscv64/` and in its own temporary edk2 tree:

| File | sha256, both runs |
|---|---|
| `RISCV_VIRT_CODE.fd` | `489db47885e292d3be7a3de85a7a1ff7ccab8a3d1503ff86584c9838b057da19` |
| `RISCV_VIRT_VARS.fd` | `ea8094e953b1215444bd001ee1cf22818f1f7f8abcb158e62180cbaa6c1f70af` |
| `fw_dynamic.bin` | `fc2f3926245672a08c3d6574875705b6fd7958d25a71952603d851bab51d1e1c` |
| `COPYRIGHT` | `32a2dba9e396d88e297164d0d60807a1270c326cf6515a0a7fea6d6b4efcf980` |

`cmp` found `VERSION` and `BUILDINFO` the same too.

Card #2888 later added `guest/edk2/boot-logo-fw-cfg.patch` (the boot logo
from fw_cfg). One build in the e2e image's firmware stage on helios on
2026-12-21 gave `RISCV_VIRT_CODE.fd`
`47257c6a7b165737dbf6ebc80e1667cb3fbb54c734c0edfd4053f4a72681e049`, with
`RISCV_VIRT_VARS.fd` unchanged.

## The unit tests

- `config::hypervisor`: `automatic_selection_puts_riscv64_on_vmlab_hv_and_migrates_existing_qemu`,
  `a_riscv64_vm_is_refused_what_its_virt_machine_lacks_by_name`,
  `every_riscv64_linux_template_selects_vmlab_hv_and_runs_headless`, and the
  QEMU tests moved from riscv64 to ppc64 as the architecture vmlab-hv does
  not run.
- `vmlab_hv::describe`: `a_riscv64_vm_is_the_emulated_riscv_virt_machine_in_qemus_slots`,
  `what_a_riscv64_launch_cannot_describe_is_refused`.
- `qemu::firmware`: `riscv64_bundled_pair_and_sbi_beat_the_hosts`.
- `config::validate`: `tcg_and_another_arch_on_vmlab_are_refused` (riscv64
  with `accel = "kvm"`).
- `guest/tests/test_build_firmware.py`: the riscv64 route.

## vmlab up

A release build of the branch, run under its own XDG directories so that it
started its own supervisor, against the local store's templates:

- A lab whose riscv64 VM declares 9 vCPUs, a TPM, `usb = true`, `audio` and
  a `cpu_model`: `vmlab validate` and `vmlab up` exit 1 with five errors,
  one per device, each naming riscv64.
- `riscv64/debian-13` at 2 vCPUs and 2 GiB with one NIC, on the host's
  firmware (before the bundle existed): `up` exit 0, `hypervisor=vmlab`,
  ready 45 s after `up`; `uname -m` is `riscv64`, `nproc` is 2; no
  `qemu-system-riscv64` ran; `vm screenshot` says the machine has no
  display. The NIC (slot 3, `enp0s3`) took a DHCP lease from the segment
  and pinged its gateway once a `.network` file named it: the template's
  netplan matches its build-time MAC (`enp0s5`), which is the template's
  matter, not the machine's.
- The same template on the bundle installed under the data directory: the
  description names `firmware/riscv64/RISCV_VIRT_CODE.fd` and
  `fw_dynamic.bin`, and the VM was ready 48 s after `up`.
- A blank 1 GiB disk on the bundle: OpenSBI v1.8.1, then `RISC-V EDK2
  firmware version 2026.08+ds-2-vmlab`, `UEFI v2.70 (vmlab, 0x00010000)`,
  `UEFI Interactive Shell v2.2` and `Shell>` on the serial log, 10 s after
  `up`. The logo is seen only on a display, which the machine gains with R2.

## Speed

No code of `hv/` changed (the vmlab-hv binary of this branch is next's), so
the bench rows of the core stand as C10 left them.

## Sources

L4 and L5 (the licences of OpenSBI and EDK2, and Debian's `copyright`
files that ship beside them), Debian's `debian/rules` of `edk2`
2026.08+ds-2 for the flags. No QEMU source was read (X1), no GPL emulator
was used (X2).

# Card C12 (#1406): e2e `arch.emulated` for riscv64

The proof of row C12 of the design (O7): `just e2e::run` for
`arch.emulated` on `--hypervisor vmlab` runs a riscv64 guest on vmlab-hv
to the UEFI shell on the serial log, and no product path starts a
`qemu-system-riscv64`. All numbers come from helios on 2026-11-30.

## What C12 holds

- `e2e/labs/admin-lab` gains `rv01`: riscv64, `template = "scratch"`, one
  vCPU, 512 MiB and a blank 1 GiB disk, beside `arm01` and `arm16`.
- `emulated_aarch64` in `e2e/scenarios/admin.py` checks, on a vmlab run,
  that `rv01`'s process is `vmlab-hv`, that no `qemu-system-riscv64` runs,
  that its description is `riscv64`, `tcg`, `virt` with the `riscv_virt`
  firmware, the bundled `RISCV_VIRT_CODE.fd` and OpenSBI `fw_dynamic.bin`
  under `/usr/share/vmlab/guest/firmware/riscv64`, and no display, tablet
  or USB keyboard, and then waits for `OpenSBI`, `UEFI Interactive Shell`
  and `Shell>` on its serial log. A QEMU run still starts `arm01` alone,
  so it starts no riscv64 guest.
- The firmware stage of `e2e/Dockerfile` builds `riscv64` beside `x86_64`
  and `aarch64` (`guest/build-riscv-virt.sh` and its patch), so the image
  carries the bundle that a release installs.
- The scope tables of `e2e/features.py`: `arch.emulated` and its
  `EVERY_RUN` reason name the riscv64 guest, which runs on vmlab-hv on a
  vmlab run and on no QEMU run. No feature needs a QEMU run for riscv64.
  `e2e/run.py` and `e2e/README.md` say the same. `test_scope.py` counted
  8 features of phase 4 where `vm.raspi` made 9, a failure that was already
  in `next`; the count is now 9 and the six tests pass.

## The run

`VMLAB_E2E_IMAGE=vmlab-e2e-b1406 VMLAB_BUILD_IMAGE=vmlab-build-b1406
just e2e::run --only admin --hypervisor vmlab` at commit `181d5e51`:

- The image's `/usr/share/vmlab/guest/firmware/riscv64` holds
  `RISCV_VIRT_CODE.fd`, `RISCV_VIRT_VARS.fd`, `fw_dynamic.bin`, `VERSION`,
  `BUILDINFO` and `COPYRIGHT`. The image has no `qemu-system-riscv64`
  binary at all (`qemu-system-x86` and `qemu-system-arm` only), so a
  product path cannot start one there.
- `vmlab up` of `admin-lab` exit 0 in 20.7 s, with `rv01` as
  `vmlab-hv --machine …/rv01/machine.json`.
- `rv01`'s serial log at the first poll: `OpenSBI v1.8` (Base ISA
  `rv64imafdcb`, `zicntr,zihpm`, 29 MHPM counters), then `RISC-V EDK2
  firmware version 2026.08+ds-2-vmlab`, `UEFI Interactive Shell v2.2`,
  `UEFI v2.70 (vmlab, 0x00010000)`, the mapping of its blank disk as
  `BLK0` and `Shell>`.
- `[admin] PASS arch.emulated: … a riscv64 machine on vmlab-hv reached
  OpenSBI and the UEFI shell on serial, no qemu-system-riscv64`.

The suite ended `pass: 12 (of 12) on vmlab-hv through phase 4 excluding
phase 3`.

The same image with `--hypervisor qemu`: `vmlab up arm01` alone, `PASS
arch.emulated: qemu-system-aarch64 -accel tcg; the bundled AAVMF reached
its UEFI shell on serial; vm screenshot wrote a PNG`, `pass: 1, skip: 11
(of 12) on qemu`. The lab with `rv01` in it validates on a QEMU run, and
`rv01` is not started.

So riscv64 runs on vmlab-hv in this e2e, and C16 of 3d (#1051) is free
of it (operator decision Q3).

## Speed

No code of `hv/` changed, so the bench rows of the core stand as C10 left
them.

## Sources

None beyond those of C11. No QEMU source was read (X1), no GPL emulator
was used (X2).

# Card #1442: the display, virtio-gpu, the xHCI keyboard and tablet, and the e2e screenshot

The follow-up of Q3 (answer O1) and of row R2 of the table in V4: the
riscv64 `virt` machine takes the 2D virtio-gpu and the xHCI of the USB
tablet and keyboard of the aarch64 machine, with no new device. All
numbers come from helios on 2026-12-01.

## What the card holds

- `vmlab-hv-vmm/src/riscv_virt.rs`: `display` (a 2D virtio-gpu, no ROM,
  no host GPU), `tablet` and `usb_keyboard` are no longer refused. The
  two functions are placed after the NICs by the slot-placing code of C7,
  so each takes INTA of its slot on PLIC sources 32 to 35 and has no MSI.
  The GPU is the machine's video and the xHCI its input, as on aarch64:
  the display sockets, the input path, the xHCI poll, reset and snapshots
  are the shared code of `VmShared`. `usb` (passthrough, R3) stays
  refused. A keyboard without the tablet's xHCI is refused.
- `src/labd/hypervisor/vmlab_hv/describe.rs`: a riscv64 VM whose profile
  names a display gets the virtio-gpu after its NICs and the xHCI after
  that, with `usb_keyboard`, as `describe::virt` does for aarch64. A VM
  with no display device is headless and its xHCI takes the slot after
  the NICs.
- `src/config/hypervisor.rs`: the display device is no longer left out.
  A display device other than `virtio-gpu-pci` is refused by name, as on
  aarch64. `emulated_display_left_out` is gone, and `labd/vm.rs` gives a
  riscv64 VM with a display device its screen, input and recording verbs.
- e2e: `rv01` of `admin-lab` is described with the display, the tablet
  and the keyboard, and `arch.emulated` takes a screenshot of it on
  vmlab-hv after the UEFI shell.

## Tests in `ci::check`

- `riscv_virt::tests::the_display_and_the_xhci_of_the_tablet_and_keyboard_are_pci_functions_on_intx`:
  1af4:1050 class 0380 in its slot and 1b36:000d class 0c0330 in its
  slot, each with interrupt pin INTA, the keyboard and the tablet on the
  root ports of the xHCI, and the display sockets served.
- `riscv_virt::tests::a_description_that_is_not_a_riscv64_virt_machine_is_refused_by_name`:
  `virtio-vga`, a display ROM, `usb_keyboard` without the tablet and
  `usb` are refused by name.
- S1 without a host asset,
  `riscv_acceptance::a_riscv64_virt_machine_with_a_display_serves_its_screen_and_its_input`:
  the control socket says `Display` and `Input`, both display sockets are
  served, the screen is the 640x480 placeholder before a driver, keys and
  pointer moves go in while an M-mode guest counts, and an online snapshot
  with the two functions saves and loads (the count comes back).
- vmlab: `a_riscv64_vm_is_the_emulated_riscv_virt_machine_in_qemus_slots`
  (display at 6 and xHCI at 7 after the NIC at 5, headless xHCI at 6),
  `a_riscv64_vm_is_refused_what_its_virt_machine_lacks_by_name`
  (`virtio-gpu` and `virtio-vga` taken, `std` and `ramfb` refused) and
  `every_riscv64_linux_template_selects_vmlab_hv_with_its_display`.

## The proof (S1 with the assets, outside `ci::check`)

`riscv_acceptance.rs` in `vmlab-hv`, release build at `72d85e1b`, with
`VMLAB_HV_FIRMWARE_DIR_RISCV64` set to the bundle of the e2e image
(OpenSBI 1.8.1-1, EDK2 `2026.08+ds-2-vmlab` of `guest/build-riscv-virt.sh`)
and `VMLAB_HV_TEST_RISCV_DEBIAN` set to `debian-13` 13.20261001.0. 3 of 3
passed. Both tests skip without their assets and wait for the guest with no
time limit (`vmlab_ci_no_host_assets`).

- `edk2_shows_the_vmlab_logo_and_its_shell_on_the_virtio_gpu_and_reads_the_usb_keyboard`
  (P4): a frame of the virtio-gpu before the shell holds
  `guest/logo/Logo.bmp` pixel for pixel, at (543, 371) of 1280x800. The
  UEFI shell then ran `echo vmlab-usb-keyboard`, typed as qcodes over the
  display socket on the USB keyboard of the xHCI, and the shell's screen
  has 6,634 lit pixels.
- `debian_shows_its_console_on_the_virtio_gpu_and_reads_the_usb_keyboard_and_tablet`:
  the guest's kernel says `xhci_hcd 0000:00:04.0`, `input: QEMU QEMU USB
  Keyboard`, `input: QEMU QEMU USB Tablet`, `[drm] Initialized virtio_gpu`
  and `fb0: virtio_gpudrmfb frame buffer device`. `/proc/interrupts` has
  `xhci-hcd:usb1` on PLIC 32 (slot 4) and the GPU (`virtio2`, slot 3) on
  PLIC 35, both counting up. With `login:` on tty1, the screen is 1280x800,
  1,146 lit pixels, and tesseract reads `Debian GNU/Linux 13 debian tty1`
  and `debian login:` on it. Keys (left shift) and pointer moves sent over
  the display socket arrive in the guest: the first 24-byte events read
  from `/dev/input/by-id/usb-QEMU_QEMU_USB_Keyboard_68284-…-event-kbd`
  are `EV_MSC` `MSC_SCAN` 0x700e1, and from
  `usb-QEMU_QEMU_USB_Tablet_28754-…-event-mouse` `EV_ABS` `ABS_X`.

## e2e

`VMLAB_E2E_IMAGE=vmlab-e2e-b1442 VMLAB_BUILD_IMAGE=vmlab-build-b1442
just e2e::run --only admin --hypervisor vmlab` at `c2883a40` (the e2e and
machine code of this card): `rv01` described with `"display": {"device":
"virtio-gpu"}`, a tablet and `usb_keyboard`, OpenSBI v1.8 and `Shell>` on
its serial log, `vmlab vm screenshot rv01` wrote a PNG, `PASS
arch.emulated`, and the suite ended `pass: 12 (of 12) on vmlab-hv through
phase 4 excluding phase 3`.

## Speed

The core and the headless machine did not change. The bench pin of #1205
(`bench/run.py --backend vmlab-hv --arch riscv64 --vcpus 1 --repeats 3
--suite boot --guest debian-13`, the release binary of this card, cores
12, 15, 28 and 31 under load) gave 68.4, 54.6 and 68.3 s to agent ready,
median 68.3 s, against C10's 65.2 s (65.2, 70.8, 54.1): the same within
the spread.
The same binary with the display, the Debian S1 test above three more
times at `95e7beb1` (not pinned, 2048 MiB): agent ready after 65.6, 66.6
and 70.4 s, median 66.6 s, each run passing. The virtio-gpu, the xHCI and
the guest's framebuffer console add no time that the spread of the
headless rows can show.

## Sources

No document of a device was read for this card: the two functions are
those of #1225, unchanged. No QEMU source was read (X1), no GPL emulator
was used (X2).

# Phase 3c card C1 (#1533): the JIT counters as product code

Row C1 of `../../docs/plans/phase-3c-riscv64-speed/DESIGN.md`: the
counters of `measure/probe.patch` as product code, a JIT line on stderr at
the end of a run, and `boot_mips` in the bench rows of riscv64. All
numbers come from helios (Ryzen 9 9950X) on 2026-12-03 between 02:19 and
03:14, under the load of other cards (load average 9 to 37 of 32
threads), with the bench pin of #1205 and one VM at a time. Work folder
`/home/vmlab/src/stc/b1533`.

## What the card holds

- `src/exec/stats.rs`: `Stats`, the counts of one hart. Aliases (a
  translation of a `(physical PC, context)` that the hart translated
  before at another virtual PC, and those in U-mode), the time of the
  translations and of the compiles (`Instant` around `translate` and
  `jit::compile`), the blocks and instructions of the interpreter, the
  stops by kind (`StopKind`: AMO, `lr`, `sc`, `fence`, CSR, `sfence.vma`,
  `mret`/`sret`, `wfi`, `ecall`, `ebreak`, illegal, fault) at a block head
  (the stop is the first instruction of its block) and at a block end, CSR
  accesses by number (writes, and accesses that only read), `sfence.vma`
  by operands (none, ASID, address, both), the SBI timer calls (an
  `ecall` from S-mode with `a7` the `TIME` extension and `a6` 0, or the
  legacy extension 0), and the histogram of runs per block.
- `exec/jit.rs`: `JitCounts` gains the drops of the whole fast TLB by
  cause (a change of level or of the key of a level, an epoch of `mmu`,
  `satp`, the host mapping or kind of memory) and the bytes and the
  resets of the code region.
- `Cpu::jit_line` renders the counts. Its start is the line of aarch64
  (`bench/lib.py`'s `JIT_REPORT`: instructions, interpreter, compiled,
  refused, bytes, resets, compile time), so `run.py` keeps the last line
  of each riscv64 run in `env.jit_reports`. With `histogram` it walks the
  store for the runs per block.
- `vmlab-hv-vmm`: the riscv64 vCPU logs `vcpu N: JIT: …` every 10^9
  instructions with the JIT on, as aarch64 does, and at the exit of the VM
  (`RiscvVirt::report_end`, from `Vm::wait`) the line of the whole run with
  the runs per block. With `VMLAB_HV_BOOT_INSTRUCTIONS` it also writes
  `boot instructions: N I`, the instructions the hart retired whatever
  `mcountinhibit` says (`Cpu::executed`, C10).
- `bench/run.py`: `measures_boot_mips` takes every riscv64 VM template
  boot without a probe (not `flat-rv64gc`): the run quits at agent ready
  and reads `boot instructions`, as the aarch64 Debian boots do. The debug
  port's `read_registers` gives `minstret`, which Linux inhibits early in a
  boot, so it is not used for riscv64.

What the histogram counts: the runs of a block that the loop starts (the
interpreter, or an entry into its compiled code from `run_block`) and the
jump-cache misses served with it. A run reached by a linked jump or a hit
of the jump cache inside compiled code is not counted per block (the
`chained` and jump-cache-hit totals of the line are those runs). So the
share of blocks with one run is an upper bound of the blocks that run
once, not a measure of it: C7's decision needs a count inside compiled
code if it rests on this.

The cost of the counters: two clock reads per translation and compile
(W1c: about 0.3 s of a boot), one map insert per translation for the
aliases, and a counter add on each stop. The alias map holds one entry
of 24 bytes per distinct `(physical PC, context)` (est. 100 to 200 MB at
the 4 million blocks of a Fedora boot, beside a block store of GBs, K5);
`Cpu::flush` empties it with the store. C4, which keys the store by
physical PC, makes it unneeded.

## Tests in `ci::check`

- `exec::stats::tests`: the bucket of a run count, the alias rule (same
  PC, another PC, another context, after a flush), the two SBI timer
  calls, the top CSRs.
- `tests/stats.rs`:
  `the_stops_are_counted_by_kind_at_a_block_head_and_at_its_end` runs a
  loop of a CSR read at a block head, a CSR write and an AMO at a block
  end, `sfence.vma` without and with an address, three times, with the JIT
  on and off, and checks every count, the CSR numbers, the `sfence.vma`
  kinds, the interpreter's instructions and the histogram;
  `the_jit_line_starts_as_the_line_of_aarch64_and_names_every_count`
  checks the line.
- `bench/test_bench.py`: `measures_boot_mips` for the riscv64 templates
  (not `flat-rv64gc`, not with a probe, not another suite or QEMU), and
  the riscv64 line read by `JIT_REPORT`.

## The counts of the three boots

The line at agent ready of the bench's boot suite (the run quits there),
release build of this card at `e43864a7`, one vCPU, 2 GiB. Debian and
Ubuntu: the median run of three by boot time, with the range of the three
where it matters. Fedora: repeats 1 and 2 (repeat 3 went to emergency
mode, below).

| | debian-13 | fedora-42 | ubuntu-24.04 |
|---|---|---|---|
| Boot to agent ready (s) | 62.6 | 136.4 | 132.9 |
| Instructions | 21.10 G (20.81 to 21.35) | 34.92 G, 36.17 G | 35.15 G (35.15 to 38.18) |
| boot_mips | 337 | 256, 261 | 264 |
| Translations | 5.15 M | 7.52 M | 7.36 M |
| of them aliases | 1.68 M (32.6 %) | 3.18 M (42.3 %) | 3.04 M (41.3 %) |
| aliases in U-mode | 99.97 % | 99.99 % | 99.98 % |
| Translation time | 7.18 s | 12.35 s | 12.04 s |
| Compiles, and their time | 2.74 M, 3.73 s | 5.02 M, 7.38 s | 4.79 M, 7.03 s |
| Blocks in the store | 2.33 M | 4.09 M | 3.94 M |
| Blocks run by the interpreter (instructions) | 20.4 M | 37.0 M | 28.0 M |
| Runs of compiled code | 42.6 M | 84.8 M | 62.4 M |
| Jump-cache hits, misses served | 506 M, 43.2 M | 946 M, 127 M | 807 M, 75.6 M |
| Inline accesses, fast TLB misses (rate) | 5.84 G, 95.9 M (1.6 %) | 11.63 G, 240 M (2.1 %) | 10.35 G, 160 M (1.5 %) |
| Fast TLB drops: level, epoch, `satp` | 2.37 M, 516 k, 12.6 k | 3.76 M, 907 k, 62.8 k | 2.73 M, 600 k, 34.8 k |
| `sfence.vma`: all, ASID, page, page and ASID | 11.3 k, 1.2 k, 470 k, 33.2 k | 3.2 k, 1.7 k, 843 k, 58.5 k | 1.8 k, 2.0 k, 558 k, 38.1 k |
| SBI timer calls | 27.1 k (25.5 to 28.4) | 224 k, 230 k | 66.9 k (60.3 to 67.1) |

Stops, in millions, at a block head / at a block end (the same runs):

| | debian-13 | fedora-42 | ubuntu-24.04 |
|---|---|---|---|
| CSR | 13.32 / 8.64 | 26.07 / 20.12 | 17.54 / 12.92 |
| AMO | 0.71 / 7.08 | 1.33 / 14.85 | 0.47 / 10.25 |
| `lr` | 0.51 / 1.40 | 0.02 / 3.57 | 1.26 / 2.43 |
| `sc` | 1.40 / 0.86 | 2.75 / 1.50 | 2.97 / 1.31 |
| `fence` (W before R) | 1.23 / 0.17 | 3.15 / 0.42 | 2.29 / 0.25 |
| `sfence.vma` | 0.47 / 0.05 | 0.31 / 0.59 | 0.07 / 0.53 |
| `mret`/`sret` | 0.00 / 0.47 | 0.00 / 1.21 | 0.00 / 0.85 |
| `ecall` | 0.01 / 0.33 | 0.01 / 0.80 | 0.01 / 0.65 |
| access fault | 0.02 / 0.06 | 0.07 / 0.09 | 0.04 / 0.07 |
| All at a head | 17.7 | 33.7 | 24.6 |

The CSRs (C2's H1c), Debian: writes of `sstatus` 15.9 M (`csrs`/`csrc`
of SUM and SIE around every user access and every critical section),
`sscratch` 1.26 M, `sepc` 0.43 M; reads of `sstatus` 1.90 M, `scause`,
`sscratch`, `stval` and `sepc` 0.43 to 0.44 M each, `mscratch` 0.19 M.
Fedora and Ubuntu have the same order, with `sstatus` writes at 30.3 M and
20.0 M; Fedora reads `mscratch` (0x340) 1.57 M times, second after
`sstatus`, from OpenSBI's M-mode trap entry of its 224 k timer calls.

Runs per block (the histogram, above for what it counts), of the blocks
of the whole boot:

| | debian-13 | fedora-42 | ubuntu-24.04 |
|---|---|---|---|
| Blocks | 2.36 M | 4.10 M | 3.96 M |
| One run from the loop | 72.9 % | 73.8 % | 76.1 % |
| Fewer than 8 | 90.9 % | 91.4 % | 92.7 % |
| Fewer than 16 | 94.1 % | 94.0 % | 95.2 % |

Debian at two vCPUs (three runs): 21.7, 21.8 and 22.0 G instructions of
both harts to agent ready, boot_mips 426, 452 and 450.

## The counts of the W2 probe

The fork-and-exec probe of W2 (400 runs of `/bin/true`, 200 of `ls /`)
after agent ready, one run per template. The window is the difference of
vCPU 0's periodic JIT lines, the last before agent ready and the first a
second after the probe ended; the lines come every 10^9 instructions, so
the window is a few seconds wider than the probe. Ubuntu wrote no
periodic line after its probe: its window ends at the line of the end of
the run and holds the guest's shutdown.

| | debian-13 | fedora-42 | ubuntu-24.04 |
|---|---|---|---|
| `/bin/true` x400, `ls /` x200 (s, guest clock) | 25, 14 | 34, 19 | 34, 13 |
| Window (s), probe (s) | 44.9, 40.0 | 77.6, 55.0 | 84.5, 47.0 |
| Instructions | 3.00 G | 5.00 G | 3.30 G |
| Translations | 3.97 M | 4.27 M | 4.25 M |
| of them aliases | 3.39 M (85.5 %) | 3.58 M (83.8 %) | 3.48 M (81.9 %) |
| Translation, compile time (s) | 8.29, 6.18 | 9.12, 7.19 | 8.47, 6.63 |
| Compiles | 4.16 M | 4.78 M | 4.56 M |
| Blocks run by the interpreter | 8.56 M | 13.64 M | 7.60 M |
| Runs of compiled code | 20.7 M | 38.0 M | 22.4 M |
| Fast TLB misses / inline accesses | 3.2 % | 4.5 % | 5.2 % |
| Fast TLB drops: level, epoch, `satp` | 1.14 M, 309 k, 9.3 k | 1.48 M, 542 k, 30.0 k | 805 k, 326 k, 16.1 k |
| `sfence.vma` page, page and ASID | 288 k, 20.2 k | 503 k, 36.0 k | 301 k, 23.1 k |
| SBI timer calls | 22.2 k | 121 k | 36.7 k |
| CSR stops, head / end | 5.96 M / 3.21 M | 9.74 M / 7.07 M | 5.13 M / 3.40 M |
| AMO stops, head / end | 0.47 M / 4.16 M | 0.85 M / 7.67 M | 0.16 M / 3.88 M |

The alias share and the translation time agree with W2 (68 to 95 %, 22 to
41 % of the time): translation with compile is 32 % of Debian's window.

## Rows

`bench/run.py --backend vmlab-hv --arch riscv64 --suite boot
--timeout-scale 3 --vcpus V --repeats 3 --guest G`, the bench pin of #1205
(no `--cpus`), recorded in `bench/history/riscv64.jsonl` as the before
rows of 3c. The host was not quiet. M1c asks for a quiet hour, and none
came in the window of this card: the rows' `env` records a load average of
9 to 12 for the Debian rows and 11 to 14 for the Ubuntu and two-vCPU rows.
Whether these loaded rows are accepted as the 3c baseline is for the board
leader (F3).

| Build | Template | vCPUs | Boot to agent ready (s) | Median | boot_mips (median) |
|---|---|---|---|---|---|
| base `b5dc0e48` (`next`) | debian-13 | 1 | 76.4, 58.6, 59.0 | 59.0 | not counted |
| C1 `e43864a7` | debian-13 | 1 | 57.0, 62.6, 65.0 | 62.6 | 365, 337, 328 (337) |
| C1 | ubuntu-24.04 | 1 | 142.7, 132.9, 121.0 | 132.9 | 268, 264, 291 (268) |
| C1 | debian-13 | 2 | 51.0, 48.3, 48.8 | 48.8 | 426, 452, 450 (450) |
| C1 | fedora-42 | 1 | 136.4, 138.7, emergency mode | no row | 256, 261 |

The base and C1 Debian rows overlap (58.6 to 76.4 s against 57.0 to
65.0 s): the counters cost less than the spread of the host. The three
W2 probe runs (one sample each, at loads up to 33) are not in the history:
`check.py` compares the newest row of each guest and workload with the one
before it and does not tell a probe run from a boot run, so they would
have become the baselines of C2 to C7. Their counts are above.

Four of the seven rows say `"dirty": true`. The checkout was clean at
`e43864a7`; each configuration after the first saw the history file that
the bench itself had appended to (`run.py`'s `git status` check). The code
built and run is that of the commit.

- **F1.** Fedora repeat 3 went to emergency mode (`Dependency failed for
  local-fs.target`), C7's and C10's F1 and the design's M1b at a load of
  15. It was stopped by hand, so the Fedora configuration wrote no row.
  A second run of the configuration at 03:03 (load 18 to 37) went to
  emergency mode in its first repeat and was stopped the same way. No
  Fedora row was recorded. The counts above are from the two boots that
  reached agent ready.
- **F2.** `bench/run.py` does not see a VM that exits while it waits for
  the agent: `VmSession.exit_code` reads `Popen.returncode` without a
  `poll`, so a killed VM leaves the bench waiting out the deadline (1800 s
  times `--timeout-scale`). The bench was stopped by hand. Not fixed here.
- **F3. A second try at quieter rows failed.** At 03:40 the load average
  was 8 to 11, so the C1 rows were run again from a clean checkout at
  `e0c4b8fb` (the history file reset between configurations, so no row
  would be dirty). The load rose to 24 within two minutes: Debian
  repeat 1 took 122.8 s to agent ready (boot_mips 183, against 57.0 to
  65.0 s above), and repeat 2 went to emergency mode (`Timed out waiting
  for device`, `boot-efi.mount`, `local-fs.target`). The run was stopped
  and wrote no row. The rows above stay as the before rows of 3c unless
  the board leader asks for a run at a quiet hour, which a later card can
  add with the same command.

## Sources

None beyond the design and the documents of the riscv64 SBI (the `TIME`
extension's ID and `sbi_set_timer`, and the legacy `set_timer` of
extension 0). No QEMU source was read (X1), no GPL emulator was used
(X2).

# Phase 3c card C2 (#1534): stops inside compiled code

Row C2 of `../../docs/plans/phase-3c-riscv64-speed/DESIGN.md` (H1): the
AMOs, `lr` and `sc` as direct calls of compiled code, the store-before-load
`fence` inline, the CSR reads that a boot makes most inside the block, and
a stop at a block head run without a block. All numbers come from helios
(Ryzen 9 9950X) on 2026-12-03 between 10:44 and 12:30, under the load of
other cards (load average 7 to 37 of 32 threads), with the bench pin of
#1205 and one VM at a time. Work folder `/home/vmlab/src/stc/b1534`.

## What the card holds

- **H1a.** `lift/atomic.rs` lifts `lr`, `sc` and the AMOs as one
  `Event::AtomicMemory` of the block (`Builder::atomic`), its code naming
  the mnemonic (`atomic::MNEMONICS`). `lower` makes it a `Code::Call` whose
  callee is `Callee::Atomic`, and `Call::effect` runs it through
  `exec::atomic`, the body of the former `Cpu::atomic` as a function of the
  memory, the MMU, the state and the reservation: the interpreter runs it
  in place, compiled code calls it directly (`jit::Effect::direct`,
  `exec/jit.rs` `effect_call`). A refused or misaligned access leaves the
  block through the exit of its instruction (`Stop::AccessFault`, the
  exception in `Cpu::pending`, as for a load). `sc` and the AMOs end their
  block after them, as a store does (R6); `lr` does not. `sc` keeps the
  compare-and-exchange against the value of its `lr` (C10). `Stop::Atomic`
  is gone.
- The reservation and the inline stores: an `lr` inside compiled code
  points the run's write table at the empty table, so the stores after it
  go through the thunk and `own_write` keeps the reservation, as for a run
  entered with one; the `sc` that ends the reservation points it back at
  the fast TLB (F1).
- **H1b.** A `fence` with W in its predecessor set and R in its successor
  set is the ordered helper `helpers::FENCE`, `Callee::Fence`: a host
  `SeqCst` fence in the interpreter and an inline `mfence` in compiled code
  (`vmlab-hv-tcg-jit`: `Effect::fence`, `Asm::mfence`, its encoding checked
  against llvm-mc with the other forms). The other fences stay nothing.
- **H1c.** `lift::csr_in_block`: a read of `sstatus` or `mstatus` is the
  block's own `mstatus` slot under a mask, so an FP instruction earlier in
  the block that made FS dirty shows in it; a read of `sscratch`, `sepc`,
  `scause`, `stval`, `mscratch`, `mepc`, `mcause` or `mtval` is the ordered
  helper `helpers::CSR_READ`, `Callee::Csr`, read from the state of the
  hart, which nothing inside a block changes. Only where the privilege of
  the block may read the CSR (bits 9 and 8 of its number), and only a read
  (`csrrs`/`csrrc` of `x0`, the immediate forms with 0). Every CSR write
  stays a stop, as do the other CSRs, `ecall`, the returns and
  `sfence.vma`. These reads are no longer in the JIT line's `CSR reads`.
- **H1d.** `run_block`: a block whose last exit completes no instruction
  and stops runs that stop at once (`Cpu::stop`), without the interpreter,
  without `run_compiled` and without settling the JIT forms.
- The replay check (O2) does not run a block that holds an instruction of
  A (`Translated::atomic`): its memory of a replay has no reservation to
  replay. Such blocks are covered by the lockstep and the stress tests
  below.
- The JIT line keeps its kinds: `amo`, `lr`, `sc` and `fence` count 0 from
  this card on.

## Tests in `ci::check`

- `tests/jit.rs`: `the_instructions_of_a_run_inside_compiled_blocks` (an
  `amoadd.d` and an `lr.d`/`sc.d` retry loop whose `lr` heads the block
  that its branch goes to, 100 times: the totals, one stop (the `ecall`), no
  block in the interpreter with the JIT on, the same state on and off);
  `a_store_between_lr_and_sc_keeps_the_reservation` (a store to the
  reserved address between `lr` and `sc`, three times: every `sc`
  succeeds, JIT on and off); `the_reads_of_the_hot_csrs_stay_inside_their_block`
  (`mscratch`, `mepc`, `mstatus` and `sstatus` after an FP move that made
  FS dirty, `sscratch`: one block, one stop, the values);
  `a_fence_of_stores_before_loads_is_a_host_fence_inside_its_block` (was
  "is a step of the loop": no stop, compiled).
- `tests/atomics.rs`: the stress test of C8 at two and four harts, JIT on
  and off (`two_and_four_harts_lose_no_update_through_lr_sc_and_the_amos`,
  R4), and the misaligned faults with the JIT on and off.
- `tests/stats.rs`: the AMO of the loop is no stop, and with the JIT on no
  block runs in the interpreter.
- `lift::tests`, `lift::atomic::tests`: the CSRs a block reads and where;
  the sizes of the instructions of A.
- `vmlab-hv-tcg-jit`: `a_fence_effect_is_inline_and_calls_nothing`.

## O1: the memory group against the Sail C model, JIT on

`just tcg-rv64-lockstep memory 100000 1` with the JIT on (the default) on
the code of `08c9b479` (the commit before F1, whose change is to the run
loop of compiled code only; a step of the lockstep runs one block of one
instruction): 9,966 streams, 15,109,544 instructions, no difference,
330.9 s. Every form ran at least 100,000 times: the least were `lhu`
100,006 and `amomind` 100,046; `lr.d` 100,127, `lr.w` 100,801, `sc.d`
172,880, `sc.w` 173,452, `fence` 100,542, `fence.tso` 100,452. The oracle
library was built for this run (`tcg-lockstep-oracle-build`).

## The zero-instruction blocks of a boot

The JIT reports of the rows below (`env.jit_reports`, one per repeat). A
block that the interpreter runs holds at least one instruction unless it
starts at a stop, so blocks less instructions is a floor of the blocks of
no instruction.

| | debian-13, 1 vCPU | ubuntu-24.04, 1 vCPU | debian-13, 2 vCPUs (vCPU 0) |
|---|---|---|---|
| Before: blocks in the interpreter | 20.42 to 20.55 M | 27.28 to 27.85 M | 8.75 to 9.73 M |
| Before: their instructions | 2.79 to 2.80 M | 3.40 to 3.42 M | 1.08 to 1.40 M |
| Before: blocks of no instruction, at least | 17.6 M | 23.9 M | 7.7 M |
| After: blocks in the interpreter | 2.79 to 2.81 M | 3.39 to 3.42 M | 1.28 to 1.97 M |
| After: their instructions | the same counts | the same counts | the same counts |

After the card the interpreter runs as many blocks as instructions (the
single steps at the end of a budget, and blocks on a page that PMP does not
give one answer), and `run_block` runs a stop at a block head before the
interpreter is reached, so the blocks of no instruction are 0: below 1 % of
before.

The JIT line at the end of the third Ubuntu repeat after the card (C1's
Ubuntu column in brackets): stops at a block head 12.54 M (24.6 M), of them
CSR 12.43 M (17.54 M) and AMO, `lr`, `sc` and `fence` 0 (7.0 M); stops at a
block end 12.94 M, CSR 10.91 M (12.92 M) and the instructions of A 0
(14.0 M); runs of compiled code 37.6 M (62.4 M); fast TLB misses 155 M of
10.47 G inline accesses, 1.5 % (1.5 %). For Debian (a kept run of the
build before F1, whose stops are those of the card): head stops CSR 9.84 M
(13.32 M), `sfence.vma` 0.47 M, the instructions of A and `fence` 0;
runs of compiled code 28.5 M (42.6 M).

## Rows

`bench/run.py --backend vmlab-hv --arch riscv64 --suite boot
--timeout-scale 3 --vcpus V --repeats 3 --guest G`, the bench pin of #1205
(no `--cpus`), `next` at `c9023ee0` and the card at `33c30593` in turn per
configuration, recorded in `bench/history/riscv64.jsonl`. The host was not
quiet (load average at the start and the end of each configuration in the
last column).

| Build | Template | vCPUs | Boot to agent ready (s) | Median | boot_mips (median) | Load |
|---|---|---|---|---|---|---|
| before `c9023ee0` | debian-13 | 1 | 68.7, 68.3, 68.3 | 68.3 | 303.5 | 14.0 to 10.5 |
| C2 `33c30593` | debian-13 | 1 | 92.2, 76.3, 75.1 | 76.3 | 272.9 | 10.5 to 13.7 |
| before | debian-13 | 2 | 62.9, 44.3, 44.2 | 44.3 | 485.2 | 9.8 to 8.8 |
| C2 | debian-13 | 2 | 45.5, 44.6, 53.9 | 45.5 | 473.7 | 8.8 to 11.1 |
| before | ubuntu-24.04 | 1 | 113.7, 110.7, 125.4 | 113.7 | 311.3 | 7.2 to 11.0 |
| C2 | ubuntu-24.04 | 1 | 133.1, 113.8, 109.5 | 113.8 | 307.2 | 10.1 to 8.8 |

The card does not show the 3 to 5 % of the design's estimate (section 7)
above the spread of the host: Ubuntu and Debian at two vCPUs are equal
within it, and Debian at one vCPU is 12 % slower at the median, in a run
whose load rose from 10.5 to 13.7 while the before run's fell from 14 to
10.5. A first round, under the load of a `ci::check` of this card, gave
Debian at one vCPU 130.0 s before and 91.0 s after. No speed bar applies
(Q1). C8 measures again on a quieter host. Fedora was not run: its boots
went to emergency mode under load in C1 (C1's F1).

Six of the twelve rows say `"dirty": true`: each configuration after the
first saw the history file that the bench itself had appended to, as in
C1. The code built and run is that of the commit.

- **F1.** The first round of after rows, at `08c9b479`, had Ubuntu at
  122.4 s before and 149.8 s after, and the JIT line of a kept Debian boot
  showed fast TLB misses at 266 M of 5.54 G inline accesses (4.8 %, C1
  1.6 %). After an `lr` inside compiled code the write table stayed empty
  for the rest of the run (up to `CHUNK`, 16 K instructions), so every
  store went through the thunk until the run ended. `33c30593` points the
  table back at the fast TLB when the `sc` ends the reservation; the miss
  rate went back to 1.5 %. Those first rows are not in the history.
- **F2.** The replay check (O2) does not cover a block with an instruction
  of A. Covering it would need a replay memory with reservations, the
  memory's reservation generations and its compare-and-store in the log.
  Not done here.

## Sources

None beyond the design, the documentation of `vmlab-hv-tcg-jit` and the
Intel SDM for the encoding of `mfence`. No QEMU source was read (X1), no
GPL emulator was used (X2).

# Phase 3c card C4 (#1536): position-independent blocks, the store keyed by physical PC

Row C4 of `../../docs/plans/phase-3c-riscv64-speed/DESIGN.md` (H3, R1,
R2), as the operator answered Q2 (O1, C4 as designed). All numbers come
from helios (Ryzen 9 9950X) on 2026-12-03 between 11:45 and 14:10, under
the load of other cards (load average 6 to 25 of 32 threads), with the
bench pin of #1205 and one VM at a time. Base: `next` at `c9023ee0`. Card:
`0f2178b0`. Work folder `/home/vmlab/src/stc/b1536`.

## What the card holds

- H3a. The PC at the entry of a block is an input of the block: slot
  `state::PC_SLOT` of `REGISTER_FILE`, after the slots that an exit
  writes back. The lifter writes every use of the PC as that input plus a
  constant (`Builder::code_address`): `auipc` and the link of `jal` and
  `jalr`. Every next PC that the block knows is a distance from the entry:
  `lift::Next::Relative` for a fall-through, a `jal`, a branch (a select
  of two distances) and a leave, `Next::Stop { distance }` for a stop and
  a fault. Only `jalr` keeps an absolute next PC (`Next::Pc`). The read of
  `time` keys its helper call by the distance, not the PC.
- The loop finds the PC of an exit from the PC of the entry
  (`LoweredExit::next_pc`): the interpreter from the PC it entered at, a
  leave of compiled code from the PC slot, which holds the entry of the
  block that left, and the replay check from the state it replays.
- Compiled code takes the distances as they are (`NextPc::Relative`,
  `NextPc::Fixed`): `jit::relative`, which made distances of the constant
  PCs, is gone. The chain's page offset is that of the physical entry.
- H3b. The block store is keyed by `(physical PC, limit, context)`
  (`jit::BlockKey`), and a miss of the jump cache is served from the store
  by the physical PC of its fetch. The jump cache keeps the virtual PC in
  the address space of the ASID, and maps it to the shared code.
- H3c and H3d need no change: a linked jump stays in the page of its block
  (3b:G8c), and a block is entered only after the fetch of its virtual PC
  was translated and checked (`run_block`, `serve`). H3e: the context key
  is unchanged.
- R2 needs no change: the stamps already name the physical range of a
  block, and the code mark unlinks every block and empties the whole jump
  cache, so the entries of every virtual address go.

## Tests in `ci::check`

`tests/jit.rs`, S-mode under Sv39 with one physical page of code mapped
at two virtual pages; the code reads its PC (`auipc`), links (`jal`), takes
a branch that falls through and faults on a load of an unmapped address:

- `one_physical_page_at_two_addresses_is_translated_once_and_traps_at_each`
  (R1, H3b): run at the first address, then three times at the second and
  the first in turn, on the interpreter, with the JIT, and with the JIT
  and the replay check (O2). Each run reports the fault at the PC of its
  own address, `auipc` gives that address and the link of `jal` is in it.
  No translation after the first run, three blocks in the store, no
  alias, three compiled blocks, and at least six replay checks (the second
  run of each block is at the other address).
- `a_write_into_shared_code_drops_its_block_under_every_address` (R2): a
  guest store through the identity mapping and `fence.i` change the code;
  the new code runs at both addresses, the second without a translation,
  and the interpreter and the JIT end in the same state.

`cargo test -p vmlab-hv-tcg-rv64` on helios: every test passes (jit.rs
15 of 15).

## The aliases (the proof of the row)

The JIT line at agent ready (one vCPU, 2 GiB), base and card in turn:

| | base | card |
|---|---|---|
| Debian boots (three each) | 85.8, 134.8, 94.4 s | 120.3, 66.5, 66.3 s |
| Translations | 5.18 M (each) | 3.47 to 3.50 M |
| of them aliases | 1.68 to 1.71 M | 5,252 to 5,276 |
| Translation time | 7.8 to 8.5 s | 4.2 to 4.4 s |
| Compiles, and their time | 2.76 to 2.80 M, 4.0 to 4.6 s | 0.68 M, 1.1 to 1.4 s |
| Bytes of code, resets of the region | 1.05 GB, 12 to 13 | 258 MB, 0 |
| Blocks in the store | 2.34 M | 0.66 M |
| Ubuntu boot | 289.2 s, 2.78 M aliases | 100.3 s, 8,803 aliases |
| Debian at two vCPUs (vCPU 0) | 52.7 s, 834 k aliases | 52.5 s, 3,186 aliases |
| Debian with the W2 probe, whole run | 9.00 M translations, 5.07 M aliases | 3.92 M, 8,714 aliases |
| W2 probe: `/bin/true` x400, `ls /` x200 (guest clock) | 37.8 s: 24, 13 | 14.3 s: 10, 4 |

The aliases that remain are not caused by the virtual address. A probe
build (`probe.py` in the work folder, not in the tree) sorted each alias
of one Debian boot with the W2 probe (8,455 in all) by why the key was
not in the store: 34 had a block whose stamp failed (the code changed),
2,743 were translated with the limit of one instruction (the end of a
budget, `Cpu::run`), 4,469 were blocks that are not kept (an instruction
that crosses a page, or a page that PMP does not give one answer), 1,209
followed a block of the limit of one at the same physical PC, and 0 had
none of these causes. The alias count of C1 keys by `(physical PC,
context)` without the limit, so these count.

## R1 with a JIT on

- The Sail lockstep (3b:O1) with the JIT on (the default),
  `just tcg-rv64-lockstep <group> 100000`: memory, 9,966 streams,
  15,109,544 instructions, no difference; privileged, 126,472 streams,
  115,207,377 instructions, no difference.
- The replay check (3b:O2) on a Debian boot of the card
  (`VMLAB_HV_JIT_CHECK=1`): agent ready after 177.4 s, 19.2 G
  instructions, 695,602 blocks compiled, the first two runs of each
  replayed on the interpreter (`CHECK_RUNS`), no difference.

## O3: the window lockstep on a Debian boot

A Debian boot of the card wrote 21 windows to agent ready
(`VMLAB_HV_RV64_WINDOWS`, every 1,000,000,000 instructions from
300,000,000), and `just tcg-rv64-window-lockstep` followed them against
QEMU 11.1.3 with the CPU of M2, at most 20,000,000 instructions a window:
three times on the same windows, with the follower of the card (JIT on,
306,226,624 instructions compared), of the base (JIT on, 306,216,224) and
of the card with the JIT off (306,227,406). The three ended every window
at the same kind of end. The counts of windows 8, 11 and 15 (a `wfi`, a
difference, a device) differ by 6 to 11,182 instructions between any two
runs, the JIT-off run included, with the `time` reads adopted from the
leader. The three differences are in the follower of the base too, so none
comes from this card:

- Window 4 (18,270,957 compared): `x15 ours 0x0 theirs 0x2a` in OpenSBI,
  the read of `marchid` (0x2a on QEMU, 0 here), the approved difference of
  3b:Q2 (O4's hwref diff).
- Windows 11 (10,675,918 compared) and 19 (1,847,475 compared): ours takes
  a load page fault at `0xffffffff80211634`, a kernel access of a user
  address (`stval` `0x7fff979c8a28` and `0x7fffbd0943a8`), where QEMU
  loads. Not found before: C10's windows of another boot ended without it.
  It needs its own card (F1).

The other windows ended at the budget, a device, `wfi` or the start in
the flash. A first windowed boot of the card (11 windows, every
2,000,000,000) showed the same kind of difference in window 10 (a load page
fault in U-mode at `0x55557b820000` that QEMU did not take); its windows
were removed before the base follower ran on them.

## Rows

`bench/run.py --backend vmlab-hv --arch riscv64 --suite boot
--timeout-scale 3 --vcpus 1 --repeats 3 --guest debian-13` on the card's
build at `0f2178b0`, recorded in `bench/history/riscv64.jsonl` (clean
checkout): 62.01, 62.27, 57.86 s (median 62.01 s), boot_mips 337, 336,
365 (median 337), load average 6 to 12. C1's row on the same workload was
62.6 s, boot_mips 337. The boots in turn above were one repeat each at
loads of 12 to 25 and spread from 66 to 135 s, so they do not measure the
boot time. The W2 probe and the store do: 2.6 times faster on the
fork-and-exec loop, a quarter of the compiles, and no reset of the code
region. Fedora was not run: its boots go to emergency mode at these loads
(C1's F1).

- **F1.** The load page fault of windows 11 and 19 (above), at `next`
  too. A later card can follow window 11 again with `--only 11` and the
  leaf that the page table holds for the address.

## Sources

None beyond the design and the documentation of `vmlab-hv-tcg-jit`. No
QEMU source was read (X1), no GPL emulator was used (X2).

# Phase 3c card C3 (#1535): the fast TLB by level and address space

Row C3 of `../../docs/plans/phase-3c-riscv64-speed/DESIGN.md` (H2): the
fast TLB of the JIT forms by level and by address space, `sfence.vma` by
page and by ASID without an epoch that drops everything, and the stamp
check of a served jump-cache miss by the code mark. All numbers come from
helios (Ryzen 9 9950X) on 2026-12-03 between 10:55 and 12:30, with the
bench pin of #1205 and one VM at a time, under the load of other cards
(given with each table). Work folder `/home/vmlab/src/stc/b1535`.

## What the card holds

- **H2a, both levels** (`exec/jit.rs` `settle`). The fast TLB keeps the
  tables of U-mode and of S- or M-mode side by side, and a change between
  them drops nothing. A level is dropped (`FastTlb::flush_level`, new in
  `vmlab-hv-tcg-jit`) only when its own key changes: the privilege of its
  data accesses (S and M share the upper level) or MXR. SUM is not in the
  key: S-mode reaches a page of U-mode only under SUM, so the fill of such
  a page is listed (`Forms::sum_pages`, up to 64), and clearing SUM drops
  those pages (`FastTlb::flush_page`) and nothing else, or the upper level
  past 64.
- **H2b, a set per address space.** A new ASID in `satp` switches the set
  of tables (`FastTlb::switch`, 3e:V6), and the jump cache follows it as
  before (`set_jump_space`). A new root under the same ASID drops the
  entries of the set that are not global (`drop_local`) and empties the
  jump cache; a change between Bare and Sv39 or Sv48 drops everything. A
  fill now carries the size of its mapping and whether it is global
  (`mmu::Translated` gains `span`, `global` and `user`).
- **H2c, `sfence.vma` by page and ASID.** `Mmu::sfence` still moves its
  epoch (the `last` cache of the TLB and the link that a run leaves for
  the next block need it), and reports what went in `Mmu::take_fences`:
  everything, the pages of the addresses (sign-extended from bit 58, as
  `sfence.vma` compares bits 58 to 12), or the ASIDs (up to 32 of the two,
  then everything). A flush and a PMP write report everything. `settle`
  drops a page from every set (`flush_page`), the entries of an ASID that
  are not global (`drop_space`), or everything. The jump cache drops the
  entries of the page (`Jit::drop_jump_page`, new: the 1,024 places of the
  page's PCs) unless a fetch since the last emptying went through a
  mapping larger than a page that holds the address
  (`Mmu::code_mapping_holds`: a list of up to 16 such mappings, kept by
  the TLB's translations of fetches): then, and for an `sfence.vma` of an
  ASID or of everything, it is emptied, as before.
- **R3, a megapage.** Before this card the riscv64 fill gave the fast TLB
  every entry as a 4 KiB page that is not global (`span` 12, `global`
  false). That was correct only because every `sfence.vma` dropped
  everything. A fill now records the size of its mapping, so an
  invalidation of one page of a megapage or a gigapage finds every entry
  of it (the `LARGE` path of `FastTlb`), and a set given to a new space
  keeps the global ones.
- **H2d, the served miss.** `Current::current` keeps in the block the code
  mark under which it last saw the block's stamp hold
  (`Translated::checked`), and under the same mark takes the block without
  computing the stamp again. A write that could change the block's code
  moves the mark: only a watched block is compiled, and `serve` already
  leaves when the mark moved during the run.
- The JIT line names the new counts: the drops of the fast TLB by level,
  everything, `satp`, memory, page, ASID and SUM, the switches of the set,
  and the jump cache's emptyings and page drops. "epoch" of C1 is now
  "all": what drops everything, a flush, a PMP write or `sfence.vma` with
  no operands.

Shared interfaces changed: `vmlab-hv-tcg-jit` gains
`FastTlb::flush_level`, the count `FastTlb::level_drops`,
`Jit::drop_jump_page` and the counts `Stats::page_drops` and
`page_dropped`. aarch64 does not call them.

## Tests in `ci::check`

- `tests/fast_tlb.rs`, ten tests of the drop rules. Each runs the same
  steps on a hart with the JIT and one without (Sv39, S-mode, PMP open),
  and asserts the same values, the same traps and the same state, then
  the counts of the JIT: an `sfence.vma` of a page drops that page and
  keeps the next one (it hits); one of a page of a megapage drops the
  other pages of it (R3); one in the gigapage of the code empties the
  jump cache; a new ASID keeps the set of the old one, an `sfence.vma` of
  another ASID keeps it, one of its own drops it; a new root under the
  same ASID; Bare and back; three rounds of S and U drop no level and
  miss nothing after the first; S to M drops the upper level and keeps
  U's entry; clearing SUM faults on the page of U-mode and keeps the page
  of S-mode; a change of MXR drops the level. A mutation check on helios:
  the fill with `span` 12, no drop at a SUM clear, no drop at a change of
  a level's key, and no page drop at `sfence.vma` each fail at least one
  of the ten.
- `vmlab-hv-tcg-jit`: `a_level_drop_keeps_the_other_level_in_every_set`
  (tracked places and a sweep) and
  `a_page_drop_of_the_jump_cache_drops_that_page_in_every_space_and_no_other`
  (two spaces, the next page, and a page 16 KiB away that shares the
  places).
- Unchanged and passing: `tests/jit.rs` (the block differential of every
  group, the privileged one over a `FlatMemory` under Sv39 and Sv48, and
  `the_fast_tlb_follows_a_new_mapping_after_sfence_vma`), the corpora of
  `tests/corpus.rs` with the JIT on and off, and `tests/stats.rs`.

## The privileged group of the Sail lockstep, JIT on

`just tcg-rv64-lockstep privileged 100000 1` from `hv/` of this card at
`9babdf3f`, with the JIT on (the default, as C10 ran it), the oracle
library built by `tcg-lockstep-oracle-build` in the work folder: 126,472
streams, 115,207,377 instructions, no difference, 3,402.8 s (33,857
lockstep steps/s, under load). The same stream count, instruction count
and per-form counts as C10's run of the same seed (`wfi` 100,000,
`sfence.vma` 2,219,403, `csrrw` 21,379,333): the generator did not
change, and the core gave the model's result at every step.

## The replay check on a Debian boot

One Debian boot of the bench's boot suite with `VMLAB_HV_JIT_CHECK=1`
(3b:O2), release build of `9babdf3f`, one vCPU: agent ready after 185.3 s,
no difference (a run that differs panics). Under the check every access
goes through the thunk (0 inline accesses, the one drop for the kind of
memory), so it covers the jump cache's 503,644 page drops, its 12,594
emptyings and the served misses of H2d (36.7 M), not the inline fast TLB,
which `tests/fast_tlb.rs` and the block differential cover.

## After the merge with C2 (#1534) and C4 (#1536)

Both cards merged into `next` before this one. The merge `b0f8a24e` keeps
C2's `atomic` and this card's `checked` on a block, and serves a jump-cache
miss by the key of C4 (the physical PC) under this card's code mark. C2's
AMO, `lr` and `sc` calls translate through `Mmu`, fill no fast TLB entry
and record no fence, so the write table they put back into the context of
a run is that of the active set. C4's links stay inside one page and are
position-independent, and the jump cache keeps the virtual PC, so the page
drops by virtual page still hold. Run again on helios at `b0f8a24e`:

- `just tcg-rv64-lockstep privileged 100000 1`, JIT on: 126,472 streams,
  115,207,377 instructions, no difference, 3,415.7 s, the same counts as
  above.
- The replay check on a Debian boot (`VMLAB_HV_JIT_CHECK=1`, one vCPU):
  agent ready after 205.3 s, no difference, 503,771 page drops of the jump
  cache and 39.7 M served misses. `next` at `67638585` alone, the same
  way, just before it: 200.4 s. Two earlier check boots of the merge fell
  into emergency mode (systemd timed out waiting for the `/boot/efi`
  device) with no difference in the replay up to that point. That is the
  slow-boot failure of the "before" boot below, not a fault of the core.
  A plain boot of the merge reached agent ready in 50.5 s.

## Counts before and after

Release builds of `next` at `c9023ee0` (before) and of this card at
`9babdf3f` (after), the bench's boot suite (the run quits at agent
ready), one vCPU, 2 GiB, the counts of the JIT line at the end of the run.
Debian: three runs of each build, in turn. Ubuntu: one of each.

| | Debian before | Debian after | Ubuntu before | Ubuntu after |
|---|---|---|---|---|
| Instructions | 20.93 to 22.80 G | 21.17 to 21.46 G | 34.83 G | 37.35 G |
| Inline accesses | 5.77 to 6.27 G | 5.89 to 5.93 G | 10.26 G | 10.88 G |
| Fast TLB misses | 105.5 to 111.3 M | 62.4 to 69.3 M | 163.8 M | 104.2 M |
| Miss rate | 1.76 to 1.83 % | 1.05 to 1.17 % | 1.60 % | 0.96 % |
| Fast TLB fills | 83.0 to 89.8 M | 45.6 to 52.9 M | 134.7 M | 75.6 M |
| Jump-cache misses served | 52.8 to 57.0 M | 27.8 to 34.3 M | 76.7 M | 47.1 M |
| Drops of the whole fast TLB | 3.37 to 3.53 M | 11.4 k | 3.76 M | 1.8 k |
| Drops of one level (S and M, MXR) | none | 110 to 172 k | none | 210 k |
| Drops of one page / of one ASID | none | 502 to 511 k / 1.2 k | none | 593 k / 2.0 k |
| SUM clears that dropped pages | none | 762 to 816 k | none | 537 k |
| Set switches for a new ASID | none | 14.7 to 23.7 k | none | 37.2 k |
| Jump cache emptied / page drops | 514 to 554 k (each epoch) / none | 12.6 k / 502 to 511 k | 598 k / none | 3.8 k / 593 k |

"Drops of the whole fast TLB" before is C1's sum of the level, epoch and
`satp` drops (2.83 to 2.96 M, 514 to 554 k, 24 to 27 k for Debian); after,
it is the drops for an `sfence.vma` of everything (11.3 k) and 7 for
`satp` (the change from Bare to Sv39 and the firmware's). The misses that
remain are the first touch of a page, the device accesses that always
miss, the pages of U-mode that a SUM clear drops, and the upper level
after each SBI call (S to M and back).

The W2 probe, one run of each after agent ready (the counts of the whole
run, boot and probe): fast TLB misses 133.1 M before and 89.4 M after
(rate 1.98 % and 1.34 %), served jump-cache misses 75.8 M and 45.2 M. The
probe's guest times were 24 s and 15 s before, 28 s and 17 s after, at a
load that rose from 13 to 31 during the second run: no speed claim rests
on them.

## Rows

`bench/run.py --backend vmlab-hv --arch riscv64 --suite boot
--timeout-scale 3 --vcpus 1 --guest G`, the bench pin of #1205 (no
`--cpus`). The host was loaded the whole time, and the boot times moved
more with the load than with the build, so this card claims no speed
change from them (R5, Q1). The counts above are what changed.

| Run | Build | Debian boot to agent ready (s) | boot_mips | Load at the start |
|---|---|---|---|---|
| First pass, in turn | before | 157.4, 338.2, 376.8 | not read | 20 to 37 |
| First pass, in turn | after | 145.7, 151.2, 112.2 | not read | 20 to 27 |
| Row of this card, `--repeats 3` | after `9babdf3f` | 68.4, 72.2, 76.3 (median 72.2) | 307, 289, 274 (289) | 16 |
| Second pass, in turn | before | 76.3, emergency mode, 76.7 | 278, 267 | 7 to 9 |
| Second pass, in turn | after | 197.6 (the load rose to 26 during it), 68.2, 82.0 | 113, 312, 245 | 8 to 14 |
| C1's before row (`e43864a7`) | before | 57.0, 62.6, 65.0 (median 62.6) | 337 | 9 to 12 |

Ubuntu, one boot of each in the first pass: 218.6 s before, 138.7 s after,
at loads of 16 to 22.

The row of this card is in `bench/history/riscv64.jsonl` (two lines:
`boot_to_agent_ready` and `boot_mips`, `"dirty": false`). The runs in turn
wrote one-sample lines that were taken out of the history again, as C1
did with its probe runs, so that `check.py` does not take them for
baselines. No Fedora boot and no two-vCPU row were run: the Fedora boots
went to emergency mode under load in C1 (its F1), and the host's load
did not drop below 7 in the window of this card.

- **F1.** The second before run went to emergency mode (`Timed out
  waiting for device`, `boot-efi.mount`, `local-fs.target`) at a load of
  9 to 14, as C1's F1 and the design's R6. Its VM and its bench process
  were stopped by hand (C1's F2: the bench does not see a VM that does
  not reach agent ready before the deadline). The build of `next` ran it,
  not this card's.
- **F2.** The recipe line of C10's report, `just tcg-rv64-lockstep
  group=privileged per_form=100000 seed=1`, passes `group=privileged` as
  the group: the recipe takes its arguments by position (`just
  tcg-rv64-lockstep privileged 100000 1`). Not changed here.

## Sources

None beyond the design and the documents of `vmlab-hv-tcg-jit` and the
RISC-V privileged specification (L2: `sfence.vma`, SUM, MXR, the ASID of
`satp`). No QEMU source was read (X1), no GPL emulator was used (X2).

# Phase 3c card C6 (#1548): no heap calls per block

Row C6 of `../../docs/plans/phase-3c-riscv64-speed/DESIGN.md` (H5). All
numbers come from helios (Ryzen 9 9950X) on 2026-12-03 between 17:00 and
17:47, under the load of other cards (load average 10 to 67 of 32
threads), with the bench pin of #1205 and one VM at a time. Base: `next`
at `9f1dd24e`. Card: `7b8f622a`. Work folder `/home/vmlab/src/stc/b1548`.

## What the card holds

- H5a, translation. The hart keeps the buffers of a translation from one
  block to the next (`exec::Translator`, as 3e:J11 and card #1282 did for
  aarch64): the block that the lifter fills (`BlockOf::clear` keeps the
  memory of its graph, its interning table and its lists), the lists of
  the writes of the exits of the lifter (`lift::builder::Spare`), the
  buffers of the pruning (`dce::prune_scalars_with`), the lowering
  (`Lowering::reset`), the scheduling (`schedule::scalars_into`, one list
  for every event, where `schedule::scalars` made one per event), and the
  lists that `lower` gathers. The block of the store takes lists of its
  own size, each made once.
- The writes of the exits of a block are one list of the block, each exit
  holding its range (`LoweredExit::writes`, `Translated::writes`): one
  heap call for all of them, where each exit made its own. A helper call
  holds its arguments in place (`Call::places`), not in a list.
- H5a, compile. The lists that a compile hands to the emitter (the
  inputs, the outputs, the words of each leave, the effects of the calls)
  are buffers of the hart's JIT (`exec::jit::ShapeBuffers`). What a
  compile still makes is its form: the box, the frame and the operations
  (C5's H4b makes the last two one copy).
- H5b. The two functions that the design names, `Graph::insert` and
  `Graph::retain_into`, are the graph's interning and the pruning. Their
  heap part was the interning table and the lists that each block grew
  from empty; both now keep their memory (H5a). Their hashing and their
  moves are the shared IR's, as for aarch64, and stay. No other
  riscv64-only per-block cost was found: the compile time per block is
  the shared emitter's (below).

## Tests in `ci::check`

`tests/alloc.rs`,
`a_translation_and_a_compile_make_heap_calls_only_for_what_they_keep`
(3e:J11's method): 300 pieces of ten instructions (loads, stores,
arithmetic, a branch, a jump) run twice on one hart, the second time from
a copy at another physical address, so that each of the 1,201 blocks of
the second run is translated, and compiled, with the buffers that the
first run grew. The heap calls of the second run are counted on the
thread, with the JIT off and on. The test holds a translation to the six
lists of its block (it makes five) and a compile to the three of its form
and the lists of the jumps linked to it (`Jit::link`).

| | base `9f1dd24e` | card |
|---|---|---|
| Heap calls a translation | 27.48 | 5.00 |
| Heap calls a compile (with the links of the run) | 8.00 | 3.75 |

## Translation and compile time per block (the proof of the row)

C1's JIT line at agent ready of a Debian boot (the bench's boot suite,
one vCPU, 2 GiB), base and card in turn, release builds:

| Run | Boot (s) | Load at the start | Translations | Translation time | per block | Compiles | Compile time | per block |
|---|---|---|---|---|---|---|---|---|
| base 1 | 168.3 | 67 | 3.486 M | 4.90 s | 1.41 µs | 683 k | 1.05 s | 1.54 µs |
| card 1 | 80.9 | 33 | 3.482 M | 3.99 s | 1.15 µs | 683 k | 1.15 s | 1.68 µs |
| base 2 | 106.7 | 20 | 3.487 M | 5.27 s | 1.51 µs | 683 k | 1.24 s | 1.82 µs |
| card 2 | 164.4 | 19 | 3.488 M | 3.96 s | 1.14 µs | 681 k | 1.09 s | 1.60 µs |
| base 3 | 70.0 | 18 | 3.470 M | 4.98 s | 1.44 µs | 678 k | 1.07 s | 1.59 µs |
| card 3 | 84.3 | 16 | 3.524 M | 3.95 s | 1.12 µs | 678 k | 1.10 s | 1.63 µs |
| card row 1 | 50.8 | 10 | 3.465 M | 3.78 s | 1.09 µs | 677 k | 1.03 s | 1.53 µs |
| card row 2 | 52.3 | | 3.468 M | 3.84 s | 1.11 µs | 678 k | 1.05 s | 1.56 µs |
| card row 3 | 57.1 | | 3.466 M | 3.82 s | 1.10 µs | 676 k | 1.06 s | 1.58 µs |
| base row 1 | 81.3 | 12 | 3.477 M | 5.03 s | 1.45 µs | 677 k | 1.25 s | 1.84 µs |
| base row 2 | 78.4 | | 3.480 M | 5.24 s | 1.51 µs | 679 k | 1.25 s | 1.84 µs |
| base row 3 | 88.6 | | 3.477 M | 5.20 s | 1.50 µs | 677 k | 1.33 s | 1.96 µs |

The card and base rows are the `--repeats 3` runs of the section Rows;
the base row ran while the Sail lockstep of this card built and ran on
the same host.

- A translation costs 1.09 to 1.15 µs a block against 1.41 to 1.51 µs:
  a fifth to a quarter less, in every run, while the boot times moved
  with the load (70 to 168 s for one build). That is 1.0 to 1.4 s of a
  Debian boot.
- A compile costs the same (1.54 to 1.82 µs before, 1.60 to 1.68 µs
  after): its heap calls were four of about 8 a block, and the time is the
  emitter's (`vmlab_hv_tcg_jit::Jit::compile`, shared with aarch64) and
  the copy of the frame and the operations. The design's estimate of
  section 7 (4 to 6 % of a boot for C6) assumed that both would halve.
  After C4 a translation and a compile together take about 6 s of a
  Debian boot (by the timers), and C6 takes 1.0 to 1.4 s of that: 2 % of
  the quickest boot here (50.8 s). The rest of the per-block cost is the
  shared emitter, for C8 to weigh (Q4).
- The fork-and-exec probe of W2 after agent ready, one run of each: 17.65
  s base and 12.37 s card (`probe_secs`, the 400 `/bin/true` and 200
  `ls /`), at loads of 16 and 16 to 20. One run each under load: no speed
  claim rests on it.

## Rows

`bench/run.py --backend vmlab-hv --arch riscv64 --suite boot
--timeout-scale 3 --vcpus 1 --repeats 3 --guest debian-13 --hv-bin
<build>`, the bench pin of #1205 (no `--cpus`).

| Build | Boot to agent ready (s) | Median | boot_mips (median) | Load at the start |
|---|---|---|---|---|
| card `7b8f622a` | 50.76, 52.30, 57.07 | 52.30 | 421, 402, 375 (402) | 10 |
| base `9f1dd24e` | 81.28, 78.38, 88.57 | 81.28 | 260, 269, 235 (260) | 12, with the lockstep running |
| C4 `0f2178b0` (its row) | 62.01, 62.27, 57.86 | 62.01 | 337 | 6 to 12 |

The card row is in `bench/history/riscv64.jsonl` (two lines,
`"dirty": false`). The base row is not: it is a comparison, and it ran
beside the lockstep's build, so it does not measure `next`. The card's
row is faster than C4's and the base's, but the load differed in each,
and the timers above put C6's share at 1.0 to 1.4 s: most of the
difference is the host (R5). No Fedora, Ubuntu or two-vCPU row was run.

- **F1.** The first try at the card row went to emergency mode in its
  second repeat (`Timed out waiting for device`, `boot-efi.mount`,
  `local-fs.target`) at a load of 15 to 20, as C1's F1 and the design's
  R6. Its VM and its bench process were stopped by hand (C1's F2), and the
  row was run again; the boots in turn above all reached agent ready.
- **F2.** The JIT line at the end of the card's W2 probe run was lost to
  a cleanup of the run directories by this card's script; its probe time
  is kept.

## The replay check and the lockstep

- The replay check (3b:O2): one Debian boot of the card's build with
  `VMLAB_HV_JIT_CHECK=1`, agent ready after 184.6 s, no difference (a run
  that differs panics). It compares the first runs of every compiled
  block, so it covers the lowering of this card on 688 k compiles.
- The Sail lockstep with the JIT on, `just tcg-rv64-lockstep <group>
  10000 1` from `hv/` of the card: integer 2,968 streams, 1,372,067
  instructions; memory 1,014 streams, 1,538,432 instructions; fp 2,324
  streams, 1,206,420 instructions; no difference in any. 10,000 per form,
  not the 100,000 of C2 and C3, to fit the window of the card: the card
  changes how every block is lowered, not the forms of one group.

## Sources

None beyond the design and the documents of `vmlab-hv-tcg-ir` and
`vmlab-hv-tcg-jit` (3e:J11 and the aarch64 core's translator, for the
method). No QEMU source was read (X1), no GPL emulator was used (X2).

# Phase 3c card C5 (#1547): a bounded block store, one copy of the operations and the frame of a compiled block

Row C5 of `../../docs/plans/phase-3c-riscv64-speed/DESIGN.md` (H4, K5).
All numbers come from helios (Ryzen 9 9950X) on 2026-12-03 between 17:12
and 18:30, under the load of other cards (load average 11 to 27 of 32
threads), with the bench pin of #1205 and one VM at a time. Base: `next` at
`bd46e351`. Card: `ef1d75b7`, the code of the card but for the change of
the type that a turn hands back (`Vec` to the generation itself, for
clippy's `vec_box`), which changes no behaviour. Work folder
`/home/vmlab/src/stc/b1547`, script `measure/store.sh`.

## What the card holds

- H4a. The block store of a hart (`exec/store.rs`) has two generations
  and a budget in bytes for the young one. A new block goes into the young
  generation. When it would pass the budget, the store turns: the young
  generation becomes the old one, and the old one leaves the store, but for
  its blocks that ran since the last turn, which go back into the young one
  up to half the budget. A lookup (`run_block`, and a miss of the jump
  cache served from the store) finds a block in either generation and marks
  it with the window that it ran in. So the store holds at most twice the
  budget and one block, and the blocks of the running programs stay.
- The bytes of a block (`Translated::measure`) are the block, its entry in
  the store, every list it owns and its compiled form, taken once when it
  is translated. The code in the region of the JIT is not counted: the
  region has its own bound (3e:H13c).
- A turn unlinks every link of compiled code and empties the jump cache
  once (`Forms::forget_blocks`), then drops the blocks that left. One
  unlink of everything costs less than `Forms::drop_compiled` for each
  block, which walks the whole jump cache. The fast TLB keeps its entries.
- The budget is 256 MiB (`DEFAULT_STORE_BUDGET`, the young generation of
  the aarch64 store), at most 512 MiB a hart. `VMLAB_HV_JIT_STORE_MIB` sets
  it for the measurements, and `Cpu::set_store_budget` for the tests. The
  JIT line names the store as `store: <blocks> blocks, <MB> MB, <turns>
  turns`.
- H4b. A compiled form (`jit::Compiled`) holds no frame and no list of
  operations of its own: its code works in the frame of its block, and the
  thunk reads the operations of its block. Since C4 `compile` rewrites
  neither (the next PC is relative, `NextPc::Relative`), so the copies were
  only memory. The interpreter still runs on a copy of the frame
  (`interpret`): every word that an operation reads is a constant, which
  nothing writes, an input, or a word that an earlier operation of the same
  run wrote.

## Tests in `ci::check`

`tests/store.rs`: a program of 1,000 cold blocks (500 calls of one hot
block, each call and its return a block) run three times.

- `a_bounded_store_runs_to_the_same_state_and_stays_under_its_bound`: with
  a budget of about 40 blocks, on the interpreter, with the JIT and with
  the JIT and the replay check (O2): the same state as a store without a
  bound, at least 20 turns, the store under twice the budget and four
  blocks, and the translations at most the 3,000 cold ones and 8: the hot
  block, which runs in every window, is translated once. Without the
  blocks that ran since the last turn kept (`keep = 0` in `turn`), the
  interpreter run makes 3,043 translations and the test fails.
- `a_store_without_a_turn_translates_each_block_once`: a budget that holds
  the program makes no turn, and a second run translates nothing.
- `the_default_budget_bounds_a_store_of_hundreds_of_megabytes`.

`tests/jit.rs` (18 of 18) and `tests/stats.rs` pass with the shared frame.

## The resident size and the bound (the proof of the row)

One boot each with the W2 probe (`/bin/true` x400, `ls /` x200),
`measure/store.sh`: the peak resident size of vmlab-hv (VmHWM) and the
last JIT line, which comes at most 10^9 instructions before the end.

| Run | Budget | Boot (s) | Probe (s) | Peak RSS (MB) | Store at the end | Translations | Compiles |
|---|---|---|---|---|---|---|---|
| Debian, 1 vCPU, base | none | 53.6 | 12.4 | 1,768 | 768 k blocks | 3.91 M | 0.82 M |
| Debian, 1 vCPU, card | 256 MiB | 52.6 | 13.8 | 1,626 | 548 k blocks, 375 MB, 2 turns | 3.91 M | 0.82 M |
| Debian, 1 vCPU, card | 64 MiB | 60.2 | 16.9 | 1,153 | 168 k blocks, 116 MB, 30 turns | 4.72 M | 1.67 M |
| Debian, 1 vCPU, card | 16 MiB | 122.3 | 74.3 | 1,086 | 38 k blocks, 26 MB, 1,715 turns | 24.0 M | 20.9 M |
| Fedora, 2 vCPUs, base | none | 96.2 | 23.3 | 3,216 | 899 k and 731 k blocks | 3.24 M and 2.52 M | 0.99 M and 0.80 M |
| Fedora, 2 vCPUs, card | 256 MiB | 104.3 | 23.3 | 2,867 | 676 k and 554 k blocks, 464 and 381 MB, 2 turns each | 2.91 M and 2.86 M | 0.96 M and 0.83 M |

- The default bound costs no time on these runs (52.6 against 53.6 s, and
  the same translations and compiles), and takes 140 MB (Debian) and 350
  MB (Fedora, two harts) off the peak. Without a bound the store grows with
  every process that runs new code; with it a hart holds at most 512 MiB.
- The curve: 64 MiB adds 12 % to the boot and 36 % to the probe, 16 MiB
  doubles the boot and makes the probe six times longer, its translations
  six times as many. Below about 64 MiB the hot code of a boot no longer
  fits in half the budget and is translated again after turns.
- The resident size has a floor of about 1.1 GB for a Debian boot (the
  guest memory that it touched and the code region of the JIT, 256 MiB),
  so the store's share is what the bound acts on.
- Fedora ran at two vCPUs: a Fedora boot of the base at one vCPU went to
  emergency mode at a load of 20 (R6, C1's F1), and so did a 4 MiB Debian
  boot and a second Debian boot of the base later the same hour, at loads
  of 17 to 27. The 4 MiB point is not in the curve for that reason.

## Rows

`bench/run.py --backend vmlab-hv --arch riscv64 --suite boot
--timeout-scale 3 --vcpus 1 --repeats 3 --guest debian-13`, card then base
in turn, recorded in `bench/history/riscv64.jsonl`: card `ef1d75b7` 73.16,
78.22, 93.51 s (median 78.22 s), boot_mips median 276; base `bd46e351`
89.37, 74.07, 58.14 s (median 74.07 s), boot_mips median 281, load average
12 to 16. The spread of each (20 and 31 s) is larger than the difference,
so the rows show no change of speed, as section 7 of the design expects
(0 %). The rows are marked dirty: the probe runs before them had appended
their own rows to the history file of the same checkouts, which is the
only change in either.

## Sources

None beyond the design and the store of `vmlab-hv-tcg-aarch64` (card
C13's two generations, 3e:H13c). No QEMU source was read (X1), no GPL
emulator was used (X2).

# Phase 3c card C7 (#1549): a compile threshold

Row C7 of `../../docs/plans/phase-3c-riscv64-speed/DESIGN.md` (H6): a
compile threshold, only if C1's histogram shows that most compiles are of
blocks that run fewer than ten times after C4. All numbers come from
helios on 2026-12-03 between 21:29 and 23:20, with the bench pin of #1205
(no `--cpus`), one VM at a time, under the load of other cards (load
average 7 to 30 of 32 threads). Work folder `/home/vmlab/src/stc/b1549`.

## The count (the condition of the row)

C1's histogram at the end of a run, release build of `next` at
`4a5f5dd0` (C4 and C6 merged), one vCPU, 2 GiB, one run each. It counts
the runs that pass the loop only: a chained run inside compiled code is
not counted per block (4.96 G chained runs of a Debian boot against
26.7 M entries of compiled code from the loop), so each share is an upper
bound of the blocks that run that few times.

| | debian-13 boot | fedora-42 boot (F1) | ubuntu-24.04 boot | debian-13 W2 | fedora-42 W2 | ubuntu-24.04 W2 |
|---|---|---|---|---|---|---|
| Blocks | 682 k | 888 k | 883 k | 800 k | 1.12 M | 1.31 M |
| Compiles, and their time | 680 k, 0.97 s | 946 k, 1.53 s | 945 k, 1.33 s | 819 k, 1.17 s | 1.26 M, 1.92 s | 1.69 M, 2.35 s |
| One run from the loop | 43.2 % | 40.3 % | 44.3 % | 46.7 % | 41.1 % | 42.8 % |
| Fewer than 8 | 72.6 % | 71.8 % | 74.5 % | 75.6 % | 72.3 % | 72.0 % |
| Fewer than 16 | 82.4 % | 80.9 % | 83.0 % | 83.9 % | 80.5 % | 80.4 % |

The W2 columns are whole runs (the boot, the fork-and-exec probe of W2
and the shutdown): the histogram is printed only at the end of a run.
Boot to agent ready 104.4 s (Debian) and 88.4 s (Ubuntu) at loads of 19
to 30; the W2 probes took 11.2, 28.1 and 34.7 s.

The exact count: a probe build (not in the tree) whose histogram counts
only the blocks that the JIT would compile (watched, and not a stop at
the first instruction), run with `VMLAB_HV_JIT=0` so that every run of
every block passes the loop. One Debian boot, 350.9 s, 19.57 G
instructions, 810 k such blocks:

| Runs | 1 | 2-3 | 4-7 | 8-15 | 16-31 | 32-63 | 64 and more |
|---|---|---|---|---|---|---|---|
| Blocks | 212 k | 116 k | 88 k | 67 k | 56 k | 58 k | 213 k |
| Share below the next bucket | 26.2 % | 40.5 % | 51.4 % | 59.7 % | 66.6 % | 73.7 % | 100 % |

So 51 to 60 % of the compiles are of blocks that run fewer than ten
times: the condition holds, by a small margin, and the card builds H6.

## What the card holds

- `Cpu::set_compile_at` / `Cpu::compile_at` (`src/exec.rs`): a block runs
  in the interpreter until its run N, and the loop compiles it at that
  run (`run_block`, after the run count). Every run of a block without
  code passes the loop, because a miss of the jump cache serves only a
  compiled block (`Current::current`), so the loop's count is the exact
  count. A link from a compiled block to one not yet compiled is made
  when the target is compiled and entered from it, as before.
- A `Cpu` compiles at its first run (N = 1), as before, so the unit tests,
  the Sail lockstep, the window lockstep and the oracles compile every
  block. The vCPU of a VM (`vmlab-hv-vmm`, `vcpu/emulated/riscv64.rs`)
  takes `exec::vm_compile_at()`: `VMLAB_HV_RV64_COMPILE_AT` when it is a
  number above 0, else `VM_COMPILE_AT` = 8, and its start line names it
  (`a riscv64 hart on the JIT forms, a block compiled at its run 8`).

## Tests in `ci::check`

- `tests/compile_at.rs`: a loop of one block run 20, 8 or 5 times with
  N = 1, 2 and 8 counts the interpreter's blocks and instructions (N - 1
  runs, or every run when there are fewer than N) and one compile or
  none; with the JIT off N changes nothing; a `Cpu` starts at N = 1 and
  `vm_compile_at` is `VM_COMPILE_AT` without the variable; 0 counts as 1.

## Which N

The card's build with `VMLAB_HV_RV64_COMPILE_AT`, Debian boots in turn,
load 8 to 15. The CPU time is the user time of the `vmlab-hv` process
(all its threads), from a wrapper around it.

| N | Boots | Compiles | Compile time | Code | Interpreter: blocks, instructions | Boot (s) | CPU time (s) |
|---|---|---|---|---|---|---|---|
| 1 | 5 | 673 to 679 k | 0.92 to 1.07 s | 257 MB | 2.8 M, 2.8 M (0.01 %) | 48.7, 49.6, 66.9, 53.4, 48.3 | 64.3, 52.6, 46.3 |
| 4 | 2 | 419 to 420 k | 0.65 to 0.68 s | | 4.4 M, 7.7 M (0.04 %) | 46.8, 62.5 | |
| 8 | 5 | 352 to 353 k | 0.55 to 0.62 s | 136 MB | 6.0 M, 12.4 M (0.06 %) | 46.6, 51.1, 56.4, 53.8, 67.2 | 55.9, 49.8, 56.9 |

With the W2 probe (two runs each): N = 1 probe 14.9 and 15.7 s, CPU time
71.8 and 67.2 s, 794 to 819 k compiles; N = 8 probe 14.1 and 15.5 s, CPU
time 69.6 and 68.9 s, 422 k compiles.

At N = 8 a boot makes 48 % fewer compiles, compiles for 0.4 s less and
writes half the code; the interpreter runs 9.6 M more instructions and
3.2 M more blocks. Neither the boot time nor the CPU time moves outside
the noise of the host: the saving and the interpreter's cost are both
below 1 % of a boot. N = 8 is the bucket boundary nearest to the row's
ten and takes the larger saving; the code region holding half the bytes
is the change that does not depend on the load.

## Rows

`bench/run.py --backend vmlab-hv --arch riscv64 --suite boot
--timeout-scale 3 --vcpus V --repeats 3 --guest debian-13 --hv-bin
<build>`, base (`next` at `4a5f5dd0`) and card (`84074da2`, N = 8) in turn,
each from its own checkout.

| Build | vCPUs | Boot to agent ready (s) | Median | boot_mips (median) | Load at the start |
|---|---|---|---|---|---|
| base | 1 | 48.25, 49.17, 49.44 | 49.17 | 427 | 10 |
| card | 1 | 61.30, 68.20, 135.04 | 68.20 | 305 | 22 |
| base | 1 | 52.30, 52.69, 50.48 | 52.30 | 397 | 11 |
| card | 1 | 49.61, 57.53, 53.77 | 53.77 | 381 | 12 |
| base | 2 | 41.31, 38.63, 38.50 | 38.63 | 546 | 20 |
| card | 2 | 36.97, 42.53, 39.01 | 39.01 | 548 | 14 |

The card's second one-vCPU row and its two-vCPU row are in
`bench/history/riscv64.jsonl` (the base rows are not: they measure
`next`) (marked dirty: the rows before them had
appended to the history file of the same checkout, the only change). The
first card row ran at a load of 20 to 22 while other cards' gates ran, and
was run again. In each pair the medians differ by less than the spread of
one row: the rows show no change of speed, as H6c expects. The share of
instructions in the interpreter (the second proof of the row): 0.01 % in
each base boot (2.8 M of 21 G, the blocks of one instruction), 0.05 to
0.06 % in each card boot (12.4 to 12.5 M); at two vCPUs vCPU 0's share
is 0.01 to 0.02 % against 0.08 to 0.16 %.

- **F1.** The first boot of a first try at the card row (one vCPU, load
  10 to 12) went to emergency mode
  (`Timed out waiting for device` of `/boot/efi`, then `boot-efi.mount`
  and `local-fs.target`), as C1's F1 and C6's F1. Its JIT lines show the
  guest idle for about 95 s before it (a gap of 95 s between two lines of
  10^9 instructions), not starved of CPU. The same idle wait came before
  the emergency mode of the Fedora boot of the base build above (a gap of
  71 s), so it is not new with the threshold; its cause is not known (F2).
  The VM and its bench process were stopped by hand, and the row
  was run again: every other boot of this card's code (17 at N = 8, 2 at
  N = 4) reached agent ready.
- **F2.** The idle wait of F1 on both builds: a guest that waits 90 s of
  its clock for udev while the vCPU is idle points at a lost event (an
  interrupt or a completion of the disk) more than at the load. Not
  pursued here.

## The replay check and the lockstep

- The replay check (3b:O2): one Debian boot of the card's build at N = 8
  with `VMLAB_HV_JIT_CHECK=1`, agent ready after 177.0 s, no difference
  (a run that differs panics). It compares the first runs of each of the
  358 k blocks compiled at their eighth run.
- The Sail lockstep was not run: it drives a `Cpu`, which compiles at the
  first run as before (N = 1), and the card changes no form and no
  lowering.

## Sources

None beyond the design. No QEMU source was read (X1), no GPL emulator was
used (X2).

# Phase 3c card C8 (#1550): measure again

Row C8 of `../../docs/plans/phase-3c-riscv64-speed/DESIGN.md`: the
profile of W1 and W2 again, the full bench suite at 1 and 4 vCPUs against
QEMU, and the design's update (its section 9 and Q4). All numbers come
from helios (Ryzen 9 9950X, QEMU 11.1.3) on 2026-12-03 between 21:50 and
22:44, with the bench pin of #1205 (no `--cpus`) and one VM at a time,
at a load average of 7 to 17 of 32 threads (the quietest window of the
3c cards). Build: `next` at `8c083f96`, which holds C2 to C6. C7 (#1549)
was not merged when this card measured, so **every row here is without
C7**. Work folder `/home/vmlab/src/stc/b1550`, script `run.sh` there
(the steps below).

## What the card holds

No code of the core changed. The tools of the design's `measure/`:

- `jitwin.py` (new): the counts of C1's JIT line over a window of a run,
  the difference of two periodic lines of a vCPU. It replaces
  `probe.patch` and `probesum.py`, whose counters C1 made product code.
- `rvclass.py`: the store (`exec/store.rs`, C5), the counts
  (`exec/stats.rs`, C1) and the translator (`Translator`, C6) are classed
  with the loop, `run_compiled` and translation, as the code they came out
  of was.

## W1 again: the three boots (the proof of the row)

`measure/drive.sh` with the release build of `8c083f96` built with line
tables and frame pointers, `ipraw` on the vCPU thread, one vCPU, 2 GiB,
the boot suite with the W2 probe after it, one run per template. The
counts are those of `jitwin.py` from the launch to vCPU 0's last line
before agent ready (at most 10^9 instructions short of it). Before:
C1's counts and W1 of the design (the same counts on the code before C2).

| | debian-13 | fedora-42 | ubuntu-24.04 |
|---|---|---|---|
| Boot to agent ready, this build (s) | 46.5 | 100.3 | 86.9 |
| before (C1, W1) | 62.6, 79.0 | 136.4, 154.0 | 132.9, 113.0 |
| Instructions in the window | 20.00 G | 34.00 G | 34.00 G |
| Translations | 3.21 M (5.15 M) | 4.16 M (7.52 M) | 4.14 M (7.36 M) |
| of them aliases | 0.14 % (32.6 %) | 0.33 % (42.3 %) | 0.21 % (41.3 %) |
| Translation time | 3.33 s (7.18 s) | 5.20 s (12.35 s) | 5.21 s (12.04 s) |
| Compiles, and their time | 623 k, 0.85 s (2.74 M, 3.73 s) | 962 k, 1.41 s (5.02 M, 7.38 s) | 862 k, 1.24 s (4.79 M, 7.03 s) |
| Blocks run by the interpreter (instructions) | 2.58 M (20.4 M) | 3.26 M (37.0 M) | 3.30 M (28.0 M) |
| Resets of the code region | 0 | 2 | 2 |
| Store at the end of the window | 597 k blocks, 390 MB, 1 turn | 660 k, 428 MB, 2 turns | 580 k, 377 MB, 2 turns |
| Runs of compiled code | 23.4 M (42.6 M) | 46.6 M (84.8 M) | 32.9 M (62.4 M) |
| Jump-cache hits, misses served | 531 M, 21.8 M | 1,026 M, 75.0 M | 870 M, 41.1 M |
| Fast TLB misses / inline accesses | 1.09 % (1.6 %) | 1.33 % (2.1 %) | 0.89 % (1.5 %) |
| Fast TLB drops: level, all, page, SUM | 56 k, 11 k, 431 k, 639 k | 475 k, 3.2 k, 887 k, 701 k | 120 k, 1.8 k, 566 k, 525 k |
| Stops at a block head: CSR, `sfence.vma`, other | 8.00 M, 0.41 M, 0.03 M | 17.46 M, 0.31 M, 0.08 M | 11.85 M, 0.07 M, 0.04 M |
| Stops at a block end: CSR, `mret`/`sret`, `ecall` | 7.54 M, 0.39 M, 0.29 M | 16.48 M, 1.06 M, 0.72 M | 10.82 M, 0.76 M, 0.59 M |
| SBI timer calls | 18.2 k | 158 k | 39.2 k |

The share of the samples, in the classes of the design's W1 (the boot
window, from the launch to agent ready):

| Class | debian-13 | fedora-42 | ubuntu-24.04 | before (W1) |
|---|---|---|---|---|
| Compiled code | 51.4 % | 50.5 % | 58.1 % | 40 to 46 % |
| Translation and compile | 14.5 % | 12.0 % | 11.5 % | 15 % |
| Round trips to the Rust loop | 15.1 % | 16.0 % | 13.3 % | 12 to 13 % |
| Fast TLB misses | 11.3 % | 13.3 % | 10.7 % | 12 to 15 % |
| Jump-cache misses served from the store | 1.4 % | 1.8 % | 1.6 % | 4 to 6 % |
| Other | 6.2 % | 6.4 % | 4.9 % | 10 % |
| Samples | 41,793 | 96,727 | 82,196 | |

- The leaf functions above 2 % of a boot: `run_compiled` (3.6 to 4.8 %),
  `thunk` (2.7 to 3.6 %), `Mmu::translate` (2.4 to 2.8 %) and
  `Store::get` with its hash probe and its closure (4.3 to 5.4 %, three
  lines of the profile). Inside translation and compile, the compile is
  the larger part: 8.0 to 9.6 % of a boot against 3.0 to 4.3 % for
  decode, lift and lowering.
- The aliases are gone (C4), the fast TLB drops by level are an eighth to
  a fortieth of what they were and the drops of everything a fortieth
  or less (C3), the zero-instruction blocks of the interpreter are gone (C2).
- What the interpreter still runs: 2.58 to 3.30 M blocks of **one**
  instruction a boot, and they are almost all the translations of a boot
  that are not compiles (Debian: 3.21 M translations less 0.62 M compiles
  is 2.58 M). A block is not kept when its page is not uniform for PMP or
  its instruction crosses a page (`run_block`, `Translated::keep`), and a
  block that is not kept is translated again at every run. The line does
  not count the two causes apart. They are 80 % of the translations of a
  boot.
- The code region of the JIT (256 MiB) resets twice in a Fedora and an
  Ubuntu boot, while the store (a budget of 256 MiB of blocks a
  generation, C5) keeps its blocks: after a reset each block of the store
  is compiled again at its next run.

## W2 again: the fork-and-exec loop

The probe of the same three runs. The window is vCPU 0's last line at or
before the probe's first mark and its first line at or after the last
mark, so it is wider than the probe by a few seconds.

| | debian-13 | fedora-42 | ubuntu-24.04 |
|---|---|---|---|
| `/bin/true` x400, `ls /` x200 (s, guest clock) | 9, 4 | 20, 8 | 34, 9 |
| before (C1, W2) | 25, 14; 22, 15 | 34, 19; 35, 20 | 34, 13; 51, 13 |
| Window (s), probe (s) | 18.6, 13.0 | 37.1, 28.6 | 53.0, 43.4 |
| Instructions | 3.00 G | 5.00 G | 7.00 G |
| Translations | 612 k (3.97 M) | 733 k (4.27 M) | 1.31 M (4.25 M) |
| of them aliases | 0.5 % (85.5 %) | 0.9 % (83.8 %) | 2.5 % (81.9 %) |
| Translation, compile time (s) | 0.84, 0.25 (8.29, 6.18) | 1.20, 0.37 (9.12, 7.19) | 2.09, 1.00 (8.47, 6.63) |
| Compiles | 174 k (4.16 M) | 233 k (4.78 M) | 722 k (4.56 M) |
| Resets of the code region | 1 | 1 | 4 |
| Fast TLB misses / inline accesses | 1.6 % (3.2 %) | 2.8 % (4.5 %) | 3.9 % (5.2 %) |

| Class | `/bin/true` debian | fedora | ubuntu | `ls /` debian | fedora | ubuntu |
|---|---|---|---|---|---|---|
| Compiled code | 48.6 % | 39.4 % | 43.8 % | 49.9 % | 46.5 % | 45.7 % |
| Translation and compile | 10.8 % | 12.2 % | 10.6 % | 10.6 % | 9.1 % | 9.6 % |
| Round trips to the Rust loop | 15.8 % | 22.0 % | 19.9 % | 16.1 % | 17.8 % | 17.4 % |
| Fast TLB misses | 14.4 % | 15.7 % | 15.8 % | 12.9 % | 16.0 % | 17.4 % |
| Jump-cache misses served | 3.3 % | 3.5 % | 3.9 % | 3.5 % | 3.4 % | 4.0 % |
| Other | 7.2 % | 7.2 % | 6.0 % | 7.1 % | 7.2 % | 5.9 % |

- Translation with compile was 18 to 29 % of the loop's samples (W2) and
  is 9 to 12 %. The loop's largest machinery classes are now the round
  trips (`Store::get` with its hash probe is 7.2 to 7.7 % of `/bin/true`) and the fast
  TLB misses.
- Ubuntu's `/bin/true` loop is the slowest and the only one that did not
  get shorter in step with the others: its window compiles 722 k blocks
  for 1.31 M translations and resets the code region four times, so most
  of its compiles are of blocks that the store kept and the region
  dropped. The fast TLB filled 34 M entries for its 88 M misses.

## The rows against QEMU (full suite)

`bench/run.py --arch riscv64 --guest debian-13 --suite full --vcpus 1,4
--repeats 3`, vmlab-hv (`--hv-bin`, the plain release build of
`8c083f96`, JIT on) and QEMU (`--qemu-cpu` with the CPU of 3b:M2), one
after the other, recorded in `bench/history/riscv64.jsonl`. Seconds,
median of three, with the repeats:

| Workload | vCPUs | vmlab-hv | QEMU | Ratio | C10's ratio |
|---|---|---|---|---|---|
| boot_to_agent_ready | 1 | 46.31 (51.02, 46.26, 46.31) | 26.75 (27.00, 26.32, 26.75) | 1.73 | 2.1 (66.0, 31.0) |
| sha256_256M | 1 | 5.66 (5.66, 5.34, 5.79) | 3.03 (3.31, 3.03, 3.03) | 1.87 | 1.8 |
| xz_9_32M | 1 | 12.05 (10.78, 14.06, 12.05) | 7.21 (6.92, 7.21, 7.34) | 1.67 | 1.4 |
| boot_to_agent_ready | 4 | 33.82 (76.18, 32.45, 33.82) | 16.87 (16.85, 18.49, 16.87) | 2.00 | 2.1 (36.3, 16.9) |
| sha256_256M | 4 | 5.32 (5.32, 5.10, 6.15) | 2.99 (3.04, 2.99, 2.89) | 1.78 | 2.0 |
| xz_9_32M | 4 | 10.14 (9.69, 11.16, 10.14) | 7.13 (7.13, 7.20, 7.09) | 1.42 | 1.4 |

- The boot at one vCPU went from 66.0 s (C10) to 46.3 s, 30 % shorter;
  QEMU's from 31.0 to 26.8 s at this quieter hour, so the ratio went from
  2.1 to 1.73. At four vCPUs the boot went from 36.3 to 33.8 s, 7 %, and
  the ratio from 2.1 to 2.0.
- sha256 and xz did not change beyond their spread (sha256 5.63 to 5.66
  s, xz 10.27 to 12.05 s with a spread of 3.3 s): they run in compiled
  code, which no 3c card changed (the design's K6).
- The first four-vCPU repeat (76.18 s) is 2.3 times the other two. The
  host's load rose from 11 to 13 during it; the guest's serial log shows
  no error. It is in the median's row as run.

## The boot rows and the probe against QEMU

`bench/run.py --backend vmlab-hv --suite boot --timeout-scale 3 --repeats
3`, the plain release build, recorded in `bench/history/riscv64.jsonl`
(the rows that C1 asked for at one vCPU and Debian at two, and the Fedora
and two-vCPU rows that C3 left out):

| Template | vCPUs | Boot to agent ready (s) | Median | boot_mips (median) | Before |
|---|---|---|---|---|---|
| debian-13 | 1 | the full suite above | 46.31 | | 62.6 (C1) |
| fedora-42 | 1 | 105.88, 133.69, 120.20 | 120.20 | 291 | 136.4, 138.7 and one emergency mode, no row (C1) |
| ubuntu-24.04 | 1 | 92.25, 121.47, 85.51 | 92.25 | 379 | 132.9 (C1) |
| debian-13 | 2 | 37.60, 36.20, 36.35 | 36.35 | 575 | 48.8 (C1) |

The probe of W2 after a boot, one run of each template on vmlab-hv (the
plain release build) and on QEMU (the CPU of 3b:M2), not recorded in the
history (C1's reason: `check.py` would take a probe run as the baseline
of a boot). The loop times are the guest's clock, ±1 s each.

| Template | vmlab-hv: boot (s), `/bin/true` x400, `ls /` x200 | QEMU: boot, `/bin/true`, `ls /` | Ratio of the loops | M2's ratio of the loops |
|---|---|---|---|---|
| debian-13 | 48.26, 7, 3 | 28.18, 5, 3 | 1.4, 1.0 | 7 to 9, 7.5 to 8 |
| fedora-42 | 101.70, 17, 7 | 56.23, 10, 4 | 1.7, 1.8 | 3.5 to 8.3, 2.9 to 3.4 |
| ubuntu-24.04 | 137.32, 13, 15 | 54.33, 15, 4 | 0.9, 3.8 | 4.3 to 5.3, 2.6 to 3 |

- The loops were 7 to 9 times QEMU's time on Debian (M2b) and are 1.0 to
  1.4 times now; on Fedora 1.7 to 1.8 times. QEMU's own Debian loops took
  5 and 3 s here against 3 and 2 s in M2: the clock of one-second steps
  and the host move them by that much.
- Ubuntu's two vmlab-hv runs disagree: 34 and 9 s in the sampled run
  (W2 above) and 13 and 15 s in this one, which ran on a pin that
  `reserve_cores` called `loaded` (9-10,25-26) and booted in 137 s
  against 86.9 to 121.5 s in the other runs. One run each is no
  measurement of Ubuntu's loop; K9 of the design (the resets of the code
  region in its window) is what the counts show.
- **F1.** The first vmlab-hv Ubuntu probe run went to emergency mode at
  22:34 (`Timed out waiting for device /dev/disk/by-label/BOOT`, then
  `boot.mount`, `boot-efi.mount` and `local-fs.target`) at a load average
  of 10 to 16, the design's R6 and C1's F1. The script stopped it after
  180 s (it watches the serial log for the emergency target, so C1's F2
  did not hold the bench for the deadline) and the run above is the
  second. R6's count for this card, of the vmlab-hv boots that ran to
  agent ready or to emergency mode: 1 of 17 at one vCPU, 0 of 3 at two,
  0 of 3 at four.
- **F2.** All 18 rows say `"dirty": true`: the sampled runs before them
  appended their own rows to the history file of the same checkout (the
  only change in it; C5's case). Those 3 rows and the 7 rows of the probe
  runs are not in the committed history. The code built and run is that
  of `8c083f96`.
- **F3.** The first attempt of the vmlab-hv full suite stopped in its
  second repeat and the script ran the configuration again from the
  start: the script does so only when the bench reports that it lost its
  VM slot to another card. The rows above are the second attempt's.

## Sources

None beyond the design and the documents of the bench. No QEMU source was
read (X1), no GPL emulator was used (X2).

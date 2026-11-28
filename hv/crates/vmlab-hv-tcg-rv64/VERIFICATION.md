# Verification of the riscv64 core, cards C1 (#1251), C2 (#1256) and C3 (#1257)

Card C3 (F and D) is the last part of this file, after the part of C2.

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

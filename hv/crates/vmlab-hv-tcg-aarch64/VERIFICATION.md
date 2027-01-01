# Verification of `vmlab-hv-tcg-aarch64`

What each card of phase 3d proved for this crate, with the commands, the
counts and the seeds. The method is in
`hv/docs/plans/phase-3d-aarch64/DESIGN.md` (G1 for the decoder, O3 for the
instruction lockstep). Every number here is from helios (Ryzen 9 9950X) with
QEMU 11.1.3 and LLVM 23.1.4. The recipes run in `hv/`.

## Card C1 (2026-11-26)

Scope: the decoder for the 3d set, the eight format classes of data processing
with an immediate (32 records), and the six branch classes `BranchImm`,
`CallImm`, `BranchCond`, `BaseCmpBranch`, `BaseTestBranch` and `BranchReg`
(14 records).

### The generated files are what the pinned tables give

`just tcg-a64-generate-check` passes with the container-built LLVM tools and
with the host tools (`llvm=host`). The JSON dump has the pinned sha256
`22741631ef3adfdb8248891180a2b83176d816eb4ef3a746a9f19365755d5631`: 2,332
records in 168 format classes, with 15 constraints.

The design counts 2,331 records in 167 format classes. The difference is
`UDF` (format class `UDFType`), which is in no group of its table.

### The decoder names the record that LLVM names

`just tcg-a64-decode-check` (10,000,000 words, seed 1): 9,230,767 words decode
to the same record as `llvm-mc --show-inst`, 769,233 are undefined on both
sides, and 0 differ. No word is refused by a constraint that LLVM does not
have. Nine words in ten are the fixed bits of a random selected record with
random free bits, and one in ten is a random word.

The run found what the mask and value of a record do not say, and
`tables/constraints.toml` now holds it: the conditions of the LLVM decoder
methods `DecodeThreeAddrSRegInstruction`, `DecodeAddSubERegInstruction`,
`DecodeMoveImmInstruction`, `DecodeAddSubImmShift`,
`DecodeLogicalImmInstruction`, `DecodePRFMRegInstruction`,
`DecodeSystemPStateImm0_15Instruction`, `DecodeSystemPStateImm0_1Instruction`,
`DecodeSVCROp` and `DecodeGPRSeqPairsClassRegisterClass`. It also found that
LLVM's `SoftFail` bits are free bits (30 records: the exclusive loads and
stores, `SMULH` and `UMULH`).

`just ci::check` replays this without LLVM: `tests/vectors.rs` decodes the
13,660 committed vectors of `tests/vectors.txt` and compares the decision tree
with a linear scan of the record table on 400,000 more words.

### Instruction lockstep against QEMU

`just tcg-a64-lockstep c1 100000 1 "<the four traces>"`: 1,933,143
instructions verified in 371,934 rounds, no difference, 75 s. An instruction
is verified when both sides ran it from the same registers and had the same
registers after it (X0 to X30, SP, PC and CPSR).

| Format class | Instructions verified |
|---|---|
| `ADRI` | 183,398 |
| `AddSubImmShift` | 165,317 |
| `BaseLogicalImm` | 115,062 |
| `BaseMoveImmediate` | 124,868 |
| `BaseInsertImmediate` | 123,200 |
| `BaseBitfieldImm` | 112,831 |
| `BaseBitfieldImmWith2RegArgs` | 100,861 |
| `BaseExtractImm` | 101,569 |
| `BranchImm` | 109,584 |
| `CallImm` | 312,691 |
| `BranchCond` | 113,893 |
| `BaseCmpBranch` | 131,316 |
| `BaseTestBranch` | 133,477 |
| `BranchReg` | 105,076 |

- Random phase: 71,359 rounds of 1,024 random instructions each, seed 1, until
  every class had 100,000. Every one of the 46 records was verified, the
  least often `EORXri` with 12,617. 346,966 words of the images were made
  without the constraints (one in 200).
- Executed phase: the four traces of the template boots hold 734,599 distinct
  encodings. 493,591 of them are of this group (193,205 that do not branch and
  300,386 branches), and all 493,591 were verified. The counts of the table
  include them.
- "Undefined on one side only": 0. In 479 rounds both sides took the Undefined
  Instruction exception at the same word.
- How the rounds ended: 293,048 at their budget, 21,463 at a branch into
  QEMU's flash or devices, 17,384 at a fetch abort on both sides, 15,873 at
  the exception of a `UDF` word, 14,617 at a loop of the stream, 9,070 at a
  PC that is not a multiple of four on both sides, 479 undefined on both sides.

The traces are the output of `measure/a64trace.c` of the design card for the
four template boots on `-cpu cortex-a53`. They are not in the repository. On
helios they are under `/home/vmlab/src/stc/card-1032/runs/`.

`just ci::check` replays `tests/corpus/c1.txt` without QEMU: three verified
instructions of each record, sampled from this run, with the registers that
QEMU had before and after.

What this run does not compare: which exception QEMU takes (the class and the
syndrome), the vector registers, and memory writes. No instruction of this
group writes memory or a vector register, and the follower fails a round in
which QEMU writes memory. The exception card (C6) compares the syndromes.

What the run showed about the oracle, for the later cards:

- QEMU does not keep the PC register current inside a translation block. The
  plugin takes the PC of an instruction from the address of its block.
- The `virt` machine puts its device tree at the start of the RAM. The
  follower starts from a copy of QEMU's RAM.
- For a PC that is not a multiple of four, QEMU writes an instruction record
  before the exception in some cases and none in others. The follower takes
  both.

### The speed of the loop

`taskset -c 30 just tcg-a64-mips` (100,000,000 iterations of
`add x0, x0, #1 ; subs x1, x1, #1 ; b.ne`, 300,000,000 instructions, 3
repeats): 97.24, 97.34 and 97.35 MIPS, median 97.34. The loop is one block of
three instructions, translated once and run 100,000,000 times.

This is the block executor as it is: a lookup in a direct-mapped cache, the
register slots copied in, the packed operations run on `u128` slots, and the
slots copied out, for every block. It has no chaining of blocks and no memory
access. Card C5 measures a flat CoreMark image against the gate of the design
(M6: 100 MIPS).

### Sources read for this card

- S1: the JSON dump of the LLVM AArch64 TableGen records, and two LLVM
  source files: `MCTargetDesc/AArch64AddressingModes.h` (the logical
  immediate, ported with its notice) and
  `Disassembler/AArch64Disassembler.cpp` (the conditions of the decoder
  methods, restated in `tables/constraints.toml`).
- S6: the behaviour of a running QEMU through its gdbstub and its plugin API
  header `qemu-plugin.h`.
- S2, S3, S4, S5, S7 and S8 were not opened.
- X1 to X3 hold: no QEMU source, no Arm ASL, XML or pseudocode, no Unicorn.

## Card C2 (2026-11-26)

Scope: data processing with registers, 101 records in the nineteen format
classes of `lift/register.rs`: add and subtract with a shifted register, with
an extended register and with the carry, the logical operations, conditional
compare and select, the shifts by a register, divide, multiply and
multiply-add, the bit operations, and CRC32. The lifters are pure IR. CRC32
is one multiply by a constant and one exclusive-or per data bit, because the
helper call of the design (R10) comes with card C4.

### Instruction lockstep against QEMU

`just tcg-a64-lockstep c2 100000 1 "<the four traces>"` on the commit
`8a12cd2e`: 1,958,284 instructions verified in 4,656 rounds, no difference,
18 s. The registers compared are those of card C1 (X0 to X30, SP, PC and
CPSR with N, Z, C and V).

| Format class | Instructions verified |
|---|---|
| `BaseAddSubSReg` | 120,421 |
| `BaseAddSubEReg` | 104,216 |
| `BaseAddSubEReg64` | 100,198 |
| `BaseAddSubCarry` | 100,162 |
| `BaseAddSubCarrySetFlags` | 100,188 |
| `BaseLogicalSReg` | 111,537 |
| `BaseCondComparisonImm` | 101,549 |
| `BaseCondComparisonReg` | 101,835 |
| `BaseCondSelect` | 106,123 |
| `BaseCondSelectOp` | 101,427 |
| `BaseShift` | 103,340 |
| `BaseDiv` | 100,887 |
| `BaseMulAccum` | 102,680 |
| `WideMulAccum` | 102,179 |
| `MulHi` | 100,521 |
| `BaseOneOperandData` | 100,467 |
| `OneWRegData` | 100,199 |
| `OneXRegData` | 100,203 |
| `BaseCRC32` | 100,152 |

- Random phase: 4,600 rounds of 1,024 random instructions each, seed 1, until
  every class had 100,000. Every one of the 101 records was verified, the
  least often `EONWrs` with 6,158. 23,534 words of the images were made
  without the constraints (one in 200).
- Executed phase: of the 734,599 distinct encodings of the four template
  boots, 56,881 are of this group, and all 56,881 were verified. The counts
  of the table include them.
- "Undefined on one side only": 0 in the final run. In 1,247 rounds both
  sides took the Undefined Instruction exception at the same word.
- How the rounds ended: 56 at their budget, 3,353 at the exception of a `UDF`
  word after the image, 1,247 undefined on both sides. No instruction of the
  group branches, so a round runs from its start to the end of its image.
- A second seed, `just tcg-a64-lockstep c2 100000 2` without the traces:
  1,901,401 instructions in 4,481 rounds, no difference.
- The groups of both cards mixed in one stream,
  `just tcg-a64-lockstep all 20000 3`: 670,122 instructions in 14,669 rounds,
  no difference. Here the flags that a compare of this card sets feed the
  conditional branches of card C1, and blocks hold instructions of both.

The first run found one difference, and it is a decoder difference: QEMU takes
the Undefined Instruction exception for `SMULH` and `UMULH` when the bits 14 to
10 are not all ones (first seen at the word `9bc16413`). LLVM marks those bits
`SoftFail` and decodes any value. `tables/constraints.toml` now refuses such a
word (16 constraints), the decoder and the vectors are regenerated
(`just tcg-a64-generate`), and the run above is the one after that change. No
lifter needed a change after its first lockstep run.

`just ci::check` replays `tests/corpus/c2.txt` without QEMU: three verified
instructions of each of the 101 records, sampled from the run with the seed 1.
`tests/register.rs` runs 400 random instructions of each record against a
second model in plain Rust (40,400 instructions), and the corner cases that
random registers reach seldom: a division by zero, the most negative number
divided by minus one, a shift amount of the register width or more, the carry
in and out of `ADCS` and `SBCS`, and a block of 64 `CRC32CX`.

What this run does not prove: the same limits as card C1. In addition, the
speed of CRC32 as pure IR is not measured (about 3 operations per data bit,
193 for `CRC32X`). Card C5 measures the interpreter. A helper call (R10) can
replace the lifter body when card C4 has added it.

### Sources read for this card

- S1: the generated tables of the LLVM AArch64 records (the fields and
  operand classes of the nineteen format classes). No LLVM source file was
  opened for this card.
- S6: the behaviour of a running QEMU through the lockstep harness of card C1.
- S2, S3, S4, S5, S7 and S8 were not opened. The prose of the Arm manual that
  the operator allowed (Q1) was not opened either.

## Card C4 (2026-11-26)

Scope: the second SoftFloat build (R4), helper calls in the IR (R10), FPCR
and FPSR, and the 16 format classes of scalar FP that are not loads and
stores (140 records): `BaseSingleOperandFPData`, `BaseTwoOperandFPData`,
`BaseThreeOperandFPData`, `BaseTwoOperandFPComparison`,
`BaseOneOperandFPComparison`, `BaseFPCondComparison`, `BaseFPCondSelect`,
`BaseFPConversion`, `BaseFPMoveImmediate`, `BaseFPToIntegerUnscaled`,
`BaseFPToInteger`, `BaseIntegerToFPUnscaled`, `BaseIntegerToFP`,
`BaseUnscaledConversion`, `BaseUnscaledConversionFromHigh` and
`BaseUnscaledConversionToHigh`.

### How it is built

- **SoftFloat.** `build.rs` compiles the generic sources of the vendored
  SoftFloat 3e with the `ARM-VFPv2` specialisation of the same upstream
  commit, beside the `RISCV` copy of `vmlab-hv-tcg`. Every symbol of this
  copy has the prefix `a64sf_`. `build.rs` reads the symbol index of the
  archive at every build and fails on a symbol without the prefix. The
  archive refers to nothing outside itself but `__stack_chk_fail`,
  `__tls_get_addr` and `_GLOBAL_OFFSET_TABLE_` (`nm -u`).
- **R10.** A helper is a static with a function pointer. The pure form is the
  scalar `Operation::Call`: a function of its arguments, one scalar for equal
  arguments, dropped when nothing reads it. The ordered form is the event
  `Event::Call`, which runs once at its place and gets the state of the
  frontend. The interpreter loop runs both. Every FP helper is pure: FPCR is
  an argument, and the bits for FPSR come back above the value. No lifter of
  this card needs the ordered form, and a unit test of the loop runs it.
- **What SoftFloat does not decide.** `helpers/fp.rs` picks the NaN of a
  result by the A64 rules before SoftFloat sees an operand, and adds the
  default NaN mode, flush-to-zero on operands (FPSR.IDC) and on results
  (FPSR.UFC alone), the four minimum and maximum forms, the conversions to a
  fixed-point integer, and the alternative half-precision format.

### TestFloat on the helpers

`just tcg-a64-testfloat` builds `testfloat_gen` of Berkeley TestFloat
(`a9c849f1`) against upstream SoftFloat (`0a5ad290`, `ARM-VFPv2`), from the
archives that `toolchain/testfloat/pins.env` pins by sha256. That SoftFloat
is not our build: it comes from upstream's makefile. Each test case goes
through `helpers/fp.rs`, and the result and the exception bits must be the
same.

Level 1, tininess before rounding: 51,025,344 test cases the same in 174
runs, 162,456 not compared, no difference, 8 s. A run is one function in one
rounding mode:

- `add`, `sub`, `mul`, `div`, `sqrt` and `mulAdd` of 32 and 64 bits, in the
  four modes of FPCR.
- `roundToInt` in the four modes with inexact raised (`FRINTX`), and in five
  modes without (`FRINTN`, `FRINTZ`, `FRINTM`, `FRINTP`, `FRINTA`, each run
  with another mode in FPCR).
- The six compares, as the flags of `FCMP` and `FCMPE`.
- The conversions to `i32`, `ui32`, `i64` and `ui64` in five modes, and from
  them in four.
- The six conversions between 16, 32 and 64 bits in four modes.

The cases that are not compared are those of `mulAdd` with a NaN addend and a
NaN factor. SoftFloat takes the NaN from the factors first and A64 from the
addend first, so the two differ by design. The lockstep covers them.

`just ci::check` replays `tests/testfloat.txt` without the generator: 16
cases of each run, 2,784 cases.

The unit tests of `helpers/fp.rs` also compare our own code with SoftFloat
where both can do the same: 300,000 conversions to an integer in every mode
and width, and 300,000 roundings to half precision in the IEEE format (the
same routine that rounds to the alternative format).

### Instruction lockstep against QEMU

`just tcg-a64-lockstep fp 100000 1 "<the four traces>"`: 1,601,649
instructions verified in 133,476 rounds, no difference, 38 s. In this group
an instruction is verified when both sides ran it from the same X0 to X30,
SP, PC, CPSR, V0 to V31, FPSR and FPCR and had the same of all of them after
it. This is the comparison that review note N3 of card C1 asked for, without
the memory writes, which no instruction of this group makes.

| Format class | Instructions verified |
|---|---|
| `BaseSingleOperandFPData` | 100,045 |
| `BaseTwoOperandFPData` | 100,233 |
| `BaseThreeOperandFPData` | 100,041 |
| `BaseTwoOperandFPComparison` | 100,189 |
| `BaseOneOperandFPComparison` | 100,111 |
| `BaseFPCondComparison` | 100,032 |
| `BaseFPCondSelect` | 100,075 |
| `BaseFPConversion` | 100,088 |
| `BaseFPMoveImmediate` | 100,080 |
| `BaseFPToIntegerUnscaled` | 100,039 |
| `BaseFPToInteger` | 100,075 |
| `BaseIntegerToFPUnscaled` | 100,197 |
| `BaseIntegerToFP` | 100,078 |
| `BaseUnscaledConversion` | 100,306 |
| `BaseUnscaledConversionFromHigh` | 100,024 |
| `BaseUnscaledConversionToHigh` | 100,036 |

- Random phase: 133,413 rounds of 12 instructions, seed 1. Every one of the
  140 records was verified, the least often `FCVTZUUWDr` with 2,409. 7,938
  words were made without the constraints. Each of them decodes to a record
  of the group, which has no constraint.
- Executed phase: the four traces hold 734,599 distinct encodings, 693 of
  them of this group, and all 693 were verified.
- The same run with the seeds 2 and 3: 1,601,553 and 1,601,361 instructions
  verified, no difference.
- "Undefined on one side only": 0. No round met an undefined word: every
  round ended at its budget.
- The start of a round: FPCR takes each of the four rounding modes, and
  flush-to-zero, default NaN and alternative half precision each one time in
  four. FPSR is clear in half of the rounds. A vector register holds zeros,
  denormals, infinities, quiet and signalling NaNs, the powers of two where a
  conversion saturates, ties and random bits, in the layouts of all three
  formats, with zeros or other bits above them.
- A round is short because FPSR only collects. After a few instructions most
  of its bits are set, and an instruction that sets one more or one less no
  longer shows.
- QEMU runs FP only with CPACR_EL1.FPEN set, and its gdbstub writes no system
  register. The leader lets QEMU run a prelude of three instructions that sets
  it, once.

That the comparison finds an FP difference was checked with two bugs put in
by hand, each run with 3,000 instructions per class. Without FPSR.IDC on a
flushed operand the run stopped at `FCVTSDr` (FPSR `0x8` against `0x88`).
With the NaN of a fused multiply-add taken from the factors first it stopped
at `FMSUBSrrr` (V22 `0x7fffffff` against `0xffffffff`).

`just ci::check` replays `tests/corpus/c4.txt` without QEMU: three verified
instructions of each record, with the vector and FP registers.

### The speed of the loop

`taskset -c 30 just tcg-a64-mips` with the helper calls in the loop, two
runs of 3 repeats: medians of 96.22 and 95.84 MIPS, against 97.34 in card C1.
That is about 1 % lower. A block without a helper call runs the same loop of
packed instructions as before, after one test for calls. The loop has no FP
benchmark yet: card C5 measures CoreMark.

### What this card does not do

- The check that FP is enabled (CPACR_EL1.FPEN) and its trap. The FP lifters
  run as if it were. It belongs to the exception card (C6), which must add it
  to every lifter of `lift/fp.rs`.
- `MRS` and `MSR` of FPCR and FPSR (C6). Until then nothing in a guest
  changes FPCR. The lockstep sets it through the gdbstub.
- The other bits of FPCR. The rounds set RMode, FZ, DN and AHP only. The trap
  enables, FZ16 and the AArch32 fields are not written, and FPSR.QC is only
  carried.
- Half-precision arithmetic (`FullFP16`) is not in the 3d set. Half precision
  is here as a format of `FCVT` only.
- The FP and vector forms of the loads and stores are card C3, and AdvSIMD is
  card C7.

### Sources read for this card

- S1: the generated decode tables, for the records, their fields and their
  fixed bits.
- S3: dynarmic `src/dynarmic/common/fp` (`process_nan.cpp`, `unpacked.cpp`,
  `op/FPMulAdd.cpp`, `op/FPToFixed.cpp`, `op/FPRoundInt.cpp`,
  `op/FPConvert.cpp`, `op/FPCompare.cpp`), 0BSD, checked in its
  `LICENSE.txt`. No code of it is copied. Where it and the lockstep
  disagreed the lockstep decided: dynarmic calls every negative operand of a
  conversion to an unsigned integer invalid, and QEMU rounds first.
- S5: SoftFloat 3e (the `ARM-VFPv2` specialisation is now vendored, with its
  original headers) and Berkeley TestFloat, both BSD-3-Clause.
- S6: the behaviour of a running QEMU through its gdbstub and the plugin.
- S2, S4, S7 and S8 were not opened. The Arm manual was not opened (Q1).
## Card C3 (2026-11-27)

Scope: loads and stores on a flat address space, the 49 format classes of the
group (578 records): every addressing mode with its write back, the pairs, the
literal, the unscaled and unprivileged forms, the exclusives, `LDAR` and
`STLR`, the FP and vector register forms, `LD1` to `LD4` and `ST1` to `ST4` of
whole registers, of one lane and replicated, and the prefetches.

### Instruction lockstep against QEMU

`just tcg-a64-lockstep loadstore 100000 1 "<the four traces>" <corpus> 1`, at
the commit `0c534006`: 5,408,033 instructions verified in 3,181,492 rounds, no
difference, 1,256 s. An instruction is verified when both sides ran it from
the same registers, wrote the same bytes to memory, and had the same registers
after it: X0 to X30, SP, PC, CPSR, V0 to V31, FPSR and FPCR.

- Every one of the 49 format classes has at least 100,000 verified
  instructions, the fewest `LoadStore128RO` with 100,182. Every one of the 578
  records was verified, the least often `ST3Threev2s_POST` with 878.
- Memory: 2,051,632 of the verified instructions wrote memory, 20,720,045
  bytes, and every byte was compared.
- Random phase: 2,980,860 rounds, seed 1. 696,460 words were made without the
  constraints.
- Executed phase: the four traces hold 734,599 distinct encodings, 180,209 of
  them of this group. All 180,209 were verified. Each ran alone, with its base
  register pointing into the data. Where its address was not aligned that
  way, it ran again at another place.
- Exclusive stores: 108,857 wrote and 206,357 did not, with the same result
  and the same bytes on both sides.
- "Undefined on one side only": 0. In 1,572 rounds both sides took the
  Undefined Instruction exception at the same word.
- How the rounds ended: 1,512,017 at a load or store that reaches QEMU's flash
  or devices, 862,759 at a load or store outside the memory on both sides,
  624,931 at an access that is not aligned to its size on both sides, 180,209
  at the zero word behind the image, 1,572 undefined on both sides, and 4 at a
  store into the code of the round.

How a round of this group differs from a round of C1:

- QEMU first runs a prelude that sets `CPACR_EL1.FPEN` and clears
  `SCTLR_EL1.SA` and `SA0`. The gdbstub cannot write a system register. Our
  side has neither register yet and behaves as with those values.
- The plugin runs with `vectors=on`. The vector registers are set once, at
  random, and then carry over from round to round on both sides.
- A round is a straight run of 48 instructions on registers that mostly point
  into 64 KiB of data, which is loaded once. It ends at the first exception.
  A zero word behind the image ends a round that got that far.
- An exclusive load is followed by an exclusive store at the same base three
  times out of four, and one such store in four is of another size or kind.

What the run does not compare:

- A round that ends at a device of QEMU. Our memory is the RAM only. Where a
  register is a small number and is used as a base, QEMU reads its flash and
  runs on, and our side stops with a data abort. The round ends there, and the
  instructions before it count.
- Which exception QEMU takes at a failed access, and its syndrome. Both sides
  must stop at the same instruction with the registers unchanged. Card C6
  compares the class, `ESR_EL1` and `FAR_EL1`.
- A store into the code of the round (4 rounds). QEMU goes on with the block
  that it has translated and runs the old word. Our side runs the new word.
  A CPU may do either until the guest synchronizes its caches (DESIGN.md U3).
- Encodings that the architecture leaves open (DESIGN.md U2):
  `stream::unpredictable` lists them, and the generator leaves them out.
- More than one CPU (DESIGN.md U5). `tests/loadstore.rs` has the stress test
  of the exclusives on two threads: each adds one to a shared counter 20,000
  times through `LDXR` and `STXR`, and the counter ends at 40,000.

`just ci::check` replays `tests/corpus/c3.txt` without QEMU: one verified
instruction of each of the 578 records from this run, with the registers, the
vector registers and the memory that QEMU had before and after. An exclusive
store that wrote is not in the corpus, because alone it does not write.

### What the run showed about QEMU, and what the core does about it

Each line is a probe on QEMU 11.1.3 (`a64_lockstep --probe`), kept as a test
in `tests/loadstore.rs`.

- **Alignment with the MMU off.** QEMU takes an exception for every load and
  store whose address is not a multiple of its size, with `SCTLR_EL1.A` set or
  clear. The size is that of one register (16 for a Q register), or of one
  element for `LD1` to `LD4` and `ST1` to `ST4`. The core does the same on the
  flat address space (`Stop::Alignment`). Card C8 makes it depend on the
  memory that an address maps to. Card C5 must know it: a flat image that
  makes an access which is not aligned stops on both sides.
- **`LDAR` and `STLR`.** QEMU takes the Undefined Instruction exception unless
  the bits 20 to 16 and 14 to 10 are ones. `tables/constraints.toml` has the
  two conditions. For `LDXR` and `STXR` QEMU ignores the same bits.
- **Exclusives on one CPU.** An exclusive store writes when its address is
  that of the last exclusive load and the memory still holds the value of
  that load, read at the size of the store. The sizes need not be the same. A
  store that is smaller than the value of its load writes where the low bytes
  agree and reports failure unless the whole value agrees. A pair of 64-bit
  registers compares its upper half with the upper half of the last 16-byte
  exclusive load. A store at another address reads no memory and checks no
  alignment. A store at the marked address is an access and checks its
  alignment. "No mark" is the address 2^64 - 1, so a store there is an access
  too. An exception keeps the mark. The core follows all of it (DESIGN.md
  U1). With more CPUs it also fails a store when a device or a write into a
  page of translated code wrote to the page of the load since the load,
  which QEMU does not when the value is the same again. The store takes no
  lock of the machine (card #1232): it checks the stamp of the page, then
  makes one compare and exchange of the host. A write of another CPU that
  leaves the value as it was succeeds the store, also a stamped one that
  lands between the check and the exchange. That is the ABA case, which
  the architecture forbids and the operator accepted (3e DESIGN.md,
  "Exclusives without the lock").
- **The plugin reports an exclusive store that fails its compare as a write**
  of the bytes that were there. The follower compares what the memory holds
  after an instruction, not the two lists of writes.
- **QEMU runs ahead** of the records that the follower has read. Where a
  round ends without an exception of QEMU, the follower takes the memory
  writes that QEMU made since, reads its vector registers, and runs
  `LDXP` and `STXP` on both sides to make the exclusive monitors the same.

### The decoder

This card added two constraints to `tables/constraints.toml`, for
`LoadAcquire` and `StoreRelease`. `just tcg-a64-generate-check host` passes on
the regenerated `decode.rs` and `tests/vectors.txt`. `tests/vectors.rs` passes
on the 13,660 vectors.

### The speed of the loop

`taskset -c 30 just tcg-a64-mips`: 95.40, 95.47 and 95.65 MIPS, median 95.47.
Card C1 measured 97.34 on the same image. A block now carries its memory
events and its early exits, and the loop looks at them for every block. The
image has no load and no store, so this is the cost of the change for code
that does not use it.

### Sources read for this card

- S1: the generated tables of this crate (records, fields, fixed bits,
  operand classes). No LLVM source file was opened in this card. The cases of
  `stream::unpredictable` are the soft failures of LLVM's decoder for pairs,
  writing-back loads and stores and exclusives, written from memory of that
  decoder and not read again. They shape the test stream only.
- S6: the behaviour of a running QEMU 11.1.3 through its gdbstub and the
  lockstep plugin.
- S2, S3, S4, S5, S7 and S8 were not opened. No prose chapter of the Arm
  Architecture Reference Manual was opened (the operator's answer Q1 allows
  it). The fields of `CPACR_EL1` and `SCTLR_EL1` in the prelude of the
  lockstep are written from general knowledge of the two registers, and the
  lockstep shows that they have the effect that the prelude wants.
- X1 to X3 hold: no QEMU source, no Arm ASL, XML or pseudocode, no Unicorn.

## Card C6 (2026-11-26)

Scope: exceptions, exception levels and the system registers. New files:
`sysreg.rs` (the register table and the CPU model), `exception.rs` (entry,
return, syndromes, interrupt masks), `timer.rs` (the generic timer and the
clock) and `lift/system.rs` (the twelve format classes of the system
instructions but `SYS` and `SYSL`, which are card C8). `exec.rs` now takes
the exceptions of the guest itself.

### How it is built

- **A terminal instruction.** An instruction that can take an exception,
  change the level or write a system register is the last of its block. The
  block ends in `A64Next::Trap`, and the loop runs the instruction in Rust
  after the register slots are written back. The hints, the barriers, `MRS`
  and `MSR` of NZCV, FPCR and FPSR, and `MRS` of a stored register (through
  the ordered helper `stored::READ_WORD`, the first use of R10's ordered
  form) stay inside the block. Card #3123 added more of them (see "System
  registers, `DC ZVA` and `DAIFSet` in compiled code").
- **Exceptions are delivered.** `Stop::Undefined`, `Stop::FetchAbort` and
  `Stop::PcAlignment` are gone. The guest takes the exception to VBAR_EL1,
  and `Cpu::taken` names it. The loop still stops for a hypercall
  (`Stop::Hypercall` with `Conduit::Hvc` or `Conduit::Smc`), for `WFI` with
  no interrupt line high (`Stop::Halt`), and for a record without a lifter.
- **The table.** 153 rows, keyed by the LLVM encoding: 94 of the 101
  measured registers answer, and the 7 PMU registers of that list have rows
  that say why they are absent (V5). The unallocated ID space reads as zero.
  A machine adds registers and instructions through `Cpu::hooks` (G3e, A5).
  An access without a row, and a word that no record matches, are in
  `Cpu::unknown` by name, each once (G3f).
- **The CPU model.** `sysreg::V8_0` is the CPU of G2. `QEMU_CORTEX_A53` is
  the same table with QEMU's ID values, and the lockstep runs our core as it.
- **Interrupts and the timer.** `Cpu::irq` and `Cpu::fiq` are levels that a
  machine drives. The timer is a value in the state, `Cpu::timer_lines`
  gives its two output lines, and `Cpu::timer_deadline` the count at which
  one rises. The counter comes from `timer::Clock`: host time with a base
  that a machine keeps over a pause, or a count that the owner sets.

### The probe of QEMU's system registers

`just tcg-a64-sysprobe` (`examples/a64_sysprobe.rs`) runs `MRS` and `MSR` of
each of the 32,768 encodings with op0 of 2 or 3 on QEMU's `cortex-a53`, at
EL1 and at EL0, from a reset each time. 175 encodings are not undefined. For
each it notes the value, whether a write runs, the syndrome of a trap, and
for 61 named registers the value read back after a write of all ones and of
zero. It also notes which bits of PSTATE an exception return takes from
SPSR_EL1, and CCSIDR_EL1 of each cache. The output is the committed file
`tests/qemu-cortex-a53-sysregs.txt`. A second run of the probe gave the same
file, byte for byte.

`just ci::check` compares the table with that file, without QEMU
(`src/sysreg/tests.rs`): every encoding is run through `MRS` and `MSR` on our
interpreter at EL1 and at EL0, as the 3d CPU and as QEMU's CPU.

- As the 3d CPU, 58 names differ, and they are exactly the allow-list
  `sysreg::QEMU_DIFFERENCES`: MIDR_EL1 and REVIDR_EL1 (the 3d CPU is no
  Cortex-A53), the 16 AArch32 ID registers that read as zero (G2),
  ID_AA64PFR0_EL1 (`0x11` against `0x22`), ID_AA64DFR0_EL1 (no PMU, V5),
  ID_AA64MMFR0_EL1 (the 4K granule only, little-endian only), RMR_EL1, the 28
  PMU registers, and 8 IMPLEMENTATION DEFINED registers of the Cortex-A53.
  The test fails on a difference that is not in the list, and on an entry
  that is no difference. The value that the list gives for QEMU is the value
  of the probe.
- As QEMU's CPU, only the 37 registers that we leave out differ.

### Instruction lockstep against QEMU

The follower now takes the exceptions of a stream on both sides and goes on
at the vector. A round of the group `system` starts from a reset of both
sides (QEMU's monitor command `system_reset`). Before every instruction it
compares X0 to X30, SP, PC, CPSR, V0 to V31, FPSR, FPCR and 72 system
registers (`oracle::compared`), among them ESR_EL1, FAR_EL1, ELR_EL1 and
SPSR_EL1, every stored register that a write changes, the timers and the
stack pointer that is not in use. The plugin sends them with each record
(`sysregs=`).

A stream (`oracle/system.rs`) has a vector table, a prelude that sets
VBAR_EL1, and about 400 instructions: `MRS` and `MSR` of the rows and of
random encodings, the PSTATE forms, the hint space, the barriers, `SVC`,
`HVC`, `SMC`, `BRK`, `HLT`, `DCPS`, `UDF`, `DRPS`, `ERET` with a saved state
that the stream made (EL0, EL1 with either stack pointer, illegal states,
PSTATE.IL), branches to a PC that is not a multiple of four, and integer and
FP instructions of the earlier cards. The handlers return to the instruction
after the fault. A call `SVC #0xe1` from EL0 returns to EL1.

`just tcg-a64-lockstep system 100000 1 "<the four traces>"` on the commit
`0d98e906`: 14,146,918 instructions verified in 15,868 rounds, no difference,
47 s.

| Format class | Instructions verified |
|---|---|
| `ExceptionGeneration` | 140,363 |
| `UDFType` | 192,590 |
| `SpecialReturn` | 937,266 |
| `HintI` | 100,048 |
| `SystemNoOperands` | 195,483 |
| `CRmSystemI` | 116,454 |
| `MRSI` | 2,929,713 |
| `MSRI` | 2,618,170 |
| `MSRpstateImm0_15` | 116,125 |

- Random phase: 15,387 rounds, seed 1. `MRS` ran with 24,624 distinct
  encodings and `MSR` with 25,249. The other 6.8 million verified
  instructions are those of the earlier groups in the streams.
- Exceptions that both sides took, with the same registers after them:
  1,120,189. Undefined instruction 589,314, instruction abort 292,285, `SVC`
  82,733, FP access trap 50,816, trapped system instruction 38,536, PC
  alignment 34,345, `BRK` 18,532, illegal execution state 13,626, trapped
  `WFI` and `WFE` 2. `ERET` ran 927,724 times.
- Executed phase: the four traces hold 495 distinct encodings of the group.
  Each ran alone after a reset. 480 were verified. 1 is `WFI`, and 14 name a
  PMU register that the 3d CPU does not have (V5).
- A directed round runs `WFI` and `WFE` at EL0 with SCTLR_EL1.nTWI and nTWE
  clear: both trap, with the syndromes `0x07e00000` and `0x07e00001`.
- "Undefined on one side only": 0.
- QEMU leads in 9,617 verified instructions: the value of a counter read
  (CNTVCT_EL0, CNTPCT_EL0 and the two timer values) and the answer of a host
  call come from its next record (O4).
- The seeds 2 and 3, without the traces: 14,141,960 and 14,143,307
  instructions verified, no difference.
- With the follower of this card the earlier groups still agree:
  `fp 5000 1` 80,184 instructions, `all 5000 3` 167,998, no difference.
- 71 rounds ended before a write that the lockstep does not follow
  (`oracle::system::unfollowed`): SCTLR_EL1.M and TCR_EL1.TBI (card C8),
  MDSCR_EL1.SS, KDE and MDE (V3), and a timer compare value near the count
  of the host. 72 ended at a load, a store or an AdvSIMD record that has no
  lifter yet.

What the lockstep found, each now in the code with the reason:

- QEMU clears N, Z, C and V at an exception entry. We follow it (P2, U1).
- QEMU reports op1 in the place of op2 and op2 in the place of op1 in the
  syndrome of a trapped `MSR DAIFSet` or `MSR DAIFClr` at EL0. We follow it.
- After an exception return to a state that does not exist, QEMU keeps bit
  13 of SPSR_EL1 in PSTATE. `State::pstate13` holds it. It does nothing.
- A write of DBGBCR<n>_EL1 stores bit 5 also in bit 6 and bit 7 also in bit 8.
- DBGCLAIMSET_EL1 and DBGCLAIMCLR_EL1 are one set of eight claim tags.
- A PC above 40 bits takes an address size fault of level 0 while the MMU is
  off, not an external abort.
- `WFE` at EL1 stops QEMU as `WFI` does. Our core runs it as a NOP, which
  the architecture allows. The streams hold neither.
- QEMU names the instruction after an `SVC` as the source of its exception.
- CCSIDR_EL1 of the instruction cache and of the level 2 cache are now the
  values of the probe.

`just ci::check` replays `tests/corpus/c6.txt` without QEMU: 363 verified
instructions with the system registers before and after them, one for each
row that `MRS` and `MSR` reached and three for each other record. 92 unit
tests cover the rest, among them every row of the table against the probe, the
interrupt lines and their masks, `WFI`, the timer, the hooks of a machine,
and 40 streams run on our interpreter alone.

### What this card does not do

- Interrupts and the timer are not in the lockstep: O3 has no device and no
  interrupt. Unit tests cover the masks, the vectors, `WFI` and the timer
  lines. kvm-unit-tests come with card C10. When both lines are high and not
  masked, our core takes FIQ first.
- `SYS` and `SYSL` (cache operations, TLBI, AT, DC ZVA) stop the loop with
  `Stop::Unimplemented`: card C8.
- Translation: the PC is a physical address. A fetch outside the memory is an
  external abort (fault status `0x10`), or an address size fault above 40
  bits. The counts above do not separate the two.
- The debug registers are stored and nothing acts on them (V3). MDSCR_EL1.SS
  does not step.
- A return to AArch32 at EL0 is illegal on our CPU (G2) and legal on QEMU's
  `cortex-a53`. The streams do not make one.
- RMR_EL1 does not exist: a reset is a request of the machine.
- `SMC` is undefined on QEMU's `virt` without EL3. Our core leaves it to the
  machine, as `HVC` (G4). In the lockstep the harness refuses the call where
  QEMU did, and takes QEMU's answer where it served one.
- The speed of the loop was not measured again: card C5 measures it.

### After the merge of card C3 (2026-11-27)

Card C3 (loads and stores) reached `next` first, and this branch took it in.
How the two fit:

- The loop is that of card C3 (blocks with several exits, the exclusive
  monitor, the code pages) with the exceptions, the interrupts and the
  terminal instruction of this card. `ERET` and `CLREX` end the exclusive
  mark, as the record of card C3 expected of this card.
- A load or a store that fails still stops the loop (`Stop::DataAbort`,
  `Stop::Alignment`), as card C3 left it. It is not an exception of the
  guest yet: the syndrome of a data abort needs the lockstep of the
  translation card (C8).
- The follower has two kinds of round. A round that ends at the first
  exception and compares the memory writes is the one of card C3
  (`run_plain`). Our CPU now takes its exceptions itself, so that round puts
  the registers back as they were before the exception. A round of system
  instructions (`run_system`) is the one of this card. It ends before a load
  or a store.
- The programs of `tests/loadstore.rs` ended in a zero word, which stopped
  the loop as a record without a lifter. `UDF` is now an exception of the
  guest, so they end in `IC IALLU`, which has no lifter before card C8.

On the merged commit `98d30c68`:
`just tcg-a64-lockstep system 100000 1 "<the four traces>"` verified
14,144,660 instructions in 15,867 rounds with no difference, and 68 rounds
ended before a load or a store. `c1 100000 1` without the traces verified
1,439,552 instructions, `loadstore 3000 1` 156,639, `fp 3000 1` 48,156,
`c2 3000 1` 57,991 and `all 3000 3` 101,049, each with no difference.

### Sources read for this card

- S1: the generated tables (`generated/decode.rs`, `generated/sysreg.rs`)
  for the records, the fields, and the names and encodings of the registers.
  No LLVM source file was opened.
- S6: the behaviour of a running QEMU through its gdbstub (with the monitor
  command `system_reset`), the plugin, and the plugin API header
  `qemu-plugin.h` (the discontinuity callback and the register calls).
- S2, S3, S4, S5, S7 and S8 were not opened. The Arm manual was not opened
  (Q1). The first version of each file came from the author's general
  knowledge of the A64 exception model, and the probe and the lockstep
  settled every value that is in the code.
- X1 to X3 hold: no QEMU source, no Arm ASL, XML or pseudocode, no Unicorn.

## Card C5 (2026-11-27)

Scope: the flat aarch64 CoreMark image and the scalar loop in `bench/a64`,
their runner on the interpreter and on QEMU (`bench/micro_a64.py`), the
aarch64 lines of the bench history, and the gate of the design (M6): the
interpreter runs the CoreMark mix at 100 MIPS or more, or it gets a
pre-decoded block form in this card. It was below, and it got the form
(`src/block.rs`).

### The gate

All numbers are from helios, 3 repeats, pinned with `taskset`, QEMU 11.1.3.

| | CoreMark mix, MIPS (median) | Scalar loop, MIPS (median) |
|---|---|---|
| The interpreter of `next` (the slot executor on `u128` slots), commit `820007cd`, CPU 30 | 88.50, 88.51, 88.48 (**88.50**) | 96.10, 95.23, 95.46 (**95.46**) |
| The pre-decoded block form, commit `0053c015`, CPUs 16-19, in the history | 160.76, 167.16, 167.73 (**167.16**) | 168.16, 165.74, 168.81 (**168.16**) |
| QEMU TCG, `-machine virt -cpu cortex-a53`, CPUs 16-19, in the history | 2716.48, 2702.74, 2647.84 (**2702.74**) | 3441.74, 3197.08, 3458.65 (**3441.74**) |

- The first row is the measurement that decided the gate: 88.50 MIPS is
  below 100. It is not in the history, because that commit is not the code
  of this card.
- The CoreMark mix is 245,425,680 instructions in 336 blocks, and the loop is
  300,000,014 instructions (3 N + 14, which the run asserts) in 3 blocks.
- CoreMark's own checksums: the image leaves `0xe714` (list), `0x1fd7`
  (matrix) and `0x8e3a` (state) in X2 to X4 and an error count of 0 in X5,
  and its exit code is 0. The runner compares the four values on the
  interpreter. QEMU ends with the same exit code of 0, which the image
  computes from the same comparison.
- The interpreter's time holds the translation of the blocks. A QEMU sample
  is the wall time of the process less the median startup (0.0303 s, 15 runs
  of the loop image with one iteration). The net time of a QEMU sample is
  0.09 s, so its spread is a few percent.
- QEMU is 16 times faster on the mix and 20 times on the loop. The design
  expects that for 3d (M6) and leaves the bar of D1 to the JIT of 3e.
  `just bench-report` prints the ratio as "BELOW D1".
- The commands: `just bench-run qemu aarch64 1 3 flat-a64`, then
  `just bench-run interpreter aarch64 1 3`.

### What the block form is

A block of the typed IR is lowered once into a stream of 16-byte operations
on a frame of 64-bit words. A scalar of at most 64 bits is one word and a
wider one is two. An operation with a result of one word that needs one word
of each operand has a code of its own, and every other operation runs through
the `u128` evaluators of `vmlab-hv-tcg-ir`, as before. Loads and stores of 1
to 8 bytes, guards and helper calls are operations of the same stream. The
semantics are still only in the lifters: `block.rs` knows the operations of
the graph and nothing of aarch64. The slot executor of `vmlab-hv-tcg-ir`
(`packed`) is unchanged and the riscv path still uses it.

What it does not do, and what is left for speed: the registers are still
copied into the frame before a block and out after it, a block is still looked
up by its PC after every block (no chaining), the four flags are computed at
the end of every block that sets them, and a vector or FP operation runs on
the generic path at about the old speed. The mix of this card has no FP and
no vector instruction, and no MMU: a boot has both, and a softmmu lookup per
access (card C8). So 167 MIPS is the measure of the integer path on a flat
memory, not of a boot.

### The block form computes what the slot executor computed

- `src/block.rs` has a test that builds a graph of one operation for every
  binary and unary operation, slice, concat and select over twelve types, and
  compares the lowered form with `linear::lower` and `Packed::evaluate` on 16
  random values each: 30,481 binary graphs (11,152 of them with a code of
  their own), 14,325 unary graphs (7,345), and the binary operations again
  with a literal operand.
- The tests of the crate pass on it unchanged, among them the corpus of
  cards C1 to C4 with the registers that QEMU had: `cargo test --release -p
  vmlab-hv-tcg-aarch64`, 96 tests.
- Instruction lockstep against QEMU on the block form, commit `c4e7fcde`, no
  difference in any run:

| Run | Instructions verified | Rounds |
|---|---|---|
| `just tcg-a64-lockstep all 100000 3` | 3,347,191 | 73,159 |
| `just tcg-a64-lockstep fp 100000 5` | 1,600,560 | 133,380 |
| `just tcg-a64-lockstep loadstore 100000 5` | 5,226,214 | 2,977,243 |
| `all 1000 3` with the four traces | 584,441, with all 550,472 executed encodings of the group | 301,376 |
| `fp 1000 3` with the four traces | 16,773, with all 693 executed encodings | 1,403 |
| `loadstore 1000 3` with the four traces | 232,673, with all 180,209 executed encodings | 230,587 |

A finding about the harness, not about this card: `just tcg-a64-lockstep all
100000 5` stops after 50,000 rounds with "QEMU wrote no record before the
timeout". It does the same with the executor of `next` (the sources of
`820007cd`), at the same round.

### What the image needed

- No FP and no vector register (`-mgeneral-regs-only`): the vector lifters
  and `CPACR_EL1` come with later cards.
- Aligned accesses only (`-mstrict-align`), as card C3 found for a flat
  memory.
- No linker relaxation (`-Wl,--no-relax`): lld turns an `adrp` and `add`
  pair into a `nop` and an `adr`, and the hint space has no lifter before
  card C6. The interpreter stopped at that `nop` in the first run.
- An end that both sides honour without a system register: the semihosting
  call `SYS_EXIT`. The interpreter stops in front of `hlt #0xf000` because
  `HLT` has no lifter. Since card C6 is merged, `HLT` takes the Undefined
  Instruction exception, and `a64_bench` stops at that exception: it puts an
  `hvc` at the vector, which stops the loop, and takes the two instructions
  out of its count.

### Shared code that changed

`FlatMemory::read`, `write` and `range` of `vmlab-hv-tcg` are `#[inline]`
now, so that a load of a known size in another crate is a bounds check and a
move. Nothing else outside this crate and `bench/` changed.

### Sources read for this card

- None of S1 to S8 for semantics: this card wrote no instruction semantics.
  `block.rs` and `exec.rs` hold none.
- S6: the behaviour of a running QEMU 11.1.3, as the lockstep oracle and as
  the yardstick of the benchmark. The semihosting call is from the public
  semihosting specification of Arm (a prose document, S7 in kind).
- CoreMark (Apache-2.0, EEMBC) is fetched at its pinned revision by the bench
  and not committed, as for riscv64.
- X1 to X3 hold: no QEMU source, no Arm ASL, XML or pseudocode, no Unicorn.

## Card C7 (2026-11-26)

Scope: AdvSIMD and the crypto instructions, the 54 format classes of the 3d
set that had no lifter and are not system instructions (1,426 records). 47
classes are AdvSIMD (1,412 records, with the four `PMULL` records of the `AES`
set): three registers of one arrangement, two-register miscellaneous, across
lanes, scalar pairwise, three registers of two arrangements, indexed element,
shift by immediate, copy, permute, extract, table lookup and modified
immediate, each for vectors and for scalars. 7 classes are `AESE`, `AESD`,
`AESMC`, `AESIMC` and the ten instructions of SHA-1 and SHA-256 (14 records).

### How it is built

- **One lane helper** (`helpers/simd.rs`, DESIGN.md G3d). `eval` runs one of
  136 operations over the lanes of up to three 128-bit values. A lifter
  passes the operation, the lane size and the lane count as one constant. It
  is pure: FPCR is an argument and the bits for FPSR come back beside the
  value, with QC among them. A result of 64 bits or fewer is one call
  (`SIMD_LOW`, 72 bits). A 128-bit result that can raise a bit is two calls
  with the same arguments (`SIMD` and `SIMD_FLAGS`), because a scalar of the
  graph has at most 128 bits. A result that cannot raise a bit is one call.
- **The lifters read the instruction word** (`lift/simd.rs`). One encoding
  group of AdvSIMD is many format classes of the LLVM tables, so a `plan`
  function turns `U`, `size` and the opcode of a word into an operation.
  `lift/mod.rs` puts the word back from the fixed bits of the record and the
  fields of its class, and `lift` keeps its signature. A unit test holds the
  plan of each of the 1,323 records of the 27 planned classes against the
  mnemonic in its LLVM name.
- **Pure IR** for what needs no lane loop: `AND`, `BIC`, `ORR`, `ORN`, `EOR`,
  `BSL`, `BIT`, `BIF`, `NOT`, `DUP`, `INS`, `SMOV`, `UMOV`, the scalar `MOV`
  of a lane and the modified immediates.
- **Two calls for an accumulation**: `MLA`, `SABA`, `SSRA`, `SMLAL`,
  `SQDMLAL`, `SADALP` and their kin are the inner operation and then an add,
  a subtract or a saturating add on `Rd`. `FMLA` and `FMLS` are one fused
  operation.
- **The FP operations that only AdvSIMD has** (`helpers/fp/vector.rs`):
  `FMULX`, `FABD`, `FRECPS`, `FRSQRTS`, `FRECPE`, `FRSQRTE`, `FRECPX`, the
  compares that give a mask, and `FCVTXN`. `FRSQRTS` is `1.5 + (a / 2) * b`
  as one SoftFloat fused multiply-add, where half of one operand is exact.
  `FCVTXN` is SoftFloat's conversion toward zero with the last bit set where
  it is inexact.
- **Crypto** (`helpers/crypto.rs`): the S-box is computed at compile time
  from its definition. The unit tests compute the first round of the example
  of FIPS 197 and the SHA-1 and SHA-256 digests of "abc" with the functions
  of the instructions, in the order in which a guest uses them.

### Instruction lockstep against QEMU

`just tcg-a64-lockstep c7 100000 1 "<the four traces>" <corpus> 1`, at the
commit `bcc6090f`: 5,405,721 instructions verified in 450,498 rounds, no
difference, 137 s. An instruction is verified when both sides ran it from the
same X0 to X30, SP, PC, CPSR, V0 to V31, FPSR and FPCR and had the same of
all of them after it.

- Every one of the 54 format classes has at least 100,000 verified
  instructions, the fewest `SIMDSMov` with 100,001. Every one of the 1,426
  records was verified, the least often `FABDv4f32` with 249:
  `BaseSIMDThreeSameVector` has 335 records.
- Random phase: 450,252 rounds of 12 instructions, seed 1. 27,363 words were
  made without the constraints. No class of the group has a constraint.
- Executed phase: the four traces hold 734,599 distinct encodings, 2,697 of
  them of this group, and all 2,697 were verified.
- "Undefined on one side only": 0. No round met an undefined word: every
  round ended at its budget.
- The same run with the seeds 2 and 3, without the traces: 5,402,940 and
  5,403,108 instructions verified, no difference.
- Longer runs of the four classes with the most records, seed 4, by the
  name of the class as the group: `BaseSIMDThreeSameVector` 3,000,000,
  `BaseSIMDTwoSameVector` 1,500,000, `BaseSIMDVectorShift` 1,000,008 and
  `BaseSIMDDifferentThreeVector` 900,000 instructions verified, no
  difference.
- The start of a round: FPCR and FPSR as in card C4. Each vector register has
  lanes of one size, 8 to 64 bits, and a lane holds zero, all ones, the ends
  of the signed range, a small signed number or one near the lane size (the
  amount of a shift by a register), an FP value where the rules change, or
  random bits.
- QEMU runs these instructions only with CPACR_EL1.FPEN set. The leader sets
  it with its prelude, as for card C4.

No lifter and no helper needed a change after its first lockstep run. That
the comparison finds a difference was checked with two bugs put in by hand,
each run with 2,000 instructions per class. With `TRN2` reading the lanes of
`TRN1` the run stopped at `TRN2v2i32` (V0 differed). Without FPSR.QC it
stopped at `UQADDv1i32` (FPSR `0x10` against `0x8000010`).

`just ci::check` replays `tests/corpus/c7.txt` without QEMU: one verified
instruction of each of the 1,426 records from the run with the seed 1, with
the vector registers that the instruction names.

### What this card does not do

- The check that FP and AdvSIMD are enabled (CPACR_EL1.FPEN) and its trap
  came with card C6. After the merge of `next`, `lift::needs_fp` names the
  format classes of this card too, so they trap as the scalar FP classes do.
- The speed of AdvSIMD. Every lane operation is a helper call, and a 128-bit
  result that can raise a bit of FPSR is computed twice. The loop of
  `just tcg-a64-mips` has no vector instruction and was not measured again:
  this card changes no line of `exec.rs`.
- Encodings that the LLVM tables do not decode. The stream is made from our
  decode tables, so a word that QEMU runs and LLVM refuses is not in it. The
  decoder check of card C1 covers that side.
- Half-precision lanes (`FullFP16`), `RDM`, `DotProd`, `SHA3`, `SHA512` and
  the other later sets are not in the 3d set.

### Sources read for this card

- S1: the generated tables of this crate (records, fields, fixed bits,
  names). No LLVM source file was opened. The opcode tables of the `plan`
  functions are written from the author's knowledge of the published A64
  encoding and checked against the record names.
- S3: dynarmic at the commit `65a221dd` of the fork
  `github.com/PabloMK7/dynarmic`, 0BSD, checked in its `LICENSE.txt`:
  `src/dynarmic/common/fp/op/FPRecipEstimate.cpp`, `FPRSqrtEstimate.cpp`,
  `FPRecipExponent.cpp`, `FPRecipStepFused.cpp`, `FPRSqrtStepFused.cpp` and
  `src/dynarmic/common/math_util.cpp`, for the two estimates, `FRECPX` and
  the two steps. No code of it is copied. No other file of it was opened: the
  translator files `simd_*.cpp` were listed and not read.
- S5: SoftFloat 3e, as vendored by card C4.
- S6: the behaviour of a running QEMU 11.1.3 through the lockstep harness.
- FIPS 197 and FIPS 180-4, and the published definitions of the integer
  AdvSIMD, AES and SHA instructions, from the author's memory. These are not
  among S1 to S8. The known answers of the standards and the lockstep check
  what was written from them.
- S2, S4, S7 and S8 were not opened. No chapter of the Arm Architecture
  Reference Manual was opened (the operator's answer Q1 allows its prose).
- X1 to X3 hold: no QEMU source, no Arm ASL, XML or pseudocode, no Unicorn.

## Card C8 (2026-11-27)

Scope: translation and the softmmu. New files: `mmu.rs` (the stage-1 walk
with its parameters as data, the permissions, the faults, and the TLB of one
CPU), `vmlab-hv-tcg/src/tlb.rs` (the generic softmmu TLB, R12),
`oracle/translate.rs` (the streams with the MMU on) and `tests/translate.rs`.
`exec.rs` now translates every fetch, load and store, takes the data and
instruction aborts of the guest itself, and runs `SYS`.

### How it is built

- **The walk is a pure function** (`mmu::walk`): the control registers as a
  value (`Controls`), a virtual address, and a function that reads a
  descriptor. The granule (4K, 16K, 64K), the size of each half and the
  output size are numbers, and `geometry` gives the first level and the bits
  of each level from them (A4). The regime is a value (`Regime`, G4): EL1&0
  is the one that exists.
- **The TLB is generic** (`vmlab_hv_tcg::tlb`): direct-mapped, one 4K page
  per entry, tagged with an ASID unless the mapping is global, with the size
  of the guest mapping that an invalidation by address takes whole. It knows
  no architecture, so riscv 3b can use it. A CPU has one for each regime. A
  fault is never kept. A new table base or ASID drops nothing. A write of
  SCTLR_EL1, TCR_EL1 or MAIR_EL1 drops everything. New permission registers of
  SPRR drop the entries whose rights they change, and a `TLBI` of a long range
  drops the range (macos-m1 card #3836). `mmu/pages_tests.rs` runs random
  programs under random mappings, rights, permission registers and `TLBI`s in
  steps, in the loop and in compiled code against a CPU that keeps nothing
  from one round to the next, at EL1 and at EL2. It has a case for each event
  that drops an entry, also one of another CPU.
- **Every access goes through it, also with the MMU off**: the identity
  mapping is an entry like another, of Device memory. The fast path of a
  load or a store is one lookup, a permission bit and the read or write.
- **Aborts are exceptions of the guest.** `Stop::DataAbort` and
  `Stop::Alignment` are gone. `Exception::DataAbort` carries the fault status
  code, the direction, the cache bit and the address for FAR_EL1.
- **Alignment is decided where the guard fails**, because it depends on the
  memory that the address maps to.
- **`LDTR` and `STTR`** are made as EL0. A tagged address translates with
  TCR.TBI, and a branch to a register and `ERET` drop the tag.
- **`SYS`**: `DC ZVA`, the cache operations (which do nothing: the blocks
  follow the memory by their stamps), `AT S1E1R/W` and `S1E0R/W` into
  PAR_EL1, and the TLBI operations of Armv8.0 for the regime, in the forms
  for this CPU and for all of them. Another operation is undefined and is in
  `Cpu::unknown` by name (G3f).
- **Self-modifying code through the code stamps.** A block is kept under its
  virtual PC, its context and the physical address of its code, with the
  code stamp of the memory for its bytes. A store of this CPU into a page of
  translated code, or a write of anything else, starts a new epoch, and a
  block of an older epoch is used again only when its stamp still holds. A
  write into a data page no longer drops the blocks. A write of another CPU
  is seen at the start of `run` and `step` and at every exception and
  exception return.
- **No hardware update of the access flag, and no dirty state.** The CPU is
  Armv8.0, as QEMU's `cortex-a53`: a descriptor with the access flag clear
  faults, and the guest sets the flag.

### Instruction lockstep with the MMU on

A round of the group `mmu` starts from a reset of both sides. The stream
(`oracle/translate.rs`) builds translation tables for the 4K or the 64K
granule in each half, with any size of a half, any output size, TBI, both
sizes of an ASID, EPD and random MAIR, turns the MMU on, and runs about 260
items: loads and stores of every record of card C3 at addresses that the
tables map, do not map or map without the permission (at the start of a
page, at its end where the access crosses into the next, with and without a
tag), calls through a mapped page of `RET`, `AT` with a read of PAR_EL1,
`DC ZVA` and the other cache operations, TLBI, any `SYS` and `SYSL`, a new
descriptor for a mapped address with its TLBI, a new ASID, MAIR or SCTLR_EL1
(with WXN, A, UCI, DZE, and the MMU off and on again), returns to EL0 and to
EL1, and integer instructions between them. The mapped addresses are pages
next to each other and blocks, with any descriptor: valid or not, the access
flag, AP, UXN, PXN, nG, any attribute index, the ignored bits, an output
address in the data, beyond the RAM or beyond the output size, and on the
way to it a missing table, a table beyond the output size or beyond the RAM,
a block where none exists, and APTable, UXNTable and PXNTable.

The follower compares, before every instruction, X0 to X30, SP, PC, CPSR, V0
to V31, FPSR, FPCR and the 72 system registers of card C6, among them
ESR_EL1, FAR_EL1, ELR_EL1, SPSR_EL1 and PAR_EL1, and the memory writes of
each instruction.

`just tcg-a64-lockstep mmu 100000 <seed>` on helios, QEMU 11.1.3
`-cpu cortex-a53`:

| Seed | Instructions verified | Rounds | Halves 4K / 64K | `SYS` verified | Loads and stores | Bytes written and compared | Result |
|---|---|---|---|---|---|---|---|
| 1 | 4,403,165 | 1,155 | 1,169 / 1,141 | 100,008 (4,129 distinct) | 117,604 | 156,024 | no difference, 28 s |
| 2 | 4,457,567 | 1,164 | 1,143 / 1,185 | 100,010 (4,161 distinct) | 117,311 | 153,890 | no difference, 27 s |
| 3 | 4,454,408 | 1,168 | 1,123 / 1,213 | 100,060 (4,148 distinct) | 117,600 | 154,598 | no difference, 28 s |

Exceptions that both sides took in the run of seed 1, with the same
registers after them: data aborts 18,754 translation, 19,054 permission,
9,223 access flag, 16,165 address size, 12,506 alignment, 9,359 external and
7,167 external on a table walk. Instruction aborts 7,737 translation, 3,012
permission, 1,946 access flag, 4,102 address size, 2,251 external and 1,582
external on a table walk. 2,624 trapped system instructions, 13,871 `SVC` and
63,912 undefined instructions (among them the 4,166 `SYSL` and the `SYS`
operations that the CPU does not have). Every level from 0 to 3 is among the
syndromes.

### The walk test for 16K and 64K

`just tcg-a64-lockstep walk 100000 <seed>` runs the same streams for the 16K
and the 64K granule against QEMU's `-cpu max,sve=off,sme=off`. Our side runs
as the model `sysreg::QEMU_MAX_WALK`: 16K, 64K, 48 bits of physical address.
The streams stay inside what an Armv8.0 walk and the walk of that CPU agree
on (`Profile::strict`): sizes of a half from 16 to 39, an output size of at
most 48 bits, no bit of TCR above TBI1, no reserved descriptor bit, no block
where a later extension allows one, the MMU on all the time, no exclusive
access, no `DC ZVA`, and no other `SYS`. The comparison leaves out the
control registers and the bits of PSTATE that an Armv8.0 CPU does not have.

| Seed | Instructions verified | Rounds | Halves 16K / 64K | Loads and stores | Result |
|---|---|---|---|---|---|
| 1 | 4,454,798 | 1,099 | 1,096 / 1,102 | 115,891 | no difference, 22 s |
| 2 | 4,419,636 | 1,092 | 1,101 / 1,083 | 115,029 | no difference, 23 s |

The 3d CPU itself has the 4K granule only (G2). The 16K and 64K walks are
the same code with other numbers, and this test is their proof.

### What the lockstep found on QEMU, and what the core does about it

Each line was a difference of a run, and is now in the code with the reason.

- PAR_EL1 after a translation has bit 9 set (not secure) and bit 11. Device
  memory and the attribute bytes 0x44 and 0x40 read as outer shareable.
- `AT` takes a data abort when its walk meets a descriptor that the memory
  does not hold, with the cache bit and "write" in the syndrome. Every
  other fault of its walk is in PAR_EL1.
- `DC ZVA`: a translation, access flag or permission fault names the address
  that the instruction gave, and an external abort the first byte of the
  block. The syndrome says "write" and has no cache bit.
- A size of a half outside 16 to 39 translates nothing: a translation fault
  of level 0.
- The address bits of TTBR reach below bit 12 for a first table that is
  smaller than 4K.
- TCR.TBID0 and TBID1 (the bits 51 and 52) and TCR.HPD0 and HPD1 (41 and 42)
  belong to later extensions, and QEMU's `cortex-a53` acts on them: a branch
  keeps its tag, and a table descriptor takes no permission away. We follow
  QEMU (P2, U1). A guest for an Armv8.0 CPU leaves them clear.
- Alignment. With the MMU off, or with SCTLR_EL1.A, the fault comes before
  every other one. In Device memory it comes after the faults of the walk
  and before the permission fault, the page of the first byte decides, and
  it asks for the size of the register, also for one of 16 bytes. A load or
  a store of whole vector registers as a structure (`LD1` to `LD4`, `ST1` to
  `ST4`) takes none in Device memory. The forms of one lane and the
  replicating ones do. The alignment fault of an exclusive store says
  "read".
- A pair of general registers is one access: where it crosses into a page
  that faults, that fault comes before the memory of the first page is
  looked at, and no register is written. A pair of vector registers is two
  accesses, and a load has written the first register when the second
  faults.
- `LD1` and `ST1` of whole registers are accesses of 8 bytes, and a load has
  written what it loaded when a later access faults. The upper half of a
  register of 8 bytes is cleared after the last access.
- QEMU keeps a translated block under its physical address and runs it at
  every virtual address that maps there, and the plugin then names the
  address of the first one. The streams run code at one address only.
  `tests/translate.rs` has the two cases with code at two addresses.

### What the lockstep does not compare

- **What a TLB keeps** (DESIGN.md U3). After a write to a descriptor or to a
  control register a stream runs a TLBI that names every ASID. QEMU drops
  its whole TLB at a write of TTBR, and our TLB keeps the entries of another
  ASID. Whether a TLBI with an ASID leaves the entries of another ASID is in
  the unit tests (`tests/translate.rs`, `mmu.rs`, `tlb.rs`).
- **The registers of a load of several vector registers that faulted**: 4,
  5 and 11 such loads in the three runs, and 11 in each walk run. QEMU
  writes them element by element, and our side register by register (`LD1`,
  the forms of one lane and the replicating ones) or not at all (`LD2` to
  `LD4`). The architecture leaves those registers open. Our registers take
  QEMU's there, and the round goes on.
- **A store of several parts that faulted after another count of parts**: 0
  in every run.
- **A round that reaches QEMU's flash or devices** (3 rounds of seed 1): our
  memory is the RAM.
- **The stack pointer alignment check** (SCTLR_EL1.SA and SA0) is not built.
  The streams clear both bits and use no stack pointer as a base.
- **Big-endian data** (SCTLR_EL1.EE and E0E): the 3d CPU is little-endian
  only (G2).
- **More than one CPU** (U5): a TLBI for all CPUs acts on this one. A machine
  with more CPUs hands it on (card C9).

### The other groups still agree

With the softmmu under every access, on the last commit of this card:
`loadstore 20000 1` verified 1,045,883 instructions (395,881 of them wrote
4,035,686 bytes, every byte compared), `system 100000 1` 14,143,805, `c1 20000
1` 288,490, `c2 5000 1` 95,746, `fp 5000 1` 80,184, `c7 3000 1` 162,456 and
`all 3000 3` 101,049, each with no difference.

### Without QEMU

`just ci::check` replays `tests/corpus/c8.txt`: 244 verified instructions of
the run of seed 1, two for each outcome (no exception, or the class and the
low byte of ESR_EL1) of a load or a store, of a system operation and of the
other instructions. An entry names its memory by physical address (`p=`):
the word of the instruction, the descriptors of its walks and its data. A
replay puts them into an empty memory, runs the instruction with the MMU
on, and compares the registers, ESR_EL1, FAR_EL1, ELR_EL1, SPSR_EL1,
PAR_EL1 and the bytes written.

The unit tests: the shape of a walk for each granule, a page and a block of
each granule in both halves, each fault with its level, the permissions with
the table bits and WXN, the controls (ASID, tags, output size), PAR_EL1, the
TLB (`mmu.rs`, 10 tests, and `tlb.rs`, 3 tests). 14 programs with the MMU on
(`tests/translate.rs`): each fault of an access with ESR_EL1 and FAR_EL1, an
access that crosses pages, `LDTR` and `STTR`, alignment, execution, tagged
addresses, `DC ZVA`, `AT`, every TLBI with and without the ASID of the
entry, the cache operations, code written through a second address, an
address that is mapped to other code, and a guest that takes an abort,
repairs the descriptor and returns to the access. A test of
`oracle/translate.rs` runs 24 streams on our interpreter alone, through
every kind of fault.

### Speed

`taskset -c 16-19 just bench-run interpreter aarch64 1 3` on helios, the flat
images of card C5, which run with the MMU off:

| | CoreMark mix, MIPS | Scalar loop, MIPS |
|---|---|---|
| Card C5, commit `0053c015` | 160.76, 167.16, 167.73 (**167.16**) | 168.16, 165.74, 168.81 (**168.16**) |
| This card | 142.84, 138.69, 137.21 (**138.69**) | 142.32, 141.59, 142.43 (**142.32**) |

The softmmu costs 17 % on the mix and 15 % on the loop. The loop has no load
and no store: its cost is the lookup of the code page and the check of the
block (physical address and epoch) before every block. Both stay above the
gate of the design (M6: 100 MIPS). The two lines are not in the bench
history. What is left for speed: the code page of the last block could be
kept beside the TLB, and a pair of general registers is one access of 16
bytes on the path of the wide accesses, not two inlined ones.

### What this card does not do

- EL2 and stage 2: the regime is a value, and only EL1&0 exists (G4).
- 52-bit addresses, the contiguous bit as a hint, and the hardware update
  of the access flag (Armv8.1): not in Armv8.0.
- The `Memory` trait still has no host pointer: a TLB entry holds a physical
  page, and an access is one call of the memory.
- A machine with more CPUs must hand a TLBI for all CPUs to the others, and
  a `DC ZVA` of another CPU into our code is seen at our next exception.

### Sources read for this card

- S1: the generated tables of this crate, for the `SYS` records and the
  names and encodings of the `DC`, `IC`, `AT` and `TLBI` operations.
- S6: the behaviour of a running QEMU 11.1.3 through the lockstep, as
  `cortex-a53` and as `max`. Every rule of "What the lockstep found" was a
  difference of a run first.
- The layout of a translation table descriptor, of TCR_EL1, TTBR, MAIR_EL1,
  PAR_EL1 and of the data and instruction abort syndromes, and the rules of
  AP, UXN, PXN, WXN and the table bits, are written from the author's
  knowledge of the published architecture. They are not among S1 to S8, and
  the lockstep checks what was written from them.
- S2, S3, S4, S5, S7 and S8 were not opened. No chapter of the Arm
  Architecture Reference Manual was opened (the operator's answer Q1 allows
  its prose).
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn. Some guesses about the order of two faults came from the
  author's general knowledge of how an emulator of this kind is built. A
  guess stayed in the code only where a run of the lockstep confirmed it,
  and the runs refuted several.

## Card C10 (2026-11-27)

Card C10 is the `virt` machine: `vmlab-hv-vmm/src/virt.rs` with the device
tree (`virt/tree.rs`, `virt/fdt.rs`) and PSCI (`virt/psci.rs`), the flash
bank of `vmlab-hv-devices/src/pflash/cfi.rs`, fw_cfg over MMIO in
`vmlab-hv-firmware`, and the boot lockstep (DESIGN.md O4):
`src/oracle/boot.rs` here and `vmlab-hv-vmm/examples/a64_boot_lockstep.rs`.
A machine with `arch: aarch64`, `accel: tcg`, `machine: virt` needs no KVM:
`VmShared` holds no KVM VM for it.

### AAVMF to its UEFI shell (S1)

`cargo test --release -p vmlab-hv --bin vmlab-hv virt_acceptance` starts the
`vmlab-hv` binary on a machine description, as vmlab does, and reads the
serial log. On helios, with AAVMF 2026.08+ds-2 of `guest/fetch-firmware.sh
aarch64`, unchanged:

| vCPUs | Seconds to `Shell>` | Guest resets | Bytes on the serial log |
|---|---|---|---|
| 1 | 17.0 | 0 | 3,247 |
| 2 | 16.4 | 0 | 3,247 |

This AAVMF starts no shell by itself. Without a disk it prints `BdsDxe: No
bootable option or device was found.` and waits for a key, on QEMU 11.1.3
too. The key opens its boot menu, whose second entry is `EFI Internal
Shell`. The test sends four keys through a socket on the PL011 (a `com1`
port of the machine description).

### Boot lockstep against QEMU (O4)

`just tcg-a64-boot-lockstep` runs QEMU 11.1.3 as `-machine
virt,dtb-randomness=off -cpu cortex-a53 -smp 1 -m 1024 -icount
shift=0,sleep=off -rtc base=2020-01-01T00:00:00,clock=vm -nodefaults` with
the two flash banks and the plugin, and our machine beside it as the same
CPU (`QEMU_CORTEX_A53`). Before every instruction it compares X0 to X30,
SP, PC, PSTATE, V0 to V31, FPSR, FPCR and 20 system registers (those of an
exception, of the translation and of the timers, and both stack pointers),
and after it the memory writes that the leader reports. The leader gets the
same four keys on its serial port.

The run of this card on helios, from the reset to `Shell>` on our serial
log (`just tcg-a64-boot-lockstep`, 2,401 s, 0.59 million instructions a
second):

| | |
|---|---|
| Instructions compared | 1,404,633,088 |
| CPU differences | 0 |
| Interrupts taken where the leader took them | 873, each pending in our GIC |
| Host calls (PSCI) | 2, the same answers |
| Counter reads taken from the leader | 91,007,818 |
| Timer and interrupt status reads that differed | 0 |
| ID registers that differed | none |
| Device reads taken from the leader | 9,265 |
| Device reads where our device answered differently | 411, all of the PL011 flag register |
| Guest resets | 0 |

The 411 reads are `UARTFR` at `0x09000018`: the leader has a key in its
receive FIFO (`0x80`) and our PL011, which gets no key, has none (`0x90`).
The shell takes the last key after one second of the leader's instruction
clock, which is a thousand million instructions: most of the run is that
wait, and most of the counter reads are its loop.

What the leader leads, as the design says: the moment of an interrupt, the
value of a device read, the counter and what follows from it, and the answer
to a host call, which is compared. The follower also takes the device tree
(`dumpdtb`) and the fw_cfg files of the leader (read from a second QEMU over
qtest), because the firmware gets both without a device read: the tree is in
RAM, and the files come through DMA.

### What the lockstep found

- **The flags at reset.** QEMU's CPU starts with Z set (PSTATE `0x400003c5`
  in the first record of the plugin; the gdbstub of the design measurement
  showed `0x3c5`). With NZCV at 0 the standalone boot of AAVMF ended in
  `Synchronous Exception at 0x46AF2284`. The `virt` machine now starts each
  CPU with Z set.
- **`SMCCC_VERSION`.** The leader answers `0x80000000` with NOT_SUPPORTED.
  DESIGN.md G4 lists the SMCCC version among what the machine serves. PSCI
  of `virt` now answers as the leader does.
- **The host bridge.** QEMU has a function at 00:00.0 (1b36:0008, class
  06 00) that our PCI root did not have: 152 ECAM reads differed. It is
  added, with the writable bits that qtest shows.
- **The DSDT names the PCI functions of the machine.** The generated tables
  of card C11 start from the capture of a machine with five PCI functions.
  For a leader without them the DSDT is 68 bytes shorter (5,320 against
  5,388), and the firmware read different bytes at instruction 327,549,115.
  The follower now gets the files of its leader. The product still presents
  the DSDT of the capture, whatever functions the machine has: that is a
  finding for card C11, not changed here.

The second matrix, at commit `f7346539` (the head of this card), measures
the speed of each boot. The same `bench/run.py` command in two lanes of
four cores (16-19 and 20-23); every 20 s the sampler turns on the debug log
of `vmlab_hv_vmm::vcpu::emulated` for 1 s and reads the instruction count of
each vCPU from its exception lines. MIPS is the sum over the vCPUs of the
last count, divided by the time from the process start to that sample, so
idle time is inside it, and a boot in emergency mode idles after it fails.
Other cards ran one or two emulated aarch64 VMs on other cores of helios
during the first runs (load average 11 to 15); Debian ran again at load 5.

| Template | vCPUs | Result | MIPS | Instructions, over |
|---|---|---|---|---|
| alpine-3.23 | 1 | agent ready in 296 s | 50.3 | 14.86e9, 295 s |
| alpine-3.23 | 2 | agent ready in 298 s | 51.1 | 15.08e9, 295 s |
| debian-13 | 1 | emergency mode under load; agent ready in 274 s at load 5 | 25.8; 64.2 | 18.23e9, 708 s; 18.94e9, 295 s |
| debian-13 | 2 | emergency mode under load; agent ready in 204 s at load 5 | 27.2; 89.1 | 19.45e9, 715 s; 18.79e9, 211 s |
| fedora-44 | 1 | emergency mode | 43.8 | 31.33e9, 715 s |
| fedora-44 | 2 | emergency mode | 52.2 | 37.35e9, 716 s |
| ubuntu-24.04 | 1 | emergency mode; the agent answered from it at 522 s | 44.6 | 24.42e9, 547 s |
| ubuntu-24.04 | 2 | agent ready in 341 s | 68.5 | 24.50e9, 358 s |

An agent that answers from emergency mode does not count as a pass of S1.
Debian's two results show how near its timeouts it runs: the load of other
VMs on the host is enough to push it over them.

### kvm-unit-tests

`just tcg-a64-kvm-unit-tests` builds kvm-unit-tests (commit `32f8ad45`, with
clang and lld under the names of the GNU cross tools) and runs each selected
test of `arm/unittests.cfg` on QEMU 11.1.3 (`-cpu cortex-a53`, TCG) and on
`vmlab-hv`, booted as a kernel with our own device tree, and compares the
result lines:

| Test | vCPUs | Result |
|---|---|---|
| selftest-setup | 2 | the same: 2 pass |
| selftest-vectors-kernel | 1 | the same: 3 pass |
| selftest-vectors-user | 1 | the same: 2 pass |
| selftest-smp | 4 | the same: 1 pass |
| gicv2-ipi | 4 | the same: 3 pass |
| gicv2-mmio | 4 | 17 pass on vmlab-hv; on QEMU 15 pass and 2 fail |
| gicv2-mmio-up | 1 | the same: 15 pass, 2 fail |
| gicv2-mmio-3p | 4 | 17 pass on vmlab-hv; on QEMU 15 pass and 2 fail |
| gicv2-active | 4 | the same: 1 pass |
| psci (with `cpu-on`) | 4 | the same: 5 pass |
| timer | 1 | the same: 18 pass |

The two subtests that fail on QEMU with four CPUs and pass here are
`ITARGETSR: bits for non-existent CPUs masked` and `ITARGETSR: byte writes
successful`. No subtest passes on QEMU and fails on vmlab-hv.

### Without QEMU

`just ci::check` runs, without KVM and without host assets: the `virt`
machine on guests of a few words (`vmlab-hv-vmm/src/virt/tests.rs`: a kernel
boot with the device tree in X0, PSCI `CPU_ON` and `CPU_OFF` on two CPUs, a
reset in place and with `exit_on_reset`, a firmware that runs from flash and
reads fw_cfg, the tree and its variables), the same through the binary and
its control socket (`vmlab-hv/src/virt_acceptance.rs`), the device tree, the
FDT writer, PSCI as a decision, the flash bank, and the records and the
adoption rules of the boot lockstep.

### What this card does not do

- Snapshots, the debug port and CPU state in a snapshot: card C14. The
  control server of an emulated machine offers neither capability.
- A display, a TPM, USB, shares and vhost NICs on `virt`: `validate` names
  each as not a part of the machine yet.
- The keys of the lockstep are sent to the leader alone. Our PL011 reads
  what the leader's did, so its own receive path is proven by the S1 test
  and not by the lockstep.
- The follower keeps the last 4,096 instructions before a difference, not
  the 100,000 records of DESIGN.md M4.
- The lockstep runs at 0.6 million instructions a second, not the 1.5
  million of the design estimate.

### Sources read for this card

- S6: QEMU 11.1.3 as a running program: the plugin stream, `dumpdtb`, and
  qtest for fw_cfg, the function 00:00.0 and an empty virtio-mmio
  transport.
- S7: the Devicetree Specification and the Linux binding documents of the
  nodes of `tree.rs`; the PSCI specification (DEN 0022) and the SMC Calling
  Convention (DEN 0028); QEMU's `docs/specs/fw_cfg.rst`; the CFI
  specification and the Intel command set for the flash bank; VIRTIO 1.2
  for the empty transport; the arm64 boot protocol of the Linux kernel.
- The generated tables of this crate (S1) for the encodings of `MRS`, `HVC`
  and `SMC` in the adoption rules.
- S2, S3, S4, S5 and S8 were not opened. No chapter of the Arm Architecture
  Reference Manual was opened.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn. kvm-unit-tests (GPL-2.0) was built and run, and its sources
  were not read to write this code. Its `unittests.cfg` is parsed by the
  script that runs it.

## Card S3 (2026-11-27)

Guest RAM straight from the TLB entry, and stores without stamps on pages
that hold no translated code (the five model views of card #1145, F2 and F3
of each).

### What changed

- **The TLB entry keeps the host address of its page** (`tlb::Entry::host`)
  and the address of the page's watch word (`Entry::watch`), from
  `Memory::host_page` when the entry is filled. A load whose page the TLB
  holds that way is a probe, an add and one host access; a store is the same
  plus two relaxed loads of the watch word. Neither calls the memory. The
  CPU drops its entries when the memory names another mapping
  (`Memory::host_mapping`, checked at every `run` and `step`). `FlatMemory`
  and `GuestBus` hand out host pages; every other memory keeps the call.
- **The TLB has 2,048 entries and a folded index** (the page number XOR the
  page number shifted by the index width), so pages 4 MiB apart no longer
  take one place. An invalidation by address looks at one place when no
  entry of a mapping larger than a page covers the address. It looks at
  every entry when one does, and while more than 64 such mappings are kept.
- **A store into a page without translated code moves no stamp.** The
  page's watch word is odd while a CPU holds code it translated there.
  `GuestBus` stores straight when it is even: no stamp, no `SeqCst`
  operation, no lock. The argument for the race between a translator and a
  straight store is the module comment of `vmlab-hv-vmm/src/vcpu/guest_bus.rs`:
  the translator makes the word odd under a mutex and then runs
  `membarrier(MEMBARRIER_CMD_PRIVATE_EXPEDITED)`, takes the stamp before it
  reads the code (the old code read first and stamped after, which let a
  write between the two go unseen), and checks the word after. A stamped
  write makes the word even before it moves the stamps. A device write is
  always stamped. A host without the barrier or without `cmpxchg16b` runs
  more than one CPU with every write stamped, as before.
- **The exclusive store is one host compare and exchange** against the value
  of its load (`Memory::compare_and_store`), under the transaction lock and
  after the generation check. A store of another CPU that changed the value
  fails it; one that wrote the same value back is taken as one before the
  load, which is what QEMU does. The 16-byte form is `lock cmpxchg16b`.
- **The code-page filter bits are cleared again**: each bit has a count of
  the pages of `code_set` that have it, and the bit goes when the count
  reaches zero.
- A memory that counts the stamps of its own writes (`own_generation`)
  tells `settle` how far they moved the generation, so a straight store does
  not start a new epoch.

### Speed

On helios, pinned to cores 28-31, 3 repeats each, with `bench/run.py`
(`just bench-run interpreter aarch64 1 3` for the flat images, and
`--backend vmlab-hv --arch aarch64 --guest debian-13 --suite boot` at 1 and 2
vCPUs for the boot MIPS row). Before is `next` at `8f98e8f4`, which holds
the lazy flags of card S1 and its boot MIPS row. After is `57ad9140`, a
merge of that `next` and this branch on helios: the branch merges into it
without a conflict. The two ran one after the other, before first, while
other cards booted VMs on other cores. The rows are in
`hv/bench/history/aarch64.jsonl` with a `note`.

| | Before (median) | After (median) | Change |
|---|---|---|---|
| CoreMark mix, MIPS | 132.85, 138.38, 141.39 (**138.38**) | 151.74, 150.99, 150.47 (**150.99**) | +9 % |
| Scalar loop, MIPS | 154.54, 148.81, 157.83 (**154.54**) | 158.70, 158.97, 155.81 (**158.70**) | +3 % |
| Debian boot, 1 vCPU, MIPS | 82.55, 84.74, 81.33 (**82.55**) | 91.26, 96.64, 96.86 (**96.64**) | +17 % |
| Debian to agent ready, 1 vCPU, s | 220.46, 212.27, 220.67 (**220.46**) | 196.47, 184.97, 184.38 (**184.97**) | -16 % |
| Debian boot, 2 vCPUs, MIPS | 104.65, 101.45, 107.58 (**104.65**) | 127.41, 124.60, 110.32 (**124.60**) | +19 % |
| Debian to agent ready, 2 vCPUs, s | 173.53, 180.35, 169.32 (**173.53**) | 142.14, 145.14, 167.13 (**145.14**) | -16 % |

The scalar loop has no load and no store, so its change is within the
noise. The five views estimated 25 to 40 % at 1 vCPU and 50 to 70 % at 2
for the whole of their W1; what is left of the gap at 2 vCPUs is the block
loop and the operations, which card S0 profiled.

### Equal behaviour

- O3 lockstep on `ef5a139c` (the code of this card): `just tcg-a64-lockstep
  loadstore` verified 5,227,768 instructions in 2,980,769 rounds, `mmu`
  4,403,165 in 1,155 rounds and `walk` 4,454,798 in 1,099 rounds (seed 1,
  100,000 per class), no difference in any. Those groups run on
  `FlatMemory`, which hands out host pages, so they run the new paths.
- kvm-unit-tests (`just tcg-a64-kvm-unit-tests`) on `57ad9140`: 11 tests,
  9 with the same results as QEMU 11.1.3, 2 (`gicv2-mmio`, `gicv2-mmio-3p`)
  pass the two `ITARGETSR` subtests that fail on QEMU, as in card C13, and
  none differs otherwise.

### Tests

- `vmlab-hv-vmm/src/vcpu/emulated_tests.rs`: a store moves the stamps only
  where a CPU holds code, a translator sees a write that raced it
  (`watch_holds`), a device write is always stamped; the exclusive store is
  a compare and exchange at 1, 2, 4, 8 and 16 bytes; and two CPUs on two
  threads, 200,000 rounds each, take a spinlock with `LDAXR`/`STXR`, count
  under it with plain loads and stores, give it back with a straight `STLR`,
  count a second word with `LDXR`/`STXR` alone and store beside both in the
  same page: both counts end at 400,000.
- `vmlab-hv-tcg/src/tlb.rs`: the folded index, an invalidation by address
  with and without a larger mapping, and past 64 of them.
- `exec.rs`: a new memory under the CPU drops the host pages of the old one.

### What this card does not do

- The JIT of phase 3e can take the entry as it is (host address and watch
  word); no code of it is here.
- An invalidation by ASID still looks at every entry.
- Code on pages that a CPU also writes as data (mixed pages) is stamped and
  translated again as before: each stamped write makes the watch even, and
  the next translation makes it odd, with a barrier at 2 or more CPUs.

### Sources read for this card

- The state of this crate, of `vmlab-hv-tcg` and of
  `vmlab-hv-vmm/src/vcpu/guest_bus.rs`; the Linux man page of `membarrier`
  for its two commands, and the x86 `cmpxchg16b` instruction from general
  knowledge of the instruction set.
- S1 to S8 for semantics: none opened. No chapter of the Arm Architecture
  Reference Manual was opened.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn.

## Card C14 (2026-11-27)

Snapshots, reset and the debug port of an emulated machine (DESIGN.md F6,
D13).

### How it is built

- `Cpu::replace_state` puts a new state into the core from outside the
  guest and drops what the core derived from the old one: the TLB, the
  translated blocks, the code pages and the exclusive reservation. The TLB
  is tagged by ASID and keeps its entries over a new table base, so a
  restore that brings other tables under the same `TTBR` would otherwise run
  on stale translations. A reset, PSCI `CPU_ON`, a snapshot restore and a
  register write of the debug port all go through it.
- `virt/snapshot.rs` (vmlab-hv-vmm) writes the sections of the machine: each
  CPU (its slots, PSTATE, every system register row by name and both generic
  timers, under the name of the CPU model), which CPUs are on, the system
  counter, the GICv2, the PL011, the PL031, the GED, fw_cfg, the flash bank
  of the variables (its blocks that are not erased) and the host bridge. RAM,
  the virtio functions and the BARs go through the common path of
  `snapshot.rs`, which skips the KVM state and the memory slots on an
  emulated machine. A restore sets the counter first, then the devices, then
  the CPUs.
- The debug port of an emulated machine (`debug/emulated.rs`): pause,
  continue, detach, the registers (`aarch64_registers` in the reply),
  `set_registers` by name, a step that runs one instruction on the thread of
  the request while the machine stays paused, and memory by physical or
  virtual address through the CPU's own walk.
- A boot without firmware unpacks an EFI zboot kernel (gzip), which the
  aarch64 guest asset ships.

### Tests

- S1 (`vmlab-hv`, `virt_acceptance.rs`):
  `snapshots_of_an_emulated_aarch64_machine_online_and_offline` takes an
  online snapshot of a counting guest over the control socket, loads it in
  the same process and in a new one on the same disk (the count and X1 come
  back, and the guest counts on), and refuses the load of an offline
  snapshot of the disk with `snapshot_incompatible`.
- vmlab-hv-vmm: the CPU, GIC, timer and RAM come back equal to the save
  (`a_snapshot_of_an_emulated_machine_brings_its_cpu_gic_timer_and_ram_back`),
  refusals change nothing, the debug port reads, steps and writes a CPU, a
  zboot kernel boots, and the CPU state refuses another model or layout.
- vmlab-hv-tcg-aarch64: a replaced state runs on caches that are built
  again. vmlab-hv-devices: the flash bank's restore brings the array and the
  file back.
- `vmlab-hv-tests/tests/s1_aarch64.rs` boots the aarch64 guest asset to
  agent ready, loads an online snapshot and resets the guest in place, with
  the agent answering after each. It skips without the asset.

### What this card does not do

- The agent proof did not run to its end on helios (2026-11-27): Linux
  6.12 of the guest asset boots on the emulator, then reports a soft lockup
  in the timer softirq and reaches no user process in 540 s. Booting the
  guests is card C13.
- Breakpoints and `write_registers` (x86 registers) are refused on an
  emulated vCPU. A step of a vCPU that PSCI has not turned on is refused.
- The exclusive reservation is not saved: a restore ends it, which an
  exception return also does.

### Sources read for this card

- The state of this crate. For the EFI zboot header: the first bytes of
  the guest asset's kernel (`od`) and what `file` says of it (`MZ`, `zimg`,
  the payload offset and size, `gzip`). No kernel source was read.
- S1 to S8 for semantics: none opened. No chapter of the Arm Architecture
  Reference Manual was opened.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn.

## Card C13 (2026-11-27)

The four templates to agent ready (DESIGN.md P4, M6). The card lands what
it found and fixed. Five of the eight boots reach agent ready inside 600 s
on a quiet host, Debian among them, and the boot lockstep (O4) of Debian did
not run. What stops the rest is the speed of the interpreter, not an
instruction or a device that a boot misses. The boots that fail on speed and
the O4 lockstep of Debian move to card C13b (decision of the overseer,
2026-11-27): guest time stays real time and no guest timeout is lengthened.

### What the boots missed, and what changed

- The virtio functions of `virt` are transitional (`1af4:1001` and so on),
  as QEMU presents them: AAVMF bound no driver to a modern-only function.
  An I/O BAR at port 0 decodes on `virt`, where AAVMF places the first one.
- An Inner Shareable TLBI reaches every CPU of the machine (`shootdown.rs`).
- The vmlab-hv binary ran every emulated vCPU in slices of 64 instructions,
  because the flight recorder makes `log_enabled!(Trace)` always true. The
  slices follow the stderr filter now. With long slices two faults showed:
  the core read its interrupt lines once a slice, so AAVMF took an
  acknowledged interrupt again and again until its stack overflowed, and a
  timer that came due inside a slice was raised at its end, which failed the
  busy-loop subtests of kvm-unit-tests `timer`. A machine CPU reads its lines
  before every block, and leaves its loop within 64 blocks of its timer's
  deadline.
- The boots spent their time in three places (stack samples of the vCPU
  thread of a Debian boot, `eu-stack` through a `PR_SET_PTRACER` wrapper):
  - about 40 % in the RAM path of `GuestBus`: vm-memory's slice lookup for
    each load and store. RAM is read and written through its mapping now,
    with one host access for an aligned access of 2, 4 or 8 bytes, and the
    bitmap of the region still told of each write;
  - about 15 % in SipHash, in the interning of the graph of a translation:
    the tables of a translation hash with a multiply-and-rotate hasher;
  - translations of code translated before: between 120 s and 240 s of a
    Debian boot, 4.8 million translations, 3.6 million of them at a PC whose
    block the cache had dropped (it emptied its store when full), and 1.1
    million of the same code at another virtual address (a library in two
    programs). The store keeps two generations bounded by bytes, a block
    computes its PC-relative values from the PC at its entry, and the cache
    is indexed by the physical address of the code. To the same point of the
    boot the translation time fell from 44.8 s to 7 s.
- The loop reads the words of a block without bounds checks, which every
  operation passes once when its block is made (`block::op_in_frame`).

### The boots (S1)

`bench/run.py --backend vmlab-hv --arch aarch64 --suite boot` on helios,
the templates of `~/.local/share/vmlab/templates/aarch64`, AAVMF of
`guest/fetch-firmware.sh`, 2 GiB, pinned to four cores, under the memory cap
(`systemd-run --scope -p MemoryMax=24G`). One run each at commit `29189e7f`
(the code of this card less its tests and lints), Debian at 1 vCPU three
times.

| Template | 1 vCPU | 2 vCPUs |
|---|---|---|
| alpine-3.23 | agent ready in 358 s | agent ready in 356 s |
| debian-13 | agent ready in 278 s, 285 s and 302 s; one run of an earlier commit of this card in emergency mode | agent ready in 247 s |
| fedora-44 | emergency mode | emergency mode |
| ubuntu-24.04 | emergency mode | agent ready in 317 s |

Each boot that fails falls into systemd's emergency mode: a device unit
(`/boot/efi`, `/dev/ttyAMA0`, the root of the Fedora initrd) does not appear
inside its 90 s job timeout, because udev's coldplug runs too slowly while
the rest of early userspace runs beside it. The guests run nothing that the
CPU does not have: the unknown-is-loud log names nothing, and no boot ends in
an unimplemented instruction.

The speed it takes: Fedora executes 30.7e9 instructions to agent ready on
QEMU (M2). The interpreter runs a boot at about 45 to 60 million
instructions a second, so Fedora needs more than 500 s with no idle time,
and its device timeouts come first. Dynamic counts on the Debian boot: about
23 operations a block and 4.2 a guest instruction, 11 register copies a
block; `Add` is 27 % of the operations, `Slice` 13 %, `And` 10 %, `IsZero`
9 %, `Xor` 6 %, most of it the NZCV of the flag-setting instructions, which
every block that ends in a compare writes out. Lazy flags, block chaining or
the JIT of 3e are what is left for a gain of the size that Fedora needs.

### kvm-unit-tests

`just tcg-a64-kvm-unit-tests` at commit `3353f252`: 11 tests, 9 give the
same result lines as QEMU and 2 (`gicv2-mmio` and `gicv2-mmio-3p`, 4 vCPUs)
pass the two `ITARGETSR` subtests that fail on QEMU, as in card C10. The 4
vCPU tests `selftest-smp`, `gicv2-ipi`, `gicv2-active` and `psci` give the
same results. `timer` gives the same results after the deadline exit above.

### Tests

- vmlab-hv-tcg-aarch64: `one_translation_serves_code_at_two_addresses`
  (`tests/translate.rs`) maps one page of code at two addresses, calls an
  `ADR` at each and counts one translation fewer than for a copy;
  `a_machine_cpu_leaves_its_loop_when_its_timer_is_due` (`exec.rs`).
- vmlab-hv-tcg-ir: the hasher spreads near keys over the buckets.

### What this card does not do

- Fedora at 1 and 2 vCPUs and Ubuntu at 1 vCPU do not reach agent ready,
  and Debian at 1 and 2 vCPUs is near its device timeouts: the speed above.
  These move to card C13b.
- O4 for Debian did not run: at the 0.59 million instructions a second of
  card C10 the 18e9 instructions of the boot take about 8.5 hours. It moves
  to card C13b.
- The S1 test of the aarch64 guest asset (`s1_aarch64.rs`, card C14) did
  not run: helios has no aarch64 guest asset.

### Sources read for this card

- The state of this crate and of vmlab-hv-vmm, and vm-memory's
  `GuestRegionMmap` interface (`as_ptr`, the bitmap) for the RAM path.
- The multiply-and-rotate hash from its description (the hasher of Firefox
  and rustc); no code of it was read or copied.
- The serial logs of the guests, and kvm-unit-tests as a running program.
- S1 to S8 for semantics: none opened. No chapter of the Arm Architecture
  Reference Manual was opened.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn.

## S0: Debian boot profile (#1146)

S1 lazy flags landed in `ab1dc54d` via PR #1031 and is included in this
branch. The S0 function samples, block counts and ceilings below describe
the **pre-S1 interpreter**. The S0 measurement binary was `2251fc8b`.

The `boot_mips` row belongs to the aarch64 Debian 13 `vmlab-hv` boot
suite. A run starts a fresh overlay, waits for the guest agent handshake,
then issues `quit`. The VM emits the instruction count of every vCPU
after joining its workers. The bench divides their sum by the monotonic
wall time at the handshake. A small amount of guest execution can occur
between the handshake and the quit request. A failed handshake or absent
counter supplies no MIPS sample.

```sh
python3 hv/bench/run.py --backend vmlab-hv --arch aarch64 --guest debian-13 \
  --suite boot --vcpus 2 --repeats 3 --cpus 24-27 --hv-bin /path/to/vmlab-hv
```

### Repeat measurements

[Aarch64 history](../../bench/history/aarch64.jsonl) keeps the pre-S1 S0
rows before the S1 comparison. Use the **87.92 MIPS** one-vCPU row
(`ca5825bb`) as the post-S1 baseline. S1 measured **76.68 to 87.92 MIPS**
(+14.7%) at one vCPU, using pin 16–19 and the debug-port count
(`54317232` before S1). There is no post-S1 two-vCPU row. Measure that
configuration on the relevant base commit before comparing future changes.

S0's 62.87 MIPS and S1's 76.68 MIPS before row both predate lazy flags.
They used different pins (16–17 and 16–19 respectively), and S0 measured
under higher host load. S0's successful one-vCPU repeats started at
one-minute load averages of 12.50–13.24, while the S1 before batch
started at 10.19 and ended at 4.39. S0 counted at VM exit just after
the handshake, while S1 read the paused vCPUs through the debug port.
These differences confound the comparison, and the samples cannot
isolate how much each contributed.

At two vCPUs on the pre-S1 S0 build, the median was
80.12 MIPS with block counting disabled and 74.89 MIPS with it enabled,
with three boots per setting. One instrumented run took 350.74 s
compared with 224.99 s for another, so the median difference does not
isolate counter overhead.

At one vCPU, three complete baseline boots pinned to CPUs 16–17 took
285.53–296.45 s, with a median of 62.87 MIPS. One complete instrumented
boot on that pin took 308.34 s (60.19 MIPS) and supplied the block counts.
Other one-vCPU attempts hit the shared VM limit before launch or entered
systemd emergency mode on the device timeout. Only complete boots enter
the history. Guest time ran in real time with the standard timeouts.

Flat CoreMark checked the same 245,425,680 instructions and guest
checksums in each repeat. Three interleaved pairs pinned to CPUs 0–1
gave median 111.12 MIPS on the initial boot-row build (`591d6274`) and
120.07 MIPS on the build with the block counter code (`2251fc8b`).
The initial build's 14.38 MIPS spread is larger than the median
difference. Both builds used release optimization with line tables.
Cargo updated the local lockfile to include the existing `flate2`
dependency of `vmlab-hv-vmm` during the builds.

### Function samples

The one-vCPU column reuses the two windows of the
[JIT design's W1 profile](../../docs/plans/phase-3e-aarch64-jit/DESIGN.md#w1-the-profile-measured)
weighted by their sample counts. Those windows cover the busy part of a
boot that did not reach agent ready. The two-vCPU run used Debian
`13.20261001.0`, 2 GiB of RAM, two vCPUs pinned to logical CPUs 24–27 on
helios, and the release binary of `2251fc8b` with line tables. It reached
agent ready in 241.13 s at 77.17 MIPS (13.35 billion and 5.26 billion
instructions on vCPU 0 and 1 respectively).

The two-vCPU run used `bench/ipsample.c` with raw instruction pointer
output and a `vcpu-*` thread filter. It requested user-space samples at
1 kHz through `perf_event_open`, starting when the control socket
appeared. `addr2line -f -i -C` resolved ELF offsets. The classifier used
function names and inline callers where they identify a subsystem.
Each sample is counted once. This measures on-CPU vCPU work. Idle time,
kernel execution and time descheduled on the host are outside the profile.

| Work | 1 vCPU, W1 (166,057 samples) | 2 vCPUs (342,753 samples) |
|---|---:|---:|
| Operation execution and dispatch, `step_unchecked`, `Compiled::run` | 38.33% | 32.25% |
| Block loop, IRQ/FIQ, shootdown mail and PC translation, `run_inner`, `code_address` | 20.31% including cache | 15.58% |
| Cache probe and code stamps, `usable`, `code_stamp` | included above | 7.35% |
| State copies at block entry and exit, `Place::write` and `Place::read` | 3.57% | 9.73% |
| RAM load path, `Side::load`, `GuestBus::read`, `copy_in` | 26.44% for RAM and other VMM frames combined | 5.37% |
| RAM store path, `GuestBus::write`, ROM check, `copy_out_to` | included above | 3.67% |
| Dirty callback and generation atomics, `WriteDiscard::mark_dirty`, `Stamps::wrote` | included above | 12.77% |
| Global RAM transaction lock in store and exclusive accesses | one-vCPU branch bypasses lock | 3.44% |
| TLB and page walks, `Tlb::lookup`, `Mmu::walk` | 6.04% including load/store dispatch | 1.92% |
| Wide and exclusive access dispatch, `Compiled::access` | 0.28% for all effect dispatch | 0.65% |
| Translation, decoder, lifter, IR and lowering | 1.03% | 0.41% |
| Helpers, system registers and exceptions | 1.11% combined | 1.52% |
| Other or unresolved | 2.85% | 5.36% |

At two vCPUs the helpers account for 0.76% in vector/crypto functions,
0.38% in common helper dispatch, 0.36% in system register/timer functions,
and 0.02% in exception handling. The sampler attributed zero samples
directly to a scalar FP helper. Other samples include 1.38% in outlined
mutex routines whose callers were unavailable. The lock share attributable
to guest RAM is therefore 3.44%, with a ceiling of 4.82% if all of those
outlined mutex samples belong to it. The dirty callback with its SeqCst
generation updates and the identified lock together account for 16.21%.
The rest of the RAM store path accounts for 3.67%.

### Registers that end a block

Set `VMLAB_HV_REGISTER_COUNTS=1` with the JIT log on
(`VMLAB_HV_LOG=vmlab_hv_vmm::vcpu::emulated=info`) to get, after each line of
the JIT, the `MRS`, `MSR` and `DC ZVA` that ended a block of the vCPU: the
register, the exception level, and how many the thunk of compiled code ran
and how many the loop (card #3123).

### System registers, `DC ZVA` and `DAIFSet` in compiled code

Card #3123 (G821 to G826). These instructions no longer go to the loop or
the thunk:

- **An `MRS` whose value is a word of the state or follows from the context**
  (`stored::source`). Compiled code loads the word in place
  (`jit::StateAccess::Load`), and the interpreter reads it through
  `stored::READ_WORD`. These are the stored rows of `sysreg`, at EL2 by the
  register that the name reaches there, DAIF, CurrentEL, SPSel, SP_EL0 and
  SP_EL1 above EL0, and the registers of SPRR and GXF while each is on, which
  the context of a block names (`Context::sprr`, `Context::gxf`).
- **`DC ZVA`** where the context lets it run (`Context::zva`: SCTLR.DZE at
  EL0, HCR_EL2.TDZ in a guest). It is a store of 64 bytes (`Code::Zero`):
  one lookup in the fast TLB, eight stores of the host, and the test of the
  watch word that every inline store makes. A store into a page that holds
  code of this CPU leaves the block and runs alone, as any other store does.
- **`MSR DAIFSet` above EL0** (`stored::MASK_INTERRUPTS`), an `or` of one
  byte. It can make no interrupt due.
- **`MSR` of a stored register from which nothing else follows**
  (`stored::target`): TPIDR, ELR, SPSR, ESR and FAR of EL1 and EL2, TPIDR_EL0
  and TPIDRRO_EL0, and SP_EL0 while SP is another register. No translation,
  no context of a block and no interrupt depends on one of them. It is one
  store of the state (`jit::StateAccess::Store`, `stored::WRITE_WORD`).
- **`MSR` of a register of a guarded bank of GXF** (`gxf::target`, card
  #3784): TPIDR, VBAR, SPSR, ASPSR, ESR, ELR and FAR of GL1 and GL2, the
  entry and the abort entry, and SP_GL12, while GXF is on. Only an entry to
  the level, a return from it and an `MRS` read them, and no lock holds them.
- **`MSR SPSel, #imm` above EL0** (`Builder::select_sp`). It stores one byte
  and ends its block, because the context names PSTATE.SP. The end of the
  block goes on to the block of the other context with the key of that
  context (`Compiled::onward`).
- **`APCTL_EL1` of the Apple cores**, above EL0 and outside a guest. The
  machine holds the register. The state has a copy from the first access that
  the machine serves (`State::set_apctl`, `Context::apctl`), and a new state
  has none.

An access of a register that the machine answers ends its block still. The
thunk asks the hook of the machine for the reads that `Hooks::thunk_reads`
names and the writes that `Hooks::thunk_writes` names, and the run goes on.
For the M1 these are reads of the counter alias, of `APCTL` without a copy, of
ten rows that only store a value, of two registers of AMX and of the pending
fast IPI, and writes of `APCTL`, of one row and of the pending fast IPI (cards
#3123 and #3784). After a write the thunk reads the interrupt lines of its CPU
again, so an interrupt that the write made due comes before the next
instruction.

The thunk does not know the count of the instructions that ran, and says so to
the hook (`state::UNCOUNTED`). A counter of the PMU that stands still has a
value without it, so the thunk reads `PMC2` to `PMC9` then. One that counts,
and so the two fixed counters, is read by the loop, which holds the count.

The thunk also makes every access of SPRR and GXF that is defined
(`guarded_register`, card #3784): a write of a permission register, its mask
or a configuration goes to the MMU as in the loop, and the next block is found
under the new rights. The loop runs the other accesses: a request of a fast IPI
to another core, a write of a register of the PMU, and a write of a timer,
which ends the slice for its new deadline.

`ISR_EL1`, the counters, the timers and the registers that the machine
answers stay outside, and so does every write of PSTATE that can make an
interrupt due (`DAIFClr`, `MSR DAIF`) or that changes the context of a block
in another way or the TLB (`MSR SPSel, Xt`, PAN, UAO).

The tests are in `exec.rs`. `an_mrs_in_a_block_reads_and_traps_as_the_loop_does`
runs an `MRS` of every register with a name on three CPU models, at EL0, EL1
and EL2, guarded and not, with the bits that trap or gate a register clear,
set and random, in a block and by the loop, and compares the exception and the
whole state. `a_dc_zva_in_a_block_clears_and_traps_as_the_loop_does` and
`a_daifset_in_a_block_masks_and_traps_as_the_loop_does` do the same for the
other two. `a_dc_zva_over_translated_code_drops_it` zeroes a function that ran
in compiled code, and the end of the block that runs.
`the_thunk_reads_the_registers_that_the_machine_names` compares the thunk with
the loop for a register of the hook, and for its trap at EL0 and in a guest.
`the_thunk_writes_the_registers_that_the_machine_names_and_looks_for_an_interrupt`
does the same for a write, also for one that raises the line of its own CPU.
`compiled_code_reads_and_writes_the_registers_of_sprr_and_gxf_as_the_loop_does`
writes and reads every register of SPRR and GXF at each level, guarded and not,
under each lock, and compares the state, the controls of the MMU and the
exceptions of the interpreter, the loop and the thunk.

### Counts per translated block

Set `VMLAB_HV_BOOT_BLOCK_COUNTS=1` for the boot command to collect these
counters. The VM prints totals per vCPU at exit. The first complete
instrumented boot at each vCPU count supplied the totals below. The
two-vCPU column sums the vCPUs before dividing by the number of blocks.

| Counter | 1 vCPU, 492,167 blocks | 2 vCPUs, 711,911 blocks |
|---|---:|---:|
| Lowered operations per block | 13.961 | 14.224 |
| Alignment guard operations per block | 3.326 | 3.398 |
| Exit-only writeback operations per block | 0.938 | 0.966 |
| LDP X instructions per block | 0.179 | 0.184 |
| STP X instructions per block | 0.191 | 0.195 |

The alignment count includes each alignment guard and its lowered scalar
dependencies used exclusively by such guards. The exit writeback count
includes lowered operations needed only to rebuild registers on a side
exit. Values also used by a normal operation, the terminal writeback,
the exception syndrome or an alignment guard are excluded. The LDP/STP
counts include the offset, pre-indexed and post-indexed X register forms.
These counts weight each translation once, including retranslations and
single-instruction blocks. About 31% of the static operations are alignment
or exit-writeback work. The profile gives no execution frequency for those
operations.

### Pre-S1 ceilings for remaining cards

The ceilings below come from the pre-S1 profile. Lazy flags changed
interpreter work, so current shares and relative gains require a new profile.
The ceilings include all of the indicated measured functions, even
where the planned change can remove only part of the work. They express
shares of sampled boot CPU work under the measured guest workload. The
two-vCPU wall-clock effect also depends on which vCPU delays agent readiness,
how much work overlaps and whether faster execution changes the boot path.
The ceilings overlap and should be recalculated after each change.

For a generous wall-time budget at two vCPUs, the sampler's requested
frequency gives about 343 vCPU-seconds over 241 s of elapsed time. The
last column assumes that every saved vCPU-second shortens wall time by
a full second at fixed guest work. It is a sizing estimate.

| Card | Work included in the ceiling | 1 vCPU CPU share | 2 vCPU CPU share | 2 vCPU wall budget |
|---|---|---:|---:|---:|
| S3 TLB RAM access and unwatched stores | RAM load, RAM store, dirty stamps, TLB/page walks and the entire possible lock share. The W1 ceiling includes other VMM work. | 32.48% | 28.55% | 41% |
| S4 alignment, exit writeback and pair accesses | All operations, wide access dispatch, RAM load/store paths and TLB work. The W1 ceiling uses its combined RAM/VMM class. Most of these paths survive S4. | 71.09% | 43.86% | 62% |
| S5 cheaper block entry and chaining | The block loop, cache, register copies and all helper/system work. The W1 helper subtotal includes exceptions. | 24.99% | 34.16% | 49% |

For S4, the static 31% operation share times the two-vCPU operation-loop
share gives about 10% of sampled CPU work for guard and writeback
operations if operation costs and execution frequency are uniform. The
function profile does not distinguish those operations from other
uses of the same opcodes. The effect of the pair fast path also depends
on the proportion of X pairs that hit one page.

The pre-S1 samples suggest investigating S3 first because the dirty callback
and direct lock activity accounted for 16.21% of two-vCPU work. S4 can
proceed alongside it, with the in-page pair path checked against the S3 TLB
changes when they meet. Keep S5 on hold while the JIT's block chaining
card (J4) is on schedule.

### Behaviour checks

On helios, `just tcg-a64-lockstep loadstore 1000 1` verified 52,390
instructions, and `just tcg-a64-lockstep mmu 100000 1` verified 4,403,165.
Both exited 0 with no differences. The counter unit test compares the
same whole block with counting enabled and disabled, including an
overwritten register and both X pair instructions.

The kvm-unit-tests runner exited 0 at suite revision `32f8ad45`. Nine of
eleven cases matched QEMU. As in C13, vmlab-hv passed the two ITARGETSR
subtests that QEMU failed in both `gicv2-mmio` and `gicv2-mmio-3p`.

No instruction semantics sources were consulted for S0. QEMU was used as
a running oracle for lockstep and kvm-unit-tests.

## Card S2, #1143 (2026-11-27)

Translated blocks that do not depend on their virtual address (DESIGN.md
M6). The PC-relative blocks and the cache indexed by physical address were
made on card C13 (`73333030`, `b5117069`, after its F6); this card takes
that branch, measures it, finds what it costs and takes part of the cost
back.

### What a block is keyed by

A block is kept and found under the physical address of its first
instruction and its `Context`: the exception level, `PSTATE.SP`, the FP
enable of `CPACR_EL1.FPEN`, and `TCR.TBI0`/`TBI1` of the regime for an
instruction address. The level, the stack pointer and the FP enable change
what the lifter makes, and TBI changes the graph of a branch to a register.
Nothing else is needed in the key:

- A block never crosses a 4 KB page (`translate` ends it at a page
  boundary), so its virtual and physical addresses have the same low 12
  bits for every granule, and `ADRP` takes the page of the entry PC.
- The execute permission, the level's view of it, the ASID and the
  translation regime are checked by the TLB lookup of the PC before every
  block (`code_address`), not by the key: a mapping without execute
  permission takes its abort before any block is looked up.
- Every value that depends on the PC is computed from the PC at the entry:
  `ADR`, `ADRP`, `LDR` (literal), the link of `BL`/`BLR`, the PC of an
  exception that leaves the block, the PC of the last instruction that the
  loop runs (`Trap`), and the next PC.
- The code bytes are checked as before, by the code stamp of the memory for
  the physical pages of the block and the epoch. A store through any virtual
  address reaches the same physical page, so invalidation stays exact: the
  block is made again only when its own bytes may have changed.

### What it cost, and what changed here

On the flat images, whose translations do not matter, the PC-relative
blocks ran slower: the next PC of every direct branch and the PC of every
exception exit had become an `Add` of the entry PC in the operations of the
block, and the exit PC of a load or a store is computed before the access.
Now:

- A direct branch and the fall through carry their next PC as a distance
  from the entry (`A64Next::Relative`). A conditional branch is a `Select`
  of two constants, as before the change. The loop adds the entry PC.
- An exception exit carries the distance of its instruction (`at` of
  `A64Next::Exception`) and no PC write: the loop sets the PC when the block
  leaves there.
- The next PC is not one of the register outputs any more: the block sets
  it from its own words after them, and reads the entry PC after its
  operations, not across them.

What is still slower than the blocks at fixed addresses: `BL`, `ADR`,
`ADRP` and `LDR` (literal) read the PC and add, and the index of the cache
needs the physical address, which waits for the TLB lookup, where the
virtual index did not.

### Measurements

helios, pinned to four cores (`--cpus 28-31`), 1 vCPU, Debian 13 template,
2 GiB, `bench/run.py --backend vmlab-hv --arch aarch64 --suite boot`. The
host ran other cards' boots and builds throughout (load average 4 to 28),
so the wall times are noisy; the translation counts are not. Before is
`f91d8899`, this branch at `567c0829` with `b5117069` and `73333030`
reverted (C13's two-generation store and everything else kept); after is
`567c0829`; final is `b94d2d67`, the code of this card (a commit of a
scratch copy on helios with the tree of `40c0ffa4` of this branch;
`f91d8899` exists only there too). The instruction and
translation counts come from the line each emulated vCPU logs when the
bench pauses the machine at agent ready (`boot_counters`).

| Build | Translations to agent ready | Translation time | Instructions | Agent ready | Boot MIPS |
|---|---|---|---|---|---|
| before | 1,605,469; 1,591,822; 1,595,640; 1,586,935 | 12.8 s; 13.5 s; 12.6 s; 14.9 s | 18.02e9 to 18.31e9 | 228 s, 249 s, 250 s, 289 s; one run in emergency mode | 79.2, 72.6, 72.1, 63.4 |
| after | 490,571; 488,811; 491,088; 482,317; 491,783; 492,190; 492,717 | 3.7 s to 4.4 s | 17.92e9 to 18.22e9 | 249 s, 264 s, 269 s, 254 s, 226 s, 222 s, 221 s | 72.2, 68.5, 67.0, 71.7, 79.4, 80.9, 81.1 |
| final | 490,335; 491,570; 495,805; 495,209; 492,465 | 3.6 s to 4.0 s | 17.98e9 to 18.27e9 | 269 s, 243 s, 243 s, 220 s, 271 s; one run in emergency mode | 67.9, 74.6, 75.3, 81.9, 66.4 |

The same physical code is translated once: 3.3 times fewer translations,
and the translation time of a boot falls from about 13 s to about 4 s. The
boot time does not show it beyond the noise of the host.

The flat aarch64 images (`--backend interpreter`), 12 samples of each
build, interleaved: before, final and before again, three repeats a run:

| Build | CoreMark mix | Scalar loop |
|---|---|---|
| before | 133.1 MIPS (131.0 to 137.5) | 127.7 MIPS (111.0 to 130.1) |
| after (an earlier interleaving) | 112.9 MIPS against 131.5 before | 112.9 MIPS against 125.5 before |
| final | 123.3 MIPS (119.2 to 126.3) | 121.1 MIPS (119.6 to 123.6) |

The flat mix runs 7 % slower than with blocks at fixed addresses, and the
scalar loop 5 %, from 14 % and 10 % after the change of C13.

`hv/bench/history/aarch64.jsonl` holds the rows of the three builds:
`coremark_algorithms_1000` and `scalar_loop_300000000` of the interpreter,
and `boot_to_agent_ready` and `boot_mips` of vmlab-hv, whose `env` keeps
the counts of each repeat (`boot_counters`). These rows were taken with this
card's pause counters; since the merge with card #1142 the bench takes
`boot_mips` from #1142's instruction counts, and the pause line of a vCPU
(`parking`) remains for the translation counts.

### Equal behaviour

- O3 lockstep (`just tcg-a64-lockstep <group>`, seed 1, 100,000 a class) at
  `b94d2d67`, the tree of `40c0ffa4`: `c1` 1,439,552 instructions, `loadstore` 5,227,727, `system`
  14,143,370 (with the exceptions), `mmu` 4,403,165; no difference in any.
- kvm-unit-tests (`just tcg-a64-kvm-unit-tests`) at `b94d2d67`: 11 tests, 9
  give the same results as QEMU, and `gicv2-mmio` and `gicv2-mmio-3p` pass
  the two `ITARGETSR` subtests that fail on QEMU, as in cards C10 and C13.

### Tests

- `a_shared_block_computes_its_page_and_its_link_from_the_pc_it_runs_at`
  (`tests/translate.rs`): one page of code with `ADRP`, `BL` and a return
  at two addresses in two pages, run as blocks and stepped.
- `a_write_to_shared_code_reaches_it_at_every_address`: the block of the
  first address serves the second until a store through a third address
  changes its code, and the second address runs the new code.
- `one_translation_serves_code_at_two_addresses` (card C13).
- bench: `BootCountersTests` reads the pause lines of the vCPUs.

### Sources read for this card

- The state of this crate, of vmlab-hv-vmm's emulated vCPU and of the bench.
- S1 to S8 for semantics: none opened. No chapter of the Arm Architecture
  Reference Manual was opened.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn.

## Card J3, #1154 (2026-11-27)

The inlined softmmu of the JIT (3e DESIGN.md H7): the fast TLB of
`vmlab-hv-tcg-jit::tlb` in the `Mmu`, its fill in the Rust load and store
paths of card S3 (#1147, merged into the branch first, because the fast
TLB copies the host address of its TLB entries), the flushes of H7b, the
write table rule of H11a, and the inlined loads and stores of 1, 2, 4 and
8 bytes with their miss stub. The measured rows and H7e are in G2 of the
design.

### Equal behaviour

- K1, the O3 lockstep with the JIT on (`VMLAB_HV_JIT=1 just
  tcg-a64-lockstep <group> 100000 1`, seed 1, 100,000 a class): at
  `4e079406`, `mmu` 4,403,165 instructions in 1,155 rounds and `walk`
  4,454,798 in 1,099 rounds, no difference. `loadstore` stopped once, after
  896 s, on a difference of the low byte of V7 at the start of a round
  (ours 0x00, QEMU 0xff). It did not repeat: at `073314f6` (the same code
  with a switch for the fills, which was then removed) two full runs gave
  5,228,140 and 5,227,849 instructions and runs with only read fills and
  only write fills 5,227,893 and 5,227,817, all with no difference. The
  lockstep is not deterministic (the round counts of those runs differ).
  At `55866877`, before J3, `loadstore` with the JIT on gave 5,227,868,
  no difference, in one run.
- K2 (`just tcg-a64-jit-diff 300000 3e0001`) at `41f4fc16`, with the
  accesses of every other round kept and compared: 300,000 rounds,
  2,792,656 instructions, no difference.
- K6 with the JIT on: `VMLAB_HV_JIT=1 cargo test -p vmlab-hv-tcg-aarch64`
  (every test of the crate, among them the stores into translated code of
  `tests/loadstore.rs` and `tests/translate.rs`) and `VMLAB_HV_JIT=1 cargo
  test -p vmlab-hv-vmm --lib vcpu::`: all pass.

### Tests

- `tests/fasttlb.rs`: the fill of each table and level (H7a), nothing for
  an unprivileged access, a read-only page, or a memory without host
  pages, the write entries of a page that gets translated code (H11a), the
  exclusive mark, every flush of H7b (TLBI by address, of every entry and by
  ASID, a new TTBR0, SCTLR and TCR, a new state), the watch word after an
  inlined store, and K6 with the JIT on.
- `vmlab-hv-tcg-jit`: `tlb::tests` (the lookup, the flushes), the inlined
  forms against the interpreter of the block form on random blocks with
  misses, hits, faults and a watched page, `Memory::Logged`, and the new
  encodings against `llvm-mc`.
- `tests/jit.rs`: K2 asks for hits and misses of the fast TLB.

### Sources read for this card

- The state of `vmlab-hv-tcg-jit`, of this crate, of vmlab-hv-vmm's guest bus
  and emulated vCPU, and of the bench. The Intel 64 and IA-32 Architectures
  Software Developer's Manual, volume 2, for `MOVZX`, `TEST` and the sized
  forms of `MOV`.
- S1 to S8 for semantics: none opened. No chapter of the Arm Architecture
  Reference Manual was opened.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn.
## Card S4 (2026-11-27)

The alignment checks and the writeback of the exits off the path on which
every access succeeds, and the pairs of X registers on the fast path of the
loop (the five model views of card #1145, the parts that four of them name).

### What changed

- **Alignment.** The context of a block has a bit more, `strict`: the MMU is
  off or SCTLR_EL1.A is set (`state::strict_alignment`). `State::refresh`
  sets it, and so does the start of `run` and `step`, for an owner that
  wrote SCTLR_EL1 itself. A block lifted with it checks every alignment
  before the access, as before. A block lifted without it compiles no `And`,
  `IsZero` and `Guard` for an alignment that only Device memory asks for:
  the exit of the access carries that alignment
  (`ExceptionClass::DataAbort::device`), each load and store holds it in its
  `aux`, and the access checks it on its slow path, which a page of Device
  memory takes (`exec::device_faults`). The check is the one the guard made
  (`Side::unaligned_faults`): after the faults of the walk for the page and
  before its permissions, the page of the first byte deciding. An exclusive
  access and `LDAR`/`STLR` keep their guard in every context, since they ask
  for the alignment on every memory.
- **Exit writeback.** `compile` no longer computes the writeback of an exit
  before the event that leaves through it. Each exit gets its own list of
  operations (`Leave::ops`) with what its writeback needs and the block has
  not computed at that point, and the inputs that only that list reads.
  `Compiled::leave` runs the list, then copies the writeback out. The end of
  the block computes its writeback on the way as before.
- **Pairs.** A load or a store of 16 bytes that is not exclusive is
  `Code::LoadPair` or `Code::StorePair`: one TLB hit and two accesses of 8
  bytes where the bytes are in one page, the two words of the frame read and
  written directly. A store whose value joins two words (`STP` of X
  registers) stores the two words and computes no join. A slice of 64 bits
  at the offset 0 or 64 of a value of 128 bits shares the words of the value
  (`block::word_of`), so the two halves of an `LDP` cost no operation.
  Anything else (a crossing into another page, a Device page without the
  alignment, a page of code, an exclusive mark, the access log) takes the
  slow path of before, which makes the one access of 16 bytes. Where the
  memory refuses the second half after taking the first, the fault is the
  one that access of 16 bytes reported, and the memory has seen the same
  (it splits an access of 16 bytes to a device into two of 8 bytes too).
- **SUB and CMP** of registers and of immediates are one `Sub`:
  `Builder::sub_with_carry` computes `a - b` as one operation when the carry
  is the literal 1, and `a + NOT b + carry` otherwise. Its flags stay the
  lazy flags of card S1, from the same operands.
- **W registers.** `Add`, `Sub`, `Mul`, `And`, `Or`, `Xor` and the shifted
  value of `ShiftLeft` read a truncated operand of one word whole
  (`exec::skip_truncations`): the block form masks the result to its type,
  so the `Slice` of a W register read from its X slot is no operation of
  its own unless another operation needs it.

### Tests

- `an_access_late_in_a_block_leaves_with_the_registers_before_it`
  (`tests/translate.rs`): a block of four instructions whose load faults in
  Device memory and with SCTLR_EL1.A and not in Normal memory, run as one
  block, with the three instructions before it written back.
- `a_pair_of_x_registers_is_one_access`: `STP` and `LDP` aligned and not, a
  pair that crosses into a page without a translation (the fault names the
  first byte of that page, no register written), and Device memory, which
  asks a pair for the alignment of one register.

### Measurements

On helios, `c90a1e7b` (next, before) against `b3ecf70d` (the code of this
card), each from its own clone, 1 vCPU, pinned to CPUs 28-31. Other cards
ran boots, lockstep and builds on the host at the same time (load average 3
to 17), and one of them was pinned to CPUs 16-17, inside the default window
of the bench. Both clones count as dirty because the build rewrites
`Cargo.lock` (the missing `flate2` entry of `vmlab-hv-vmm`). The lines are in
`hv/bench/history/aarch64.jsonl`.

| Workload | Before | After |
|---|---|---|
| `coremark_algorithms_1000`, MIPS, two alternating runs of 3 | 114.4, 103.4 | 119.7, 118.2 |
| `scalar_loop_300000000`, MIPS, the same runs | 113.8, 109.8 | 115.8, 109.2 |
| Debian 13 to agent ready, s, alternating, `--repeats 1` each | 237.5, 236.4, 230.6 (median 236.4) | 194.5, 247.0, 233.2 (median 233.2) |
| the same boots, guest time at `Run /init`, s | 17.8, 17.9, 17.5 | 14.7, 17.4, 16.4 |
| the same boots, guest time at the start of systemd, s | 47.2, 47.4, 47.2 | 38.7, 45.4, 42.9 |

- The flat images run with the MMU off: their blocks are strict and keep
  the alignment guards, so the CoreMark mix gains from the exits, the pairs,
  `Sub` and the W registers only, 4 to 14 %. The loop of three instructions
  has no access and no exit inside a block, and does not move.
- The boot gains about 9 % to the start of systemd on the boots of the
  quietest host (42.9 s against 47.2 s), and 1 % to agent ready by the
  median, inside the spread of the runs (6.9 s before, 52.5 s after). From systemd on the boot waits on
  devices and timers in real time as much as it computes.
- The boot MIPS row (card S0) is not on `next` yet, so the boots are
  recorded as time to agent ready. Each boot is its own line with one
  sample: a run of three repeats writes no line when one repeat fails, and
  two of the boots fell into emergency mode (one of each side, under load:
  the device of `/boot/efi` did not appear inside its 90 s, as in card C13).
  A first run of the baseline gave 312.4 s and 266.4 s before its third
  repeat did that, and wrote no line.

### Equal behaviour

The instruction lockstep against QEMU 11.1.3 `-cpu cortex-a53` at
`b3ecf70d`, no difference in any run:

| Run | Instructions verified | Rounds |
|---|---|---|
| `just tcg-a64-lockstep mmu 100000 1` | 4,403,165 | 1,155 |
| `just tcg-a64-lockstep mmu 100000 2` | 4,457,567 | 1,164 |
| `just tcg-a64-lockstep mmu 100000 3` | 4,454,408 | 1,168 |
| `just tcg-a64-lockstep walk 100000 1` | 4,454,798 | 1,099 |
| `just tcg-a64-lockstep system 100000 1` | 14,143,984 | 15,388 |
| `just tcg-a64-lockstep loadstore 100000 5` | 5,226,330 | 2,977,680 |
| `just tcg-a64-lockstep all 100000 3` | 3,347,191 | 73,159 |

The mmu runs give the same counts as in card C8, with their alignment, Device
and permission faults in the same order on both sides. The lockstep runs one
instruction a block, so the tests above hold the exits inside a longer
block. `just tcg-a64-kvm-unit-tests`: 11 tests, 9 give the same result lines
as QEMU, 2 (`gicv2-mmio`, `gicv2-mmio-3p`) pass the two `ITARGETSR`
subtests that fail on QEMU, as in card C13.

### What this card does not do

- The boot MIPS row, which card S0 adds, and a profile of where the boot
  time goes now.
- The x86-64 back end, lazy flags, block chaining and the RAM store path
  (the other cards of the five views).

### Sources read for this card

- The state of this crate, `vmlab-hv-tcg-ir` (the graph, the scheduler, the
  pruning) and the RAM path of `vmlab-hv-vmm` (`guest_bus.rs`), and the five
  model views of card #1145.
- The two's complement identities for the flags of a subtraction.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn. QEMU ran as the black box of the lockstep and of
  kvm-unit-tests only.

## Card J6, #1157 (2026-11-27)

The remaining forms of the JIT (3e DESIGN.md J6): no block of a boot runs
in the interpreter for a missing form any more. The measured rows are in J6
of the design.

### What the emitter has now

- `RBIT` (`Code::ReverseBits`) inline on every x86-64 host: the bits of
  each byte swapped in halves of 1, 2 and 4 bits, then `bswap`. It was the
  one form that the boots of J1 to J4 refused (361 blocks of the string
  functions of the kernel and glibc).
- The generic operations of two words that a block makes most, inline,
  each value in two registers: `And`, `Or`, `Xor`, `Add` and `Sub` of a
  bitvector (`adc`, `sbb` for the high word), `Equal`, `NotEqual`, `Slice`,
  `Concat`, `BitNot`, `Truncate` and `Select`. The other kinds (a multiply,
  a shift, a division of two words, a value of the type `Integer`) stay
  calls of the thunk, which is no fallback of the block.
- `LoadPair` and `StorePair` (every access of 16 bytes that is not
  exclusive: `LDP`, `STP` of X registers and the Q forms) inline over the
  fast TLB. A pair is looked up as an access of 8 bytes and misses at the
  last 8 bytes of its page, so its two words are two accesses of 8 bytes of
  the host in one page. `load_pair` and `store_pair` fill the fast TLB
  where `load` and `store` do. A watched page and a kept access (`LOGGED`)
  see one access of 16 bytes, as the interpreter logs it.
- A direct System V call of each helper kind (H12): `Effect::direct` names
  a function of the thunk's type, and the code calls it in place of the
  thunk. `pure_call` runs a `HelperFn::Pure`, `ordered_call` a
  `HelperFn::Ordered` with the state, which it reads from the first field
  of `Env` (now `repr(C)`).
- Shared interfaces changed: `vmlab_hv_tcg_ir::block::Kind` is public, with
  `Generic::kind`, `ty`, `mask` and `Generic::new`; `jit::Effect` has the
  field `direct`; `asm::Alu` has `Adc` and `Sbb`.
- Not done: the eager write-back of H3, which the card leaves optional. It
  was neither built nor measured.
- A host without `lzcnt`, `bmi1` or `popcnt` still refuses the blocks that
  count bits (`Features`). Helios and every host of the bench have them.

### Equal behaviour

- K1, the O3 lockstep with the JIT on (`VMLAB_HV_JIT=1 just
  tcg-a64-lockstep <group> 100000 1`, seed 1, 100,000 a class) at
  `078143df`, no difference in any, and no refused block in any that
  prints the counts of the JIT (all but `loadstore`): `c1` 1,439,552
  instructions (the integer group, with `RBIT`), `fp` 1,600,956, `simd`
  4,702,716, `crypto` 700,320 (the helper calls, now direct), `system`
  14,143,360 (with the exceptions), and `loadstore` 5,227,771 in
  2,980,742 rounds (the pairs, inline).
- K2 (`just tcg-a64-jit-diff 300000 3e0001`) at `078143df`: 300,000
  rounds, 2,792,656 instructions, 665,512 blocks compiled, none refused, no
  difference.
- K3 on a Debian 13 boot at `078143df` (`VMLAB_HV_JIT_CHECK=1`,
  `VMLAB_HV_JIT_CHECK_RUNS=1000`, the bench, cores 16 to 19): agent ready
  after 144.2 s with no difference; 137.3 million checked runs (658.5
  million instructions) up to the last counter line, at 18.0e9
  instructions; no block refused.
- The fallback count (H2b) of the boots with the JIT on is zero: J6 of the
  design. Fedora 44 at one vCPU did not reach agent ready in either of two
  runs of this card or in the run of `next` beside the first: each fell into
  emergency mode on a 90 s device timeout (`boot-efi.mount`, `boot.mount`),
  as card #1048 found for Fedora at 1 and 2 vCPUs. Its counts are those of
  29e9 to 31e9 instructions, past the kernel and into systemd, of the 30.7e9
  that a whole boot runs (3d:M2).
- `just ci::check` at `078143df`: exit 0.

### Tests

- `vmlab-hv-tcg-jit`: `every_inline_form_computes_what_the_interpreter_computes`
  takes `ReverseBits`; `every_generic_form_computes_what_the_interpreter_computes`
  (20,000 single generic operations of one and two words, the inline kinds
  and some through the thunk); the random blocks of
  `random_blocks_spill_call_and_leave_as_the_interpreter_does` and
  `inlined_loads_and_stores_leave_what_the_interpreter_leaves` have generic
  operations of two words, outputs of two words, pairs at addresses that
  hit, miss, cross a page and leave the memory, and helper calls of which
  half are direct; `a_direct_call_runs_its_function_and_not_the_thunk`;
  `adc` and `sbb` against `llvm-mc`.
- `tests/jit.rs` (K2, K3 on the streams) runs over the new forms.

### Sources read for this card

- The state of `vmlab-hv-tcg-jit`, of `vmlab-hv-tcg-ir::block`, of this
  crate and of the bench. The Intel 64 and IA-32 Architectures Software
  Developer's Manual, volume 2, for `ADC`, `SBB`, `BSWAP` and `CMOVcc`, and
  the System V AMD64 ABI for the direct call.
- S1 to S8 for semantics: none opened. No chapter of the Arm Architecture
  Reference Manual was opened.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn. QEMU ran as the oracle of K1.

## Card J8, #1159 (2026-11-28)

Bar T1 of 3e, and the JIT on by default (3e DESIGN.md T1, J8, Q2). The
measured rows are in J8 of the design.

### What changed

- The CPU of an aarch64 machine runs the JIT by default:
  `EmulatedVcpu::new` turns it on unless `VMLAB_HV_JIT` is `0`, `off` or
  `false` (`exec::machine_jit_from_environment`, H2e). `VMLAB_HV_JIT_CHECK`
  turns it on whatever `VMLAB_HV_JIT` says. A JIT that does not start is a
  warning, and the CPU runs the interpreter. A bare `Cpu::new`, as the tests
  and the tools of this crate build one, still starts the JIT only when
  `VMLAB_HV_JIT` names it (`exec::jit_from_environment`), so that a test of
  the interpreter stays one (H2a). The vCPU says at its start which of the
  two it runs.
- `bench/lib.py` reads the switch the same way, so the rows of a run with no
  switch say `env.jit: true`.
- `bench-check` compares the aarch64 rows of vmlab-hv within their JIT mode:
  a JIT row with the JIT row before it, an interpreter row (`VMLAB_HV_JIT=0`,
  and every row from before the JIT) with the interpreter row before it. A
  row of K3 measures the check and is not gated. A JIT row also fails when
  more of its blocks ran in the interpreter for a missing form (H2b) than in
  the JIT row before it.
- The boot lockstep (O4) leaves the interrupts to the leader again. A CPU of
  a machine reads the lines of its machine before every block since card
  C13, so the follower took an interrupt that its GIC had pending where the
  leader took none (K4 below). The lockstep now runs its CPU without those
  lines, and the lines still tell the checks of the lockstep the level of
  the GIC. Its report says whether the CPU ran the JIT, and how many runs
  were compiled.

### Equal behaviour

- K7 (`vmlab-hv-vmm`, `virt::tests`): the snapshot test (save, load, the
  CPU, the GIC, the timer and RAM back, the TLB empty), the debug port test
  (pause, the registers, steps, a register write, memory by virtual address,
  detach) and the reset in place each run with the JIT and on the
  interpreter, and check that the JIT side ran compiled code before and
  after the load or the reset, and the interpreter side none.
- K7 at S1 (`vmlab-hv`, `virt_acceptance`): the snapshot test of C14 over
  the control socket runs twice, with `VMLAB_HV_JIT=1` and `=0`, in the same
  process and in a new one on the same disk, and reads in the log of the
  machine which of the two its vCPU ran.
- K4 (`just tcg-a64-boot-lockstep`, AAVMF from the reset, the JIT on):
  the first run found a CPU difference after 318,699,178 instructions, an
  interrupt that our CPU took at an `ISB` where the leader took none, from
  the lockstep reading the lines of the machine (above). After the fix, no
  CPU difference in 351,352,701 compiled instructions, where the leader
  stops by itself (it stops at the same point with no follower). J8f and
  J8g of the design. K4 for Debian to agent ready was not built.
- K1: no emitter form changed, so no group had to run. K2 ran in `ci::check`
  (`tests/jit.rs`).

### Tests

- `vmlab-hv-vmm`: `a_snapshot_of_an_emulated_machine_brings_its_cpu_gic_timer_and_ram_back`,
  `the_debug_port_reads_steps_and_writes_an_emulated_cpu` and
  `a_guest_reset_runs_the_boot_again_in_place` over both runners.
- `vmlab-hv`: `snapshots_of_an_emulated_aarch64_machine_online_and_offline`
  (the JIT) and `..._on_the_interpreter`.
- `bench`: `test_jit_rows_compare_with_jit_rows_only`,
  `test_a_slower_jit_row_fails`, `test_a_row_of_the_check_is_not_gated`,
  `test_more_refused_blocks_fail_a_jit_row`, and the switch with no value.

### What this card does not do

- K4 for Debian from the reset to agent ready, and its nightly run: the boot
  lockstep has no disk, no virtio devices whose completions the leader
  leads, and no agent, and the leader runs at 0.53 million instructions a
  second, about 9.4 hours for the 18e9 instructions of the boot.
- Why QEMU, with the plugin, stops its stream after 351,352,700
  instructions of this AAVMF, before its boot menu. The run of card C10
  reached the shell.

### Sources read for this card

- The state of this crate, of `vmlab-hv-vmm` (the emulated vCPU, the `virt`
  tests, the boot lockstep), of `vmlab-hv` (`virt_acceptance.rs`) and of the
  bench.
- S1 to S8 for semantics: none opened. No chapter of the Arm Architecture
  Reference Manual was opened.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn. QEMU ran as the oracle of K4.

## Card C13b, #1144 (2026-11-28)

The rest of the acceptance of C13 (#1048): a new stack profile of the Debian
boot, the S1 boot matrix, O4 for Debian in a form that ends in under two
hours, and kvm-unit-tests at 4 vCPUs. The numbers are in 3e DESIGN.md,
"C13b, measured by card C13b", and the form of O4 in 3d DESIGN.md, O4w.

### How it is built

- `oracle::window`: the state of a window as a text file (`Start`), our CPU
  from it, and the flash image of the leader: a prelude that runs at EL2,
  copies the first MiB of RAM (where QEMU puts its device tree), sets
  HCR_EL2, CPTR_EL2, CNTHCTL_EL2, VPIDR_EL2, VMPIDR_EL2 and CNTVOFF_EL2,
  writes every register of `oracle::compared`, the stack pointer in use, V0
  to V31, FPCR and FPSR, loads X0 to X30 and leaves with `ERET`.
- `oracle::boot::Options::window`: the leader as
  `virt,virtualization=on` with `-bios` of that image and the RAM above its
  first MiB as `-device loader`.
- `vmlab-hv-vmm`, `vcpu/windows.rs`: `VMLAB_HV_A64_WINDOWS` makes vCPU 0 of
  an emulated machine write its windows at the end of a slice.
- `examples/a64_window_lockstep.rs` and `just tcg-a64-window-lockstep`:
  the follower of every window, with the comparisons and the adoptions of
  the boot lockstep. A window ends at its budget, at an external abort of
  our CPU (an access outside RAM), at `WFI`, at a host call, at an
  interrupt or at a device read of the leader, or at a CPU difference. On a
  difference it prints the walk of both PCs in our RAM.
- `plugin/a64lock.c`: the PC of an instruction is the PC register at the
  start of its block, read in the block callback, plus its offset.

### O4 for Debian, as windows

- The boot of the windows: Debian 13 at one vCPU to agent ready in 124.9 s,
  68 windows from 1e9 instructions every 250 million (the 68 copies of 2 GiB
  of RAM held the guest for about 0.7 s each).
- `just tcg-a64-window-lockstep /tmp/c13b-windows2 2048 40000000`, cores 16
  to 19, the JIT on: 68 windows, 1,821,246,744 instructions compared in
  3,410 s, no CPU difference. 24 windows in the firmware and the boot
  loader (769 million instructions), 33 in the kernel (866 million, 47,999
  exceptions, 338 of them at a fetch) and 11 in user space (186 million,
  14,682 exceptions, 164 at a fetch). 39 windows ended at their budget, 28
  at an access outside RAM and 1 at `WFI`. 86,047 counter and timer reads
  were taken from the leader. The boot and the run took 59 minutes.
- The first two runs found two defects of the harness, no defect of the CPU:
  the instruction abort at a fetch, which has no record of its own, and the
  PC of the plugin in a block that QEMU translated at another virtual
  address of the same code (3e DESIGN.md, C13b-O1). The second showed as a
  `BL` whose target was the address of another process, with the link
  register right.

### The plugin change, on the other locksteps

- O3 `just tcg-a64-lockstep c1 2000`: 29,023 instructions verified in
  1,400 rounds, no difference.
- K4 `just tcg-a64-boot-lockstep` (AAVMF from the reset): no CPU difference
  in 469.8 million instructions, past the 351,352,700 where the stream of
  the leader stopped in card J8, and past the four keys of the boot menu.
  This card stopped the run after 902 s, before the shell.

### Tests

- `oracle::window`: `a_window_file_gives_back_the_state_that_wrote_it`,
  `the_prelude_is_instructions_that_end_in_eret_and_data_that_holds_the_state`,
  `the_registers_without_an_msr_of_their_own_are_written_through_the_ones_that_set_them`.
- `oracle::boot`: `the_leader_of_a_window_starts_at_el2_from_the_prelude_with_our_ram`.
- `vmlab-hv-vmm`: `the_switch_names_a_directory_the_first_window_the_gap_and_the_count`.

### What this card does not do

- O4 from the reset to agent ready with the devices, the DMA and the
  interrupts led by the leader. W1 to W5 of 3d O4w say what the windows do
  not prove.
- Any change of speed. The three largest costs of the profile are named in
  C13b-P1 of the 3e design.
- S1 for Fedora 44 at one vCPU. Of seven boots on a host at a load of 7 to
  12, four reached agent ready in 149.6 to 172.5 s and three went to
  emergency mode on systemd's 90 s device timeout, the vCPU at 37 to 130
  MIPS in the late phase (3e DESIGN.md, C13b-S1). Every other cell of the
  matrix passed its three repeats. The leader landed the card with this
  cell open (C13b-S1a): a follow-up card measures it again after J10, J11
  and J12.

### Sources read for this card

- The state of this crate (the oracle, the plugin, the boot lockstep), of
  `vmlab-hv-vmm` (the emulated vCPU, `GuestBus`, the snapshot of `virt`) and
  of the bench (`run.py`, `lib.py`, `bench/ipsample.c`, the measure tools of
  3e).
- The encodings of the registers of EL2 that the prelude writes and of the
  loads, stores and branches that it uses were written by hand from their
  op0, op1, CRn, CRm and op2 and their fixed bits, with no document opened
  for them. The tests check the words against our decoder, which is
  generated from the LLVM tables (S1), and the leader ran the prelude to the
  first instruction of every window.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn. QEMU ran as the oracle of O3, K4 and the windows, through its
  command line and the plugin API that `a64lock.c` already used.

## Card J13, #1185 (2026-11-28)

AdvSIMD and crypto without the generic evaluator (3e DESIGN.md J13, N4).
The measured rows are in J13 of the design.

### What changed

- `helpers::crypto::HELPERS`: one pure helper for each of the fourteen
  crypto operations of the 3d set, on `(d, n, m)`, in place of the one
  helper `CRYPTO` that took the operation as a fourth argument. The lifter
  of `lift::crypto` calls the helper of its operation.
- `jit::Effect::registers` (`jit::Registers`): a pure helper call whose
  words go to its function in RDI, RSI, RDX, RCX, R8 and R9, and a seventh
  on the stack (card #3430), and come back in RAX and RDX, with the
  registers of the pool that a call does not keep saved around it. The
  function has the type `jit::RegisterFn`, or `jit::StackedFn` for seven
  words, which gives `jit::Words`. A call whose words do not fit the effect
  (more than seven, more than two results, or results that are not its
  writes) goes through `direct` or the thunk as before. `exec` gives the crypto helpers
  this form when their arguments and their result are values of 128 bits
  (`helpers::in_registers_of`, `register_call`).
- `lift::simd`: the integer `ADD`, `SUB`, `CMEQ` (register and zero),
  `CMTST` and `REV16`, `REV32`, `REV64` of a whole vector of 64 or 128
  bits, and `ADD` and `SUB` of D registers, are operations of the graph on
  words of 64 bits (`inline_lanes`): the lanes without their top bits
  added or subtracted, the top bits put back with an exclusive or; a
  compare as the top bit of each lane spread over the lane; a reversal as
  `bswap` and swaps of neighbouring blocks. The emitter has inline forms
  for every operation they use. Every other lane operation still calls
  `simd::eval`.
- Shared interfaces changed: `vmlab_hv_tcg_jit::Effect` has the field
  `registers`, and the crate exports `Registers`, `RegisterFn` and
  `Words`. `helpers::crypto::CRYPTO` is gone.

### Equal behaviour

- K1, the O3 lockstep with the JIT on (`VMLAB_HV_JIT=1 just
  tcg-a64-lockstep <group> 100000 1`, seed 1) at `d28d07cc`: `simd`
  4,702,716 instructions in 391,893 rounds and `crypto` 700,320 in 58,360
  rounds, no difference, every instruction compiled, no block refused.
- K2 (`just tcg-a64-jit-diff 300000 3e0001`, and `3e0005 flags`) at
  `cb021b6b`: 300,000 rounds each, no difference. `all`: 2,792,656
  instructions, 665,512 blocks compiled, none refused. `flags`: 45,827,006
  instructions, 1,300,303 blocks compiled, none refused.
- K3 on a Debian 13 boot at `d28d07cc` (`VMLAB_HV_JIT_CHECK=1`,
  `VMLAB_HV_JIT_CHECK_RUNS=1000`, the bench, cores 24 to 27): agent ready
  after 156.7 s with no difference; 128.7 million checked runs (616.9
  million instructions) up to the last counter line, at 18.0e9
  instructions; no block refused. A first K3 boot fell into emergency mode
  on the device timeout of `/boot/efi` under a load average of 44, with no
  difference up to there (J13f of the design).
- The fallback count (H2b) of every boot of the rows is zero.
- `just ci::check` at `cb021b6b` (the code of this card, before these
  notes): exit 0.

### Tests

- `exec::tests::inline_lanes_and_register_helpers_give_what_the_helpers_give`:
  every arrangement of the inline forms, 64 rounds each of operands that
  are random, all ones, top bits only and zero, with lanes equal between
  the two operands, in the interpreter and in compiled code, against
  `simd::eval`; the fourteen crypto instructions against
  `helpers::crypto::crypto`, both ways, with their records checked
  against the plan of `lift::crypto`.
- `vmlab-hv-tcg-jit`: `a_register_call_takes_its_words_in_registers` (six
  words in, two out, with six other words live across the call, and the
  fallback to `direct` when the results are not the writes); a sixth of
  the calls of `random_blocks_spill_call_and_leave_as_the_interpreter_does`
  take their words in registers.
- `tests/jit.rs` (K2, K3 on the streams) runs over the new forms.

### Sources read for this card

- The state of `vmlab-hv-tcg-jit`, of `vmlab-hv-tcg-ir`, of this crate and
  of the bench. The System V AMD64 ABI for the argument registers and the
  return of a structure of two words in RAX and RDX. The lane tricks
  (an addition that keeps the top bits of the lanes apart, the spread of a
  top bit over its lane) are written from the author's knowledge of
  integer arithmetic, and checked by the test above against `simd::eval`
  and by K1 against QEMU.
- S1 to S8 for semantics: none opened. No chapter of the Arm Architecture
  Reference Manual was opened. The encodings of the test are from the
  author's knowledge of the A64 encoding, and the test checks each against
  the record that the decoder gives.
- X1 to X3 hold: no QEMU source was opened, no Arm ASL, XML or pseudocode,
  no Unicorn. QEMU ran as the oracle of K1 and in the J9 rows only.

## Card #1189 (2026-11-28)

S1 for Fedora 44 at one vCPU again after J10, J11 and J12 (C13b-S1a). The
numbers are in 3e DESIGN.md, "S1 for Fedora at one vCPU, measured by card
#1189". This card changes no code.

### What was run

- `next` at `838c4ee9`, the release build of `vmlab-hv`, the JIT on by
  default. Each boot: `bench/run.py --backend vmlab-hv --arch aarch64
  --vcpus 1 --repeats 1 --guest fedora-44 --suite boot --cpus 20-23`, the
  load average sampled every 10 s.
- Set A, the host as it was (load 2.9 to 7.0): seven of seven boots at agent
  ready in 122.6 to 174.6 s, median 132.3 s, no emergency mode, no timed-out
  job, no failed dependency in a serial log (S1F1).
- Set B, the load at 8 or more (mean 13.6 and 14.0, peaks 34 and 37 from
  other cards' builds): both boots in emergency mode on systemd's 90 s device
  timeout (S1F2). The set stopped after two boots because the host's VM cap
  stayed full with other cards' VMs for more than half an hour.

### The profile of the failing boots

- `schedstat` of the `vcpu-0` thread every 5 s: 0.6 s and 1.3 s of run-queue
  wait in 260 to 330 s of run time (S1F3).
- The JIT counters at 17e9 instructions: entries into compiled code, blocks
  compiled, drops of the region and fast-TLB misses of the failing boots are
  in the range of the good ones within 12 % (S1F4).
- The compile time a block, host work alone: 2.43 to 2.50 µs at a load of 3
  to 5, 3.59 and 3.82 µs in the failing boots. The guest rate fell from 140
  to 260 MIPS to 65 to 116 MIPS between 30 and 62 s, and to 44 to 75 MIPS
  in the late phase. CPUs 20 to 23 are the SMT siblings of CPUs 4 to 7 (S1F5).
- So the remaining cause is a host core that runs the same work up to 1.5
  times slower under load, not one of the three costs of C13b-P1 (S1F6).

### Sources read for this card

- This crate's and the bench's state (`run.py`, `lib.py`), C13b in the 3e
  design and in this file. No QEMU source, no Arm ASL, XML or pseudocode, no
  Unicorn (X1 to X3). QEMU did not run.

## Card Y1, #1248 (2026-11-28): one decoder for two CPU models

Scope: E1 to E4 and E6 of `hv/docs/plans/phase-aarch64-v8x/DESIGN.md`. The
generator emits the union of the 3d set and the sets I1 to I15, one set per
row of M1 in `tables/sets.toml`. `Features` is a `u32`. A record of a set
outside the base (`base = "3d"`) has a feature test in the generated match
(`gate`), and a model that lacks the feature goes on to the next candidate.
`CpuModel` holds `features`, and the translator decodes with the features of
the CPU's model (`decode_for`). `decode` is `decode_for` with
`Features::SET_3D`, the features of `vmlab-v8.0`, `qemu-cortex-a53` and
`qemu-max-walk`. No lifter: a record outside the base set lifts to the
Undefined Instruction exception, and no model has such a set yet. The
generator writes the list of T3 to `tests/outside.txt`.

### The generated files are what the pinned tables give

`just tcg-a64-generate-check` on 7798f8d1: 2,864 records in 191 format
classes (M1 counts the same), 19 constraints, 4,620 records outside the sets,
tables sha256 `22741631...5d5631`. `tests/vectors.txt` and
`tests/vectors-v8x.txt` are what `llvm-mc` gives. No new override was needed:
no record of I1 to I15 crosses a record of the same specificity. A record
whose predicates hold for more than one combination of the selected features
fails the generator (`requirement`): there is none in the pinned tables.

E4 found two things. `PstateWriteSimple` also holds `CFINV`, `XAFLAG` and
`AXFLAG`, which have no `pstatefield`, so the SVCR constraint names its record
`MSRpstatesvcrImm1`. And `CASP` takes even register pairs: the first decode
check on the union showed 18,640 words of the eight `CASP` records that
`llvm-mc` calls invalid (for example `0866ff5d`, `48337dd4`), and
`constraints.toml` now restates `DecodeGPRSeqPairsClassRegisterClass` for
`BaseCASP`.

The existing constraints of `LoadAcquire` and `StoreRelease` (the
should-be-one bits that QEMU checks) also hold for `LDLAR` and `STLLR`, which
share those classes. The decode check counts them as refused by a constraint.
The lockstep of their card (Y3) decides whether QEMU's `neoverse-n1` agrees.

### E2: the base decodes unchanged

- `tests/vectors.txt` is regenerated byte for byte: the same words, seed and
  names, with the union decoder asked with the base features.
- A digest of the record that `decode` names for 10,000,000 words (seed 1,
  the word mix of `a64_mc`: nine in ten the fixed bits of a random base record
  with random free bits, one in ten a random word) is the same before and
  after: on e1cda9b3 (the 3d tree) and on 5365a2b3 and 7798f8d1 (the union
  tree), `defined=9185671 digest=f6d68deb28deaa23`. The example that computes
  it was built in a clone of each commit and is not committed.
- `just tcg-a64-decode-check 10000000 1 container 8 3d`: 9,190,502 words name
  the same record as `llvm-mc` with the 3d features, 769,233 are undefined on
  both sides, 40,265 are refused by a constraint, 0 differ. Card C1 had
  9,230,767 and 769,233 on the same words, before the constraints of C2 and
  C3: the sum is the same.
- `tests/vectors.rs` replays this without LLVM: the base vectors with the
  base features, the union vectors with every set, the decision tree against
  the linear decoder for the base, the union, each set on top of the base and
  eight random models, and a test that a missing feature falls through to the
  less specific base record and never to a record of a set the model lacks.

### The union against LLVM

`just tcg-a64-decode-check 10000000 1 container 8 all` on 7798f8d1:
9,176,722 words name the same record as `llvm-mc` with every selected set on,
764,233 are undefined on both sides, 59,045 are refused by a constraint
(`LDAR*`, `STLR*`, `LDLAR*`, `STLLR*`, `SMULH`, `UMULH`), 0 differ.

### The speed

The flat rows of the bench with the pin of #1205 (`just bench-run
interpreter aarch64 1 5 flat-a64` and `just bench-run jit aarch64 1 5
flat-a64`, pin `16-19` both times), before on e1cda9b3 and after on
d08547d3, medians of five repeats in MIPS. The eight rows are in
`hv/bench/history/aarch64.jsonl`. The `jit` rows say `dirty` because the
`interpreter` rows were written to the history file just before them.

| Backend | Workload | Before | After |
|---|---|---|---|
| interpreter | `scalar_loop_300000000` | 133.35 | 136.66 |
| interpreter | `coremark_algorithms_1000` | 136.14 | 135.01 |
| jit | `scalar_loop_300000000` | 11,496 | 11,404 |
| jit | `coremark_algorithms_1000` | 3,034 | 3,015 |

Each change is inside the spread of the repeats of its side (2 to 9 % for the
interpreter, 1 to 2 % for the JIT): the rows do not move. The feature test
is in the decode of a translation, and these images translate each block
once (E5).

### Sources read for this card

- The JSON dump of the pinned LLVM tables (S1), the design of this card and
  this crate. No QEMU source, no Arm ASL, XML or pseudocode, no Unicorn (X1
  to X3). QEMU did not run for this card.

## Card Y2, #1252 (2026-11-28): the model vmlab-v8.5, the two leaders and the masked compare

Scope: B2, B3, T1 to T5 and R1 of `hv/docs/plans/phase-aarch64-v8x/DESIGN.md`.

### What changed

- **B2.** `sysreg::V8_5` is the model `vmlab-v8.5` at its first state: the
  3d sets (`Features::SET_3D`), no ID field of a later set, the reset values
  of the table. `sysreg::MODELS` and `sysreg::model_named` name the two
  models of the product.
- **B3.** The `virt` machine takes `cpu_model` = `vmlab-v8.0` or
  `vmlab-v8.5` from the machine description and refuses any other name
  (`virt.rs`, test `virt::tests`). The lockstep's `Options::model` still wins.
  A snapshot already records the model by name, and a restore under the other
  model refuses, both ways (`virt::snapshot` test). vmlab writes no
  `cpu_model` for an aarch64 machine: who does is Q1, card Y9.
- **R1.** `just tcg-a64-sysprobe` has a `cpu` argument. The probe files of
  `neoverse-n1` and of `max,sve=off,sme=off,pauth=off` are
  `tests/qemu-neoverse-n1-sysregs.txt` and `tests/qemu-max-sysregs.txt`
  (QEMU 11.1.3 on helios). `neoverse-n1` reads `ID_AA64ISAR0_EL1 =
  0x100010211120` (Atomic 2, RDM 1, DP 1, AES 2, SHA1, SHA2, CRC32) and
  `ID_AA64PFR0_EL1 = 0x1100000010110012` (FP 1, AdvSIMD 1: half precision).
  M2d holds, and no set moves to the leader `max`.
- **T1.** `sysreg::QEMU_NEOVERSE_N1`: the 3d CPU with the 30 ID values that
  QEMU's `neoverse-n1` reads in the rows of our table, and its cache
  geometry. A test holds each value equal to the probe file.
- **T2.** `oracle::lead::Lead` names the leader (`cortex-a53`, `neoverse-n1`,
  `max`), its `-cpu`, the CPU that our side runs as (`QEMU_CORTEX_A53`,
  `QEMU_NEOVERSE_N1`, `V8_5`), its probe file and the rules below.
  `just tcg-a64-lockstep` has a `leader` argument. `cortex-a53` keeps every
  stream and every rule of phase 3d.
- **T3.** `Lead::outside`: against `max`, a word that our side decodes to
  Undefined and the leader runs ends the round (`End::Outside`) when the
  union decoder gives it a record of a set the model lacks or it matches a
  line of `tests/outside.txt`. The report counts these by record. Against
  `neoverse-n1` only the first half holds, for the sets that later cards
  turn on. No round against `neoverse-n1` ended so.
- **T4.** `Lead::write_mask` is the mask of the model for each register: the
  row mask of our table, and for FPCR `FPCR_MASK`. For SCTLR_EL1 and
  SPSR_EL1 the row mask is QEMU's `cortex-a53` mask, wider than what the model
  gives a meaning, so the mask is cut to the Armv8.0 fields
  (`lead::MEANING`, general knowledge of the register layout). The bits
  that v8.0 calls RES1 and later versions give a meaning (SPAN, EIS, EOS,
  TSCXT, nTLSMD, LSMAOE) keep the value of our reset. The compare masks
  PSTATE and SPSR_EL1 with `PSTATE_V8_0`, the compared registers and FPCR
  with the mask, and an `MRS` of a masked register is compared under the
  mask and then takes the leader's value (`Adopt::Masked`). The system
  stream puts an `AND` with the mask (in X17) and an `ORR` with the fixed
  bits in front of every `MSR` of a masked register. A write with a bit
  outside the mask at run time (a branch that lands on the `MSR`) ends the
  round as not followed.
- **T5.** `probe::differences` (moved from the tests of `sysreg.rs` into the
  library) runs `MRS` and `MSR` of every encoding on our CPU and compares
  them with a probe file, under the mask. `Lead::excluded` is that set for a
  leader, the system streams name none of it, and `Lead::why` gives each a
  reason. A test pins the counts:

| Leader | Left out by decision (the PMU) | The leader has, the model does not | An identification value |
|---|---|---|---|
| `neoverse-n1` as `qemu-neoverse-n1` | 28 | 22 | 0 |
| `max` as `vmlab-v8.5` | 28 | 163 | 68 |

  Our side starts with CNTFRQ_EL0 at 1 GHz against `max`, the frequency of
  that machine's timer (`Lead::resets`).

The mask of T4 as the report prints it, the same for both leaders:

```
T4: PSTATE and SPSR_EL1 compared under 0xf01003cf
T4: DBGWVR0_EL1 to DBGWVR3_EL1 compared and written under 0xfffffffffffffffc, the other bits 0x0
T4: OSDLR_EL1 compared and written under 0x0000000000000001, the other bits 0x0
T4: SCTLR_EL1 compared and written under 0x00000000070dd3bf, the other bits 0xc00800
T4: SPSR_EL1 compared and written under 0x00000000f03003df, the other bits 0x0
T4: VBAR_EL1 compared and written under 0xffffffffffffffe0, the other bits 0x0
T4: CSSELR_EL1 compared and written under 0x000000000000000f, the other bits 0x0
T4: FPCR compared and written under 0x0000000007f70000, the other bits 0x0
```

### What the lockstep found, and what was changed for it

- `max` sets PSTATE.BTYPE at `BLR` and `BR` (BTI cannot be turned off,
  M2b). The plain rounds compared PSTATE whole: they now use the mask of
  the leader, as the system rounds did.
- `max` saves BTYPE in SPSR_EL1 when an indirect branch lands on an
  instruction that faults, and the handler reads it with `MRS`: hence
  `Adopt::Masked`.
- With TCR_EL1.IPS of 42 to 48 bits `max` takes an output address above 40
  bits, where `vmlab-v8.5` (40 bits) has an address size fault. A strict
  walk stream now keeps IPS inside the PA size of its profile. The profiles
  of the two leaders run the 3d group's walks: 4K and 64K at 40 bits against
  `neoverse-n1`, 4K at 40 bits against `max` (the granules of
  `vmlab-v8.0`).
- An exception return to an illegal state at an address without memory:
  QEMU takes the instruction abort, our core took the Illegal Execution
  State exception first. The core now takes a failed fetch (PC alignment,
  instruction abort) before the illegal state (`exec.rs`, with a test).
  This is a change of the product CPU.
- An EL0 access to the IMPLEMENTATION DEFINED space trapped on `max` after
  a branch landed on an `MSR SCTLR_EL1` past its `AND`, with TIDCP set:
  hence the run-time check of T4.
- A stray branch of a system round ran the device tree that QEMU writes at
  the start of its RAM at every reset, with other seeds, while our copy of
  that RAM is from the first reset. Such a round now ends as at a PC outside
  the mirrored memory. This holds for the leader of phase 3d too.
- `max` returns to AArch32 at EL1, which the model does not have: such a
  return is not followed (2,043 of 18,335 system rounds).

### The proof

`just tcg-a64-lockstep <group> 100000 1 "" "" 3 <leader>` on helios, seed 1,
100,000 instructions per format class, every record of the group verified,
no difference. The group `mmu` counts system operations.

| Group | `neoverse-n1`: verified instructions, rounds | `max`: verified instructions, rounds | T3 rounds against `max` |
|---|---|---|---|
| `c1` | 1,439,552 in 71,359 | 1,439,552 in 71,359 | 15: ADDG, SUBG (MTE), SMAX, SMIN, UMAX, UMIN (CSSC) |
| `c2` | 1,901,403 in 4,600 | 1,901,403 in 4,600 | 0 |
| `fp` | 1,600,956 in 133,413 | 1,600,956 in 133,413 | 0 |
| `c7` | 5,403,024 in 450,252 | 5,403,024 in 450,252 | 0 |
| `loadstore` | 5,227,714 in 2,981,103 | 5,227,877 in 2,981,116 | 0 |
| `system` | 14,397,142 in 16,148 | 14,498,789 in 18,335 | 7: CBLO (CMPBR), STLURB (RCPC_IMMO) |
| `mmu` | 4,439,701 in 1,093 | 4,497,634 in 1,101 | 0 |

The runs of `c1`, `c2`, `fp`, `c7` and `loadstore` were on the commits
from a3d29f95 to d6e6d7a7 (`c1` against `max` on fa24139f, after the BTYPE
finding). The later commits touch only system rounds, walk streams and the
core's order of a fetch abort and the illegal state, which a plain round
never reaches: it ends at its first exception. `system` and `mmu` ran on cf118010, and
`system` against `neoverse-n1` on 32d78aba. No `--corpus-out`: a corpus
replays as `cortex-a53`.

### What this card does not do

- No set is turned on: `vmlab-v8.5` decodes and runs what `vmlab-v8.0` does.
- The 16K granule and 48 bits of physical address against `neoverse-n1`
  are card Y7. A first run at 48 bits with the 4K granule found an `LDP`
  that loads other data on the two sides (seed 1, group `mmu`, on
  d6e6d7a7); it is not looked at here.
- The walk test of card C8 keeps its own CPU (`QEMU_MAX_WALK`).

### The speed

The flat rows of the bench with the pin of #1205 (`just bench-run
interpreter aarch64 1 5 flat-a64` and `just bench-run jit aarch64 1 5
flat-a64`, pin `16-19`), before on b784e5ff (`next`) and after on 32d78aba,
medians of five repeats in seconds. The before tree was a `git archive` of
b784e5ff, which `bench/run.py` cannot name a commit for: its rows carry that
commit, set by hand. The `jit` rows of the after side say `dirty` because
the `interpreter` rows were written to the history file just before them.
The eight rows are in `hv/bench/history/aarch64.jsonl`.

| Backend | Workload | Before | After | Spread before / after |
|---|---|---|---|---|
| interpreter | `scalar_loop_300000000` | 2.395 | 2.349 | 0.722 / 0.160 |
| interpreter | `coremark_algorithms_1000` | 1.917 | 1.868 | 0.364 / 0.112 |
| jit | `scalar_loop_300000000` | 0.02772 | 0.02735 | 0.0206 / 0.0036 |
| jit | `coremark_algorithms_1000` | 0.08527 | 0.08951 | 0.0061 / 0.0121 |

Each change is inside the spread of the repeats of its side: the rows do
not move. The host ran the lockstep of another card at the same time, which
the spreads show. The one change of this card on a hot path is where the
check of the illegal state sits in `run_block_within`: one test of a flag
per block, as before.

### Sources read for this card

- The design of this card, this crate and its probe files; QEMU as a
  running program only (its ID registers, its answers to `MRS` and `MSR`,
  its instruction records). The layout of SCTLR_EL1 and SPSR_EL1 in Armv8.0
  and the order of a fetch abort before the Illegal Execution State
  exception as general knowledge of the architecture, the latter confirmed
  against the leader. No QEMU source, no Arm ASL, XML or pseudocode, no
  Unicorn (X1 to X3).

## Card Y3, #1325 (2026-11-29): ordered loads and stores, flags and SB

Scope: L2, L3, L9, N2, N9 and N13 of
`hv/docs/plans/phase-aarch64-v8x/DESIGN.md`, row Y3 of its cards.

### What changed

- **L2.** `LDLAR` and `STLLR` (LOR) are records of the classes of `LDAR`
  and `STLR` and take their lifter. `LDAPR` (`RCPCLoad`, LRCPC) is the load
  of `LDAR`: every load of this core is ordered already. `LDAPUR`,
  `LDAPURS*` and `STLUR` (LRCPC2) are records of `BaseLoadStoreUnscale` and
  take the unscaled lifter with the alignment rule of the ordered accesses
  on every memory (`loadstore::ordered_unscaled`).
- **L3.** `CFINV`, `RMIF`, `SETF8`, `SETF16` (FlagM), `AXFLAG` and `XAFLAG`
  (FlagM2) in `lift/flagm.rs`: each reads NZCV as four bits and writes the
  explicit kind of the lazy flag record. Pure IR.
- **L9.** `SB` does what `ISB` does here: nothing, and the block goes on.
  The design says "ends the block as `ISB` does", and `ISB` does not end
  its block on this core.
- **N2.** The rows `LORSA_EL1`, `LOREA_EL1`, `LORN_EL1`, `LORC_EL1` and
  `LORID_EL1`. `LORID_EL1` reads 0 (no region, no descriptor), and the four
  others read 0 and ignore a write, as both leaders answer (their probe
  files say `ones=0`). EL0 has no access.
- **N9, N13.** `State::dit` and `State::ssbs`: bit 24 and bit 12 of CPSR
  and of an SPSR, `MRS` and `MSR` of the registers `DIT` and `SSBS` (open
  to EL0), and `MSR DIT, #imm` and `MSR SSBS, #imm` (open to EL0, the bit
  is CRm<0>). An exception clears DIT and gives SSBS the value of
  SCTLR_EL1.DSSBS. A legal `ERET` takes both from SPSR_EL1, and a return to
  an illegal state leaves both as they are. The last two are what the
  leaders do (below).
- **Which model has what.** A row of `sysreg::ROWS` can name an ID field
  (`Row::requires`, `sysreg::IdField`), and an access is undefined on a
  model whose ID registers lack the field: LO for the LORegions registers,
  DIT, SSBS 2 for the registers and the `MSR` forms. A row with an ID field
  is never read inside a block (`reads_stored`). `vmlab-v8.5` sets TS 2
  (FlagM, FlagM2), LRCPC 2, SB 1, LO 1, DIT 1 and SSBS 2, and the decoder
  features LOR, RCPC, RCPC_IMMO, FLAGM, ALTFPCMP and SB.
  `QEMU_NEOVERSE_N1` gets the features LOR and RCPC, and its ID values have
  named SSBS 2 since card Y2, so our core now has SSBS there too.
  `vmlab-v8.0` decodes and runs every word as before: each of these words
  takes the Undefined Instruction exception on it (test `tests/v8x.rs`).
- **MSR DIT and MSR SSBS with an immediate** reach the record `MSR`: LLVM's
  PSTATE table gives them the features DIT and SSBS, which are no set of
  the decoder, so `MSRpstateImm4` refuses them and the word falls through to
  the fallback record. `lift::system::msr` sends op0 0, op1 3, CRn 4, Rt 31
  with op2 1 or 2 to the PSTATE trap, which refuses them on a model without
  the field. The decoder is unchanged for these words.
- **Constraints** (`tables/constraints.toml`, decoder regenerated with `just
  tcg-a64-generate`): `LDAPR` needs the bits 20 to 16 ones, and `CFINV`,
  `SB`, `AXFLAG` and `XAFLAG` need CRm zero. QEMU takes the Undefined
  Instruction exception otherwise (probes on QEMU 11.1.3: `38bfc141` runs,
  `38a0c141` and `38bec141` do not; `d500411f`, `d50331ff`, `d500415f` and
  `d500413f` do not). A refused `CFINV`, `SB`, `AXFLAG` or `XAFLAG` goes to
  the fallback record `MSR`, which is Undefined here: `tests/vectors.rs`
  now allows a fallback record where a constraint refuses LLVM's record.
- **T4.** Where the model has them, the compare of PSTATE and SPSR_EL1 and
  the write mask of SPSR_EL1 take DIT and SSBS, and the mask of SCTLR_EL1
  takes DSSBS (`Lead::pstate_mask`, `Lead::write_mask`). The mask as the
  report prints it against `max` (against `neoverse-n1` SPSR_EL1 is
  0xf03013df, without DIT):

```
T4: PSTATE and SPSR_EL1 compared under 0xf11013cf
T4: SCTLR_EL1 compared and written under 0x00001000070dd3bf, the other bits 0xc00800
T4: SPSR_EL1 compared and written under 0x00000000f13013df, the other bits 0x0
```

- **T5.** The registers that the leader has and the model does not: 16
  against `neoverse-n1` (was 22: SSBS and the five LORegions registers are
  ours now), 156 against `max` (was 163: DIT, SSBS and the five).
- **Snapshots.** A saved CPU records DIT and SSBS. A save from before this
  card has neither, and no LORegions rows: it restores, the rows that its
  model does not have at their reset (`SavedCpu::rows`), and a save of
  `vmlab-v8.5` without them is refused. The layout version stays 1.
- **The lockstep.** The generator takes the records of the leader's model
  (`Generator::features`, `stream::records_for`), and the follower names a
  record by the model's decoder. Two groups: `ordered` (the classes of
  `LDAR`, `STLR` and `LDUR` with `RCPCLoad`, run as the group `loadstore`)
  and `flags` (the flag classes with `B.cond` and `CSEL`). A class with no
  record of the leader's model drops out of a group. The system streams
  write `MSR SSBS, #imm` and `MSR DIT, #imm` where the model has them, and
  name the new rows as any other. The report counts the verified accesses
  of that state. `MSRpstatesvcrImm1` (SME) is in the class of `AXFLAG` and
  no round can verify it: the group `flags` does not ask for it.
- **K2.** `jitdiff::run_v8x` runs the images of `run` with the classes of
  this card four times as often, both CPUs `vmlab-v8.5`; `tests/jit.rs`
  runs 3,000 rounds plain and 1,000 with K3. `just tcg-a64-jit-diff ROUNDS
  SEED v8x` runs more.

### What the lockstep found, and what was changed for it

- QEMU's `max` clears PSTATE.DIT at an exception entry. Our core kept it.
  It now clears it (group `system`, seed 1).
- At an `ERET` to an illegal state `neoverse-n1` keeps PSTATE.SSBS as it
  was. Our core took it from SPSR_EL1. Now DIT and SSBS change only at a
  legal return.
- The should-be bits of `LDAPR`, `CFINV`, `SB`, `AXFLAG` and `XAFLAG`
  (above), found by `--probe` before the runs.
- A system round with a stray branch into the device tree at the start of
  QEMU's RAM ran an `STLURB` there (`19000000` at 0x40000208), which stored
  into QEMU's flash at 0x730, where our side has no memory. Before this card
  that word was Undefined on our side. A reset round that leaves its image
  for other memory now ends there also when the words agree
  (`follow.rs`), as card Y2 made it end when they differ.

### The proof

`a64_lockstep --group <group> --per-class 100000 --seed 1 --samples 3
--leader <leader>` on helios (the binary of `just tcg-a64-lockstep`),
QEMU 11.1.3, 100,000 instructions per format class, every record of the
group verified, no difference. K1: each run again with `VMLAB_HV_JIT=1`
(`JIT: on`, every instruction a compiled block of one instruction), with
the same result.

| Group | Leader | Interpreter: verified, rounds | JIT (K1): verified, rounds | T3 rounds |
|---|---|---|---|---|
| `ordered` | `neoverse-n1` | 402,924 in 200,360 | 402,915 in 200,360 | 0 |
| `ordered` | `max` | 402,860 in 200,619 | 402,868 in 200,672 | 0 |
| `flags` | `max` | 613,926 in 57,887 | 613,926 in 57,887 | 0 |
| `system` | `neoverse-n1` | 16,314,636 in 20,236 | 16,315,300 in 20,236 | 0 |
| `system` | `max` | 18,945,066 in 26,875 | 18,949,029 in 26,883 | 1: SMINWri (CSSC) |

The records of the group `ordered` against `max` (interpreter run):
`LDLARB` 13,059, `LDLARH` 12,524, `LDLARW` 12,473, `LDLARX` 12,148,
`STLLRB` 13,065, `STLLRH` 12,705, `STLLRW` 12,272, `STLLRX` 12,402, `LDAPRB`
26,125, `LDAPRH` 24,963, `LDAPRW` 24,945, `LDAPRX` 24,899, and in
`BaseLoadStoreUnscale` (100,001 with `LDUR` and `STUR`) `LDAPURBi` 3,110,
`LDAPURHi` 2,612, `LDAPURSBWi` 3,148, `LDAPURSBXi` 3,185, `LDAPURSHWi`
2,651, `LDAPURSHXi` 2,596, `LDAPURSWi` 2,495, `LDAPURXi` 2,277, `LDAPURi`
2,457, `STLURBi` 3,131, `STLURHi` 2,642, `STLURWi` 2,542, `STLURXi` 2,359.
Against `neoverse-n1` the class holds no LRCPC2 record (the leader has
LRCPC 1). The group `flags`: `RMIF` 102,729 (26,275 distinct encodings),
`SETF8` 51,489, `SETF16` 51,219, `AXFLAG` 49,986, `XAFLAG` 50,017, `CFINV`
51,256, `SB` 51,440, `B.cond` 103,070, `CSEL` and the rest 102,720.

The verified accesses of the new state in the group `system` against
`max` (interpreter run): `MSR DIT, #imm` 33,615, `MSR SSBS, #imm` 33,580,
`MRS DIT` 2,891, `MSR DIT` 2,966, `MRS SSBS` 2,842, `MSR SSBS` 3,086, and
for each of the five LORegions registers about 2,900 `MRS` and 3,000 `MSR`
(the writes of `LORID_EL1` are Undefined on both sides). Against
`neoverse-n1`: `MSR SSBS, #imm` 36,709, `MRS SSBS` 1,597, `MSR SSBS` 1,836,
and about 1,700 to 1,900 `MRS` and `MSR` of each LORegions register. That
leader has no DIT: the streams write no `MSR DIT, #imm`, and its 1,725
`MRS DIT` and 1,850 `MSR DIT` are Undefined on both sides.

The 3d groups against the later leaders after the change of the model
(the PSTATE mask with DIT and SSBS, the records of LRCPC2 in `loadstore`
against `max`): `c1` 1,439,552 in 71,359 against both, with the 15 T3
rounds of card Y2 against `max`; `c2` against `max` 1,901,403 in 4,600;
`mmu` 4,439,701 in 1,093 against `neoverse-n1` and 4,497,634 in 1,101
against `max`, the counts of card Y2; `loadstore` 5,227,667 in 2,980,526
against `neoverse-n1` and 5,227,810 in 2,981,302 against `max`, where the
class `BaseLoadStoreUnscale` now holds the thirteen LRCPC2 records too
(2,349 to 3,302 each). No T3 round in `c2`, `mmu` and `loadstore`.

Runs and commits: `ordered` on d3381042, `flags` on 42d74df5, `system`
against both leaders on fe193bc0, `c1`, `c2`, `mmu` and `loadstore` on
dfda7f81. The later commits change only the system rounds of the harness
and what the report prints. No `--corpus-out`: a corpus replays as
`cortex-a53`.

K2 in `ci::check`: `tests/jit.rs`
`compiled_blocks_of_the_y3_sets_leave_what_the_interpreter_leaves`, seed
0x3e0a53. The unit tests of `tests/v8x.rs` run every lifter of the card on
the interpreter, the JIT and the JIT with K3, and the flags of the six
instructions against a model of them written a second time, for the 16
values of NZCV, both from the flag slots and from flags that the block set.

### What this card does not do

- No other set of the design is turned on. LSE (Y4), half precision and the
  other AdvSIMD sets (Y8), and the system features of section N but N2, N9
  and N13 (Y6, among them the unaligned ordered accesses of LSE2: N10) are
  later cards. `vmlab-v8.5` is still not selectable outside tests (Q1).
- Nothing here takes a time that depends on data, so DIT is a stored bit,
  and this core does not speculate, so SSBS and `SB` change nothing else.

### The speed

The flat rows of the bench with the pin of #1205 (`just bench-run
interpreter aarch64 1 5 flat-a64` and `just bench-run jit aarch64 1 5
flat-a64`, pin `16-19`), before on 73fa841e (`next`, a worktree) and after
on fe193bc0, medians of five repeats in seconds. The eight rows are in
`hv/bench/history/aarch64.jsonl`. The rows of the before side and the `jit`
rows of the after side say `dirty`, because a first run of the same
commands had written the history file of that tree. That first run, with
four lockstep runs of this card on the host, gave the same picture.

| Backend | Workload | Before | After | Spread before / after |
|---|---|---|---|---|
| interpreter | `scalar_loop_300000000` | 2.393 | 2.327 | 0.164 / 1.092 |
| interpreter | `coremark_algorithms_1000` | 1.907 | 1.849 | 0.100 / 0.063 |
| jit | `scalar_loop_300000000` | 0.02594 | 0.02620 | 0.00074 / 0.00062 |
| jit | `coremark_algorithms_1000` | 0.08084 | 0.08072 | 0.00091 / 0.00452 |

Each change is inside the spread of the repeats of its side: the rows do
not move. The host had a load average of 7. Nothing of this card is on a hot path: the new lifters run at
a translation, and the checks of an ID field run at a trapped `MRS` or
`MSR`, an exception entry and an `ERET`.

### Sources read for this card

- The design of this card, this crate, its probe files, and the LLVM tables
  (S1). The meaning of `CFINV`, `RMIF`, `SETF8`, `SETF16`, `AXFLAG`,
  `XAFLAG`, `SB`, the ordered loads and stores, PSTATE.DIT and PSTATE.SSBS
  as general knowledge of the architecture's public descriptions (3d:Q1),
  each confirmed by the leaders. QEMU as a running program only. No QEMU

## Card Y4, #1326 (2026-11-29): the LSE atomics

Scope: L1 and the stress test of T6 of
`hv/docs/plans/phase-aarch64-v8x/DESIGN.md`, with the measurement that B4 and
card Y5 take as their input.

### What changed

- **L1.** The four format classes `BaseCAS`, `BaseCASP`, `BaseLDOPregister`
  and `BaseSWP` (168 records) have lifters (`lift/atomic.rs`). Each is one
  access that reads and writes: the IR event `AtomicMemory` (address, two
  operands, size, an operation code that the frontend names, the old value
  as its result). It has no inline code in a block: like an exclusive access
  it runs on the Rust path of `exec.rs` (`Access16::Atomic`), which compiled
  code calls as it calls that path for the exclusives. That is the helper of
  the design. The acquire and release forms are the plain ones, because
  each atomic is a locked instruction of the host, a full barrier. The plain
  accesses of a CPU are not all in order: an x86 host lets a load go ahead of
  an earlier store of another address, so `STLR`, `DMB` and `DSB` need a fence
  of the host (cards #1522, #3288 and #3410). An atomic asks for the
  alignment of its whole size on every memory, the pair of `CASP` too (no
  LSE2, N10). Its permission and its faults are those of a store, also for a
  compare that fails and writes nothing. It keeps the exclusive mark of its
  CPU as a store of that CPU does, and a write into a page of translated
  code leaves the block and runs the instruction alone, as a store does.
- **The `Memory` trait** has `atomic(address, bytes, op, operand)`, the
  operation as the value `Rmw`. The default is a loop of a read and
  `compare_and_store`. A compare that fails confirms its old value with a
  `compare_and_store` of that value onto itself, so a 16-byte value read in
  two parts is never reported torn. The memory of a machine
  (`GuestBus`) makes it one host operation where `compare_and_store` makes
  its compare and exchange: `lock xadd` for `LDADD`, `xchg` for `SWP`, `lock
  cmpxchg` for `CAS` and a loop of it for the others, with the stamps of a
  page of code moved as for any write. 16 bytes (`CASP` of X registers)
  take the loop of the default over `cmpxchg16b`.
- **The models.** `vmlab-v8.5` has the set `LSE` and
  `ID_AA64ISAR0_EL1.Atomic = 2` (`0x0021_1120`). `qemu-neoverse-n1`, the CPU
  that our core runs as against that leader, has `LSE` too. `vmlab-v8.0`
  does not change (B1).
- **The lockstep.** The group `atomic` (also `y4`) runs the four classes as
  the group `loadstore` runs its own, with the memory writes compared. One
  `CAS` or `CASP` in two has a load of its compared register from its base
  just before it, so that both outcomes are common. Three places decoded
  with the 3d features alone and now decode with those of the leader's CPU:
  the stream generator, `stream::records_of` (the sets of `vmlab-v8.5`) and
  the follower's record of a verified instruction. Without that, every
  word of a set after v8.0 was made as an unconstrained word and never
  verified. A corpus entry of an LSE word replays on `qemu-neoverse-n1`
  (`corpus::replay`), so `--corpus-out` is allowed for this group against
  that leader.
- **The bench.** `bench/run.py --cpu-model` writes `cpu_model` into the
  machine description of an aarch64 vmlab-hv run and into the `env` of its
  rows. The JIT report line counts the atomics of each vCPU (`machine: ...
  N atomics`), and `bench/lib.py` reads that count when the line has it.

### `3d:O3` against `neoverse-n1`

`just tcg-a64-lockstep atomic 100000 1 "" <corpus> 3 neoverse-n1` on
d453d65d: 495,331 instructions verified in 191,487 rounds, no difference,
94 s. The registers, V0 to V31, FPSR, FPCR and the memory are compared
after every instruction.

| Format class | Instructions verified |
|---|---|
| `BaseCAS` | 100,549 |
| `BaseCASP` | 100,005 |
| `BaseLDOPregister` | 100,470 |
| `BaseSWP` | 100,446 |

- Every one of the 168 records was verified, the least often `LDUMINW`
  with 722. The total holds the loads put before a `CAS`.
- Memory: 289,758 of the verified instructions wrote memory, 1,435,725
  bytes, every byte compared. `CAS` and `CASP`: 88,842 wrote and 111,712
  found another value.
- "Undefined on one side only": 0. In 560 rounds both sides took the
  Undefined Instruction exception at the same word (the words made without
  the constraints, one in 200).
- How the rounds ended: 144,411 at an access that reaches QEMU's flash or
  devices (not compared, as for `loadstore`), 35,911 at an access that is
  not aligned to its size on both sides, 10,605 at an access outside the
  memory on both sides, 560 undefined on both sides.
- No executed phase: the traces of the template boots are of
  `cortex-a53`, which has no LSE. Card Y9 adds the executed encodings (T7).
- `tests/corpus/y4.txt`: 3 verified instructions of each record from this
  run, which `just ci::check` replays without QEMU.

The same run with `VMLAB_HV_JIT=1` (K1 of 3e: every instruction a compiled
block of one instruction, its atomic reached from compiled code): 495,312
instructions verified in 191,505 rounds, no difference, 86 s, each class
above 100,000. A first pair of runs on cdbfee35, whose generator threw one
coin more for every word, had the same result (495,500 and 495,526
instructions, no difference).

### T6: the stress test

`lse_stress` in `vmlab-hv-vmm` (`vcpu/emulated_tests.rs`): 2 or 4 CPUs of
`vmlab-v8.5` on as many host threads over the memory of a machine
(`GuestBus`, the host operations above). Each round adds one to a counter
with `LDADD`, takes a lock made of `CASA`, adds one to a second counter
with a plain load and store under it, and gives the lock back with a
`SWPL` that must find its own token there. Both counters must end at
threads times rounds, and the lock at zero. `just ci::check` runs the four
configurations with 20,000 rounds. The proof, with
`VMLAB_HV_Y4_ROUNDS=10000000` (10 million rounds on each CPU) and
`cargo test --release`, on cdbfee35:

| CPUs | Interpreter | JIT, chained |
|---|---|---|
| 2 | passed, 2.68 s | passed, 1.22 s |
| 4 | passed, 5.82 s | passed, 4.73 s |

No increment was lost, no CPU found another token in the lock, and each
CPU counted at least three atomics a round.

### The measurement for B4 and Y5

`bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 2,4 --repeats 3
--guest debian-13 --cpu-model <model>`, the JIT on, one release `vmlab-hv`
of cdbfee35, the bench's own pin, template 13.20261001.0, AAVMF of
`qemu-efi-aarch64=2026.08+ds-2`. "LSE on" is `vmlab-v8.5`, "LSE off" is
`vmlab-v8.0`: at this commit the two models differ only in the set LSE and
its ID field. Two rounds, in the order off, on, then on, off. The table is
the median of the six samples of each cell, with the spread. The 32 rows are
in `hv/bench/history/aarch64.jsonl`, with `env.cpu_model`.

| vCPUs | Workload | LSE off | LSE on | Spread off / on |
|---|---|---|---|---|
| 2 | `boot_to_agent_ready` (s) | 25.24 | 24.32 | 2.32 / 16.62 |
| 2 | `sha256_256M` (s) | 0.97 | 0.935 | 0.12 / 0.29 |
| 2 | `xz_9_32M` (s) | 2.26 | 2.115 | 0.67 / 0.19 |
| 2 | `boot_mips` | 730.5 | 755.6 | 71.4 / 308.1 |
| 4 | `boot_to_agent_ready` (s) | 23.62 | 24.29 | 2.82 / 3.97 |
| 4 | `sha256_256M` (s) | 0.90 | 0.90 | 0.41 / 0.10 |
| 4 | `xz_9_32M` (s) | 2.21 | 2.225 | 0.24 / 0.21 |
| 4 | `boot_mips` | 818.5 | 832.6 | 92.6 / 366.3 |

- The guest uses the set: with LSE on, the last JIT report of a vCPU counts
  3.7 to 10.3 million atomics and 780 to 142,000 exclusive stores. With LSE
  off it counts no atomic and 4.5 to 10.1 million exclusive stores. Linux
  patches its atomics to LSE at boot, and the user space of Debian 13 picks
  them by `HWCAP_ATOMICS`.
- The boot to agent ready is 3.7 % shorter at 2 vCPUs and 2.8 % longer at 4,
  each inside the spread of the samples (the largest: one boot of 40.8 s at
  2 vCPUs with LSE on). `sha256` and `xz` run one
  user thread with few atomics and do not move.
- What this gives B4: LSE in the `virt` CPU would bring no measured speed
  at 2 and 4 vCPUs. What it gives Y5: the helper is not a cost that the boot
  shows. An atomic leaves compiled code for the Rust path once, as the
  `LDXR` and the `STXR` of the loop that it replaces each did, so the guest
  makes about half the calls that it made, and the rows do not ask for the
  inline forms of Y5.

### The speed of the flat images

The flat rows with the pin of #1205 (`bench/run.py --backend interpreter`
and `--backend jit`, `--vcpus 1 --repeats 5 --guest flat-a64`, pin `16-19`
both times), before on 73fa841e (`next`) and after on cdbfee35, medians in
MIPS. The eight rows are in `hv/bench/history/aarch64.jsonl`. The `jit` rows
say `dirty` because the `interpreter` rows were written to the history file
just before them, and the after rows also because the Debian rows were.

| Backend | Workload | Before | After |
|---|---|---|---|
| interpreter | `scalar_loop_300000000` | 135.14 | 131.77 |
| interpreter | `coremark_algorithms_1000` | 132.54 | 133.82 |
| jit | `scalar_loop_300000000` | 11,629 | 11,679 |
| jit | `coremark_algorithms_1000` | 3,017 | 3,077 |

Each change is inside the spread of the repeats of its side: the rows do not
move. The images have no atomic. The one change on their path is a larger
`Access16`, which only the 16-byte and exclusive accesses use.

### What this card does not do

- Inline emitter forms for the atomics: card Y5, which these rows do not
  ask for.
- LSE2 (N10): an atomic that is not aligned to its size takes the alignment
  fault, as on `neoverse-n1`. Card Y6.
- The order of the atomics of several CPUs is the order of the host's
  sequentially consistent operations. The leader runs one vCPU, so the
  stress test carries that proof (T9).
- A finding left open: with the coin above thrown for every word
  (cdbfee35), the streams of `tests/jit.rs` were other streams, and K2 and
  K3 failed at seed `0x3e0014` round 811 and seed `0x3e0001` round 871. A
  compiled block that holds no atomic, on `vmlab-v8.0`, left at a data
  abort with the address word of K3's poison (`0x6b33dead6b33dead`), where
  the interpreter's block left at the same instruction with the address 0,
  after an exclusive store that did not write. This card does not change
  that path. d453d65d keeps the old streams, which pass. Card #1521
  closes it: the instruction was an `LD2R` after `MOVK x0, #0x6737`, whose
  alignment guard folds to a constant, so the lowering computed the address
  of the fault after the guard that reads it. The guard of an alignment
  exit now roots that address, and `tests/jit.rs` runs the streams of the
  coin thrown for every word.

### Sources read for this card

- The design of this card, this crate, the generated tables of the four
  format classes (S1), and QEMU as a running program (S6, the lockstep). The
  semantics of `CAS`, `CASP`, `LDADD` to `LDUMIN` and `SWP` are general
  knowledge of the instruction set, checked against the leader. No QEMU
  source, no Arm ASL, XML or pseudocode, no Unicorn (X1 to X3).

## Card Y6, #1327 (2026-11-29): the system features of v8.1 to v8.5

Scope: N1, N3, N6, N7, N8, N10, N11, N12, N14 and N15 of
`hv/docs/plans/phase-aarch64-v8x/DESIGN.md`, each with its ID field in
`vmlab-v8.5`, and the measurement of R3.

### What changed

- **The model.** `sysreg::Extensions` names the system features of a CPU
  model, and `CpuModel::extensions` holds them. `V8_5` has
  `V8_5_EXTENSIONS` (all ten rows), `QEMU_NEOVERSE_N1` has PAN with
  `AT S1E1RP`, HPDS, UAO, DPB and RAS (what that Armv8.2 leader names, T1),
  every other model none. A row of the register table can name the
  extensions that it needs (`Row::needs`): on a model without them an access
  is undefined, as without a row. `vmlab-v8.0` changes in nothing that a
  guest sees (B1): `tests/v8x_system.rs` takes every new instruction and register
  as undefined on it.
- **The ID fields of `vmlab-v8.5`.** ID_AA64PFR0_EL1 RAS 1;
  ID_AA64ISAR0_EL1 TLB 2; ID_AA64ISAR1_EL1 DPB 2 and SPECRES 1;
  ID_AA64MMFR1_EL1 HPDS 1 and PAN 2; ID_AA64MMFR2_EL1 UAO 1, AT 1 (LSE2),
  IDS 1 and E0PD 1.
- **N1 PAN.** `State::pan`, CPSR and SPSR bit 22, `MSR PAN, #imm` (LLVM gives
  the PSTATE form to a feature the decoder does not select, so the `MSR`
  lifter takes op0 0, CRn 4, Rt 31 as the PSTATE forms), the register `PAN`,
  set at an exception unless SCTLR_EL1.SPAN, and `AT S1E1RP` and
  `AT S1E1WP`. The check: a need of a privileged data access carries
  `mmu::PAN`, and `mmu::allows` refuses a page that EL0 can read. The
  softmmu TLB holds the rights for both values of PAN (the need decides). The
  fast TLB of compiled code holds EL1 rights as filled: while PAN is set no
  entry of a page of EL0 goes into its EL1 tables, and a change of PAN to set
  drops those that went in while PAN was clear, and no other (`Mmu::set_pan`,
  `Mmu::note_fill`, card #2980). The jump cache keeps its entries.
- **N3 HPDS.** The walk acted on HPD0 and HPD1 already (as QEMU's
  `cortex-a53` does, card C8). The field, and the streams that set the bits.
- **N6 UAO.** `State::uao`, bit 23, `MSR UAO, #imm`, the register `UAO`,
  cleared at an exception. `Context::uao` (EL1 and UAO): `LDTR` and `STTR`
  are lifted as accesses of EL1.
- **N7 DPB, DPB2.** `DC CVAP` and `DC CVADP` translate their address, and
  fault as a read of the cache line: FAR_EL1 the first byte of the line, no
  cache maintenance bit, WnR clear (found against both leaders). EL0 runs
  them with SCTLR_EL1.UCI.
- **N8 RAS.** `ESB` was a NOP in the hint space already. ERRIDR_EL1 reads 0,
  DISR_EL1 is stored. DISR_EL1 is not a compared register: it is not in the
  plugin API of `cortex-a53`.
- **N10 LSE2.** In a block lifted without `Context::strict`, an ordered
  load or store (`LDAR`, `STLR` and their sizes) that is not aligned faults
  only where it leaves its aligned 16 bytes and SCTLR_EL1.nAA is clear, and
  that fault comes before the walk (`Builder::require_lse2`). Device memory
  and SCTLR_EL1.A still ask the alignment. The exclusives keep theirs.
- **N11 TLBI.** The outer-shareable forms (CRm 1) and the range forms (CRm
  2, 5, 6) of the EL1&0 regime. `Invalidation::Range` carries the register
  to the other CPUs; `mmu::range_of` decodes TG, SCALE, NUM and the base
  (sign-extended from its top bit); `Mmu::flush_range` drops page by page up
  to 512 pages of 4K and everything past that or for TG 0.
- **N12 IDS.** An `MRS` of the ID space that EL0 may not make traps with
  class 0x18, and an `MRS` at EL1 of an encoding of the space without a
  register traps too, as on QEMU's `max`. An `MSR` stays undefined.
- **N14 SPECRES.** `CFP`, `DVP` and `CPP RCTX` do nothing, and trap at EL0
  without SCTLR_EL1.EnRCTX.
- **N15 E0PD.** An access of EL0 (also `LDTR`, an EL0 fetch and
  `AT S1E0R/W`) to a half with TCR_EL1.E0PDx faults at level 0 before the
  walk and before the alignment that Device memory asks. A TLB entry in such
  a half carries no EL0 right, but keeps `flag::E0PD_USER` for PAN.
- **The lockstep.** The T4 masks of a model grow with its extensions
  (`lead::meaning_of`): SPAN, nAA and EnRCTX in SCTLR_EL1, PAN and UAO in
  PSTATE and SPSR_EL1, printed as `0x078dd7ff` and `0xf0d003cf` against
  `max`. The streams of a profile with extensions name them (`Profile::extensions`):
  PAN and UAO writes, SPAN clear and nAA in SCTLR_EL1, HPD and E0PD in
  TCR_EL1, `AT S1E1RP/WP`, `DC CVAP/CVADP`, SPECRES, the outer-shareable and
  range `TLBI` (a range also invalidates a changed descriptor, so a wrong
  range shows as a stale translation), and the ordered accesses with LSE2.
  The test `the_streams_of_a_later_leader_name_the_system_features_of_the_model`
  holds that every one of them is in the streams against `max`.
- **The bench.** `bench/run.py --cpu-model` writes the CPU model into the
  machine description of an aarch64 vmlab-hv run and into the row.
- **T5.** The counts of `every_register_that_answers_otherwise_has_its_reason`:
  `neoverse-n1` 28, 18, 0 (was 28, 22, 0) and `max` 28, 159, 40 (was 28,
  163, 68). PAN, UAO, ERRIDR_EL1 and DISR_EL1 agree now, and IDS makes 28
  encodings of the ID space agree with `max`.

### What the lockstep found, and what was changed for it

- An illegal exception return keeps PSTATE.PAN and UAO on QEMU's `max`; the
  core takes them from SPSR_EL1 on a legal return only.
- LSE2: an ordered access inside 16 bytes does not fault, nAA lets one that
  leaves them through, and the fault of one that leaves them with nAA clear
  comes before the walk. A first version had nAA the other way round.
- `DC CVAP` translates and faults (see N7).
- PAN sees a page of EL0 that E0PD took away from EL0.
- E0PD comes before the alignment fault of Device memory.
- Harness: our PSTATE is compared under the mask of the leader too, as the
  leader's is (bit 13, which our core keeps from an illegal return as
  QEMU's `cortex-a53` does, differed with `max`); a stream makes no access
  to the first `window::LOW` bytes of the RAM through a block larger than
  the window, where QEMU writes its device tree again at every reset with
  other seeds (an `LD4R` against `neoverse-n1` read it). The follower names
  our walk and our SCTLR_EL1 at more kinds of difference.

### The proof

`just tcg-a64-lockstep <group> 100000 1 "" "" 3 <leader>` on helios (QEMU
11.1.3), seed 1, on e13eb614, every record of the group verified, no
difference. The group `mmu` counts system operations.

| Group | Leader | Verified instructions | Rounds | Time |
|---|---|---|---|---|
| `system` | `max` as `vmlab-v8.5` | 20,600,095 | 26,157 | 127 s |
| `system` | `neoverse-n1` as `qemu-neoverse-n1` | 20,540,246 | 23,102 | 290 s |
| `mmu` | `max` as `vmlab-v8.5` | 5,625,951 (100,065 `SYSxt`) | 1,287 | 57 s |
| `mmu` | `neoverse-n1` as `qemu-neoverse-n1` | 4,506,619 (100,072 `SYSxt`) | 1,102 | 85 s |

The nine classes of `system` against `max`: `ExceptionGeneration` 204,411,
`UDFType` 276,282, `SpecialReturn` 1,338,862, `HintI` 143,286,
`SystemNoOperands` 283,895, `CRmSystemI` 166,973, `MRSI` 4,071,365, `MSRI`
3,696,930 (the PSTATE forms of PAN and UAO decode as `MSR` and are counted
here), `MSRpstateImm0_15` 100,005. Against `max` 8 rounds ended at a word of
a feature outside the model (T3: `CBLO`, `SMIN`, three `STLURB`, `SUBG`) and
262 at a write of a bit outside the mask (T4). In the `mmu` round against
`max` both sides took 28,078 permission faults, 26,319 translation faults
and 9,147 alignment faults of data, and 2,974 trapped system instructions.

`cargo test -p vmlab-hv-tcg-aarch64` on helios: every test passes, with the
nine tests of `tests/v8x_system.rs` (each feature on `vmlab-v8.5`, its absence on
`vmlab-v8.0`, interpreter and JIT, the drop of the fast TLB at PAN) and the
unit tests of `mmu::range_of` and `mmu::allows`.

### R3: the cost of PAN, and the boot rows before and after N1

`python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus <n> --repeats
3 --guest debian-13 --suite boot --cpu-model <model>` on helios, on
a98cc054, the JIT on. "Before N1" is `vmlab-v8.0`, which has none of the
features of this card; "after" is `vmlab-v8.5` with all of them, PAN among
them. Debian 13 boots to agent ready on `vmlab-v8.5`, and its kernel runs
with PAN: 813,121 changes of PSTATE.PAN by the last JIT report of the vCPU
at 1 vCPU (232,503 and 283,056 on the two vCPUs of a 2-vCPU boot, at their
first reports), and **no drop of the fast TLB**. Linux enters the kernel with
PAN set (SPAN clear) and reaches the pages of a process through `LDTR` and
`STTR`, so no EL1 entry of a page of EL0 goes into the fast TLB while PAN is
clear, and `Mmu::set_pan` never drops it. The rows (medians of three, in the
history file):

| vCPUs | Workload | `vmlab-v8.0` | `vmlab-v8.5` |
|---|---|---|---|
| 1 | `boot_to_agent_ready` (s) | 32.17 (30.73, 32.27, 32.17) | 32.85 (32.69, 32.85, 40.51) |
| 1 | `boot_mips` | 564.47 | 548.69 |
| 2 | `boot_to_agent_ready` (s) | 29.46 (25.02, 29.46, 33.27) | 25.13 (28.23, 25.13, 24.89) |
| 2 | `boot_mips` | 625.29 | 729.60 |

The differences are inside the spread of the repeats on a shared host (a load
average of 11 to 14). PAN costs no measured boot time, so R3 does not hold
the field back. The rows carry the commit by hand: the bench ran in a copy of
the checkout without `.git`.

### The speed

The flat rows with the pin of #1205 (`python3 bench/run.py --backend
<interpreter|jit> --arch aarch64 --vcpus 1 --repeats 5 --guest flat-a64`,
pin `16-19`), before on e260fd28 (`next`) and after on a98cc054, medians of
five repeats in seconds:

| Backend | Workload | Before | After | Spread before / after |
|---|---|---|---|---|
| interpreter | `scalar_loop_300000000` | 2.283 | 2.255 | 0.349 / 0.151 |
| interpreter | `coremark_algorithms_1000` | 1.921 | 1.807 | 0.092 / 0.274 |
| jit | `scalar_loop_300000000` | 0.02714 | 0.02601 | 0.00028 / 0.00022 |
| jit | `coremark_algorithms_1000` | 0.08351 | 0.08063 | 0.0016 / 0.0018 |

No row is slower. The hot paths that this card touches are the permission
test of a TLB hit (`mmu::allows`, one more `and` without a branch) and one
test of PSTATE.PAN in the need of a data access.

### What this card does not do

- No machine of vmlab asks for `vmlab-v8.5` (Q1, card Y9).
- N2, N9 and N13 (LOR, DIT, SSBS) are card Y3. At the merge with Y3 every
  ordered access takes the rule of LSE2 (`require_ordered_alignment` in
  `lift/loadstore.rs`): `LDAR`, `STLR`, `LDAPR`, `LDAPUR`, `STLUR`, `LDLAR`
  and `STLLR`. Both cards keep their own way of naming a feature of a model
  (`Extensions` here, `IdField` in Y3), and a register row has both.
- LSE2 also names 16-byte single-copy atomicity of `LDP` and `STP` inside 16
  bytes. A single vCPU cannot show it, and the lockstep runs one; more than
  one vCPU depends on how `Memory` moves 16 bytes, which this card did not
  change.
- The `mmu` group runs the 4K granule against `max` (the granules of
  `vmlab-v8.0`), so the range `TLBI` scales by the 16K and 64K granules only
  against `neoverse-n1` (4K and 64K) and in `mmu::range_of`; the 16K granule
  is card Y7 (K4).

### Sources read for this card

- The design of this card, this crate, its probe files and QEMU as a running
  program only (its answers to `MRS` and `MSR`, its instruction records and
  its exceptions). The layout of PSTATE, SPSR_EL1, SCTLR_EL1, TCR_EL1, the ID
  registers, the `TLBI` range operand and the encodings of the system
  instructions as general knowledge of the public register formats;
  everything the core does at an exception, a return or a fault was settled
  against the two leaders. No QEMU source, no Arm ASL, XML or pseudocode, no
  Unicorn (X1 to X3).

The logs of the four lockstep runs are on helios under
`/home/vmlab/src/stc/b1327/kept/`.

## Card Y8, #1328 (2026-11-29): half precision and the remaining AdvSIMD and crypto sets

Scope: L4 to L8 of `hv/docs/plans/phase-aarch64-v8x/DESIGN.md`, the sets
I2, I4 to I9 and I14 of M1, with the proof of row Y8.

### What changed

- **The model.** `sysreg::V8_5` has the sets of card Y8
  (`sysreg::Y8_SETS`: FullFP16, FP16FML, RDM, DotProd, SHA3, JS,
  ComplxNum, FRInt3264) and their ID fields: FP and AdvSIMD 1 in
  `ID_AA64PFR0_EL1` (`0x110011`), RDM 1, SHA2 2, SHA3 1, DP 1 and FHM 1 in
  `ID_AA64ISAR0_EL1` (`0x0001_1001_1001_2120`), JSCVT 1, FCMA 1 and FRINTTS 1
  in `ID_AA64ISAR1_EL1` (`0x1_0001_1000`). `QEMU_NEOVERSE_N1` has the three
  of them that `neoverse-n1` has (half precision, RDM, DotProd), so that
  leader leads them (T1). `vmlab-v8.0` is unchanged (B1).
- **FPCR.FZ16.** `sysreg::fpcr_mask(features)`: a model with half precision
  keeps bit 19 of a write to FPCR (`MSR`, and the lifted `MSR FPCR` through
  `Builder::features`, which the translator sets from the model). The
  lockstep streams set FZ16 one time in four against a leader whose model
  has half precision.
- **L4.** The scalar FP lifters take the half-precision records (the
  `H` forms of the 16 scalar FP classes). `build.rs` compiles the `f16`
  operations of SoftFloat 3e into the wrapper; `helpers/fp.rs` runs half
  precision through the same code with FZ16 (`flushes`), not FZ; the
  conversions between formats (`FCVT`, `FCVTL`, `FCVTN`) ignore FZ16. A
  conversion from an integer or fixed-point value to half precision rounds
  once through `round_to_half` (the division by a power of two is not exact
  there). `FJCVTZS` (`fp::javascript_convert`, `FP_JAVASCRIPT`) and the four
  `FRINT32/64` forms (`Unary::Round32ToZero` and the three others) are new.
- **L5.** The AdvSIMD lifters take the 14 classes that FullFP16 adds records
  to, with lanes of 16 bits in `helpers::simd::eval`: the half-precision
  group "three same" (a three-bit opcode and `a` in bit 23), "two-register
  miscellaneous", across lanes and pairwise (`U` clear), by element (index
  `H:L:M`, four bits of `Rm`), shifts to and from fixed point, and `FMOV`
  of an immediate. `FMLAL` and `FMLSL` and their "2" and by-element forms
  are `Op::FMlal` and `Op::FMlsl` (`fp::vector::mul_add_long`).
- **L6.** `SQRDMLAH` and `SQRDMLSH` (vector, scalar, by element) as
  `Op::SQRDMlaH` and `Op::SQRDMlsH`, saturated once into FPSR.QC; `SDOT` and
  `UDOT` (vector, by element) as `Op::SDot` and `Op::UDot`.
- **L7.** `FCADD` and `FCMLA` (vector, by element) on half, single and
  double lanes as `Op::FCAdd` and `Op::FCMla` with the rotation in quarter
  turns (`helpers::simd::complex`). A negated operand is negated before the
  operation, so a NaN taken from it has the other sign.
- **L8.** `helpers/sha3.rs`: `EOR3`, `BCAX`, `RAX1`, `XAR`, `SHA512H`,
  `SHA512H2`, `SHA512SU0` and `SHA512SU1`, one pure helper each, lifted by
  `lift::crypto::lift_sha3`.
- **The lockstep.** The stream generator and the follower decode with the
  sets of the leader's model (`stream::records_for`, `Generator::decode`).
  New groups of `just tcg-a64-lockstep`: `v8x-simd` (the nine AdvSIMD
  classes of RDM, DotProd, FHM and FCMA), `sha3` and `y8` (both). Half
  precision, FRINTTS and JSCVT are records of the classes of `fp` and
  `simd`, which a leader with them now runs. A class that the leader's model
  has no record of is left out with a line in the report.
- **K2.** `jitdiff::run_v8x` and `just tcg-a64-jit-diff <rounds> <seed>
  v8x`: the block differential on `vmlab-v8.5` over the FP, AdvSIMD, crypto,
  `v8x-simd` and `sha3` classes. `tests/jit.rs` runs 3,000 rounds of it in
  `ci::check`.

### What QEMU's `max` does that this core now does too

- FZ16 flushes a denormal half-precision operand to zero and raises **no
  IDC** (`FMLSL2`, `FCMLA` and `FMLAL2` rounds of seed 1 with FZ16 set and
  FPSR clear before: QEMU 0x01, ours 0x81). `fp::operand` sets IDC only for
  single and double precision. The architecture may say otherwise. QEMU is
  the oracle (3d:P2).
- `FMLAL` and `FMLSL` flush their half-precision factors by FZ16 the same
  way (the product of a denormal factor and `-2.07` left the addend as it
  was on QEMU).
- `FJCVTZS` of a denormal that FZ flushed gives 0 with Z clear (and IDC).

### The proof

TestFloat (T6): `just tcg-a64-testfloat 1 <sample>` on helios with the
`f16` functions added to the cases (`oracle::testfloat::cases`, 249 runs):
76,478,736 test cases the same, 286,752 not compared (the NaN order of a
fused multiply-add, as before), no difference. `tests/testfloat.txt` is the
new sample (16 per run, 3,989 lines), which `ci::check` replays.

FIPS (T6): `helpers::sha3::tests` compute SHA-512 of "abc" and of the empty
message with the four SHA-512 instructions as a guest does (the schedule
with `SHA512SU0` and `SHA512SU1`, two rounds at a time with `SHA512H` and
`SHA512H2`), and SHA3-256 of "" and "abc" with Keccak-f[1600] made of
`EOR3`, `RAX1`, `XAR` and `BCAX`. Both give the published digests.

`3d:O3`: `a64_lockstep --per-class 100000 --seed 1 --samples 3` on helios
(QEMU 11.1.3), on commit 528ce64f, every record of the model in each class
verified, V0 to V31, FPSR and FPCR compared before every instruction, FPCR
in each of the four rounding modes with FZ, DN, AHP and FZ16 one time in
four. Every round ended at its budget: no Undefined on either side, no T3
word.

| Leader | Group | Verified instructions | Rounds | Seconds |
|---|---|---|---|---|
| `max` | `fp` (scalar FP with half precision, FRINTTS, JSCVT) | 1,600,968 | 133,414 | 67 |
| `max` | `simd` (AdvSIMD with half precision and FRINTTS) | 4,702,860 | 391,905 | 183 |
| `max` | `y8` (RDM, DotProd, FHM, FCMA, SHA3, SHA512) | 1,500,684 | 125,057 | 62 |
| `neoverse-n1` | `fp` | 1,600,968 | 133,414 | 68 |
| `neoverse-n1` | `simd` | 4,702,860 | 391,905 | 183 |
| `neoverse-n1` | `v8x-simd` (RDM and DotProd; FHM and FCMA left out) | 400,152 | 33,346 | 16 |

The 15 classes of `y8` against `max` have each from 100,001 to 100,150
verified instructions, and the four classes of RDM and DotProd against
`neoverse-n1` from 100,004 to 100,116.

K1 of 3e: the three `max` runs again with `VMLAB_HV_JIT=1` (every
instruction a compiled block): the same counts, no difference (`fp` 69 s,
`simd` 187 s, `y8` 65 s).

K2 of 3e: `jitdiff::run_v8x` in `tests/jit.rs` (3,000 rounds, seed
0x3e0008) passes in `ci::check`. `just tcg-a64-jit-diff 300000 3e0008 v8x`
on cab39c74: 300,000 rounds, 10,336,931 instructions, 604,583 compiled
blocks, none refused, no difference, 166 s.

### The speed

`just bench-run interpreter aarch64 1 5 flat-a64` and `just bench-run jit
aarch64 1 5 flat-a64` (pin 16-19), before on 27b9f9e2 (`next`, a git
worktree) and after on cab39c74, medians of five repeats in seconds. The
eight rows are in `hv/bench/history/aarch64.jsonl`.

| Backend | Workload | Before | After | Spread before / after |
|---|---|---|---|---|
| interpreter | `scalar_loop_300000000` | 2.3075 | 2.2979 | 0.125 / 0.170 |
| interpreter | `coremark_algorithms_1000` | 1.9245 | 1.8885 | 0.121 / 0.458 |
| jit | `scalar_loop_300000000` | 0.02635 | 0.02679 | 0.0029 / 0.0051 |
| jit | `coremark_algorithms_1000` | 0.08214 | 0.08418 | 0.0050 / 0.0040 |

Each change is inside the spread of the repeats: the rows do not move. The
one change of this card on a hot path is a field of the builder that the
translator sets once per block.

### What this card does not do

- No corpus (`--corpus-out`): a corpus replays as `cortex-a53` (card Y2).
- No executed encodings: the boots of the four templates do not run these
  sets on `vmlab-v8.0` (T7 is card Y9).
- The IDC rule of half precision follows QEMU, not a reading of the
  architecture.

### Sources read for this card

- The design of this card and this crate; FIPS 180-4 and FIPS 202 for the
  algorithms and their test vectors; SoftFloat 3e and TestFloat 3e; the
  published definitions of the instructions and the A64 encodings as the
  author's general knowledge of the architecture; QEMU as a running program
  only. No QEMU source, no Arm ASL, XML or pseudocode, no Unicorn (X1 to
  X3).

## Card Y7, #1344 (2026-11-30): the 16K granule in a model, and a 16K guest

Scope: K2 to K7 of `hv/docs/plans/phase-aarch64-v8x/DESIGN.md`, with the
proof of row Y7.

### What changed

- **K2, the model.** `vmlab-v8.5` has `ID_AA64MMFR0_EL1` `0x0f10_0022`:
  TGran4 0 and TGran16 1, TGran64 15, 16 bits of ASID and 40 bits of
  physical address, as `vmlab-v8.0` has them. The design's row says
  "TGran64 0", which in that field would name the 64K granule; the same
  section keeps 64K out of every model ("no model says it"), and
  `vmlab-v8.0` has 15 there, so the model keeps 15. No LPA2: at 16K a walk
  of 48 bits has four levels, the first of two entries, and blocks of 32
  MiB at level 2 only (`mmu::walk` already refused a level-1 block at 16K).
  `vmlab-v8.0` is unchanged (B1).
- **K3, the TLBs.** The unit tests at 14 bits found that the softmmu TLB
  (`vmlab-hv-tcg/src/tlb.rs`) and the fast TLB of compiled code
  (`vmlab-hv-tcg-jit/src/tlb.rs`) kept every mapping larger than 4K in
  their list of large mappings (`LARGE`, 64 of them). A 16K guest has
  thousands of pages, so past the 64th every `TLBI` by address looked at
  all 2,048 entries of the softmmu TLB and dropped the whole set of the
  fast TLB: correct, since more may go than must, and slow. Both now keep
  the sizes of mappings up to 64K (`SMALL`, 4 bits of page number) as a
  bit set, and an invalidation drops the entries at the `1 << n` places of
  the pages of such a mapping: four places for a 16K page. The list stays
  for the 2 MiB and 32 MiB blocks. The jump cache rule of `3e:H6` holds as
  before: every flush moves `Mmu::changes`.
- **K4 and K5, the streams.** `just tcg-a64-lockstep walk ... max` runs the
  group `walk` with the leader `max` as `vmlab-v8.5` on the 16K granule
  alone (`translate::V8_5_WALK`), under T2 to T5 and with the system
  features of the model: the `TLBI` by address with its argument in 4K
  units, the range forms with TG 2 (16K pages, or another granule's pages
  where the stream picks one), permission faults from AP, UXN, PXN, the
  table bits and WXN, and the access flag clear at levels 2 and 3. The
  group without a leader is still the walk test of card C8. The group
  `mmu` takes 16K too: 4K and 16K against `max`, 4K, 16K and 64K against
  `neoverse-n1`.
- **K6, the guest.** `hv/docs/plans/phase-aarch64-v8x/measure/disk16k.py`
  makes `debian-13-16k`: a qcow2 overlay over the Debian 13 template (never
  written) whose only kernel is Debian's `linux-image-arm64-16k`
  (6.12.118+deb13-arm64-16k), installed with `apt-get` through the agent in
  a QEMU `virt` with user networking, the 4K cloud kernels purged. Debian
  13 ships the package, so R6 does not arise. The bench finds it with
  `VMLAB_BENCH_TEMPLATE_ROOT`, and counts its boot instructions as for
  `debian-13`.
- **The window lockstep led by `max`.** `just tcg-a64-window-lockstep
  <windows> <ram> <budget> max` starts QEMU as
  `max,sve=off,sme=off,pauth=off` and our CPU as `vmlab-v8.5`, and compares
  PSTATE, SPSR_EL1, FPCR and the control registers under the mask of the
  model (T4), on both sides.

### What the lockstep found, and what was changed for it

Nothing in the CPU. The first window run against `max` ended two windows
at a difference of the harness:

- `MRS X23, SPSR_EL1` read BTYPE (bits 11 and 10) on the leader: QEMU's
  `max` has BTI, which cannot be turned off, and sets PSTATE.BTYPE at every
  indirect branch. The window takes the bits of such a read that are
  outside the mask of the model from the leader, as the instruction
  lockstep does (`follow::Expect::Masked`), and counts them.
- A `CASALW` whose compare failed: QEMU reports it as a write of the bytes
  that were there, our CPU writes nothing. The window takes a byte that only
  the leader wrote when it is what our side read there, the rule of
  `follow::writes_differ`.

### The proof

`cargo test` on helios for `vmlab-hv-tcg`, `vmlab-hv-tcg-jit` and
`vmlab-hv-tcg-aarch64` (`--lib` and `--test fasttlb`): every test passes,
with the three tests of K3:

- `tlb::tests::an_invalidation_of_a_16k_page_drops_its_four_entries_at_their_places`
  (softmmu TLB, 300 pages of 16K in two address spaces, global and not, a
  `TLBI` by each 4K page of a mapping, by ASID, in 44 significant bits);
- `tlb::tests::an_invalidation_of_a_16k_page_drops_its_four_entries_and_no_other`
  (fast TLB, 100 pages of 16K over every place of the four tables: one
  `TLBI` drops 16 entries and keeps the neighbours);
- `a_tlbi_of_a_16k_page_empties_its_four_entries_from_both_tlbs`
  (`tests/fasttlb.rs`, H7a and H7b on the CPU with the JIT: `vmlab-v8.5` at
  16K fills four entries of each TLB from one page, and `TLBI VAAE1`,
  `VAALE1` of its third and last 4K page and `RVAAE1` with TG 2 drop all
  four from both; the same operations of the next 16K page drop none).

`just tcg-a64-lockstep <group> 100000 1 "" "" 3 <leader>` on helios (QEMU
11.1.3), seed 1, on 10d040ab, every record of the group verified, no
difference:

| Group | Leader as | Granules (halves) | Verified instructions | Rounds | JIT |
|---|---|---|---|---|---|
| `walk` | `max` as `vmlab-v8.5` | 16K (2,610) | 5,795,087 (100,080 `SYSxt`) | 1,305 | off |
| `walk` | `max` as `vmlab-v8.5` | 16K (2,610) | 5,795,087 | 1,305 | on |
| `mmu` | `max` as `vmlab-v8.5` | 4K (1,282), 16K (1,284) | 5,633,634 | 1,283 | off |
| `mmu` | `max` as `vmlab-v8.5` | 4K, 16K | 5,633,634 | 1,283 | on |
| `mmu` | `neoverse-n1` | 4K (704), 16K (732), 64K (764) | 4,496,166 | 1,100 | off |
| `walk` | `max` as `qemu-max-walk` (C8) | 16K (1,096), 64K (1,102) | 4,454,142 | 1,099 | off |

In the `walk` round against `max` both sides took, with the same
registers after them, 28,093 permission faults, 5,777 access flag faults,
25,879 translation faults (4,422 of them at level 0, the level of two
entries), 15,512 address size faults, 11,355 external aborts on a walk and
8,590 alignment faults of data. The data abort syndromes at 16K: access
flag at level 2 (`0x9400000a`) 701 and level 3 (`0x9400000b`) 1,403,
permission at level 2 (`0x9400000e`) 424 and level 3 (`0x9400000f`) 1,044,
for the accesses of EL1 (class `0x25`).

K6, the guest: `python3 bench/run.py --backend vmlab-hv --arch aarch64
--vcpus <n> --repeats 1 --guest debian-13-16k --cpu-model vmlab-v8.5 --suite
boot --probe 'getconf PAGESIZE; uname -r; nproc; ...'` on helios, the JIT
on, `vmlab-hv` built from 18fc36a4 (the code of this card; the later
commits change tests and tools only):

| vCPUs | Agent ready (s) | `getconf PAGESIZE` | `uname -r` | `nproc` |
|---|---|---|---|---|
| 1 | 32.84 | 16384 | 6.12.118+deb13-arm64-16k | 1 |
| 2 | 26.76 | 16384 | 6.12.118+deb13-arm64-16k | 2 |

The window lockstep of `3d:O4w` on that boot: our machine booted
`debian-13-16k` at one vCPU on `vmlab-v8.5` with
`VMLAB_HV_A64_WINDOWS=<dir>,2000000000,3000000000,6`, and `just
tcg-a64-window-lockstep <dir> 2048 20000000 max` on e3c0ae61 compared the
six windows with the leader `max` (T2 to T5): **no CPU difference**, JIT on
and JIT off alike, 87,142,047 instructions in 337 s.

| Window | Instruction of the boot | Where | Compared | Exceptions | Ended at |
|---|---|---|---|---|---|
| 0 | 2e9 | EL1, firmware or loader (MMU of 4K) | 20,000,000 | 0 | the budget |
| 1 | 5e9 | EL1, firmware or loader | 20,000,000 | 0 | the budget |
| 2 | 8e9 | the 16K kernel | 20,000,000 | 0 | the budget |
| 3 | 11e9 | the 16K kernel and user space | 20,000,000 | 870 | the budget |
| 4 | 14e9 | the 16K kernel and user space | 6,836,520 | 26 (3 at a fetch) | `WFI` |
| 5 | 17e9 | the 16K kernel and user space | 305,527 | 73 | a device access |

Taken from the leader: 4,391 counter and timer reads, 172 reads of
CTR_EL0 (the allow-list), and 3 reads of SPSR_EL1 with BTYPE set (T4). The
windows 0 and 1 are before the kernel: they prove nothing about 16K.

### K7: the rows of the 16K guest beside the 4K guest

`python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus <n>
--repeats 3 --guest <guest> --cpu-model vmlab-v8.5 --suite <full|boot>` on
helios, the same build, the JIT on, the pin that the bench picks (#1205),
the load average 8 to 10. Medians of three, in the history file:

| vCPUs | Workload | `debian-13-16k` | `debian-13` (4K) |
|---|---|---|---|
| 1 | `boot_to_agent_ready` (s), boot suite | 32.69 (33.82, 32.69, 32.52) | 32.82 (32.25, 32.82, 33.34) |
| 1 | `boot_mips`, boot suite | 613.72 | 546.89 |
| 2 | `boot_to_agent_ready` (s), boot suite | 28.30 (28.31, 28.17, 28.30) | 30.07 (30.07, 28.18, 34.13) |
| 2 | `boot_mips`, boot suite | 746.45 | 614.09 |
| 1 | `xz_9_32M` (s) | 2.30 (2.27, 2.30, 2.30) | 2.24 (2.29, 2.20, 2.24) |
| 1 | `sha256_256M` (s) | 1.15 (1.15, 1.07, 1.46) | 1.03 (1.14, 0.99, 1.03) |
| 1 | `boot_to_agent_ready` (s), full suite | 32.44 | 44.30 (49.92, 30.71, 44.30) |

The 16K guest boots as fast as the 4K one and runs `xz` 3 % slower, inside
the spread of a shared host; no bar (K7). Its boot runs more instructions
(20.1e9 against 18.5e9 at one vCPU: another kernel build) in the same time.
The rows carry the commit 10d040ab and `dirty`: the bench ran in a worktree
whose history file it had written.

### The speed

The flat rows with the pin of #1205 (`python3 bench/run.py --backend
<interpreter|jit> --arch aarch64 --vcpus 1 --repeats 5 --guest flat-a64`,
pin `16-19`), before on 7b5e78da (`next`) and after on 10d040ab, medians of
five repeats in seconds:

| Backend | Workload | Before | After | Spread before / after |
|---|---|---|---|---|
| interpreter | `scalar_loop_300000000` | 2.3580 | 2.3738 | 0.052 / 0.189 |
| interpreter | `coremark_algorithms_1000` | 1.8825 | 1.8541 | 0.075 / 0.069 |
| jit | `scalar_loop_300000000` | 0.02642 | 0.02596 | 0.0008 / 0.0006 |
| jit | `coremark_algorithms_1000` | 0.08136 | 0.08098 | 0.0010 / 0.0028 |

No row moves past its spread. The flat images run with the MMU off; the
change of this card on a hot path is in the invalidation by address only,
which no lookup takes.

### What this card does not do

- No machine of vmlab asks for `vmlab-v8.5` (Q1, card Y9); the 16K guest
  runs through the bench's `--cpu-model`.
- 64K stays out of every model; the walk and the lockstep keep it.
- The contiguous hint is ignored: the TLBs hold 4K entries.
- The windows compare the CPU only (W1 to W5 of `3d:O4w`).

### Sources read for this card

- The design of this card, this crate and the bench; Debian's package
  index for the 16K kernel; the layout of `ID_AA64MMFR0_EL1`, TCR_EL1, the
  translation table descriptors and the `TLBI` operands as general
  knowledge of the public register formats; QEMU as a running program only
  (its answers in the lockstep and in the windows). No QEMU source, no Arm
  ASL, XML or pseudocode, no Unicorn (X1 to X3).

The logs of the lockstep and window runs are on helios under
`/home/vmlab/src/stc/b1344/`.

## Card C8b, #1339 (2026-11-30): the guest-free run loop behind a trait

Scope: G8f and R1 of `hv/docs/plans/phase-3b-riscv64/DESIGN.md`. The parts
of this crate's loop of compiled code that know no guest moved to
`vmlab_hv_tcg::run`, with this crate as their first user and
`vmlab-hv-tcg-rv64` as the second.

### What changed

- `run::enter` holds the entry into compiled code that `run_chained` made
  itself: the context in the seat of a machine's vCPU or on the stack, the
  code entered, and the budget left, the kick, `chained`, `hits`,
  `accesses`, `refund` and the last block read back. Its exit code comes
  back as a `run::Exit`, and `Entered::pending` gives the link that a
  `CHAIN`, `LOOKUP` or `VERIFY` exit leaves. `run::budget` clamps a run to
  `jit::seat::MOST` and `u32::MAX` (J14) for both cores.
- `run::Links` holds the link that the next block makes and the two marks
  of its exit, which were `Chaining::pending`, `epoch`, `mmu` and
  `mismatches`. `make_link` keeps the report of a hit that `verify` finds
  wrong.
- `run::Store` and `run::serve`: `serve_jump` and `serve_next` look the
  block up through `Seen`, the cache entry of the physical address and the
  context, seen in the epoch of the run with no check of K3 left, as
  before.
- `run::Block` is `Compiled` (its code, its frame, its checks of K3), and
  `run::check_due` the "first runs of each block" of K3.
- What stays here knows aarch64: the shape of a block, the thunks, the
  terminal instructions of T3-D2, the fast TLB tables of each level, the
  context key, the epochs and when the jump cache is cleared.

### Equal behaviour

All at the commit `dcb2e365` (after) beside `45221e40` (`next`, before),
on helios.

- K1, the O3 lockstep with the JIT on (`VMLAB_HV_JIT=1 just
  tcg-a64-lockstep <group> 100000 1`), no difference and no refused block:
  `c1` 1,439,552 instructions in 71,359 rounds, `dp-immediate` 801,276,
  `branch` 668,709, `fp` 1,600,956, `simd` 4,702,716, `crypto` 700,320,
  `c7` 5,403,024, `system` 16,214,096 and `mmu` 4,402,739. The counts of
  `c1`, `fp`, `simd` and `crypto` are those of card J6 (#1157) above.
- K2 (`a64_jitdiff`) gives the same answer before and after, for each
  seed: `300000 3e0001` differs at round 144,714, `300000 3e0002` at
  109,392 and `300000 3e0003` at 192,968, on `next` as on this card; the
  register slots agree, and a word of the system registers differs.
  `144000 3e0001` passes on both: 313,253 blocks, 1,345,199 instructions,
  none refused. The difference is older than this card and not in its
  scope. `tests/jit.rs` (K2 and K3 on the streams) passes in `just
  ci::check`.
- K3 on the flat images (`VMLAB_HV_JIT_CHECK=1`, `bench/run.py --backend
  jit --guest flat-a64 --repeats 1`): the loop and CoreMark ran to their
  ends, exit code 0.
- K3 on a `debian-13` boot (`VMLAB_HV_JIT_CHECK=1`,
  `VMLAB_HV_JIT_CHECK_RUNS=1000`, `bench/run.py --backend vmlab-hv --arch
  aarch64 --vcpus 1 --suite boot`, the branded AAVMF): agent ready after
  49.9 s with no difference; 37,678,423 checked runs (276,681,517
  instructions) up to the last counter line, at 18.0e9 instructions; no
  block refused.

### The speed

The flat rows with the pin of #1205 (`python3 bench/run.py --backend
<jit|interpreter> --arch aarch64 --vcpus 1 --repeats 5 --guest flat-a64
--cpus 16-19`), before on `45221e40` and after on `dcb2e365`, each in its
own worktree, medians of five in seconds:

| Backend | Workload | Before | After | Spread before / after |
|---|---|---|---|---|
| jit | `scalar_loop_300000000` | 0.02664 | 0.02640 | 0.0005 / 0.0011 |
| jit | `coremark_algorithms_1000` | 0.08183 | 0.08237 | 0.0016 / 0.0004 |
| interpreter | `scalar_loop_300000000` | 2.3326 | 2.3666 | 0.160 / 0.135 |
| interpreter | `coremark_algorithms_1000` | 1.8747 | 1.8536 | 0.037 / 0.106 |

No row moves past the spread of its before row. The interpreter does not
take the moved code; its rows say what the host did between the runs.

The JIT rows again, interleaved (before, after, three times, five repeats
each, the same pin), the medians of each set and of the fifteen:

| Workload | Before, sets | After, sets | Before / after, of 15 | Spread before / after |
|---|---|---|---|---|
| `scalar_loop_300000000` | 0.02559, 0.02555, 0.02557 | 0.02560, 0.02584, 0.02572 | 0.02557 / 0.02573 | 0.0009 / 0.0010 |
| `coremark_algorithms_1000` | 0.07942, 0.07962, 0.07936 | 0.07944, 0.08010, 0.08029 | 0.07945 / 0.08010 | 0.0019 / 0.0027 |

The medians of fifteen differ by 0.6 % and 0.8 %, inside a spread of 3.5 %
and 2.4 %; the first set of each pair is equal, and the first table had
the loop faster after. The hot path gained no work but the match of the
exit as a `run::Exit` and the read of `Mmu::changes` at the end of every
run, a field.

### Sources read for this card

- The design of 3b, the state of this crate, of `vmlab-hv-tcg-jit` and of
  `vmlab-hv-tcg-rv64`. No QEMU source, no Arm ASL, XML or pseudocode, no
  Unicorn (X1 to X3). QEMU ran as the oracle of K1.

The logs are on helios under `/home/vmlab/src/stc/b1339/`.

## Card Y9, #1345 (2026-12-01): `vmlab-v8.5` complete, a Linux guest that uses it

Scope: row Y9 of `hv/docs/plans/phase-aarch64-v8x/DESIGN.md`: the model
selectable by name (B3) by the answer to Q1, the executed encodings of T7,
and snapshots that record the model.

### What changed

- **Q1, O1 (operator, thread 1, post 243).** The existing `cpu_model` key
  of a VM names the CPU of an aarch64 VM: `vmlab-v8.0`, the default, or
  `vmlab-v8.5`. `config::hypervisor::VIRT_CPU_MODELS` holds the two names,
  and `virt_hardware_refusals` refuses every other one by name (before
  this card every `cpu_model` on an aarch64 VM was refused).
  `describe::virt` writes `vmlab-v8.5` into the `cpu_model` of the machine
  description and leaves the key out for `vmlab-v8.0` and for no
  `cpu_model`, so the description of every existing machine, and the
  digest its online snapshots are restored against, stay as they were
  (HV-D30). The PRD (§22.5), the manual (`guide/host.wcl`,
  `reference/lab-file-vm.wcl`) and the schema say it; Q1 of the design
  records the answer.
- **Snapshots record the model.** `virt/snapshot.rs` already kept the name
  of the model in each saved CPU and refused a restore under another
  (card Y2, `a_cpu_state_of_another_cpu_or_layout_is_refused`, both ways
  between the two models). Nothing was added there.
- **T7, the executed phase.** The executed phase of `a64_lockstep` took
  only the words that the 3d CPU decodes, so a word of a later set never
  reached it. It now takes the words that the leader's model decodes, and
  `--executed-corpus <file>` (`executed=` of `just tcg-a64-lockstep`)
  writes one corpus entry for each distinct executed encoding that the 3d
  CPU does not decode. A corpus entry of a set that neither `cortex-a53`
  nor `neoverse-n1` has replays on `vmlab-v8.5`
  (`oracle::corpus::replay_model`).
- **What running the executed phase against `max` found in the harness**,
  each changed:
  - The group `system` against `max` failed at the start of QEMU on
    `next`: `oracle::compared()` named the timers of EL2
    (`CNTHP_CTL_EL2` and three more, rows of card Z4 of phase asahi),
    which QEMU's `virt` without `virtualization=on` does not offer, and
    the plugin exits on a register it cannot read. The list of the groups
    at EL1 now leaves out every row that needs an extension, as it did for
    the stored rows; the group `el2` adds the timers of EL2 itself
    (`the_compared_registers_of_el1_name_no_register_of_el2`).
  - An executed word of a record of `tests/outside.txt` that our decoder
    gives to a less specific record (`WFIT`, `d5031035`, is an `MSR` of
    no register to it) was a difference. The executed phase leaves such a
    word out against `max`, as the streams do (T3,
    `Lead::listed_outside`): 20 of the trace.
  - An executed `MSR` of a register that answers otherwise on the leader
    (`TCR2_EL1`, T5) was a difference. The executed system words now use
    the leader's list (`Lead::agreed`), not the list of `cortex-a53`.

### The proof

`just ci::check` on helios (`stc check card-1345`) on c4e85a30, the code of
this card: exit 0; 5,867 tests passed, 0 failed, 317 ignored in the
libtest reports (main 2,939, hv 2,459, guest and agent 339, wscript 123,
tap 7), among them the new tests of `config::hypervisor`, `describe`,
`oracle` and the replay of the two corpus files of T7.

**The four templates on `vmlab-v8.5`.** `python3 bench/run.py --backend
vmlab-hv --arch aarch64 --vcpus <n> --repeats 1 --guest <guest> --cpu-model
vmlab-v8.5 --suite boot --probe 'grep -m1 Features /proc/cpuinfo; uname
-r; nproc'` on helios, `vmlab-hv` built from 6a39ccac (the code of the
machine is the code of this card), the JIT on, AAVMF from
`/usr/share/AAVMF` (`VMLAB_HV_FIRMWARE_DIR_AARCH64`: the vmlab account of
helios has no installed guest bundle now). Every boot reached agent ready,
and every `Features` line is the same:

```
fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm jscvt fcma
lrcpc dcpop sha3 asimddp sha512 asimdfhm dit uscat ilrcpc flagm ssbs sb dcpodp flagm2 frint
```

It names each of the 18 of the row: `atomics`, `asimdrdm`, `fphp`,
`asimdhp`, `asimddp`, `jscvt`, `fcma`, `lrcpc`, `ilrcpc`, `sha3`,
`sha512`, `asimdfhm`, `flagm`, `flagm2`, `frint`, `sb`, `dit`, `ssbs`; and
`dcpop`, `dcpodp` (DPB, DPB2) and `uscat` (LSE2) besides. No `paca`,
`pacg` or `bti`: Q2 and Q3.

| Guest | Kernel | vCPUs | Agent ready (s) | `nproc` |
|---|---|---|---|---|
| `alpine-3.23` | 6.18.22-0-virt | 1 | 95.15 | 1 |
| `alpine-3.23` | 6.18.22-0-virt | 2 | 52.17 | 2 |
| `debian-13` | 6.12.111+deb13-cloud-arm64 | 1 | 36.87 | 1 |
| `debian-13` | 6.12.111+deb13-cloud-arm64 | 2 | 30.04 | 2 |
| `fedora-44` | 6.19.10-300.fc44.aarch64 | 1 | 122.75 | 1 |
| `fedora-44` | 6.19.10-300.fc44.aarch64 | 2 | 87.02 | 2 |
| `ubuntu-24.04` | 6.8.0-138-generic | 1 | 69.25 | 1 |
| `ubuntu-24.04` | 6.8.0-138-generic | 2 | 37.64 | 2 |

The times are of a shared host at a load average of 10 to 18, one run
each; they are not rows of the history. The first run of `ubuntu-24.04` at
2 vCPUs did not start: the bench refused it at its host-wide cap of four
VMs (another card's two VMs and the lockstep's QEMU ran). The run in the
table is the one after.

**T7, the executed encodings.** `python3
hv/docs/plans/phase-3d-aarch64/measure/probe.py hv/bench debian-13
max,sve=off,sme=off,pauth=off 1 <dir> a64trace.so` booted `debian-13` on
QEMU 11.1.3 to agent ready in 93.4 s with the trace plugin: 267,200
distinct encodings, of which 726 are of a set that `vmlab-v8.5` has and
the 3d CPU does not. `just tcg-a64-lockstep <group> 20000 1 <trace> "" 3
max <corpus>` for each group that holds a class of a later set, seed 1,
our core as `vmlab-v8.5` (the random phase at 20,000 per class, then
every executed encoding of the group), no difference in any:

| Group | Verified instructions | Executed encodings of the group | Of the later sets | Into the corpus |
|---|---|---|---|---|
| `atomic` | 99,759 | 618: 606 verified, 12 in the same exception on both sides at every place | 618 | 606, `tests/corpus/y9-atomic.txt` |
| `y8` | 300,492 | 108 | 108 | 108, `tests/corpus/y9-y8.txt` |
| `c7` | 1,082,749 | 1,393 | 0 | 0 |
| `fp` | 320,477 | 137 | 0 | 0 |
| `flags` | 132,067 | 9,332 (6,742 branches) | 0 | 0 |
| `ordered` | 83,778 | 3,105 | 0 | 0 |
| `system` | 5,623,249 | 358: 262 verified, 96 of registers of the PMU or of T5 | 0 | 0 |

So the 726 are 618 LSE atomics and 108 words of RDM, DotProd, SHA3 and
SHA512; the boot executes no half precision, no LRCPC, no flag
manipulation and no `SB` on QEMU's `max`. The 714 entries of the two
corpus files replay in `ci::check` (`tests/corpus.rs`), LSE on
`neoverse-n1` and the others on `vmlab-v8.5`. The 12 atomics that no place
ran to their end (`88e17c15`, `88e1fca4`, `b821001f`, `b83b001f`,
`b8600020`, `b8e13000`, `b8f50021`, `c8e0fc3f`, `f8a03020`, `f8e08053`,
`f8e13001`, `f8f48035`) took the same exception on both sides at each of
the 19 places that the executed phase tries; their records are verified
by the random phase. The report named them `(undefined)`, because it
decoded them as the 3d CPU: it now names them by the leader's model.

**The window lockstep led by `max`.** Our machine booted `debian-13` (4K)
at one vCPU on `vmlab-v8.5` with
`VMLAB_HV_A64_WINDOWS=<dir>,2000000000,3000000000,6` (agent ready in
125.5 s, with the copies of the RAM), and `just tcg-a64-window-lockstep
<dir> 2048 20000000 max` on 793990b4 compared the six windows with QEMU's
`max,sve=off,sme=off,pauth=off` under T2 to T5: **no CPU difference**, JIT
on, 120,000,000 instructions in 420 s.

| Window | Instruction of the boot | Where | Compared | Exceptions | Counter reads |
|---|---|---|---|---|---|
| 0 | 2e9 | EL1, firmware (`0xbfdb1630`) | 20,000,000 | 0 | 0 |
| 1 | 5e9 | EL1, firmware | 20,000,000 | 0 | 0 |
| 2 | 8e9 | the kernel | 20,000,000 | 0 | 5 |
| 3 | 11e9 | the kernel and user space | 20,000,000 | 628 | 2,320 |
| 4 | 14e9 | the kernel and user space | 20,000,000 | 1,572 | 6,280 |
| 5 | 17e9 | the kernel and user space | 20,000,000 | 525 (6 at a fetch) | 19 |

Every window ended at its budget. Taken from the leader: 8,624 counter and
timer reads, and 3 reads of SPSR_EL1 with BTYPE set (T4).

**K3 of 3e on that boot.** `VMLAB_HV_JIT_CHECK=1
VMLAB_HV_JIT_CHECK_RUNS=1000 python3 bench/run.py --backend vmlab-hv
--arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 --cpu-model
vmlab-v8.5 --suite boot`: agent ready after 49.84 s with no difference;
35,817,282 checked runs of compiled blocks (268,539,868 instructions) up
to the last counter line at 18.0e9 instructions, 269,952 blocks compiled,
none refused. The same line counts what the guest did with the model:
13,304,482 LSE atomics against 125,091 exclusive stores.

### The boot and D2 rows beside `vmlab-v8.0`

`python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus <n>
--repeats 3 --guest debian-13 --cpu-model <model> --suite full` on helios,
the same build, the JIT on, the pin that the bench picks (#1205), the load
average 6 to 11. Medians of three, in the history file (the rows carry
793990b4 and `dirty`: the bench ran in a worktree whose history file it
had written):

| vCPUs | Workload | `vmlab-v8.0` | `vmlab-v8.5` |
|---|---|---|---|
| 1 | `boot_to_agent_ready` (s) | 45.36 (45.36, 47.07, 32.51) | 36.25 (36.25, 38.20, 32.25) |
| 1 | `boot_mips` | 396.33 | 504.19 |
| 1 | `sha256_256M` (s) | 1.34 (1.34, 1.66, 1.14) | 1.31 (1.31, 2.71, 0.87) |
| 1 | `xz_9_32M` (s) | 2.21 (2.21, 2.24, 2.21) | 2.43 (2.43, 2.47, 2.17) |
| 2 | `boot_to_agent_ready` (s) | 24.90 (25.39, 24.90, 24.90) | 24.90 (24.90, 24.77, 26.38) |
| 2 | `boot_mips` | 736.58 | 734.25 |
| 2 | `sha256_256M` (s) | 0.92 (0.95, 0.92, 0.92) | 0.94 (0.94, 0.94, 1.07) |
| 2 | `xz_9_32M` (s) | 2.17 (2.17, 2.17, 2.15) | 2.21 (2.18, 2.21, 2.28) |

The rows at one vCPU have spreads of up to 15 s and 1.8 s: the host was
loaded while they ran (a `ci::check` built beside them). At two vCPUs,
where the spreads are small, the two models are equal within their
spread. The boots run the same number of instructions (18.0e9 to 18.5e9
on each model), and the guest uses the model: the JIT's counters of vCPU 0
over a boot at one vCPU are 0 LSE atomics and 18.1 million exclusive
stores on `vmlab-v8.0`, and 17.8 to 18.2 million LSE atomics and 127,000
exclusive stores on `vmlab-v8.5`. Card Y4 measured the cost of LSE on its
own (B4); nothing here is a bar.

### The speed

The flat rows with the pin of #1205 (`python3 bench/run.py --backend
<interpreter|jit> --arch aarch64 --vcpus 1 --repeats 5 --guest flat-a64`,
pin `16-19`), before on ab660f66 (`next`) and after on 793990b4, two sets
of five each, medians in seconds:

| Backend | Workload | Before | After |
|---|---|---|---|
| interpreter | `scalar_loop_300000000` | 2.2803, 2.3907 | 2.3217, 2.3576 |
| interpreter | `coremark_algorithms_1000` | 1.8091, 1.8015 | 1.8104, 1.8169 |
| jit | `scalar_loop_300000000` | 0.02645, 0.02656 | 0.02632, 0.02646 |
| jit | `coremark_algorithms_1000` | 0.08163, 0.08316 | 0.08123, 0.08204 |

No row moves past the difference of its own two sets. This card changes
no code of the CPU or of the JIT: the machine description of vmlab, the
lockstep harness and its corpus.

### What this card does not do

- No pointer authentication and no BTI in `vmlab-v8.5` (Q2, Q3; Y13,
  Y14). A guest of the model sees neither.
- `vmlab-v8.0` stays the default and the CPU of every existing machine
  (B1). Moving PAN or LSE into it is Q7.
- A template does not record a `cpu_model` of an aarch64 VM differently
  from any other hardware key: it is inherited and overridden as before.

### Sources read for this card

- The design of the phase, this crate, `src/config/hypervisor.rs` and
  `src/labd/hypervisor/vmlab_hv/describe.rs`; QEMU as a running program
  only (the trace of its boot, its answers in the lockstep and in the
  windows). No QEMU source, no Arm ASL, XML or pseudocode, no Unicorn (X1
  to X3).

The logs are on helios under `/home/vmlab/src/stc/b1345/`.

## Card Y13, #1437 (2026-12-01): pointer authentication

Scope: row Y13 of `hv/docs/plans/phase-aarch64-v8x/DESIGN.md` by the
answer to Q2 (operator, thread 1, post 244): not in the first model, built
behind its own ID field, off in `vmlab-v8.5`, with its measured cost on a
boot. I16, the five keys, the PAC function as a value of the model
(3d:A2), QARMA5 for the lockstep with `pauth-qarma5=on` (M2c).

### What changed

- **The decoder.** The set `pauth` (LLVM `PAuth`) in `tables/sets.toml`,
  generated by `just tcg-a64-generate`: 35 records in 8 new format classes,
  `Features::SET_PAUTH`. The PAC instructions of the hint space stay records
  of the base and NOPs on a model without the set (3d:M2).
- **The model.** `sysreg::V8_5_PAUTH`, named `vmlab-v8.5-pauth` in a
  machine description (`MODELS`): `vmlab-v8.5` and the set, with APA 5
  (FEAT_PAuth, PAuth2, FPAC, FPACCOMBINE) and GPA 1 in `ID_AA64ISAR1_EL1`,
  as QEMU's `max` with `pauth-qarma5=on` says (`0x0111211101211052`, its
  probe `tests/qemu-max-pauth-sysregs.txt`). `vmlab-v8.5` keeps APA and GPA
  at 0 and its `pac` at `None` (the test
  `the_model_is_named_and_keeps_its_field_off_in_vmlab_v8_5`). vmlab
  offers no lab file value for the new name: `cpu_model` still takes
  `vmlab-v8.0` or `vmlab-v8.5` (Q1 O1); the bench takes it with
  `--cpu-model vmlab-v8.5-pauth`.
- **The keys.** Ten rows, `APIAKeyLo_EL1` to `APGAKeyHi_EL1`, stored, EL1
  only, which exist on a model with `sysreg::APA` (`GPA` for the generic
  key) and are undefined without it. A snapshot of an older model lacks
  them and still restores (`Row::requires`).
- **The PAC function as a value.** `CpuModel::pac:
  Option<helpers::pauth::PacFunction>`; the one value is `Qarma5`, QARMA5
  with 64-bit blocks and Arm's constants. `qarma5` works on whole words
  (S-boxes on bytes, the matrix on rows of 16 bits); the module `reference`
  of its tests is the cipher cell by cell, and 20,000 random blocks agree.
  The first, cell-wise version cost a boot twice the time of this one
  (below).
- **The pointer.** `helpers::pauth::Controls`: the code field from TCR.TxSZ
  of the half that the bit 55 selects (16 to 39: no TTST, no LVA), TBI and
  TBID, the insertion and the check of FEAT_PAuth and FEAT_PAuth2, and the
  strip. `Level` reads APA: PAuth2 from 3, FPAC from 4, FPACCOMBINE from 5.
  A key that SCTLR does not enable leaves the pointer as it is.
- **The lifters** (`lift/pauth.rs`), one per format class: `PACxx`,
  `AUTxx` and their zero forms, `XPACx`, `PACGA`, `BRAA`/`BLRAA` and their
  zero forms, `RETAA`/`RETAB`, `LDRAA`/`LDRAB` (indexed and write back),
  and the hint forms (`PACIASP`, `AUTIA1716`, `XPACLRI` and the rest). Each
  is one call of the ordered helper `PAUTH`, which reads the keys, SCTLR and
  TCR from the state: a block needs no key for them, and the JIT runs them
  as calls. A failed check leaves the block before the instruction through
  a guard with the new exit class `ExceptionClass::PointerAuth`, which the
  loop turns into the exception of class 0x1C (`Exception::PointerAuth`,
  the ISS bit 1 for a data key, bit 0 for key B). `ERETAA` and `ERETAB` end
  their block as `ERET` does (`Trap::EretAuth`) and check ELR with SP in the
  loop (`exception::exception_return_to`).

### What the lockstep found, and what was changed for it

- QEMU's `XPACI`, `XPACD` and `XPACLRI` are NOPs while the SCTLR of the
  regime enables none of the four keys. The architecture names no enable
  for them; we follow QEMU (3d:P2, U1), and say so in `helpers::pauth`.
- The size of the code field is that of the half that the bit 55 of the
  pointer selects, and the bit that the code keeps in bit 55 is the bit 55
  where that half has a tag, else the bit 63 (gem5 looks at the tags of
  both halves). The first difference stalled the first Debian boot at its
  user space (lower half, TBI0 set); the lockstep found it once its
  streams set TBI.
- PAN takes nothing away while stage 1 is off (`Mmu::need`): an `LDRAA` at
  EL1 with PAN set and the MMU off faulted on our side only. This is in the
  PAN of card Y6, which no round had reached with the MMU off.
- Harness: the keys are no registers of the plugin API, so the compare
  leaves them out (the codes are compared); against `max-pauth` a TCR with
  MTX0 or MTX1 (FEAT_MTE4 on `max` takes the tag out of the field) or a
  size of a half outside 16 to 39, a branch that authenticates above the 40
  bits of the model with the MMU off (`max` has 52 and takes an external
  abort), and a load that authenticates outside the image are not followed.

### The proof

`3d:O3` for the eight format classes and the hint forms against `max`:
`just tcg-a64-lockstep pauth 100000 1 "" "" 3 max-pauth` on helios (QEMU
11.1.3, `-cpu max,sve=off,sme=off,pauth-qarma5=on`), seed 1, on 0d8222f7,
every class at 100,000 or more, no difference: 19,719,607 instructions in
32,690 rounds, 165 s. With `VMLAB_HV_JIT=1` (every instruction compiled,
K1 of 3e): 19,719,623 instructions, no difference, 7,771,626 blocks
compiled, none refused. Both sides took 331,747 exceptions of class 0x1C.
The streams (`oracle/system/pauth.rs`) are those of the group `system`
with the PAC words of the set at random, a sign followed by a check with the
same key and modifier or another, branches, returns and loads to a signed
target or with a changed key, `ERETAA` to a signed return address, the
hint forms, and writes of the keys, the enable bits and TCR (sizes 16 to
39, TBI and TBID).

| Class | Verified |
|---|---|
| `SignAuthOneData` | 820,116 |
| `SignAuthZero` | 563,441 |
| `ClearAuth` | 179,757 |
| `SignAuthTwoOperand` | 102,304 |
| `AuthBranchTwoOperands` | 100,535 |
| `AuthOneOperand` | 100,002 |
| `AuthReturn` | 200,328 |
| `BaseAuthLoad` | 200,422 |
| `SystemNoOperands` (the hint forms, `NOP`, `CHKFEAT`, `PACM`) | 400,689 |

The groups `system` and `mmu` against `max` as `vmlab-v8.5`, 20,000 per
class, seed 1, on the same commit: 5,579,138 and 1,118,492 instructions, no
difference (the PAN change touches every model).

`tests/v8x_pauth.rs`, interpreter and JIT: sign, check, strip and
`PACGA`; a failed check takes class 0x1C with ELR at the instruction and
the register unchanged; `BRAA` and `RETAA` with `PACIASP` reach a signed
target and fault after a change of the modifier; `LDRAA` and its write back
with PAN set and the MMU off; `ERETAA`; on `vmlab-v8.5` the hints are NOPs
and `PACIA` is undefined.

**A Debian boot with `paca` and `pacg`.** `python3 bench/run.py --backend
vmlab-hv --arch aarch64 --vcpus 1 --repeats 1 --guest debian-13 --cpu-model
vmlab-v8.5-pauth --suite boot --probe 'grep -m1 Features /proc/cpuinfo;
uname -r; nproc'` on helios, `vmlab-hv` of 1be266a7, AAVMF from
`/usr/share/AAVMF`: agent ready after 53.98 s, 17.89e9 instructions,
kernel 6.12.111+deb13-cloud-arm64, and

```
fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm jscvt fcma
lrcpc dcpop sha3 asimddp sha512 asimdfhm dit uscat ilrcpc flagm ssbs sb paca pacg dcpodp
flagm2 frint
```

### The cost on a boot (Q2)

`python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 1,2
--repeats 3 --guest debian-13 --cpu-model <model> --suite boot` on helios,
`vmlab-hv` of 1be266a7 (the code of the PAC instructions is that of the
last commit; 0d8222f7 changed PAN with the MMU off, which a booted Linux
does not reach), the JIT on, the pin that the bench picks (#1205), the load
average 4 to 8. Two rounds, in the order `vmlab-v8.5`, `vmlab-v8.5-pauth`
each time; medians of three, in the history file (the rows carry 1be266a7
and `dirty`: the bench wrote the history file of its checkout).

| vCPUs | Workload | `vmlab-v8.5` | `vmlab-v8.5-pauth` |
|---|---|---|---|
| 1 | `boot_to_agent_ready` (s) | 32.35, 30.11 | 53.84, 54.97 |
| 1 | `boot_mips` | 567.4, 596.9 | 332.0, 325.9 |
| 2 | `boot_to_agent_ready` (s) | 27.08, 24.41 | 37.88, 40.17 |
| 2 | `boot_mips` | 683.2, 749.1 | 479.2, 457.9 |

Both models run the same work, 17.9e9 to 18.0e9 instructions to agent
ready. With the field on, Linux signs and checks the return address of
every function of the kernel and of the user space of Debian 13, and each
of those is one call of the helper: the boot takes about 75 % longer at one
vCPU and about 55 % longer at two. The cell-wise QARMA5 of the first
version took 105.32 s at one vCPU (171.1 MIPS, aefba967); that boot is not a
row of the history. Where the rest of the cost goes, and what an inline
form or a cache of codes would save, this card did not measure.

### The speed

The flat rows with the pin of #1205 (`python3 bench/run.py --backend
<interpreter|jit> --arch aarch64 --vcpus 1 --repeats 5 --guest flat-a64
--cpus 16-19`), before on 52430641 (`next`, built in a copy of its tree)
and after on 0d8222f7, two rounds of five each in the order before, after,
medians in MIPS (higher is faster):

| Backend | Workload | Before | After |
|---|---|---|---|
| interpreter | `scalar_loop_300000000` | 133.0, 128.5 | 130.2, 128.7 |
| interpreter | `coremark_algorithms_1000` | 138.4, 130.3 | 135.7, 135.4 |
| jit | `scalar_loop_300000000` | 11,686, 11,473 | 11,777, 11,422 |
| jit | `coremark_algorithms_1000` | 3,080, 2,983 | 3,072, 3,039 |

No row moves past the difference of its own two rounds. The flat images run
on `vmlab-v8.0`, where the PAC hints are NOPs as before; what this card
adds to every model is a test of the features in `system::no_operands` at
translation, and one more condition in `Mmu::need`.

### What this card does not do

- The field is off in `vmlab-v8.5`, and no vmlab machine asks for
  `vmlab-v8.5-pauth`: the operator decides from the rows above (Q2).
- No EL2 trap of pointer authentication (HCR_EL2.API, APK): the model has
  no EL2; `vmlab-v8.5-el2` has no `pac`.
- No IMPLEMENTATION DEFINED PAC function (API, GPI): the M1 brings one as a
  second value of `PacFunction` (3d:A2, B5).
- No FEAT_PAuth_LR (`PACM` stays a NOP, which agreed with `max` in the lockstep), no
  FEAT_CONSTPACFIELD, no BTI (Y14).
- No inline emitter form of the PAC instructions: each is a helper call.

### Sources read for this card

- The design of the phase, this crate, gem5 `src/arch/arm/qarma.cc` and
  `src/arch/arm/pauth_helpers.cc` (S2, BSD-3-Clause, the headers checked)
  for QARMA5 and FEAT_PAuth, the QARMA paper for the cipher, the published
  descriptions of FEAT_PAuth2, FPAC and FPACCOMBINE as general knowledge,
  and QEMU as a running program only (its probe, its answers in the
  lockstep and to the probe rounds). No QEMU source, no Arm ASL, XML or
  pseudocode, no Unicorn (X1 to X3).

The logs are on helios under `/home/vmlab/src/stc/b1437/kept/`.

## Card Y14, #1438 (2026-12-01): BTI

Scope: N16 of `hv/docs/plans/phase-aarch64-v8x/DESIGN.md`, by the answer
to Q3 (operator, thread 1, post 244): BTI behind its own ID field, off in
`vmlab-v8.5`, and its measured cost on a boot. The operator decides
afterwards whether the field is turned on.

### What changed

- **The model.** `Extensions::BTI` and a third model, `vmlab-v8.5-bti`
  (`sysreg::V8_5_BTI`): `vmlab-v8.5` with BT 1 in ID_AA64PFR1_EL1 (`0x21`,
  beside SSBS 2). `vmlab-v8.5` and `vmlab-v8.0` keep BT 0 and do nothing of
  this card: a guest of either sees no change (`tests/v8x_bti.rs` runs their
  code with GP set and finds no check). The model is in `sysreg::MODELS`, so
  a machine description and `bench/run.py --cpu-model vmlab-v8.5-bti` name
  it; vmlab's `cpu_model` still takes `vmlab-v8.0` and `vmlab-v8.5` only.
  Turning the field on is: add `Extensions::BTI` and BT 1 to `V8_5`.
- **PSTATE.BTYPE.** `State::btype`, bits 11 and 10 of CPSR and of an SPSR,
  taken from SPSR_EL1 at an exception return, saved at an exception entry,
  in a snapshot (`SavedCpu::btype`, 0 in an older one).
- **GP.** On a model with BTI the bit 50 of a block or page descriptor is
  `Translation::guarded`, kept in the TLB entry above the level
  (`mmu::GUARDED_ENTRY`). With stage 1 off no page is guarded.
- **`BR` and `BLR`.** On a model with BTI the lifter ends the block with
  `Trap::BranchRegister`, and the loop runs it (`exec::branch_register`):
  BTYPE 2 for `BLR`, 1 for `BR` from X16 or X17 or from a page that is not
  guarded, 3 for any other `BR`. `RET` stays in the graph. A model without
  BTI lifts both as before, onto the jump cache of `3e:H6`.
- **The check.** While BTYPE is not 0 the loop takes the next instruction
  itself (`Cpu::run_after_indirect_branch`): an interrupt, a fetch abort and
  the illegal state come first and save BTYPE; then, in a guarded page, an
  instruction that is not compatible takes the Branch Target exception
  (class 0x0d, BTYPE in the ISS, `Exception::BranchTarget`); else the
  instruction runs as a block of one with BTYPE held aside
  (`State::btype_held`), so that an exception it takes saves it.
  `exec::btype_compatible`: `BTI c` takes 1 and 2, `BTI j` 1 and 3, `BTI jc`
  all, `BTI` none, `PACIASP` and `PACIBSP` 1 and 2, and 3 while SCTLR.BT0
  (EL0) or BT1 (EL1) is clear, `BRK` and `HLT` all. The run loop's fast path,
  the thunk's next block (`serve_next`) and the terminal thunk leave BTYPE
  to that way.
- **The lockstep.** A fourth leader, `max-bti`: QEMU's `max` as for `max`
  (BTI cannot be turned off there, M2b), our core as `vmlab-v8.5-bti`. The
  T4 masks grow with BTI: BTYPE in PSTATE and SPSR_EL1 (`0xf1d01fcf`), BT0
  and BT1 in SCTLR_EL1 (`0x00001018078dd7ff`). The group `bti` runs the
  streams of `mmu` for it (`Lead::MaxBti.profile()`): GP in half of the
  probe descriptors and in a quarter of the code mappings, a `RET` page of
  landing pads and of `BTI`, `NOP`, `BRK`, `HLT`, `SVC` and `ADD` with a
  `RET` every fourth word, calls by `BLR` and `BR` (after `ADR X30`) from
  X16, X17 and X3 to X15, and random BT0 and BT1.

### What the lockstep found, and what was changed for it

QEMU's `max` is the reference (`3d:P2`). Four behaviours were settled
against it:

- `SVC` saves BTYPE in SPSR_EL1 like any other exception of the checked
  instruction, though it returns after itself. A first version saved 0.
- An `ERET` that is itself the checked instruction (in a page that is not
  guarded) leaves BTYPE 0, not the BTYPE of SPSR_EL1. A plain `ERET`
  restores it, and its target is checked (`--probe` of the group `c1`:
  `d280f8b1+d5184011+100000b2+d5184032+10000050+d61f0200+d69f03e0+...`).
- A call to the machine (`HVC` and `SMC` that QEMU's firmware serves, PSCI)
  as the checked instruction returns with BTYPE as it was, and the next
  instruction is checked. A refused call (`Cpu::refuse_hypercall`) saves it
  in SPSR_EL1.
- `BR` with the MMU off sets BTYPE 1 from every register (no page is
  guarded).

The boot below found one more defect, which the lockstep could not: it
steps one instruction at a time. The run loop's fast path ran a block that
it had translated before without the check, so BTYPE lived on into a later
block and every user program of Debian built for BTI took a Branch Target
exception (`Illegal instruction` from the initramfs). The fast path now
leaves to `run_block_within` while BTYPE is not 0;
`a_cached_block_after_an_indirect_branch_is_checked_too` fails on the old
loop and passes on the new.

### The proof

`just tcg-a64-lockstep <group> 100000 1 "" "" 3 <leader>` on helios (QEMU
11.1.3), seed 1, every record of the group verified, no difference.

All on 25f9fc6f, the last commit of the code:

| Group | Leader | JIT | Verified instructions | Rounds | Time |
|---|---|---|---|---|---|
| `bti` | `max-bti` as `vmlab-v8.5-bti` | off | 6,459,542 (100,002 `SYSxt`) | 1,604 | 69 s |
| `bti` | `max-bti` as `vmlab-v8.5-bti` | on | 6,459,542 | 1,604 | 69 s |
| `system` | `max-bti` as `vmlab-v8.5-bti` | off | 27,930,391 | 41,377 | 212 s |
| `system` | `max-bti` as `vmlab-v8.5-bti` | on | 27,931,054 | 41,377 | 201 s |
| `branch` | `max-bti` as `vmlab-v8.5-bti` | off | 668,709 | 76,243 | 78 s |
| `mmu` | `max` as `vmlab-v8.5` | off | 5,633,634 | 1,283 | 59 s |
| `system` | `max` as `vmlab-v8.5` | off | 27,932,001 | 41,377 | 203 s |

The last two show that `vmlab-v8.5` follows `max` as before the card.

In the group `bti` both sides took 64,370 Branch Target exceptions, with
BTYPE 1 (14,209), 2 (33,671) and 3 (16,486) in the syndrome, and 517
breakpoints at a landing place; the 3,208 halves of an address space were
1,631 of the 4K and 1,577 of the 16K granule.

`cargo test -p vmlab-hv-tcg-aarch64` on helios: the nine tests of
`tests/v8x_bti.rs` pass, each with the JIT off and on: every kind of branch
against every landing word with BT1 clear and set (60 Branch Target
exceptions), pages that are not guarded and the two models without BTI,
`BR` from a page that is not guarded, BTYPE saved by a data abort and by
`SVC` and not by a later instruction, an `ERET` with BTYPE in SPSR_EL1 and
one that is itself checked, a refused and a served call, a cached block,
and the ID field of each model. `lead::tests` and `translate::tests` hold the
masks of `max-bti` and that its streams have GP, landing pads, BT0 and BT1
and `BR` and `BLR` from both kinds of register.

### The measured cost of BTI on a boot

`python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus <n>
--repeats 3 --guest debian-13 --suite boot --cpu-model <model> --probe
'grep -m1 Features /proc/cpuinfo'` on helios, the JIT on, the pin that the
bench picks (#1205), on 25f9fc6f. The firmware is the host's
`/usr/share/AAVMF` (`VMLAB_HV_FIRMWARE_DIR_AARCH64`): the default
`~/.local/share/vmlab/guest/firmware/aarch64` was gone on helios. On
`vmlab-v8.5-bti` the guest's `Features` line ends in `bti`, and Debian 13
reaches agent ready with its kernel and its programs guarded.

| vCPUs | Workload | `vmlab-v8.5` | `vmlab-v8.5-bti` |
|---|---|---|---|
| 1 | `boot_to_agent_ready` (s) | 32.13 (32.13, 30.81, 33.24) | 38.55 (38.23, 38.55, 40.19) |
| 1 | `boot_mips` | 570.43 | 465.35 |
| 2 | `boot_to_agent_ready` (s) | 28.18 (28.18, 56.45, 26.98) | 30.56 (30.56, 36.28, 30.16) |
| 2 | `boot_mips` | 666.81 | 602.36 |

At one vCPU, where the spreads are 2.4 s and 2.0 s, BTI costs 6.4 s of
32.1 (20 %) and 18 % of the boot's MIPS. At two vCPUs the spread of
`vmlab-v8.5` is 29 s (one repeat of 56 s on a loaded host); the other
repeats put BTI at 2 to 4 s. The cost is where the design said (N16): every
`BR` and `BLR` leaves compiled code for the loop, and the instruction after
it runs as a block of one. Making that cheaper (the check in compiled code,
keyed on the guarded bit of the target's page) is work for a later card if
the operator turns the field on.

### The speed

The flat rows with the pin of #1205 (`python3 bench/run.py --backend
<interpreter|jit> --arch aarch64 --vcpus 1 --repeats 5 --guest flat-a64
--cpus 16-19`), on `vmlab-v8.0`, before on 52430641 (`next`, a copy without
`.git`) and after on 25f9fc6f, two sets of five each, medians in seconds:

| Backend | Workload | Before | After |
|---|---|---|---|
| interpreter | `scalar_loop_300000000` | 2.2904, 2.3659 | 2.3188, 2.2395 |
| interpreter | `coremark_algorithms_1000` | 1.8119, 1.8143 | 1.7667, 1.7889 |
| jit | `scalar_loop_300000000` | 0.02710, 0.02728 | 0.02636, 0.02652 |
| jit | `coremark_algorithms_1000` | 0.08404, 0.08287 | 0.08155, 0.08257 |

No row is slower: each after is inside or below the two sets before.

The indirect branch path of `3e:H6` on `vmlab-v8.0` is the code it was: the
lifter takes the BTI form only on a model with BTI. The run loop's fast path
tests one more byte (PSTATE.BTYPE) beside PSTATE.IL.

### What this card does not do

- BTI is not in `vmlab-v8.5` (Q3): the operator decides on the rows above.
- No pointer authentication (Q2, Y13): `PACIASP` and `PACIBSP` stay NOPs,
  and are landing pads.
- The check is not in compiled code; see the cost above.
- `vmlab-v8.5-bti` is not a value of vmlab's `cpu_model`.

### Sources read for this card

- The design of the phase, this crate, and QEMU as a running program only:
  its answers in the lockstep of the groups `bti`, `system` and `branch`
  and to `--probe`. The layout of PSTATE.BTYPE in an SPSR, GP in a
  descriptor, SCTLR.BT0 and BT1, the class 0x0d and the encodings of the
  `BTI` hints, `PACIASP` and `PACIBSP` as general knowledge of the public
  register and instruction formats; what the core does at the check, at an
  exception and at a return was settled against the leader. No QEMU source,
  no Arm ASL, XML or pseudocode, no Unicorn (X1 to X3).

The logs are on helios under `/home/vmlab/src/stc/b1438/`.

## Cards Y13 and Y14 together (2026-12-01): the merge

Y14 (BTI) merged into `next` first; the merge keeps both models, each
field behind its own model and both off in `vmlab-v8.5`: `MODELS` names
`vmlab-v8.0`, `vmlab-v8.5`, `vmlab-v8.5-pauth` and `vmlab-v8.5-bti`, and
the lockstep has both leaders, `max-pauth` and `max-bti`.

No model has both fields, but the code takes the order of the
architecture where they meet. A branch of pointer authentication (`BRAA`,
`BRAB`, `BLRAA`, `BLRAB` and their zero forms) on a model with BTI goes to
the loop as `BR` and `BLR` do (`Trap::BranchRegister` with `auth`): it
checks the target first, and a failed check takes class 0x1C at the branch
with BTYPE 0 in the SPSR and X30 as it was; a check that passes sets
PSTATE.BTYPE as the plain branch would, and the first instruction at the
target is checked against it. `RETAA` and `RETAB` set no BTYPE and stay in
the block. `PACIASP` and `PACIBSP` are landing pads on a model with BTI
whether or not it signs. `a_branch_of_pointer_authentication_checks_its_target_and_then_sets_btype`
in `tests/v8x_bti.rs` runs this on a test model with both fields,
interpreter and JIT.

The lockstep again after the merge, on f2ad660c, seed 1, 100,000 per class,
no difference: `bti` against `max-bti` 6,459,542 instructions in 1,604
rounds, the same with `VMLAB_HV_JIT=1`; `pauth` against `max-pauth`
19,719,623 instructions in 32,690 rounds with 331,749 class-0x1C
exceptions agreed, the same with `VMLAB_HV_JIT=1`. Logs on helios under
`/home/vmlab/src/stc/b1437/merge/`.

## Card #1521 (2026-12-02): the address of a folded alignment guard

- **The finding.** With the coin of cdbfee35 thrown for every word, K2 and
  K3 failed at seed `0x3e0014` round 811 (and K2 at EL2 at seed `0x5a0004`
  round 746). The block was `MOVK x0, #0x6737 ; BL` to `STXP wzr, x3, x8,
  [x1]` (which did not write) and `LD2R {v30.2s, v31.2s}, [x0]`, strict.
  The plain interpreter took the alignment fault with FAR_EL1
  `0x80006737`. The block interpreter left with the address 0, compiled
  code with a stale register (K2: 0) or K3's poison.
- **The cause.** An alignment guard reads the address of its fault from
  the frame when it fails (`Compiled::guard`, and compiled code stores the
  word for it), before the operations of its leave run. The lowering
  rooted only the condition of the guard. The `MOVK` makes the low bits of
  `x0` constants, the condition folds and no longer reads the address, and
  the address was computed after the guard. The exclusive store only
  placed the guard first in the block.
- **The fix.** `compile_with` roots the address of an alignment exit before
  its guard. Where the condition reads the address, as almost always, this
  adds no operation.
- **The tests.** `exec::tests::a_folded_alignment_guard_faults_at_its_address`
  runs the two instructions in the block interpreter and in compiled code:
  FAR_EL1 was 0 before the fix. The stream generator throws its coin for
  every word again (the order of cdbfee35), and the ten tests of
  `tests/jit.rs` pass on the streams that it gives.
- **The speed.** `bench/run.py --backend jit --arch aarch64 --vcpus 1
  --repeats 5 --guest flat-a64 --cpus 16-19` on helios (load about 17 of 32
  CPUs), medians in MIPS, before on 81cbf674d (`next`), after on 988f3c4c:
  `scalar_loop_300000000` 8,693 and 9,443, `coremark_algorithms_1000` 2,642
  and 2,858. Each side spreads over more than the change (7,156 to 10,843
  before): the rows do not move. The images have no folded alignment guard.

## Card #1522 (2026-12-02): `DMB` and `DSB` order a store before a load

- **The finding.** The lifter took every `DMB` and `DSB` as nothing
  (`lift/system.rs`), the exposure that riscv64 fixed as its F1 (its
  `VERIFICATION.md`, card C10). Each access of a block is one host access
  in program order, and an x86 host keeps every order of two accesses but
  one: a store waits in the store buffer of its host CPU while a later load
  of another address goes ahead. So `str; dmb ish; ldr` on two vCPUs gave
  the outcome that the barrier forbids.
- **The fix.** A `DMB` or `DSB` of both kinds (CRm<1:0> = 3) at a domain
  other than `NSH`, and the options of kind 0 that have no name in S1, are
  an ordered call of `system::FULL_FENCE`, a SeqCst fence of the host
  (`mfence`). The block interpreter and compiled code both call the
  function of an ordered helper, so the two run the same fence, and the
  block goes on: no block end and no trap. The load-only and store-only
  kinds (`ishld`, `ishst`, ...), `NSH`, `SSBB`, `PSSBB` and `ISB` stay free
  (`system::orders_store_load`, test
  `only_the_barriers_that_order_a_store_before_a_load_fence_the_host`). Card
  #3410 gave the store-only `DSB` its fence.
- **The test.** `tests/litmus.rs`: the store-buffering test (SB) on two
  CPUs on two host threads, 20,000 rounds with a turn handshake before
  each, over a test RAM that hands its data pages out as host pages, so
  the accesses race as on the guest bus of a machine. On helios, on the
  commit with the test and without the fix (a8924d45b), `dmb ish` on the
  interpreter gave 331 rounds of 20,000 where both loads read 0, and the
  test failed. With the fix, `dmb ish`, `dmb sy`, `dsb ish` and `dsb sy`
  give 0 on the interpreter and on the JIT. The ignored control
  `without_a_fence_an_x86_host_lets_both_loads_read_zero` counts what a
  host gives without a fence: `nop` 0 to 208 and `dmb ishst` 19 to 321
  rounds of 20,000 over three runs, on both runners. It is out of the
  merge bar because the count rests on the host.
- **The speed.** `bench/run.py --backend jit --arch aarch64 --vcpus 1
  --repeats 5 --guest flat-a64` on helios (load 20 to 35 of 32 CPUs),
  medians in MIPS, before on 754bd8e10 (`next`), after on 65df55173:
  `scalar_loop_300000000` 10,161 and 10,102, `coremark_algorithms_1000`
  2,498 and 2,713. The images have no barrier, and the rows do not move
  beyond their spread. The rows of a Debian boot, which runs barriers,
  are in the report of the card.

## Card #1580 (2026-12-03): the TLBI-while-store test hung once under load

- **The finding.** `exec::tests::a_tlbi_taken_while_a_store_waits_ends_the_chained_run`
  hung once in a full `just ci::check` under load (review of card #1577,
  N3), and passed alone and in the rerun.
- **The cause.** The test, not the core. The first run of the test,
  `cpu.run(200)`, translates its block and so posts
  `Invalidation::CodePage` to CPU 1 (H11c). CPU 1 does not run then, so
  CPU 0 does not wait, and that mail stays in the mailbox of CPU 1. The
  helper thread that plays CPU 1 waits for `has_mail(1)` as its sign that
  the store waits, finds it true at once, and takes the mail. When it
  takes it before the store of `cpu.run(2000)` posts the code mail, as a
  descheduled main thread allows, the mail has no `code` flag: the
  assertion in the thread panics, CPU 1 stays running with the code mail
  pending, and CPU 0 waits for it in `broadcast` for ever. The ordering of
  the core is right: a wait of CPU 0 takes the mail of CPU 0
  (`take_mail` in the loop of `broadcast`), so a TLBI of another CPU is
  not lost.
- **The proof of the cause.** On helios, the test with a 100 ms sleep
  after the spawn of the thread (not committed): on `next` (e09b290b8) the
  thread panicked at `take(1).is_some_and(|mail| mail.code)` and the test
  hung until it was killed after 20 s. With the fix it passes in 0.2 s.
- **The fix.** The test takes the `CodePage` mail of the first run before
  the thread starts, and asserts that it is there and is not code mail.
  The thread hands back the mail it takes and leaves its loop
  (`set_running(1, false)`), and the main thread asserts on that mail
  after the join: a wrong mail now fails the test and does not hang it.
  The core is unchanged.

## Card #1607 (2026-12-04): `WFE` waits for an event

- **The finding.** `WFE` completed at once (review of card #1604, N2):
  the lifter took it as a NOP at EL1 and EL2, and the loop let it go on
  where it trapped to the loop. So a vCPU that waits with `WFE` spun in
  its run loop, and each `TLBI ... IS` of another vCPU waited for it to
  take its mail. On the Fedora Asahi boot of #1598, pinned to 4 host CPUs,
  the seven secondary vCPUs spun in m1n1's polling loop, and the first 369
  broadcasts of vCPU 0 waited 744.7 ms (353 of them waited). `SEV` and
  `SEVL` were NOPs.
- **The change.**
  - Each CPU has the event register: `Side::event` for what the CPU sets
    itself, and `Shootdown`'s mailbox for `SEV` of another CPU, which
    also calls the wake that the machine gave the mailbox
    (`Shootdown::set_wake`). `SEVL` sets the CPU's own, `SEV` its own and
    every other CPU's (`Trap::Sev`).
  - `WFE` that no trap takes (HCR_EL2.TWE and SCTLR nTWE are as before)
    clears the register and goes on when an event is pending, or a line is
    high (as for `WFI`). Else the run ends with `Stop::WaitEvent`, the PC
    after the instruction. The run loop is left, so the CPU counts as not
    running for a TLBI broadcast and for code mail, as in `WFI`.
  - `Cpu::take_event` is the wake test: the register, `SEV` of another CPU,
    the exclusive mark gone (a stamped write moved its granules, or the
    RAM no longer holds the value of the load; the mark then ends, so the
    next `WFE` waits), and the event stream of the generic timer since the
    register was last cleared: CNTKCTL_EL1 on the virtual counter and, on
    a model with EL2, CNTHCTL_EL2 on the physical counter (EVNTEN, EVNTDIR,
    EVNTI; `timer::stream_next`). ECV's EVNTIS is not modelled: no model
    has ECV.
  - The vCPU (`EmulatedVcpu::wait_event`) waits outside the run loop until
    a line, a kick (pause, stop, snapshot, debug port), `SEV`, the mark,
    or the stream. With an exclusive mark it first looks at the mark for
    50 us, then sleeps from 20 us doubling to 1 ms between looks. An
    exclusive store or an LSE atomic of another vCPU wakes it at once
    (`Shootdown::nudge`); a plain store (`STLR`, the unlock of a Linux
    spinlock) is seen by the look. A restore or a reset of the state sets
    the register, so a waiting `WFE` wakes once and loses no event.
  - The lockstep examples take `Stop::WaitEvent` as a completed `WFE`,
    which is what QEMU does.
- **The tests.** `tests/wfe.rs`, in the interpreter and in compiled code
  where it runs code: `WFE` waits with the register clear; `SEVL` and one
  `WFE`; `SEV` of another CPU sets the register and calls the wake, once;
  a high line; the event stream at its transitions; another CPU's plain
  store ends the mark of a `LDAXR`/`WFE` waiter, which takes one event and
  leaves its loop; the same on two threads, where only the wake of the
  other CPU's exclusive store ends the waiter's sleep; and a `TLBI
  VMALLE1IS` that finds no CPU to wait for (count 1, waited 0) while the
  other waits in `WFE`. `timer::tests::the_event_stream_sends_at_each_transition_of_its_bit`,
  `shootdown::tests::an_event_reaches_every_other_cpu_once_and_wakes_its_wait`,
  and in vmlab-hv-vmm
  `vcpu::emulated_tests::a_vcpu_in_wfe_sleeps_until_a_kick_an_event_or_a_store_of_another_vcpu`:
  a kick, `SEV` of another vCPU and its plain store each end the sleep of
  the vCPU loop.
- **Fedora Asahi, 8 vCPUs pinned to host CPUs 24-27** (#1598), release
  builds, before on b7dc46af0 (`next`), after on 6c5221dc (the wait
  without the spin) and 8053bf92 (with it). The time from the start of
  the test process, the serial log polled every 50 ms; the TLBI rows are
  from the vCPUs' `broadcasts` log lines, which come every 10^9
  instructions of a vCPU. Host load average 11 to 19.

  | | before | after |
  |---|---|---|
  | disk of #1604 (U-Boot watchdog off): GRUB to the first line of Linux | 32.6 s | 12.7 s (6c5221dc) |
  | same: agent ready | 184.2 s | 152.9 s (6c5221dc) |
  | gate disk (watchdog armed): GRUB to the first line of Linux | reset by the watchdog first | 12.4 s (8053bf92) |
  | same: agent ready | none: m1n1 started twice in 134 s | 120.4 s (8053bf92) |
  | vCPU 0, the first 369 TLBI broadcasts | 353 waited, 744.7 ms | 0 waited, 7 us |
  | vCPU 0, up to `ftrace_init` (about 145,000) | 9,135 waited, 6.14 s | 0 waited, 3.2 ms (6c5221dc) |
  | log lines of the secondary vCPUs (10^9 instructions each) to agent ready | 564 | 80 (6c5221dc), 75 (8053bf92) |
  | all vCPUs to agent ready: TLBI broadcasts, waited, time | 224,942, 71,370, 78.4 s | 224,603, 62,698, 75.2 s (6c5221dc) |

  The stall of #1604 is gone: the secondaries sleep in m1n1, and the
  boot reaches Linux in 12 s from GRUB, under U-Boot's 60 s watchdog. The
  broadcasts that still wait come once Linux runs its eight vCPUs on four
  host CPUs: a vCPU that runs and is not on a host CPU takes its mail late.
  That is the oversubscription of the pin, not `WFE`.
- **Debian 13 on `virt`, 4 vCPUs, the bench pin of #1205**
  (`python3 bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 4
  --repeats <n> --guest debian-13 --suite boot --hv-bin <build>`, firmware
  `/usr/share/AAVMF`), the same release builds. Sets 1 to 3 one after the
  other between 14:16 and 14:41, set 4 of each build from 15:01 to 15:22,
  then five rounds of one repeat of each build in turn from 15:23 with a
  boot deadline of 180 s (`--timeout-scale 0.1`). Host load average 9 to
  33, with e2e runs and VMs of other users on the host. `boot_to_agent_ready`
  in seconds, "stall" for a boot that the guest stall below held up:

  | Build | Set | Repeats | Median |
  |---|---|---|---|
  | before, b7dc46af0 | 1 | 28.81, 30.08, 26.02 | 28.81 |
  | before | 2 | 108.35 (stall), 26.65, 24.21 | 26.65 |
  | before | 3 | 39.07, 47.07, the third cut off by the end of the run | |
  | before | 4 | 29.76, 77.66, 26.75, 32.49, 25.26 | 29.76 |
  | before | in turn | 45.89, 29.75, 33.46, 45.01 | 39.24 |
  | after without the spin, 6c5221dc | 1 | 26.56, 87.30, 40.89 | 40.89 |
  | after, 8053bf92 | 1 | 29.21, 24.57, 32.21 | 29.21 |
  | after, 8053bf92 | 2 | 26.15, 28.40, 28.28 | 28.28 |
  | after, 8053bf92 | 3 | 28.17, 32.34, none (stall, emergency mode) | |
  | after, 8053bf92 | 4 | 71.23, 53.05, 32.44, none (stall, emergency mode) | |
  | after, 8053bf92 | in turn | 112.86 (stall), 36.79, none in 180 s (stall), 32.20 | |

  Round 5 in turn started no VM: the VM slots of the bench were taken by
  VMs of other users. Over every boot that reached the agent, the median
  is 30.08 s before (17 boots) and 32.2 s after (14 boots).

  The guest stall. In some boots systemd's starts of `systemd-udevd`,
  `systemd-journal-flush` and `systemd-resolved` and the device of the
  ESP hang until systemd's 90 s job timeout. Twice the device timed out
  first and the guest went to emergency mode. In such a boot all four
  vCPUs are idle (no vCPU logs 10^9 instructions for 80 s and more), the
  time in `WFE` stays at 30 to 50 ms per vCPU for the whole boot, and
  `random: crng init done` comes late (40 to 114 s, against 12 to 18 s in
  a boot without it). The stall is not a vCPU that waits in `WFE`: the
  vCPUs sleep in `WFI`. It comes with the build before too (set 2, 108 s,
  the same jobs, crng at 27.7 s). Boots with a stall of 90 s: before 1 of
  18, after 4 of 17. Its cause is not found. This card does not show that
  the change causes it, nor that the change has nothing to do with how
  often it comes.

  The build without the spin lost 12 s and 22 s of the r2 boot in systemd's
  start with more instructions on vCPU 0; the vCPU log of 8053bf92 shows
  why the spin is there: in one boot each vCPU waits 2,000 to 15,000
  times in `WFE`, every wait with an exclusive mark, and 97 to 99 % of the
  waits end within the 50 us spin, a few tens of ms per vCPU in all.
  Without the spin each such wait slept at least 20 us and saw a plain
  unlock only at its next look.
- **What this card does not do.** The broadcasts that wait for a vCPU
  that runs but is off its host CPU (the eight vCPUs on four host CPUs
  above) still wait. Asahi's `noautostart` guard of #1604 stays. A plain
  store of another vCPU does not wake a `WFE` wait at once (only the look
  of the spin and the polls sees it). The guest stall above is open.
- **Sources.** General knowledge of the event register, `SEV`, `SEVL`,
  the wake-up events of `WFE`, the global monitor's event, and the layout
  of CNTKCTL_EL1 and CNTHCTL_EL2. No file of S2 to S5, no QEMU source
  (X1), no Arm ASL, XML or pseudocode (X2), no Unicorn (X3).

The logs and the scripts are on helios under `/home/vmlab/src/stc/b1607/`.

## Card #1625 (2026-12-04): a virtio-blk flush stalled the guest's reads

- **The finding.** The stall of #1607 (a Debian `virt` boot of the bench
  of #1205 where systemd's jobs hang until the 90 s job timeout, the
  vCPUs idle in `WFI` and `random: crng init done` late) is the disk, not
  the CPU core and not entropy. The guest has no entropy source on this
  machine (`EFI_RNG_PROTOCOL unavailable`, `KASLR disabled due to lack of
  seed`, no `RNDR`, no `rng-seed`), but the crng is late only because a
  stalled guest takes few interrupts: in a boot without a stall it is
  ready at 13 to 18 s. With a probe build (the GIC's and every virtqueue's
  state dumped while the guest was idle, and the time of each request on
  the queue thread), every stall was a `VIRTIO_BLK_T_FLUSH`. The device
  ran the flush on its one queue thread: the qcow2 metadata writes and
  `fsync` of the overlay. On helios (btrfs on LUKS, 93 % full, load
  average 20 to 30) one such sync took 0.2 to 26 s. Every request behind
  it waited, the reads of the boot included, so the vCPUs had nothing to
  do. One 1-vCPU boot made 13 flushes, 72 s in all, the longest 25.8 s;
  one 4-vCPU boot 7 flushes, 14.3 s in all, the longest 4.9 s. The GIC and
  the rings were consistent during a stall (`avail.idx` 4 ahead of the
  device, no interrupt lost). A second flush with nothing new to sync
  still took up to 4 s, so a sync ahead of the flush does not help.
- **The change.**
  - `DiskImage` has a flush in steps (`flush_start`, `flush_continue`,
    `FlushStep`, `SyncJob`, in `vmlab-disk`): the image does its metadata
    writes in a step and hands out each sync as a job that runs without
    the image. qcow2 keeps its order (refcounts, a sync, the L1 and L2
    tables and the header, a second sync only when a mapping changed or a
    table was evicted). An image that nothing wrote since it was opened,
    and that has no dirty metadata, needs no sync (the open's dirty-bit
    sync was 8 s of one boot). The default of the trait is the old
    `flush`. Syncs are `fdatasync` (`File::sync_data`), as a host flush
    of QEMU is: the data and the length, not the times.
  - The virtio-blk device runs each sync on a helper thread
    (`<id>-flush`), which wakes the queue (`VirtioDevice::set_queue_wake`,
    `QueueWake`, given by `QueueWorker`) when it is done. While a flush is
    in flight, reads (`T_IN`, `T_GET_ID`) are served, and every other
    request is held in ring order and served when the flush ends. The
    flushes held behind a flush end with one flush. A quiesce for a
    snapshot ends the flush in flight and serves what it held; a reset
    or a restore drops it. A device with no wake runs the flush in line,
    as before.
  - The guest still waits for each flush to be durable on the host, as
    under QEMU's default `cache=writeback`; a flush is never answered
    before its sync.
- **Tests.** In `vmlab-hv-devices`: reads pass a flush while writes wait;
  the flushes behind a flush in flight share one flush; a failed sync
  fails the flush and releases what waited; a quiesce ends a flush in
  flight with the requests behind it; a reset drops it; without a wake a
  flush runs in line; the wake of a device kicks its queue on the worker.
  The durability contract of the flush path, each with its test in
  `virtio/block.rs` (the syncs held on a channel the test releases):
  a flush completes only after its last sync, the qcow2 mappings' too
  (`a_flush_completes_only_after_its_last_sync`); a write completed
  before a flush reaches the disk before the flush starts, and a read
  during the flush returns it
  (`a_read_during_a_flush_returns_the_write_completed_before_it`); a
  write given during a flush reaches the disk only after the flush
  completes, and the flushes given after it cover it
  (`a_flush_syncs_off_the_queue_and_reads_pass_it_while_writes_wait`,
  `the_flushes_behind_a_flush_in_flight_share_one_flush`); a quiesce runs
  every sync before it completes the flush
  (`quiesce_ends_a_flush_in_flight_with_the_requests_behind_it`,
  `quiesce_runs_every_sync_of_a_flush_in_flight`); a reset or a restore
  never reports the flush done (`reset_drops_a_flush_in_flight`,
  `restore_drops_a_flush_in_flight`).
  In `vmlab-disk`: a raw flush in steps is one sync; a qcow2 flush in
  steps hands out its syncs and ends synced; and at the S2 seam, an image
  copied after a flush in steps and before it is closed passes
  `qemu-img check` and holds every write
  (`s2_a_flush_in_steps_leaves_a_checkable_image_before_close`). No test
  has a wall-clock limit: the held syncs are released by the test.
- **The boots.** The Debian 13 `virt` bench of #1205 on helios, the
  1-vCPU and 4-vCPU sets side by side on separate host CPUs (24-27 and
  16-23), seconds to agent ready. A stall is a systemd job that ran into
  the 90 s timeout, emergency mode, or no agent.

  | build | vCPUs | seconds to agent ready | stalls |
  |---|---|---|---|
  | before, 8d3e528e | 1 | 40.87, 72.40, 50.95, 52.94, 81.04, 49.37, 42.72, 76.34, 86.63, 46.90 | |
  | before, 8d3e528e | 4 | 30.87, 68.38, 26.07, 32.19, 41.53, 33.19, 76.77, 37.94, 28.70 | |
  | after, 243ea357 | 1 | 69.36, 37.39, 48.45, 117.18, 36.31, 40.22, 37.90, 36.17, 33.01, 33.99 | 1 (`systemd-journal-flush`, 90 s) |
  | after, 243ea357 | 4 | 30.19, 61.17, 136.40, 26.20, 28.91, 53.70, 36.44, 29.59, 29.01, 26.58 | 1 (`systemd-journal-flush`, 90 s) |

  The 4-vCPU set before the change has 9 boots: the tenth did not run.
  The median falls from 51.9 s to 37.6 s at 1 vCPU and from 33.2 s to
  29.9 s at 4 vCPUs. In boots of a probe build of the change, the probe saw
  no request on the queue thread wait longer than 236 ms (a write), and
  the vCPUs no longer sit idle behind a flush while the guest has reads to
  do. The crng is ready at 13 to 20 s in every boot without a stall. The
  stall that remains is one job: `systemd-journal-flush` copies the
  journal to `/var/log/journal` with a chain of `fsync`s, and each one
  waits for a host sync of the overlay, which on helios under load takes
  up to 22 s. That wait is the guest asking for durability. A flush that
  is answered before its sync would end it, but it would lose the guest's
  data on a host crash. The 4-vCPU stall ran while a test of mine wrote and
  compared a 1 GiB file on the same file system. So the card's bar, 10
  boots at each vCPU count with no stall, is not met on helios as it is
  loaded now (load average 22 to 29, the file system 93 % full). The board
  lead dropped that bar for this reason: the card is done with the
  flush path's correctness held by tests and these numbers recorded.
- **What this card does not do.** It does not give the guest an entropy
  source: entropy is not the cause. The machine has no virtio-rng and the
  firmware no `EFI_RNG_PROTOCOL`, which other work may add. The flush
  latency of the host is not vmlab-hv's.
- **Sources.** The VIRTIO 1.2 specification (the block device's
  `VIRTIO_BLK_T_FLUSH`, the order of requests), the qcow2 specification,
  and `fdatasync(2)`. No QEMU source, no Arm ASL, XML or pseudocode, no
  Unicorn. The CPU core is not changed.

The logs and the scripts are on helios under `/home/vmlab/src/stc/b1625/`.

## Card #2990 (2026-12-23): a `TLBI` drops a part of the jump cache

- **The finding.** Every `TLBI` emptied the whole jump cache of the JIT. A
  Debian 13 arm64 boot and a load of many processes on 4 vCPUs apply 5.5
  million `TLBI` of a page and 110,000 of an ASID, about three quarters of
  them from another vCPU, and 800 of everything. No guest here used a range.
  Each emptying cost about 95 misses, and most of the pages named hold data.
- **The change.**
  - An entry of the jump cache holds the size of the stage 1 mapping that its
    PC was fetched through, as the TLB holds it. A `TLBI` of a page or of a range drops each entry whose mapping
    holds one of the pages, so a block of 2 MiB goes whole. The ASID and the
    regime of the `TLBI` are not looked at: more goes than must.
  - A filter of 16,384 bits says which mappings the cache may hold. A `TLBI`
    of a page without code reads the filter and looks at no entry. One that
    finds its page there looks at all 4,096 entries and makes the filter
    again.
  - An ASID that is invalidated gets a new number in the key of the entries,
    so its entries never hit again, without a look at them.
  - What stays as it was, an empty cache: a `TLBI` of everything, of a
    regime, by IPA, of an ASID in a regime that does not run, a range
    without a granule or past the limit, and more than 64 drops that wait.
  - A `TLBI` still ends the block, and one from another vCPU still ends the
    run of compiled code before that vCPU answers. The drop comes before the
    next lookup or run.
- **The proof.** `tests/jump_tlbi.rs`, each test on the JIT with chaining and
  in the interpreter (card #3017 added the interpreter to the two tests with
  a second vCPU). Both leave the same registers, which the last test does not
  compare, as its count of turns depends on time: a page mapped to other code
  (granules of 4K, 16K and 64K, by page and by range), a block split into
  pages, a page that loses the right to execute, an ASID used again, a
  chained jump into the page, and a `TLBI` from another vCPU, also into a
  loop that runs in compiled code. Without the drop a call can reach stale
  code. The test of a page without code keeps the same mapping, so only
  its JIT counters can detect a missing invalidation request.
  With every mapping recorded as 4 KiB the test
  of the split block fails. In `vmlab-hv-tcg-jit` a model test of 3,000
  rounds compares the cache with a list of what must go. A boot and the load
  with `VMLAB_HV_JIT_CHAIN=verify`, which compares each hit with the lookup
  of the run loop, had no mismatch.
- **The counters**, 4 vCPUs, boot and load, the median of 6 runs:

  | | before | after |
  |---|---|---|
  | emptyings of the jump cache | 5.58 million | 84,000 |
  | misses | 533 million | 212 million |
  | hits in code | 1,218 million | 1,540 million |
  | looks at all entries | none | 20,000 |

- **The time**, 4 vCPUs, the median of 6 pairs. Both builds ran at the same
  time, each on five cores that share one L3, and changed places after each
  pair:

  | | before | after | lower after in |
  |---|---|---|---|
  | many processes, seconds | 38.2 | 37.9 | 3 of 6 |
  | many processes, host instructions | 601.6 G | 596.5 G | 3 of 6 |
  | `mmap` and `munmap`, seconds | 19.1 | 15.5 | 6 of 6 |
  | `mmap` and `munmap`, host instructions | 577.8 G | 510.4 G | 6 of 6 |
  | the boot, host instructions | 428.0 G | 423.3 G | 3 of 6 |

  With 1 vCPU, the median of 4 pairs: many processes 73.3 s and 72.1 s, with
  1 % more host instructions after in all 4, `mmap` and `munmap` 43.0 s and
  38.1 s (lower in all 4), and the boot 350.0 G host instructions in both.

  So a load that unmaps pages takes 19 % less time with 4 vCPUs and 11 %
  less with one. The boot and the load of many processes take the same time
  within the noise. A first form that looked at
  all entries for each ASID cost 2 to 4 % more instructions in the load of
  many processes, which is why the ASID has a number.
- **How not to measure it.** `bench/run.py` chooses its CPUs for each run.
  Pairs taken so compared one core group with two, and showed the change up
  to 58 % slower or 23 % faster in cycles at equal instructions. Give both
  sides `--cpus` with cores of one L3.
- **Sources.** The TLB of this crate and the rustdoc of the JIT. No QEMU
  source, no Arm ASL, XML or pseudocode, no Unicorn.

## Card #3048 (2026-12-23): fewer misses of the jump cache and of the fast TLB

- **The finding.** In a macOS boot to the login window compiled code left its
  path mostly for two reasons: a miss of the jump cache (3.8 for each 1,000
  guest instructions) and a miss of the fast TLB (4.7). Interrupt checks and
  changes of the address space are less than 0.1. The jump cache was too small,
  gave one PC one place whatever the address space, and was emptied by changes
  that left its entries true.
- **The change.**
  - The jump cache has 16,384 entries, and the place of a PC depends on the
    address space (`Jit::spread_jump_spaces`). riscv64 has the size and not
    the spread, because `drop_jump_page` looks at the places of one page.
  - A new table base under the ASID of now keeps the jump cache, as it keeps
    the TLB: a `TLBI` drops what the guest changed. A `TLBI` by range of more
    than 512 pages drops its own pages from the jump cache. A write of a
    permission register of SPRR empties it only when a right to execute moves,
    at the privileged level, its guarded state or EL0.
  - The filter of card #2990 is a count for each mapping, with the sixteenths
    of the cache that got entries of it. A `TLBI` of a page of code looks at
    those and not at every entry.
  - Each table of the fast TLB has 1,024 entries.
- **The proof.** `tests/jump_tlbi.rs` has a long range, and a new table base
  under the same ASID followed by the `TLBI` of that ASID, on the JIT and in
  the interpreter. `mmu::tests::new_rights_empty_the_jump_cache_when_one_to_execute_moves`
  covers each half of the SPRR rule in both guarded states. In
  `vmlab-hv-tcg-jit` the model test of 3,000 rounds runs with the places spread
  and not, with ranges of up to 2^22 pages, and checks at its end that no count
  is left. A Linux boot and its load with `VMLAB_HV_JIT_CHAIN=verify` had no
  mismatch.
- **What did not work.** One word of 64 bits for each group of 64 places, in
  place of the filter: the words fill, each `TLBI` looked at 115 of the 256
  groups, and the load of many processes took 1,334 G host instructions
  against 613 G. 32,768 entries miss 12 % less than 16,384 and gave the same
  share of the dispatch.
- **The numbers** are in
  `hv/docs/plans/phase-macos-m1/reports/card-3048.md`.
- **Sources.** The TLB of this crate, the rustdoc of the JIT, and the module
  text of `gxf.rs` for SPRR. No QEMU source, no Arm ASL, XML or pseudocode, no
  Unicorn.

## Card #3062 (2026-12-24): a vCPU that panics inside its run loop

- **The question.** `Cpu::run` marks the CPU as running, calls `run_inner`,
  and clears the mark after it. A panic in `run_inner` leaves the mark, and
  another CPU that posts mail then waits in `Side::broadcast` without end
  (card #1580 met this in a test process).
- **The answer.** In `vmlab-hv` the wait ends with the process, so the core
  is unchanged. `main` calls `diagnostics::report::configure` before it
  builds the machine, and that sets a panic hook for the whole process. The
  hook runs on the thread that panics, before anything unwinds: it sends the
  event `exiting` with the reason `panic`, writes the crash report, and ends
  the process with exit code 3. A CPU that spins does not hold up the exit.
- **What the hook can wait for.** It reads the state of the machine with
  `try_lock`, the control socket has a write timeout of 1 s, and the last
  lines of the log have 5 s and the output files 10 s. In `finish_report`,
  acquiring the stderr lock and writing the final line to stderr both have
  no time limit. No code of `vmlab-hv`
  replaces the hook or raises a panic that passes it by (`resume_unwind` is
  in tests only). A panic inside the hook aborts the process.
- **Compiled code.** A helper that compiled code calls is `extern "sysv64"`,
  and a panic cannot unwind out of it. The hook runs before that, so the
  process ends in the same way. Without the hook it aborts.
- **Devices.** A plain device access takes the CPU out of its loop
  (`Quiesce`), so a panic in the device leaves no mark. The device read of
  an exclusive load does not, and the test panics there.
- **The other cores.** A riscv64 hart has no mailbox and waits for no other
  hart: `sfence.vma` is local, and the guest sends its own interrupts. No
  machine runs the x86 core of `vmlab-hv-tcg` on a vCPU thread. KVM vCPUs do
  not wait for each other in the process. The hook covers the threads of all
  of them.
- **The tests**, in `vmlab-hv-vmm`, `vcpu::emulated_tests`:
  `a_panic_inside_the_run_loop_ends_the_process` starts a process with the
  hook and two vCPUs, one of which sends `TLBI VMALLE1IS` again and again
  while the other panics with its mark set. It asks for exit code 3, the
  thread `vcpu-1` and the crash report, in the interpreter and with the JIT.
  The ignored control `without_the_panic_hook_the_other_vcpu_waits` runs the
  same process without the hook: the thread of the panic ends, and the other
  vCPU makes no round for a second. The process of both has a time limit of
  60 s of its own.
- **What stays.** A process that runs `Cpu` on threads and has no such hook,
  as the tests and examples of this crate, can still wait without end after
  a panic. Its author has to end the loop of the CPU that is gone, as the
  test of card #1580 does.

## The counts of compiled code (phase macos-m1, card #3133)

- `VMLAB_HV_JIT_COUNTS=1`, `on` or `true` lets compiled code count its inlined
  accesses, its jumps to the next block and its hits of the jump cache
  (`Jit::counting`). It is off by default, and these three counts of the log
  are then 0. The riscv64 CPU has the same switch. The tests turn it on
  themselves (`Cpu::set_jit_counting`).
- The line `hot code:` of each vCPU in the log gives the guest instructions
  compiled and the bytes of the hot code by its parts
  (`vmlab_hv_tcg_jit::HOT_PARTS`), with the switch or without.
- On `apple-m1` a form that signs or checks a pointer calls a pure helper
  (`helpers::pauth::in_words`). Compiled code calls it with its six words in
  registers (card #3170, `helpers::pauth::in_registers_of`).
  `tests/apple_pauth_inline.rs` compares 28 forms with the general helper in the
  interpreter, in compiled code and under K3.

## A store with release before a load with acquire (card #3288)

- **The fault (stop G1790 of macos-m1).** `STLR` and `STLUR` were plain
  stores of the host. The architecture keeps a store with release before a
  later `LDAR` or `LDAXR` of the same CPU, and compilers rest on it: a C++
  store and load with `seq_cst` are `STLR` and `LDAR` with no barrier between
  them. An x86 host lets the load go ahead while the store waits in its store
  buffer. The atomics of the guest and `STLXR` are locked instructions of the
  host and were in order.
- **The fix.** `lift::loadstore::fence_release` runs `FULL_FENCE` after the
  store, in the interpreter and in compiled code.
- **The test**, in `vmlab-hv-vmm`, `vcpu::emulated_tests`:
  `a_store_with_release_is_seen_before_a_later_load_with_acquire` has two CPUs
  store a flag each and load that of the other, 20,000 rounds. Without the
  fence 5 to 31 rounds gave the outcome that the architecture forbids, with it
  none. The same rounds with `SWPL` gave none before the fix too.
- **A CPU knows its instruction sets when it is made (stop G1791).** It learned
  them at its first translation. A CPU that ran a block of the shared store
  before that, and left it through a fault, lifted the block for the smallest
  CPU, and the process ended with "a block lifted again is not the block that
  was compiled". The test is
  `a_cpu_that_translated_nothing_leaves_a_shared_block_through_a_fault`.

## The instruction sets of a block that is lifted again (card #3577)

- **The fault (stop G2330 of macos-m1).** The fix of G1791 was not whole. A
  machine makes each of its CPUs as the smallest one, and gives it its model
  when it starts (`Cpu::start`). The CPU learned its instruction sets when it
  was made, and again at its first translation. Between its start and that
  translation it still lifted for the smallest CPU, so a block of the shared
  store that it left through a fault in that time ended the process.
- **The fix.** A lift reads nothing of the CPU any more. The instruction sets
  of a block are in its record (`record::Source::features`), beside its
  context and its flags.
- **The message names what differs**, as names of fields and counts
  (`Compiled::differs`). The check still stops the CPU.
- **A guest that writes over the code between the two lifts** is no
  difference: the second lift reads the words of the record, not the memory.
- **The tests**, in `vmlab-hv-vmm`, `vcpu::emulated_tests`:
  `a_cpu_that_translated_nothing_leaves_a_shared_block_through_a_fault`, now
  also with CPUs that start as in a machine, and
  `cpus_that_start_leave_shared_code_that_changes_through_a_fault`, 7 CPUs that
  start 2,000 times each while another one writes over the code. Both gave the
  message before the fix, the second one in its first round.

## A store-only `DSB` before a load (card #3410)

- **The fault.** `DSB ST` and its forms `OSHST`, `NSHST` and `ISHST` had no
  fence of the host, so an x86 host let a later load go ahead of the store
  before the barrier.
- **What the manual says** (Arm Architecture Reference Manual, DDI 0487 issue
  N.a). B2.3.7, "DSB-ordered-before": an explicit write before a `DSB ST` is
  ordered before every later effect but the implicit ones of a table walk and
  of an instruction fetch. B2.6.9: no later instruction does any part of its
  work until the `DSB` completes. C6.2.152: the three other forms behave as
  `ST`. `DMB ST` is weaker: B2.3.7, "Barrier-ordered-before", names later
  writes only. So `DMB ISHST` stays without a fence.
- **The fix.** `system::orders_store_load` gives each store-only `DSB` the
  `FULL_FENCE` of the other barriers, in the interpreter and in compiled code.
- **The tests.** In `vmlab-hv-vmm`, `vcpu::emulated_tests`:
  `a_store_before_a_store_only_dsb_is_seen_before_a_later_load` has two CPUs
  store a flag each, run the barrier and load the flag of the other. Without
  the fix each of the four forms gave the forbidden outcome, in 22 to 738 of
  20,000 rounds, compiled and interpreted. With it there are none.
  `tests/litmus.rs` has `dsb ishst` too, and
  `only_the_barriers_that_order_a_store_before_a_load_fence_the_host` lists the
  options of both instructions.
- **The cost.** A Debian 13 boot at one vCPU runs 211,735 and 221,431 such
  barriers in its first 10 s (two boots). In a loop of a store, the barrier and
  a load in compiled code, one takes about 11 ns more than before (62 ns
  against 51 ns a loop), so those of the 10 s take about 2.4 ms.
  The time of that boot to agent ready does not show it. Two sets of 5 boots
  before and 5 after, in turn, on a host with other work, in s:

  | Set | Before | Median | After | Median |
  |---|---|---|---|---|
  | 1 | 22.4, 24.3, 22.5, 24.6, 23.1 | 23.1 | 22.7, 32.2, 24.6, 27.1, 24.6 | 24.6 |
  | 2 | 36.4, 28.4, 32.3, 41.9, 40.2 | 36.4 | 33.0, 28.5, 40.7, 32.3, 36.4 | 33.0 |

  The medians of the two sets move in opposite directions, and one build
  spreads over more than they differ.

# Verification of the riscv64 core, card C1 (#1251)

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
- `just tcg-rv64-decode-sweep`: RESULT_SWEEP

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
- The executed encodings of the three boots (M2): RESULT_BOOTS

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

RESULT_SPEED

## Sources

L1 (the `ast` clauses and the configuration of the pinned sail-riscv), L2
(the opcode tables and the instruction descriptions of the RISC-V
Instruction Set Manual, volumes I and II), L6 and L7 (built at test time,
never committed). Not read: QEMU (X1), Unicorn or any GPL emulator (X2).
QEMU ran only as a program, for the boot encodings of M2.

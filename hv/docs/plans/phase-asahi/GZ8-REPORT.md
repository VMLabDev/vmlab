---
slug: phase-asahi-gz8-translator
kind: verification
created: 2026-12-08
card: 1743
---

# GZ8 of GS1: the translator's arithmetic and control flow

The verification report of row GZ8 of `GS1-GPU.md` (GP-c slices 2 and 3,
GU6). The codes are those of `GS1-GPU.md`. Every number is *measured* on
helios on 2026-12-08 at the commits of the branch `card-1743`.

The seam of the row, the pass rate of the dEQP shader groups in the guest,
is not in this card (see "The dEQP baseline in the guest" at the end).

## What the card built

- **The generated corpus** (`hv/scripts/agx-oracle/alu.c`, run by
  `agx-oracle.sh`): fragment programs built as NIR and compiled by Mesa's
  AGX compiler at the pin of GW2, each one NIR operation of 32 or 16 bits
  on sources made from four uniforms and the pixel, or one of 9 control
  flow programs (`if`, `if`/`else`, nested `if`, a float condition, counted
  loops, `continue`, nested loops, a loop in an `if`, a `break` from a
  nested `if`). Kept as `vmlab-hv-agx/tests/corpus/alu.jsonl`. Mesa itself
  refuses 3 (`i2i16` 32, `ufind_msb` 16, `f2f16_rtz` 16). The same program
  sweeps instruction words through Mesa's disassembler
  (`tests/corpus/encodings.jsonl`).
- **The conformance corpus** (`hv/scripts/agx-deqp.sh`,
  `agx-oracle/deqp.py`, `agx-oracle/fence-shim.c`): Mesa's GL and EGL with
  the asahi driver, deqp-gles2 of VK-GL-CTS `opengl-es-cts-3.2.14.1` for
  the surfaceless platform, and `dEQP-GLES2.functional.shaders.*` run on
  Mesa's noop asahi drm-shim with `AGX_MESA_DEBUG=shaders`, which prints
  each program Mesa writes in its disassembly syntax with its bytes. The
  drm-shim stubs the syncobj ioctls, so our preload gives each fence a
  signalled sync file. No device of the host is opened. Kept, one distinct
  part of a program a line, as `tests/corpus/deqp.jsonl.gz`.
- **The table** (`isa.rs`): the instructions of slices 2 and 3 added to
  those of GZ6, 90 rows in all, with their operand encodings, the float
  source modifiers, the conditions, the rounding modes and Mesa's printed
  forms.
- **Slice 2** (`translate/flow.rs`, `program.rs`): a part may hold control
  flow. `r0l` is the nesting counter of GF12, kept as the register it is;
  `if`, `else`, `while`, `pop_exec` and `update_exec` (Mesa's `push_exec
  0`) change it for every thread, and every other instruction runs in a
  selection on "the counter is zero". A backward `jmp_any` closes a loop;
  a forward `jmp_none` skips code in which no thread is active and is
  translated as nothing. A call, a return and any other jump are refused
  (GX6). Mesa's compiler at the pin writes no call: `agx_compile.c` stops
  on any function but the entry point and the preamble ("General functions
  not yet supported").
- **Slice 3** (`translate/alu.rs`): the integer, bit, conversion and float
  operations in both widths, with half floats, `sat`, the float conditions
  of `csel`, and the functions of GF12 (`rcp`, `rsqrt`, `rsqrts`, `exp2`,
  `log2`, `sinr`/`sinc`). The rounding of the functions is the host's
  (GR2), and so is the split of a sine between `sinr` and `sinc`.
- **The executor** (`exec.rs`, `spirv.rs`): the SPIR-V that the slices
  emit (selections, loops, 64-bit and 16-bit arithmetic, GLSL.std.450).

## The harness and its count

`vmlab-hv-agx/tests/alu.rs` and `tests/deqp.rs`, in `ci::check` through
`hv-test`.

For each generated program: **D**, every instruction's line equals Mesa's,
address and bytes included; **S**, each part decodes and ends at its
`stop`; **T**, it translates; **V**, `spirv-val --target-env vulkan1.0`
accepts the module; **E**, the module, run by the executor at four pixels
for each of four sets of uniforms, gives what the NIR operation means, by a
reference written in the test from the meaning of the operation. The float
functions are checked within a stated tolerance (GR2), and a point where
NIR leaves the result undefined is skipped and counted.

| Generated corpus | Value |
|---|---|
| Programs | 192 (183 arithmetic, 9 control flow) |
| Instructions decoded, each matched to Mesa's line | 2,261 |
| Through D, S, T, V and E | 192 of 192 |
| E: points checked | 3,050 |
| E: points skipped, undefined in NIR | 22 |
| Swept encodings matched to Mesa's line | 2,041 |
| Swept encodings refused for a register source with no hint (Mesa's compiler writes none) | 351 |

For the conformance corpus, D and the count. These programs read and write
varyings, sample and spill, which are slices 4 and 5 (GZ7, GZ9, GZ10), and
a fragment main part falls through to the epilog that the GL driver links
at draw time, so T is for those cards. The test asserts that every
instruction the table decodes prints as Mesa printed it, and that every
instruction it refuses is one of a later slice.

| Conformance corpus | Value |
|---|---|
| dEQP cases run | 10,252 |
| Shaders compiled by Mesa | 27,600 |
| Distinct parts (main or preamble) | 5,038 |
| Instructions | 101,790 |
| Decoded by the table, each matched to Mesa's line | 79,512 |
| Refused, all of later slices | 22,278: `st_var` 17,277, `iter` 2,884, `load` 1,924, `stack_store` 160, `sample_mask` 12, `stack_load` 10, `pixwait` 7, `stack_adjust` 4 |
| Parts wholly in the table | 121 |

The pass rate of that run (1,019 of 10,252) means nothing, as the drm-shim
executes no draw, and is not a baseline.

## GU6

GU6 asks how many of the 136 instructions of AGX2 the GL driver emits for
the proof programs and the dEQP groups.

- **The dEQP groups** reach 50 distinct instructions by Mesa's mnemonic.
  The table decodes 42 of them: every arithmetic and control flow
  instruction they reach (`and`, `or`, `xor`, `csel`, `extr`, `iadd`,
  `isub`, `imul`, `imadd`, `fadd`, `fmul`, `ffma`, `hadd`, `hmul`, `hfma`,
  `floor`, `ceil`, `trunc`, `f_to_s32`, `f_to_u32`, `s32_to_f`, `u32_to_f`,
  `u16_to_f`, `rcp`, `rsqrt`, `rsqrts`, `exp2`, `log2`, `sinr`, `sinc`,
  `ldimm`, `mov`, `if`, `else`, `while`, `jmp_any`, `jmp_none`,
  `pop_exec`, `update_exec`, `wait`, `stop`) and `smpf`, decoded for
  GZ10. The other 8 are those of later slices in the table above.
- **The proof programs and the generated corpus** (`bg_eot.jsonl` and
  `alu.jsonl`) reach 58 rows of the table.
- **D**: 32 rows of the table are reached by no program of those two
  corpora. The dEQP groups reach 5 of them (`extr`, `jmp_none`,
  `else_fcmp`, `while_fcmp`, and `smpf`, whose translation is GZ10's), so
  27 rows are decoded and printed as Mesa prints them but reached by no
  program, and stay D: `imsub`, `u8_to_f`, `s8_to_f`, `bfi`, `bfeil`,
  `shlhi`, `shrhi`, `asrh`, the bit operations `not_a`, `mov_a`, `zero`,
  `andn1`, `nor`, `xnor`, `orn1`, `orn2`, `nand`, `one`, `intl`, `dfdx` and
  `dfdy` (GZ9: they need a quad), `trap`, `jmp_incomplete`, `ret`,
  `call_reg`, `call` and `else_icmp`.

## Findings

- **F1. `ifind_msb` of 16 bits.** Mesa's compiler at the pin writes, byte
  for byte, its 32-bit program for `ifind_msb(u2u16(x))`, so a source whose
  16-bit value is negative and 32-bit value positive gives the 32-bit
  answer (0xfff0 gives 15 where NIR's meaning is 3). The harness checks the
  translation against what the code means and asserts that the two
  programs are the same bytes (`WRITTEN_AS_32`).
- **F2. A 16-bit sine loses with its argument.** The phase `x / 2pi` of a
  half has 11 significant bits, so the error of Mesa's 16-bit sine grows
  as `|x| * 2^-10` radians (sin(100) in halves: -0.470 for -0.506). The
  tolerance of E follows that.
- **F3. No call in a GL shader.** See slice 2 above: calls, the stack of
  returns and `jmp_incomplete` are decoded and refused by the translation
  (GX6), and no corpus reaches them.

## The dEQP baseline in the guest

The seam of row GZ8, the pass rate of the dEQP shader groups in the guest
with each failure named, is measured by the card after GZ7 and GZ9. Every
dEQP shader case draws: it needs the VDM stream, vertex fetch through the
address table and `st_var` (GZ7) and the varyings, `iter` and the
fragment epilog (GZ9). The conformance corpus shows the same thing from the
other side: 22,278 of its 101,790 instructions are of those slices.

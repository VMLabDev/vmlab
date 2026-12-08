---
slug: phase-asahi-gz8-translator
kind: verification
created: 2026-12-08
card: 1743
updated: 2026-12-09 (card 1761, GZ8b: the dEQP GLES 2 baseline in the guest)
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

The seam of row GZ8 was split to card 1761 (GZ8b) because every dEQP
shader case draws: it needed GZ7's draws and GZ9's varyings. It is
measured in the next section.

## GZ8b: the dEQP GLES 2 baseline in the guest (card 1761)

Measured on helios on 2026-12-08 and 2026-12-09 at the commits of the
branch `card-1761` (the runs at `3f0d600a8` and `418bc6da3`), on RADV `renderD129` under C2
(`flock win3d-gpu-AMD1.lock`, `timeout 1800` a run, RADV's ICD alone),
guest RAM imported as a udmabuf. Mesa at `mesa-26.3.1` (commit
`fec8830e`) was read for facts (D3), and nothing was copied. No Apple file
is in the repo or in CI (C2). The codes `B1` to `B5` are new and belong to
this section.

### What the card built

- **The test image** (`hv/scripts/asahi-deqp-gles2.sh`): deqp-gles2 of
  VK-GL-CTS `opengl-es-cts-3.2.14.1` (`067e8832`, the pin of the
  conformance corpus above) cross-built for aarch64 for EGL's surfaceless
  platform, linked against the distribution's GL stubs and run on Mesa's
  `libEGL.so.1` and `libGLESv2.so.2` of the initramfs. An ext4 image on
  the ANS2's disk, as GZ22's `deqp-vk` image is. The cases are those of
  `dEQP-GLES2.functional.shaders` in the must-pass list `gles2-main` of
  the tree: 10,101, in 51 files of at most 200.
- **The runner** (`hv/scripts/asahi-deqp-gles2/run-gles2.sh`, in the
  image): deqp-gles2 on a pbuffer of 256 by 256 in the configuration
  `rgba8888d24s8ms0`, the settings of Mesa's own runs of the suite (*from
  memory*). It prints one line for each case that did not pass and the
  counts of each file. A case that ends deqp-gles2 is a `Crash`, and the
  program starts again after it. The kernel's messages stay off the
  console (see "The console" below).
- **The seam test**
  `the_deqp_gles2_shader_cases_run_on_mesa_asahi_in_the_guest`
  (`vmlab-hv-tests` `s1_apple.rs`), the recipe `just asahi-gz8b`, the
  measure script `measure/gz8b/run.sh` (some files a boot, each run under
  the lock) and `measure/gz8b/table.py`, which makes the tables below from
  the results. The test asserts that every case of each file got a result.
  The pass rate is the baseline, not a bar.
- No feature code: the run starts on what `next` has.

### The baseline

Two runs of the 10,101 cases. The first two columns of counts are the
run with the settings of the runner above and `ASAHI_MESA_DEBUG=nocompress`
(Mesa does not compress its render targets, B2), at `3f0d600a8`. The last
three are a first run at `418bc6da3` on a pbuffer of 64 by 64 in EGL's
first configuration (RGB565) with Mesa's default, compression on. The
default at 256 by 256 in `rgba8888d24s8ms0` was not run (see "What is
left").

| Group | Cases | Pass | Fail | Pass, 64 RGB565 | Fail, 64 RGB565 | NotSupported, 64 RGB565 |
|---|---|---|---|---|---|---|
| preprocessor | 516 | 256 | 260 | 256 | 260 | 0 |
| constants | 79 | 9 | 70 | 9 | 70 | 0 |
| linkage | 49 | 5 | 44 | 5 | 44 | 0 |
| conversions | 524 | 54 | 470 | 54 | 470 | 0 |
| conditionals | 41 | 20 | 21 | 20 | 21 | 0 |
| declarations | 6 | 6 | 0 | 6 | 0 | 0 |
| swizzles | 648 | 0 | 648 | 0 | 648 | 0 |
| functions | 256 | 83 | 173 | 83 | 173 | 0 |
| keywords | 95 | 95 | 0 | 95 | 0 | 0 |
| reserved_operators | 24 | 24 | 0 | 24 | 0 | 0 |
| qualification_order | 34 | 23 | 11 | 23 | 11 | 0 |
| scoping | 76 | 44 | 32 | 44 | 32 | 0 |
| invalid_implicit_conversions | 256 | 256 | 0 | 256 | 0 | 0 |
| misc | 2 | 0 | 2 | 0 | 2 | 0 |
| indexing | 568 | 0 | 568 | 0 | 568 | 0 |
| loops | 625 | 0 | 625 | 0 | 625 | 0 |
| operator | 2,949 | 6 | 2,943 | 0 | 2,949 | 0 |
| matrix | 738 | 0 | 738 | 0 | 738 | 0 |
| return | 38 | 0 | 38 | 0 | 38 | 0 |
| discard | 25 | 0 | 25 | 0 | 25 | 0 |
| struct | 102 | 0 | 102 | 0 | 102 | 0 |
| builtin_variable | 22 | 0 | 22 | 0 | 22 | 0 |
| texture_functions | 17 | 1 | 16 | 1 | 16 | 0 |
| invariance | 36 | 36 | 0 | 0 | 0 | 36 |
| fragdata | 7 | 4 | 3 | 4 | 3 | 0 |
| algorithm | 4 | 0 | 4 | 0 | 4 | 0 |
| constant_expressions | 462 | 0 | 462 | 0 | 462 | 0 |
| function | 4 | 0 | 4 | 0 | 4 | 0 |
| random | 1,898 | 75 | 1,823 | 90 | 1,808 | 0 |
| **all** | 10,101 | 997 | 9,104 | 970 | 9,095 | 36 |

The failures by message, the case lists and the counts of each file are in
`measure/gz8b/`: `table-nocompress-256.md` and `table-default-64-rgb565.md`
(made by `table.py`), every case that did not pass with deqp's message in
`results-nocompress-256.txt.gz` and `results-default-64-rgb565.txt.gz`,
vmlab-hv's refusals in `refusals-*.txt` (each line once for each distinct
text: the addresses make one line a shader), the runs in `runs-*.log`.

**The cause of every failure.** Every `Fail` of the run without
compression has B1 as the cause it shows: vmlab-hv refuses the compute
job that reads the image back, so `glReadPixels` returns what the staging
buffer held. The run has 9,174 channel errors for 9,104 failures; in the
first five files (1,000 cases) they are 676 for 676 failures, one each,
and no passing case has one. Behind B1, the draws themselves were refused
for these causes, each logged once for each distinct text, that is about
once a shader or kernel (the counts are of
`refusals-nocompress-256.txt`):

| Refusal of vmlab-hv | Distinct lines | Likely cause, the card that has it |
|---|---|---|
| a compute kernel that names textures (the read-back blit, B1) | 38 | GZ16 |
| `smpf` with an implicit level in a vertex shader, main or preamble | 19 | GZ10: `texture_functions` vertex cases |
| no instruction of the table matches `b500…`: `stack_adjust`, a spill | 2 | slice 5 (the stack) |
| `mfsr` of a special register other than `thread_in_grid_x` and `_y` | 1 | the translator (GP-c) |
| `iterproj` with a coefficient register named by a register | 1 | GZ9's `iter` |
| a coefficient source 2 (a point coordinate, a primitive ID or barycentrics) | 1 | GZ9b's bindings |

With compression on (the 64 by 64 run), every render job is refused one
step earlier, by B2, and the read-back by B1 as well: 20,083 channel
errors for 9,095 failures, and no other refusal.

**The passes.** The 970 and 997 passes are cases that need no read-back:
every case of `keywords`, `reserved_operators`, `declarations` and
`invalid_implicit_conversions`, and the cases of the other groups that
expect the compile or the link to fail (*inferred*: while B1 holds, a case that
draws passes only as B5 says). Two kinds pass without drawing
anything right (B5): the 36 cases of `invariance`, which compare two
renders with each other, and the 6 cases
`operator.float_compare.equal.{lowp,mediump,highp}_vec4_{vertex,fragment}`.
So the baseline of the translator itself is 0 drawing cases: none can
pass while B1 holds.

### Findings

- **B1. The read-back is a compute blit that samples the image.** Mesa's
  GL driver reads a GPU-tiled render target back through a linear staging
  resource: `agx_blit_to_staging` calls `agx_blit`, which takes
  `asahi_compute_blit` whenever the blit allows it (`agx_pipe.c`,
  `agx_blit.c` at the pin). That kernel names the render target as a
  texture, which vmlab-hv refuses by name until GZ16 ("the kernel of the
  launch at ... names textures, which GZ16 binds"). The proof programs of
  GZ9c render into a linear buffer (see GZ9's report), which needs no
  blit, so no seam has met this before.
- **B2. Mesa compresses the window-sized render targets.** At the pin the
  driver compresses a twiddled render target that `ail_can_compress`
  allows, and vmlab-hv does not write a compressed colour target back
  (`target.rs`: "compressed true, image mode 0: not written back (GD6)",
  the compressed form of GD6 is GZ10's). Mesa reads its device flags from
  `ASAHI_MESA_DEBUG`; `AGX_MESA_DEBUG` is the compiler's, and a first try
  with it changed nothing. EGL's first configuration on this driver is
  RGB565, which the renderer refuses too ("channels 0xb, type 0, swizzle
  [2, 1, 0, 0]: not a format of GZ5"), hence the configuration of the
  runner.
- **B3. vmlab-hv ended once.** In the run of files 37 to 39 (one boot),
  after file 37 had printed its counts, vmlab-hv wrote a crash report and
  ended (`measure/gz8b/b3-crash.log`); the report was in the test's
  temporary directory and went with it. The last lines before it are the
  refusals of `smpf` in vertex shaders, `mfsr` and the texture cache
  converting a texture again. Files 38 and 39, each in a boot of its own,
  ran through. File 37's results are taken from the serial log of that
  run (200 failures), 38 and 39 from their own runs. The cause is not
  known.
- **B4. The host device was lost once.** In the run of files 46 to 48 a
  job of pipe 1 took 2.08 s on the host, and the next
  `vkQueueSubmit` returned `VK_ERROR_DEVICE_LOST` (RADV, `renderD129`).
  The run went on and ended normally (the cases fail at B1 either way).
  The account vmlab cannot read the kernel log, so whether amdgpu reset
  the GPU is not known. I treated it as the AMD form of an Xid and ran
  nothing more on the GPU after it.
- **B5. A pass is not always a draw.** dEQP compares the read-back with a
  reference. The `invariance` cases compare two renders with each other,
  and both are the same untouched buffer; the six `float_compare.equal`
  cases expect an image that the untouched buffer matches (*inferred*:
  their reference is the "false" colour). These 42 passes will turn into
  real results or failures when B1 is gone.
- **The console.** The guest's GPU driver prints a dozen lines for each
  channel error; with thousands of them the serial port carried mostly
  that, so the runner sets `dmesg -n 1`.
- **Time.** A boot takes under 20 s. A file of 200 cases takes from 10 s
  (negative cases) to about 6 minutes (`operator`, `matrix`): the whole
  run took about 3 hours with the waits for the lock, in runs of three
  files.

### What is left

- **The default run at 256 by 256** (`rgba8888d24s8ms0`, compression
  on), the baseline of the driver as it ships, is not measured. It is
  `just asahi-gz8b` with no `debug`, about 3 hours. The 64 by 64 run
  above shows what it will show while B1 and B2 hold.
- **B3's crash report.** Run files 37 and 38 in one boot again and keep the
  temporary directory (`measure/gz8b/run.sh 37 38 2` with a copy of
  `crash-*.json` taken while it runs).
- **B4.** Someone who can read the kernel log of helios should look for an
  amdgpu reset at 2026-12-09 05:50:47 AEST.
- The baseline means more after GZ16 (B1) and the compressed form of GD6
  (B2): then the draws reach the translator's own refusals in the table
  above.

---
slug: phase-asahi-gz6-harness
kind: verification
created: 2026-12-07
card: 1690
---

# GZ6 of GS1, the harness half: Mesa's compiler as the oracle of GP-c

The verification report of the harness half of row GZ6 of `GS1-GPU.md`
(GD5, GW2, GP-c slices 1 and 2 for straight code). The codes are those of
`GS1-GPU.md`. Every number is *measured* on helios on 2026-12-07 at the
commits of the branch `card-1690`. The seam of GZ6 (`glClear` and
`glReadPixels` in a guest) needs GZ5 and is not part of this half.

## What the card built

- **The corpus** (`hv/scripts/agx-oracle.sh`, `agx-oracle/corpus.c`,
  `agx-oracle/group.py`). The script builds Mesa at the pin of GW2
  (`mesa-26.3.1`, commit `fec8830e`) with `-Dgallium-drivers=asahi
  -Dtools=drm-shim` in an archlinux container, links `corpus.c` (ours)
  against Mesa's static libraries and runs it under Mesa's asahi drm-shim,
  so no device of the host is opened. `corpus.c` calls Mesa's own
  `agx_get_bg_eot_shader` for every render target format of the GL driver
  (the predicate of `agx_is_format_supported` for a render target, written
  again), for the clear, the load and the store, at 1, 2 and 4 samples,
  with the uniform reservation of `agx_state.c`. Each program is written
  with its key, its compiled facts, its code and Mesa's disassembly of each
  part. The repo keeps the result, `vmlab-hv-agx/tests/corpus/bg_eot.jsonl`:
  the output of Mesa's compiler as a running program, no Mesa source and no
  Apple file (C2).
- **Slice 1** (`vmlab-hv-agx/src/isa.rs`): the instruction table, ours,
  with the instructions that those programs use, their operand encodings
  and enumerations, a decoder to a typed form, and the printer of Mesa's
  disassembly syntax. A bit the table does not know, an encoding value no
  case takes, an enumerated value with no name and an instruction outside
  the table are errors (GD8).
- **Slice 2 for straight code** (`program.rs`): a binary as its main
  program and its preamble, each a run up to `stop` followed by trap
  padding and zero fill. Mesa puts the preamble after the main program, at
  128 bytes. No control flow instruction is in the table, so a jump fails
  to decode (GX6).
- **The translation** (`translate.rs`, `spirv.rs`): straight code to a
  SPIR-V 1.0 module. The register file and the uniform file are private
  arrays of 16-bit halves that 32-bit operands read and write in pairs.
  The uniform words come from a uniform buffer, and the preamble runs in
  front of the main program. `st_tile` writes the colour output of the
  render target that its tile offset names, per sample when its sample mask
  is not all samples. `smpi` at level 0 is `OpImageFetch`. `imgwblk` copies
  the tile into the image of its state slot, every sample, in a compute
  dispatch.
- **An executor of the emitted SPIR-V** (`exec.rs`), so that results are
  checked on a host whose Vulkan drivers a test may not take (GQ2).
- **The harness** (`vmlab-hv-agx/tests/bg_eot.rs`), in `ci::check`
  through `hv-test`.

## The harness and its count

For each distinct program: **D**, every instruction's line in Mesa's syntax
equals Mesa's own disassembler's line, address and bytes included; **S**,
each part is straight code. For each key: **T**, it translates; **V**,
`spirv-val --target-env vulkan1.0` accepts the module; **E**, the module,
executed at a pixel for every sample, computes what the operation means for
the format: a clear writes the uniform clear colour clamped to the widths
of an integer format's channels, a load writes the fetched texel clamped the
same way, a store writes every sample of the tile into the image. The
expected values come from the format's name, not from the program.

| Count | Value |
|---|---|
| Render target formats | 89 |
| Keys (format, operation, samples) | 801, all through D, S, T, V and E |
| Distinct programs | 168 |
| Instructions decoded, each matched to Mesa's line | 2,850 |
| Distinct SPIR-V modules accepted by `spirv-val` | 104 |

`spirv-val` is installed on helios, where `ci::check` runs. On a host
without it the harness prints that V is skipped and runs the rest. A second
test shows that E fails a wrong program: the clear of `r32_uint`, which does
not clamp, checked as the clear of `r8_uint`.

## GU6 in part: the instructions the programs reach

Of the 136 instructions of GF12, the background and end-of-tile programs
reach 10. Each is E by the harness.

| Instruction | In the corpus |
|---|---|
| `mov` (unary bit operation) | 938 |
| `icsel` | 368 |
| `st_tile` | 296 |
| `ldimm32` | 294 |
| `smpi` | 259 |
| `wait` | 259 |
| `mfsr` | 222 |
| `stop` | 181 |
| `imgwblk` | 20 |
| `uniform_store` | 13 |

The table also decodes `ldimm16`, `not`, `not_a`, `mov_a`, `smpf` and
`trap`, which no program here uses. They are D, and the translation
refuses `not_a`, `mov_a` and `smpf`.

## Findings

- **F1. `r0l` is an ordinary register in straight code.** Mesa's compiler
  puts values in `r0l`, the nesting counter of GF12, in programs that have
  no control flow (`mov r0l, thread_in_grid_x` in the load of every
  format). So the rule that an instruction runs only while the counter is
  zero (GF12, *from memory*) is not a rule of the register's value. The
  rule of slice 2 for straight code is that every instruction runs for
  every thread. The rule for code with control flow stays for GZ8.
- **F2. The preamble comes after the main program**, at offset 128, with
  zero fill after the main program's trap padding.
- **F3. The clamp of an integer clear is in the shader.** The background
  program clamps the uniform clear colour to the widths of the logical
  format's channels (`csel` with `ult`, or `slt` and `sgt`), in the
  preamble for a clear and in the main program for a load. The physical
  formats are wider (`r8_uint` for `r8_sint`, `r16_uint` for
  `r10g10b10a2_uint`).

## What this half does not show

The emitted modules have not run on a Vulkan driver. helios has no software
Vulkan installed (its ICDs are the NVIDIA and AMD drivers, which tests may
not take, C2), so E runs the modules on our executor instead. Running both
ways of GD5 on the same Vulkan comes with GZ5's renderer, as the seam of
GZ6 does. GR2 holds as for all of GD5.

## How to make the corpus again

```sh
hv/scripts/agx-oracle.sh <work-dir>   # needs docker and the network
```

It writes `hv/crates/vmlab-hv-agx/tests/corpus/bg_eot.jsonl` and prints
the counts. On helios the work folder was
`/home/vmlab/src/stc/b1690/work`.

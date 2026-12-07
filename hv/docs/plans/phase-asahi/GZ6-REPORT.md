---
slug: phase-asahi-gz6-harness
kind: verification
created: 2026-12-07
card: 1690
updated: 2026-12-07 (card 1738, the seam half)
---

# GZ6 of GS1: Mesa's compiler as the oracle of GP-c, and a clear in the guest

The harness half (card 1690) comes first. The seam half (card 1738) is the
section "The seam: a clear in the guest" at the end.

The verification report of the harness half of row GZ6 of `GS1-GPU.md`
(GD5, GW2, GP-c slices 1 and 2 for straight code). The codes are those of
`GS1-GPU.md`. Every number is *measured* on helios on 2026-12-07 at the
commits of the branch `card-1690`. The seam of GZ6 (`glClear` and
`glReadPixels` in a guest) needed GZ5 and came with card 1738.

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

## What this half did not show

At the harness half the emitted modules had not run on a Vulkan driver
(they now do, see the seam). helios has no software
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

## The seam: a clear in the guest (card 1738)

Measured on helios on 2026-12-07 at `6ea920828` of the branch `card-1738`.
The raw output is in `measure/gz6/logs/`. Codes `F4` to `F7` are new and
belong to this section. The Asahi fork at `asahi-7.3.4-2` and Mesa at
`mesa-26.3.1` were read for facts (D3), and nothing was copied. No Apple
file is in the repo or in CI (C2).

### What the card built

- **The background program of a fragment job runs translated.** The
  renderer's default program is now `Program::Guest`
  (`vmlab-hv-devices` `apple/agx/vulkan.rs`). For each fragment job it reads
  the background program's USC words (`bg.address` of `JobParameters1`,
  F4) and the end-of-tile program's (`eot_usc`, GZ5), decodes the main
  program and the preamble that each list names (`decode_run`: up to the
  `stop`, as the length of code in guest memory is not known), and
  translates both (`apple/agx/background.rs`). The render pass loads each
  attachment from guest RAM as in GZ5, then draws the translated background
  program over the whole framebuffer with a full-screen triangle. Its
  output at location `rt` is the attachment of render target `rt`.
- **The uniform words** (`target::usc_list`). Each `Uniform` and `Uniform
  high` word copies its halves from guest memory into the uniform buffer
  that the translation reads (binding 0). The size field's 0 is 64 halves.
  A clear's colour comes this way: halves 4 to 11 for render target 0.
- **The tile offsets** (`target::tile_offsets`): which render target the
  tile offset of `st_tile` and `imgwblk` names, by Mesa's tilebuffer layout
  (descending pixel size, stable, packed). A layout of more than 64 bytes a
  sample would spill a target to memory, which is refused by name (GD8).
- **The textures of a load.** Mesa's background program loads render
  target `rt` from texture slot `2 * rt`. The renderer binds that slot to a
  copy of the render target as guest RAM holds it, a sampled image filled
  from the same staging bytes as the attachment.
- **The end-of-tile program** is translated and checked to be the store
  of the targets that it names: each `imgwblk` writes the tile of a stored
  render target into that target's own PBE. GZ5's write-back performs the
  store. E of the harness shows that the translation of each of Mesa's
  end-of-tile programs computes that store. Running it as a compute
  dispatch would need storage images of every render target format, which
  Vulkan does not promise (BGRA8), and gives the same bytes.
- **The Vulkan objects** of a translated program (shader module,
  descriptor set layout, pipeline layout, pipeline) are cached by SPIR-V
  and attachment formats (GD7). The uniform buffer, the texture copies and
  the descriptor pool live only for the job.
- A program that the translation refuses fails the job by name before the
  device opens. The queue takes a channel error (GZ4), and nothing is
  written.
- **The guest program** `hv/scripts/asahi-mesa/gz6-clear.c` (ours), built
  by `asahi-mesa.sh` beside `gz3-gl`. For each layout it makes an RGBA8
  buffer of 100 by 70 with GBM and one explicit modifier, `LINEAR` or
  `APPLE_GPU_TILED` (F6), imports it into EGL as an image, attaches it to an
  FBO, clears it with `glClear` to a colour of its own, and reads every
  pixel back with `glReadPixels`. The size gives the GPU-tiled layout
  partial tiles on the right and at the bottom.
- **The seam test**
  `a_gl_clear_on_mesa_asahi_reads_back_its_colour_in_both_layouts`
  (`vmlab-hv-tests` `s1_apple.rs`) and the recipe `just asahi-gz6`. The
  render node is `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129`.
  The test refuses `renderD128` (C2).

### Proofs

- **Seam.** The guest's `glClear` and `glReadPixels` return the colour in
  both layouts: `linear: 0 of 7000 pixels are not 64 128 191 255` and
  `gpu-tiled: 0 of 7000 pixels are not 255 0 128 64`, `gz6-clear exit 0`.
  The test passed (1 passed, 0 failed) on RADV `renderD129` under C2
  (`flock win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone), with
  guest RAM imported as a udmabuf. Mesa chose the modifier asked for each
  buffer (`0x0`, stride 512, and `0xc00000000000001`, stride 400), and the
  GPU-tiled buffer was read back by Mesa's CPU detile (F7). Each buffer
  starts as zeroed memory, so GZ5's `Preserve` would read back 0 0 0 0. The
  assets are those of `just asahi-gz3` built from their pins in the work
  folder `/home/vmlab/src/stc/b1738/assets`.
- **On the host, through the job engine** (`apple/agx/render_tests.rs`),
  with programs of the corpus of GD5:
  `a_clear_of_mesas_background_program_arrives_in_guest_ram_in_both_layouts`
  (the clear of `r8g8b8a8_unorm` into a linear target and of
  `b8g8r8a8_unorm` into a GPU-tiled one, every pixel the clear colour and
  no byte of padding written), `a_load_of_mesas_background_program_keeps_every_pixel`
  (the load through the texture copy), and two refusals by name that need no
  device. `measure/gz6/run.sh` ran the tests of `apple::agx`: on lavapipe
  (Arch `vulkan-swrast` 26.3.1) 48 passed, 0 failed; on RADV
  `renderD129` under C2 the render tests passed, 20 passed, 0 failed. So the
  translated modules of GD5 now run on two Vulkan drivers, not only on the
  executor of the harness.

### The review's fixes (GR8)

- **The shader readers have a fuzz target**, T12 `apple_agx_shaders`
  (`fuzz/fuzz_targets/`, row P80 of `docs/reviews/fuzz-coverage.md`). Its
  body `agx::fuzzing::shaders` writes an input's patches over a page that
  holds the USC word lists, Mesa's clear and store and the uniforms of a
  fragment job, then reads and translates both programs as the renderer
  does, and gives the whole input to `usc_list`, `decode_run` and
  `translate` as it is. The tests run it over a seeded mutator, 2000 inputs
  of two runs each, in the merge bar. helios has no `cargo-fuzz`, so the
  target was compiled (`cargo check` of `fuzz/` with `--cfg fuzzing`) but
  not run under libFuzzer there.
- **The cache of translated pipelines has a limit**,
  `MAX_GUEST_PIPELINES` (64). At the limit the cache is dropped and starts
  again (GD7). No command is pending then, as each job waits for its fence.
  `the_cache_of_translated_programs_has_a_limit` runs 70 jobs whose clears
  differ by an immediate: the cache reaches 64 and never passes it, and the
  last job still clears. It passed on lavapipe (`apple::agx`, 51 passed, 0
  failed) and on RADV `renderD129` under C2 (render tests, 21 passed, 0
  failed) at `169538348` (`measure/gz6/logs/run3-*`).

### Findings

- **F4. The background program is `bg.address` at offset 0x10 of
  `JobParameters1`**, after `utile_config`, `unk_4` and `bg.rsrc_spec`
  (`fw/fragment.rs`). The kernel copies Mesa's 32-bit `bg.usc`, relative to
  `usc_exec_base_isp` with the flag bits `| 4` (fewer than four colour
  buffers) or `| 8`, the same form as `eot_usc`.
- **F5. Mesa's clear colour for a normalised format is four 32-bit floats**
  in the uniform word of halves `4 + 8 * rt` to `11 + 8 * rt`, and the
  program moves them to the tile unchanged (`mov r0, u2` to `mov r3, u5`,
  then `st_tile`). The unorm conversion is the tile's.
- **F6. Mesa's default layout for a render target is compressed.**
  `agx_select_best_modifier` picks `APPLE_GPU_TILED_COMPRESSED` wherever
  compression is allowed, and GZ5 refuses a compressed target (GD6's
  exception). So the guest program names the modifier of each layout through
  GBM rather than relying on a texture's default.
- **F7. `glReadPixels` reads on the CPU.** Mesa's asahi driver does not
  prefer a blit for transfers, so `st_ReadPixels` maps the resource. A
  GPU-tiled level that is not compressed is detiled on the CPU, and only a
  compressed one takes a staging blit, which would be a draw (GZ7). The
  read-back of the seam is therefore the bytes the write-back put in guest
  RAM.

### What the seam does not show

- One render target, one sample. The tile offsets of several targets
  follow Mesa's layout rule as read in `agx_build_tilebuffer_layout`
  (`lib/agx_tilebuffer.c`): an insertion sort by descending alignment, then
  packed. The corpus has only programs of one target at offset 0, so that
  rule is not checked against Mesa's compiler output. A card with several
  render targets should add them to the corpus.
- The end-of-tile program is checked, not run (above). The VDM stream is
  still not walked (GZ7), so a draw between the clear and the store is not
  rendered.
- The GZ3 seam of `ci::hv-gate` (`gz3-gl`) now runs the guest's background
  program on `renderD129` too. Its texture takes Mesa's default layout, so
  if compression is allowed for it the job is refused as in GZ5 (F6). That
  test only checks that `glFinish` returns.

### How to run it again

`just asahi-gz6 <dir>` builds the assets and runs the seam; set
`VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE` to another render node than
`renderD129` if needed, never `renderD128`. Take C2's lock for it on
helios. `bash hv/docs/plans/phase-asahi/measure/gz6/run.sh <work dir>`
runs the host tests on lavapipe and RADV (`VIRGL=<virgl cache>` names the
virgl build when `build/hv.py cache-key` gives none).

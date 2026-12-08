---
slug: phase-asahi-gz23
kind: verification
created: 2026-12-08
card: 1814
---

# GZ23 of phase asahi GS3: textures by descriptor, the constant case

The verification report of row GZ23 of `GS1-GPU.md` (section "GS3: the
Vulkan driver of Mesa", part GP-j): rung 1 of GD18 and the sampler heap of
GD19. The row was built by two cards: #1796 built the translator, the
renderer and the harness, and #1814 (this report) added the E check of the
harness, the seam and the dEQP baseline. The codes are those of
`GS1-GPU.md`, `DESIGN.md` and `GZ21-REPORT.md`. Codes `F1` to `F@@` are new
and belong to this report. Mesa at `mesa-26.3.1` (commit `fec8830e`) and
VK-GL-CTS at `opengl-es-cts-3.2.14.1` (commit `067e8832`, GW8) were built
from their pins and read for facts (D3). Nothing of either is in the repo
but the corpus of the harness. No Apple file is in the repo or in CI (C2).
Measured on helios on 2026-12-08 in the work folder
`/home/vmlab/src/stc/b1814`. The raw output is in `measure/gz23/logs/`.

@@SUMMARY@@

## What #1796 built

- **The decoder** (`vmlab-hv-agx`, `isa.rs`). The two state stores,
  `load ts<n>, du<m>, <offset>, <group>` and `load ss<n>, ...` (Mesa's
  `tex_state_store` and `sampler_state_store`), and the memory form of
  `smpf` and `smpi` with a base and an offset register in place of the
  slot. Each prints as Mesa's disassembler prints it.
- **Rung 1 of GD18** (`translate/bindless.rs`). Each state store of the
  preamble names a descriptor: a uniform base that the program never
  writes, and an offset that is an immediate or a value that the trace
  knows. The trace follows a half that is written before the first control
  flow instruction of its part, from an immediate or from halves that it
  knows (`ldimm`, `mov`, and the `mov` into a uniform register of a
  preamble), and takes the last write before a read. A texture sampled in
  the memory form gets a slot of its own from `MEMORY_SLOT` (256). Refused
  by name (GD8): a state store outside the preamble, a base that the
  program writes, an offset that it computes (rung 2, GZ24), more than 64
  memory textures, and two descriptors for one slot.
- **The sampler heap of GD19.** A sampler in a register is an index into
  an array of host samplers at `HEAP_BINDING` (4096), clamped to the
  array (GR8). The renderer reads the job's `sampler_array` and
  `sampler_count` from the encoder parameters of `RunVertex`,
  `RunFragment` and `RunCompute` (`queue.rs`), reads the whole heap of
  8-byte samplers, makes one host sampler for each distinct entry
  (`draw.rs`, `heap`), and binds the array (`vulkan.rs`, with
  `shaderSampledImageArrayDynamicIndexing`). The texture descriptors
  (24 bytes) and sampler descriptors (8 bytes) of the state stores are
  read from guest memory at the base of the word list plus the offset.
- **The corpus** (`hv/scripts/agx-vk-oracle.sh`, `agx-oracle/vk_sample.c`,
  `agx-oracle/vk/`, `tests/corpus/vk_sample.jsonl`). Nine fragment shaders,
  each made into a graphics pipeline by Mesa's Vulkan driver on Mesa's
  drm-shim in a container with no device, with `customBorderColors` on.
- **The harness** (`tests/vk_sample.rs`, first test): D, every line of
  each part equals Mesa's; R, the descriptors found are as many as the GLSL
  samples, and a sampler of a combined image sampler is 24 bytes after its
  texture; T, it translates with a heap; V, `spirv-val` accepts it. Eight
  unit tests in `translate/bindless_tests.rs`.


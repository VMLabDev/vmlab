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
`GS1-GPU.md`, `DESIGN.md` and `GZ21-REPORT.md`. Codes `F1` to `F4` are new
and belong to this report. Refusals of the baseline are `R1` to `R3`. Mesa at `mesa-26.3.1` (commit `fec8830e`) and
VK-GL-CTS at `opengl-es-cts-3.2.14.1` (commit `067e8832`, GW8) were built
from their pins and read for facts (D3). Nothing of either is in the repo
but the corpus of the harness. No Apple file is in the repo or in CI (C2).
Measured on helios on 2026-12-08 in the work folder
`/home/vmlab/src/stc/b1814`. The raw output is in `measure/gz23/logs/`.

## The result in short

- **Harness: passes.** The nine sampling programs of the Vulkan driver
  decode, find their descriptors, translate and validate (#1796), and in
  the executor each asks the host's texture unit for exactly the samples
  that its GLSL means and writes the colour that it means, at 108 points,
  64 of them through the sampler heap (#1814).
- **Seam: passes.** `gs3-vk tex` in the guest, on RADV, samples a texture
  of three levels written by the host with two samplers of one descriptor
  set, one of them a custom border that the driver emulates through the
  sampler heap, and all 4,096 pixels read back right. The seam found one
  fault in #1796: a sampler handle of the heap counts from 28 (F1).
- **Baseline: recorded.** 164 cases, 0 pass, 164 fail, no crash. The
  failures are refusals outside GZ23: the read-back kernel of every case
  samples a texture (R2, removed by #1843: see R2 below), and the
  compressed colour attachment is not written back (R1, GD6 for GZ26).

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

## What #1814 built

- **The heap's first handle (F1).** A sampler handle in a register is 28
  plus the entry of the heap: the chip numbers the samplers of the heap
  from 28, and Mesa adds 28 on both drivers (`hk_descriptor_set.c` for
  `sampler_index` and `clamp_0_sampler_index_or_negative`, and the GL
  driver's `agx_uniforms.c`). #1796 indexed the heap at the handle itself.
  The translator now subtracts `HEAP_FIRST_HANDLE` (28) and clamps the
  result to the array, so a handle below 28 takes the last entry
  (`translate/sample.rs`, `heap_sampler`).
- **The E check of the harness** (`tests/vk_sample.rs`, second test). Each
  of the nine programs gets an epilog behind its main part (`pixwait`,
  `st_tile r4_r5_r6_r7` and `stop`: the driver leaves render target 0 in
  `r4` to `r7` for the epilog that it links), is translated, and runs in
  the executor at four pixels for each of three descriptor sets in guest
  memory, which it reaches through the address table of GD4 at a set
  address with high bits. The sets: no emulated border (clamp index -1);
  a border emulated with heap entry 5 (handle 33); a handle past the heap
  of 16, clamped to its last entry, on a texture of one level. The
  reference, written from the GLSL, gives the samples the host's texture
  unit must be asked for (the image and sampler bindings, the heap entry,
  the coordinate, the explicit level, the gradients, the offset and the
  gather component, with the sampler's LOD bias of the descriptor added as
  Vulkan adds it) and the colour of render target 0 made from the
  answers: for an emulated border the twin's answer plus the border colour
  times the difference, and for a gather the twin's component where both
  agree, else the border's. The texture unit answers each request with
  values from a hash of the whole request, so a wrong request or a wrong
  mix of the answers gives a wrong colour.
- **`gs3-vk tex`** (`hv/scripts/asahi-mesa/gs3-vk.c`,
  `gs3-vk-tex.frag`). The device is created with `VK_EXT_host_image_copy`
  and `VK_EXT_custom_border_color`. An RGBA8 texture of 16 by 16 with three
  levels in optimal tiling is written by the CPU with
  `vkCopyMemoryToImageEXT` after a host layout transition to `GENERAL`, so
  no copy runs on the GPU. Each texel of levels 0 and 2 has a colour of
  its own; level 1 is grey. One draw over a linear image of 64 by 64
  samples it with two samplers of one descriptor set (a sampled image and
  two samplers): the left half at level 0 through a nearest sampler that
  clamps to the edge with `maxLod` 0, the right half at level 2 through a
  nearest sampler that clamps to the custom border colour (0.2, 0.9, 0.4,
  1.0), at coordinates from -0.25 to 1.25. The CPU checks every pixel: no
  pixel centre is on a texel edge or on the border's edge, so each pixel
  is exactly one texel or the border colour.
- **The seams** (`vmlab-hv-tests`, `s1_apple.rs`):
  `a_textured_mipmapped_quad_with_two_samplers_on_mesa_honeykrisp_is_read_back`
  and `the_deqp_vk_baseline_of_gz23_gives_every_case_a_result`, on the
  machine of GZ22 (the helper `gs3_machine`), with the recipe
  `just asahi-gz23` and `measure/gz23/seam.sh`.

## Proofs

- **Harness.** `cargo test -p vmlab-hv-agx --test vk_sample` on helios: 2
  passed, 0 failed. The first test (D, R, T, V) as #1796 left it. The
  second prints `GZ23 E: 9 programs, 108 points checked, 64 of them through
  the sampler heap`. Both pass at the last commit of the card.
- **Seam.** On RADV (`renderD129` under C2, `flock win3d-gpu-AMD1.lock`,
  `timeout 1800`, RADV's ICD alone), guest RAM imported as a udmabuf, at
  `b63cfa31f` (`logs/seam.log`): 1 passed, 0 failed. `gs3-vk tex` printed
  `hostImageCopy 1, customBorderColors 1`, `3 levels written by the host,
  16384 bytes` and `0 of 4096 pixels are wrong: 2048 are texels of level 0,
  1408 of level 2, 640 the border colour`. The vmlab-hv log has no refusal
  and no GPU warning. So the texture and both samplers reached the model
  as descriptors in guest memory (rung 1 of GD18), the host copy of a
  texture in the driver's optimal tiling has the right texels at levels 0
  and 2, and the border sampler came from the heap at the address and
  count of the fragment job's encoder parameters (GD19). This is the
  first hardware check of the offsets `SAMPLER_ARRAY` and `SAMPLER_COUNT`
  of `RunFragment` that #1796 derived from Mesa's sources.
- **The first seam run** at `8da8287f6`, before F1, had every pixel of the
  left half right and every pixel of the right half wrong: each was the
  border-emulation mix of the right sample with a sample through the
  nearest sampler at level 0 (for example `51 0 77` where the texel is
  `255 0 0`: 0.2 x (1 - 0) + 0 for red, 0.4 x (0 - 0.5) + 0.5 for blue).
  The heap entry at the handle was unfilled, and the model gives an
  unfilled entry the first entry's sampler, which was the nearest one.

## The dEQP baseline

`the_deqp_vk_baseline_of_gz23_gives_every_case_a_result` at `bb2c8fd08`,
on the same node under the same lock (`logs/baseline.log`, the warnings of
vmlab-hv by kind in `logs/baseline-refusals.txt`). `deqp-vk` ran
`dEQP-VK.api.smoke.triangle` and then the case list
`draw.dynamic_rendering.primary_cmd_buff.basic_draw` of the image (163
cases) in one process. Every case gave a result and none crashed: the test
passed (164 of 164 cases gave a result) in 1,082 s, about 6.5 s a case.

| Group | Cases | Pass | Fail | Not supported |
|---|---|---|---|---|
| `api.smoke.triangle` | 1 | 0 | 1 (`Image comparison failed`) | 0 |
| `draw.dynamic_rendering.primary_cmd_buff.basic_draw` | 163 | 0 | 163 (`Fail`) | 0 |

The refusals are of three kinds, all outside GZ23. vmlab-hv logs each
distinct refusal once, so a refusal with no address in its text is logged
once for all the cases that meet it, and the log cannot tie each case to
its refusal. Every case reads its result back through the copy kernel of
R2, and the first case (the triangle) meets R1 and then R2. In order, from
the first case:

- **R1. The colour attachment is compressed** (`render target 0:
  compressed true, image mode 0: not written back (GD6)`). The tests render
  into an image of optimal tiling, which the driver compresses. The
  renderer writes back no compressed attachment, so the fragment job is
  aborted (the guest kernel prints `GPU channel error`, pipe 1 and 2). This
  is the compressed form of GD6 for attachments, which the render pass of
  the Vulkan driver needs (GZ26). One case also has a render target of
  dimension 0 (1D), refused as GZ5 does.
- **R2. The read-back is a kernel that samples a texture** (`the kernel of
  the launch at ... samples the texture of state slot 0, which a kernel
  does not yet`, 16 launches). `deqp-vk` reads every result back with
  `vkCmdCopyImageToBuffer`, which the driver records as its own compute
  kernel that copies the descriptor into `ts0` in its preamble (F3 of
  GZ21) and samples it. The compute path refuses a kernel that samples a
  texture (`compute.rs`, `translate`). Three such kernels also hold `intl`,
  the bit interleave of the twiddled address, which the translator refuses
  because it has no source of its meaning. Corrected after #1828: GZ16b
  took `intl` (its F3), and GZ16c the layout arithmetic of GF16 in a
  kernel for images loaded and stored through state slots. Neither builds
  a texture *sampled* in a kernel, and GZ16d (the seam and the dEQP
  baseline) does not either. **Removed by #1843:** `compute.rs` no
  longer refuses a kernel that samples a texture (`smpf`, or `smpi`
  without `rw`). The launch finds its descriptors as a draw's shader does
  (by its texture and sampler words, and by state stores from memory, so
  the driver's `ts0` copy is found), binds each texture as a sampled image
  of the host beside its samplers and the job's sampler heap, and is
  recorded after a wait, so the texture read from guest memory holds what
  the launches before it stored. The driver's read-back kernel
  (`hk_cmd_meta.c`, `build_image_copy_shader`: a `txf` of a 2D array view
  of the image's canonical unsigned format, compiled as an internal shader)
  is in the corpus `vk_kernel.jsonl` for rgba8 and rgba32f, and the
  executor runs its translation: it fetches each texel of the region and
  stores it where the copy puts it (`tests/vk_kernel.rs`). Its rgba8 copy
  stores 8-bit elements, which the kernel store now writes with an atomic
  AND and OR in the word. The baseline is not run again here: R1 still
  fails every case.
- **R3. Compute streams that do not parse** (`a local size of [0, 0, 0]`,
  9 launches; `a CDM block of type 7`, 2; `a USC word 0x00 at +0x0`, 15).
  They come after the first R2 refusals, mostly at addresses where an
  earlier launch was refused. They are likely the streams of a command that the
  driver wrote again after the aborted one, read by the model as they are
  rewritten (F3). They are named here and not traced.

So no case of the baseline can pass before the compressed attachment
write-back (R1) and textures in kernels (R2). `dEQP-VK.api.smoke.triangle`
needs both: it draws into an optimal image and reads it back by the copy
kernel. GZ23's own work, a texture by descriptor in a fragment shader, is
not among the refusals.

## Findings

- **F1. A sampler handle of the heap is the entry plus 28.** Above, under
  what #1814 built. GD19 holds, with the offset.
- **F2. The encoder-parameter offsets of `RunFragment` are right.** The
  seam read the heap at `SAMPLER_ARRAY` (0x8ac) with the count at
  `SAMPLER_COUNT` (0x8b4) and sampled the right entry. The count is the
  table's whole allocation, 1,024 (`hk_descriptor_table_init` grows the
  table to its maximum at once), so the model reads 8 KiB of heap per
  shader, almost all of it unfilled. The offsets of `RunVertex` and
  `RunCompute` were not reached by the seam.
- **F3. Refusals after an abort.** Each aborted job leaves later compute
  streams at the same addresses unreadable (R3). A model that aborts a job
  should not be blamed for what follows it at the same address; the next
  card that makes a baseline pass will show whether R3 goes with R1 and
  R2.
- **F4. Host image copy needs nothing of the model.** The texture of the
  seam was written by the CPU in the driver's optimal tiling, and the
  model's host copy of it (the conversion of GZ10) was right at levels 0
  and 2 with no GPU copy. So a Vulkan program can feed textures to the
  model before the copy kernels of GS2 exist.

## What this card did not do

- **The baseline passes no case** (R1, R2). Making it pass is GZ26 for R1;
  R2 is removed by #1843 (see R2 above). Neither is GZ23.
- **`ci::hv-gate` does not run the seams.** By MD15 a host GPU on helios is
  for manual checks, as for GZ22.
- **The offsets of `RunVertex` and `RunCompute`** are still not checked on
  hardware (F2).

## Commands

```sh
# the harness, on helios
cargo test -q -p vmlab-hv-agx --test vk_sample
# the seams, as vmlab in b1814/src (builds the userland, the image and the
# kernel of gz22 into b1814, then runs each test under C2's lock)
hv/docs/plans/phase-asahi/measure/gz23/seam.sh
# or, with the cache of the gate
just asahi-gz23
```


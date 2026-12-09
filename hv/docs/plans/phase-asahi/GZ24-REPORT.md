---
slug: phase-asahi-gz24
kind: verification
created: 2026-12-08
card: 1817
---

# GZ24 of phase asahi GS3: textures at a computed offset

The report of row GZ24 of `GS1-GPU.md` (section "GS3", part GP-j): rungs 2
and 3 of GD18. Three cards built it: #1817 the translator's half and the
harness, #1838 (GZ24b) the renderer's half, and #1852 (GZ24c) the proofs
of the row, under "The proofs of #1852" below. The codes are those of
`GS1-GPU.md` and `GZ21-REPORT.md`. Codes `F1` to `F4` are #1817's, `F5`
to `F9` and `R1` to `R2` #1852's, and all belong to this report. Mesa at `mesa-26.3.1` (commit `fec8830e`)
was built from its pin in a container with no device and read for facts
(D3). Nothing of it is in the repo but the corpus.

## What was built

- **Rung 2 in the translator** (`vmlab-hv-agx`, `translate/computed.rs`).
  A sample in the memory form of the main part whose offset no trace
  knows (class D of GZ21) is no longer refused by `bindless::find`. It is
  recorded, and `computed_samples` counts such samples, so the renderer
  knows that a draw needs the probe. `Bindings::computed` says how the
  translation takes it:
  - `Refused` (the default): refused by name, "the draw ran no probe".
  - `Probe`: the probe form. Every store, atomic, tile write and image
    write is left out (an atomic's old value reads 0). Each computed
    sample puts its key, the GPU address of the descriptor (the uniform
    base plus the offset), into a set of 8,192 64-bit slots in a host
    buffer (push word 24). The set is open addressed with 8 tries and a
    64-bit compare and exchange from 0, so each key is stored once. A key
    that finds no slot adds one to a lost count. The sample gives zero.
  - `Table { images, class }`: the real draw. The sorted keys are in a
    host buffer (push word 16), padded with `u64::MAX` to a power of two.
    A binary search of fixed steps (straight code) finds the element, and
    the sample takes that element of an array of `images` host images at
    binding 8192. The index, the image, the sampled image and a heap
    sampler in such a program are `NonUniform` (GH12).
- **Rung 3 (GX16).** A key the table does not hold samples zero and adds
  one to the miss count at byte 0 of the probe's buffer, for each such
  sample.
- **The key is the descriptor's address**, not the address of the image
  in it as GD18 says. The table is made for one draw from that draw's
  probe, the renderer reads the 24 bytes at the key, and two descriptors
  of one image with two formats stay two host copies.
- **The executor** (`exec.rs`): `run_device` gives a draw's invocation
  device stores and atomics, 64-bit atomics on device memory, arrays of
  images (element `i` is binding `8192 + i`). The run of a neighbouring
  pixel for a derivative writes nothing.
- **The corpus.** `pick.frag` (an array of 64 combined image samplers)
  and `pick_separate.frag` (an array of 64 sampled images and one
  sampler), each picking one element for each 8 by 8 block by a value
  from a storage buffer, `nonuniformEXT`. `vk_sample.c` adds bindings 4
  to 6 and turns on `shaderSampledImageArrayNonUniformIndexing`. The
  nine programs of GZ23 come out byte for byte as before.

## Proofs

On helios, at the last commit of the card:

- `cargo test -p vmlab-hv-agx --test vk_sample`: 3 passed. The third test
  prints `GZ24 E: 2 programs, 384 points checked through the table, 6
  misses counted`. For each program and each of GZ23's three descriptor
  sets: the probe at one pixel of each of the 64 blocks asks for no sample
  and leaves exactly the 48 distinct keys in its set, with no key lost;
  the real draw with the table of those 48 asks the host's texture unit
  for the element of the block's key, through the heap sampler of the
  element (or the one sampler of binding 3), with the border twin where
  the set emulates a border, and writes the colour the GLSL means; with
  block 0 changed after the probe to an element the probe did not see,
  the pixel is zero and the miss count is the number of its samples.
  `spirv-val` accepts the probe and the table modules.
- `cargo test -p vmlab-hv-agx --lib computed bindless`: 15 passed, among
  them six new tests of `translate/computed_tests.rs` (the refusal, the
  set holding each of 64 keys once over two rounds, a lost key, the
  element of each key and three misses in a table of five, the table's
  limits).

## Findings

- **F1. The Vulkan driver's array element is 64 bytes**, for combined
  image samplers and for sampled images alike. The offset is `i * 64`
  plus a constant of the word list (the binding's place in the set).
- **F2. The sampler of an element is a heap handle that the main part
  loads** from the element (byte 32, a 16-bit load through the address
  table), and so are its LOD bias (byte 36) and its clamp twin (byte 34).
  So the model needs no rung of its own for the sampler: the heap of
  GD19 serves it, with a non-uniform index.
- **F3. Even with custom borders on, every computed sample is two
  samples**: the driver's border emulation samples the same key again
  under a selection. Each miss is counted twice where the border is
  emulated.
- **F4. The storage buffer's address is loaded by the preamble** into a
  uniform pair, and the main part's load of the pick value goes through
  the address table. Nothing new was needed.

## What was left after #1817 (the split proposed for the leader)

GZ24b, after #1817: the renderer's half and the row's other proofs. #1838
built the renderer's half, #1852 the rest (below).

- In `vmlab-hv-devices` (`draw.rs`, `vulkan.rs`): read `computed_samples`,
  translate the probe form, run the probe draw with colour and depth
  writes off, read the set back, read each descriptor, make the host
  copies, sort the keys, translate the real program with
  `Computed::Table`, bind the image array at 8192 and the two host buffers
  in push words 16 and 24 (push constants of 32 bytes), read the miss and
  lost counts after the draw and log GX16 by name; the device features
  `shaderInt64`, `shaderBufferInt64Atomics`, `fragmentStoresAndAtomics`
  and `shaderSampledImageArrayNonUniformIndexing`; a fuzz target for the
  reader of the set (GR21).
- The seams: the same pick in the guest with `VK_EXT_descriptor_indexing`
  in `gs3-vk`, and a GL program with an array of samplers indexed by a
  uniform on the GL driver.
- The baseline of `dEQP-VK.descriptor_indexing.*` (110) and the time of a
  draw with and without the probe.

Until #1838 the renderer refused such a program by name: "a texture at an
offset the thread computes, and the draw ran no probe (rung 2 of GD18,
GZ24)".

## The proofs of #1852 (GZ24c)

Measured on helios on 2026-12-09 in the work folder
`/home/vmlab/src/stc/b1852`, Mesa at `mesa-26.3.1` (commit `fec8830e`) and
VK-GL-CTS at `opengl-es-cts-3.2.14.1` (commit `067e8832`) built from their
pins (D3). The host GPU only on `renderD129` through RADV's ICD alone,
under `flock win3d-gpu-AMD1.lock` with `timeout 1800` (C2). The output
kept is in `measure/gz24/logs/`.

### The result in short

- **Device test: passes** on lavapipe and on RADV. The renderer draws a
  whole frame with the Vulkan driver's `pick.frag` through the probe and
  the table, and every pixel is right.
- **Vulkan seam: passes.** `gs3-vk pick` in the guest picks one of 64
  textures for each 8 by 8 block by a value from a storage buffer, with
  `VK_EXT_descriptor_indexing`, and all 4,096 pixels of both frames read
  back right. vmlab-hv logs no GX16 line.
- **GL seam: passes after one fix (F5).** `gz24-pick` samples an array of
  eight samplers indexed by a uniform on the GL driver. The first run read
  back zero at every pixel: the sampler in a register was taken as a heap
  handle, and the GL job names no heap. After the fix all 7,200 checked
  pixels of both frames are right.
- **Baseline: recorded.** `dEQP-VK.descriptor_indexing.*`: 110 cases, 1
  pass, 109 fail, no crash, in 30 s. Every failure is a job aborted by a
  refusal outside GZ24 (R1, R2). The GZ24 path refuses nothing.
- **Probe timing.** After the first frame, the probe of one draw takes
  1.4 ms and its render pass 1.2 to 1.7 ms, in the guest on RADV (F7).

### What #1852 built

- **The device test** (`vmlab-hv-devices`, `render_tests.rs`,
  `a_pick_of_64_textures_runs_the_probe_and_the_table_on_the_device`).
  The triangle scene of GZ7c draws two triangles over the framebuffer of
  100 by 70, with `pick` of the corpus `vk_sample.jsonl` as the fragment
  shader: its preamble and main part with the epilog Mesa links for an
  RGBA8 unorm target (`st_tile ... u8norm`). The descriptor set is in
  guest memory as the driver lays it out (binding 4, 64 elements of 64
  bytes, each a one-texel RGBA8 texture of its own colour; binding 5, the
  storage buffer), with a sampler heap of four zero samplers in the
  fragment job's encoder parameters. Two rounds of other values in the
  buffer each draw through the probe and the table, and every pixel is
  the texel of the element its block picks. The same frame with `tex2d`
  (one texture by a descriptor at a constant offset, rung 1) runs no
  probe. The test prints the time of both. It runs with the other render
  tests of `apple::agx` in the lavapipe container of `measure/gz6/run.sh`
  (MD15) and on `renderD129`. In `ci::check` it prints `SKIP`: helios has
  no software Vulkan.
- **`gs3-vk pick`** (`hv/scripts/asahi-mesa/gs3-vk.c`,
  `gs3-vk-pick.frag`, the GLSL of the harness's `pick.frag`). It creates
  the device with `VK_EXT_descriptor_indexing` and
  `shaderSampledImageArrayNonUniformIndexing`. The 64 textures are the
  layers of one RGBA8 image of 4 by 4 in optimal tiling, written by the
  CPU (`VK_EXT_host_image_copy`), each layer one colour and seen through a
  view of its own. One command buffer draws a quad over an image of 64 by
  64 and is submitted twice, the second time after the CPU changes the
  buffer, and the CPU checks every pixel each time. `gs3-vk` now prints
  the time of each frame from submit to fence.
- **`gz24-pick`** (`hv/scripts/asahi-mesa/gz24-pick.c`, OpenGL ES 3.2).
  Eight textures of one colour on eight units, `uniform sampler2D ts[8]`
  and `uniform int pick`. Eight quads of 32 by 32 each set `pick` before
  their draw, in two orders over two frames. Every pixel at least a pixel
  inside a quad is checked with `glReadPixels`.
- **The seams** (`vmlab-hv-tests`, `s1_apple.rs`):
  `a_pick_of_64_textures_by_descriptor_indexing_on_mesa_honeykrisp_is_read_back`
  and `the_deqp_vk_descriptor_indexing_baseline_of_gz24_gives_every_case_a_result`
  on the machine of GZ22 (`gs3_machine`), and
  `an_array_of_samplers_indexed_by_a_uniform_on_mesa_asahi_is_read_back`
  on the kernel of the stage gz22 alone. `measure/gz24/seam.sh` builds the
  assets and runs them. `asahi-deqp-vk.sh` adds the case list
  `descriptor_indexing` to the image.
- **F5's fix** (`vmlab-hv-agx`, `translate/sample.rs`, `bindless.rs`;
  `vmlab-hv-devices`, `draw.rs`, `compute.rs`). `Bindings::bound_samplers`
  is the number of sampler state slots that the USC words bind. When a job
  names no heap and its words bind samplers, a sampler in a register
  indexes the array at `HEAP_BINDING`, which then holds the bound sampler
  slots, element `i` slot `i`, clamped, with nothing subtracted
  (`Interface::heap_bound`). The renderer fills that array from the
  `USC Sampler` words, and a slot that no word names takes the first slot
  that one does (GR8). With a heap nothing changes. A unit test is in
  `translate/bindless_tests.rs`.
- **A refused shader's disassembly** is logged at debug level
  (`draw.rs`), as Mesa's disassembler prints it. It showed F5.

### Proofs

- **Device test**, at `919df3d85`, `measure/gz6/run.sh`
  (`logs/device-lavapipe.txt`, `logs/device-radv.txt`). On lavapipe
  (llvmpipe, LLVM 23.1.5, Arch's `vulkan-swrast 26.3.1`) the test passes.
  The run has 284 passed and 10 failed: the 10 are tests of the compute
  and image corpus that read `tests/corpus/*.jsonl` from the checkout at
  run time, which the container does not have (`No such file or
  directory`). They are not GZ24's and are named under "Other work". On
  RADV (`renderD129`, Mesa 26.2.6) the render tests have 38 passed and 0
  failed.
- **Vulkan seam**, at `919df3d85` (`logs/vk-seam.txt`): 1 passed.
  `gs3-vk pick` printed `VK_EXT_descriptor_indexing 1,
  shaderSampledImageArrayNonUniformIndexing 1`, `frame 0: 0 of 4096
  pixels are wrong, 48 distinct textures picked` and the same for frame
  1. No GX16 line and no complaint is in vmlab-hv's log. A run before F5
  passed the same way.
- **GL seam**, at `919df3d85` (`logs/gl-seam.txt`): 1 passed.
  `gz24-pick` printed `GL_VERSION OpenGL ES 3.2 Mesa 26.3.1`, `frame 1: 0
  of 7200 pixels are wrong` and `frame 2: 0 of 7200 pixels are wrong`.
  The run before F5 (`logs/gl-seam-before-fix.txt`) read back `0 0 0 0`
  at all 7,200 pixels of each frame, and vmlab-hv logged `smpf: a sampler
  from the heap, and the job names no sampler heap`.
- **GZ23's seam again**, at `919df3d85` (`logs/gz23-tex-seam.txt`):
  `gs3-vk tex` still has `0 of 4096 pixels are wrong`. The sampler heap
  of a Vulkan job is indexed as before.
- **Unit test**: `a_sampler_in_a_register_of_a_job_with_no_heap_is_a_bound_slot`
  (`translate/bindless_tests.rs`) runs in `just ci::check`.

### The dEQP baseline

`the_deqp_vk_descriptor_indexing_baseline_of_gz24_gives_every_case_a_result`
before F5 (`logs/baseline-cases.txt`, `logs/baseline-refusals.txt`).
`deqp-vk` ran the case list `descriptor_indexing` of `vk-default` in one
process: 110 cases, each with a result, none crashed. The test passed
(110 of 110 cases gave a result) in 30 s.

| Cases | Result | Aborted jobs in the case (guest kernel, by pipe) |
|---|---|---|
| 55 | Fail (`Failed -- check log for details`) | fragment and compute |
| 44 | Fail | fragment only |
| 10 | Fail | compute only |
| 1 (`non_uniform_atomics`) | Pass | none |

`logs/baseline-cases.txt` names each case with its result and the pipes
of its aborted jobs. Every failing case had at least one job aborted by
the model (the guest kernel prints `GPU channel error`, `Error type:
Aborted`). vmlab-hv logs each distinct refusal once, so its log ties no
refusal to a case. It holds two kinds, neither of the GZ24 path:

- **R1. A kernel with an imageblock layout** (`the kernel of the launch
  at ...: a USC Shared word of layout 0x2f, not the Vertex/compute of a
  kernel`, 65 launches). `0x2f` is Mesa's `32x32` shared layout
  (`agx_tilebuffer.c`). `compute.rs` refuses it by name, as GZ15 decided
  (`GZ15-REPORT.md`). These are the compute aborts.
- **R2. A background program of a 32-bit float target writes it as
  unsigned** (`the background program: it writes render target 0 as Uint,
  which is Some(Format { channels: 56, kind: 4, ... })`, one message, no
  address: it stands for every case that meets it). The model's class
  check of a background program refuses the load or clear of an
  `R32G32B32A32` float attachment that Mesa writes as raw 32-bit words.
  These are the likely cause of the fragment aborts.

No case reached a draw with a texture at a computed offset: vmlab-hv
logged no GX16 line and no refusal of a probe or a table. So the baseline
measures R1 and R2, not GZ24.

### Timing of a draw with and without the probe

The renderer's time of a frame by part (`apple/agx: a frame of ...`, at
debug level), and the guest's time of a frame from submit to fence:

| Run | Frame | Draws | Probe | Render pass | Guest |
|---|---|---|---|---|---|
| `gs3-vk pick` | 0 | 1 | 1,124.5 ms | 1.4 ms | 1,156 ms |
| `gs3-vk pick` | 1 | 1 | 1.4 ms | 1.7 ms | 24 ms |
| `gs3-vk tex` (no probe) | 0 | 1 | 0 | 1,180.5 ms | 1,211 ms |
| `gz24-pick` | 1 | 8 | 1,142.7 ms | 4.9 ms | |
| `gz24-pick` | 2 | 8 | 3.9 ms | 0.9 ms | |

The device test (`logs/device-radv.txt`), each frame on a renderer of its
own and so a first frame: `pick` 14.2 to 15.8 ms of probe and 2.5 ms of
render pass and write-back; `tex2d` 0 ms of probe and 14.1 ms of render
pass and write-back.

### Findings of #1852

- **F5. The GL driver indexes a sampler array by the bound slot.**
  Mesa's GL driver binds up to 16 samplers as state slots and lowers a
  sampler at a computed index to a sampler in a register whose value is
  `sampler_offset + 1` (`agx_nir_lower_texture.c`: bound sampler 0 is
  reserved). It goes to the heap only past 16 samplers
  (`agx_nir_lower_bindings.c`), so such a job names no heap. GD19's
  reading of a register sampler as a heap handle holds for the Vulkan
  driver only. The texture of the same sample is class C of GZ21: the
  preamble writes `min(pick, 7) * 24` into `u13`, and the main part
  samples the GL driver's texture table (`du0`) at that offset
  (`logs/gl-refused-disasm.txt`). GZ24's probe took it with no change.
- **F6. The GZ24b path needed no fix.** The device test, the Vulkan seam
  and the GL seam's texture all ran through #1838's probe and table as
  built. The fixes of #1852 are in the device test itself (the epilog's
  format, a scene and a renderer for each frame) and in the sampler (F5).
- **F7. The probe costs about one more render pass.** After the first
  frame a probed draw spends 1.4 ms in the probe (the probe's render, the
  read of the set, the descriptors, the translation of the table form and
  the conversion of the textures) beside 1.2 to 1.7 ms of render pass on
  RADV, and 8 probed draws 3.9 ms beside 0.9 ms (`gz24-pick`). The first frame's
  1.1 s is the same with or without the probe: it is the device's first
  pipelines, and with a probe they are made in the probe.
- **F8. The timing field `conversion` includes the probe.** In every
  logged frame `conversion` is the probe time plus a few microseconds, so
  the two must not be added.
- **F9. `descriptor_indexing` does not reach GZ24 yet.** Every case fails
  on R1 or R2 before a draw with a texture at a computed offset, so the
  baseline is a measure of those two refusals.

### Other work found

- R1 (kernels with an imageblock layout) and R2 (the background program
  of a 32-bit float target) stop every case of the baseline.
- `measure/gz6/run.sh` runs the device tests in a container that holds
  the test binary only. Ten tests of the compute and image corpus read
  `tests/corpus/*.jsonl` at run time and fail there with `No such file or
  directory`.
- With a heap, a register sampler whose value is below 28 still takes
  the heap's last entry. If the chip reads such a value as a bound slot,
  as F5 suggests, a GL job past 16 samplers mixes both. Not measured.

## Commands

```sh
# the corpus (on helios, in a work folder)
hv/scripts/agx-vk-oracle.sh <work-dir> <corpus-out>
# the harness
cargo test -q -p vmlab-hv-agx --test vk_sample
cargo test -q -p vmlab-hv-agx --lib computed bindless
# the device test (#1852), on lavapipe in a container and on renderD129,
# from a checkout after just ci::hv-lint
hv/docs/plans/phase-asahi/measure/gz6/run.sh <work-dir>
# the seams and the baseline (#1852), as vmlab on helios; GZ24_LOG with
# vmlab_hv_devices::apple::agx=debug adds the time of each frame by part
hv/docs/plans/phase-asahi/measure/gz24/seam.sh
```

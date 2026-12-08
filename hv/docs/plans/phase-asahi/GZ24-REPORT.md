---
slug: phase-asahi-gz24
kind: verification
created: 2026-12-08
card: 1817
---

# GZ24 of phase asahi GS3: textures at a computed offset, the translator half

The report of card #1817 for row GZ24 of `GS1-GPU.md` (section "GS3", part
GP-j): rungs 2 and 3 of GD18. The card built the translator's half and
the harness. The renderer's half, the seams, the dEQP baseline and the
timing are not built: the split is under "What is left". The codes are
those of `GS1-GPU.md` and `GZ21-REPORT.md`. Codes `F1` to `F4` are new
and belong to this report. Mesa at `mesa-26.3.1` (commit `fec8830e`)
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

## What is left (the split proposed for the leader)

GZ24b, after this card: the renderer's half and the row's other proofs.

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

Until then the renderer refuses such a program by name: "a texture at an
offset the thread computes, and the draw ran no probe (rung 2 of GD18,
GZ24)".

## Commands

```sh
# the corpus (on helios, in a work folder)
hv/scripts/agx-vk-oracle.sh <work-dir> <corpus-out>
# the harness
cargo test -q -p vmlab-hv-agx --test vk_sample
cargo test -q -p vmlab-hv-agx --lib computed bindless
```

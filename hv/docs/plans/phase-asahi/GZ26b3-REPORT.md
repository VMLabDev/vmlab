---
slug: phase-asahi-gz26b3
kind: verification
created: 2026-12-09
card: 1857
---

# GZ26b3 of phase asahi GS3: spilled attachments

The verification report of GZ26b3, which `GZ26b-REPORT.md` split off: the
colour attachments that do not fit the tilebuffer, which Mesa's Vulkan
driver spills to memory and writes as images (GF40). Codes `F1` to `F5`
here are new and belong to this report. Mesa (mesa-26.3.1, fec8830e) was
read for facts only (D3): `asahi/lib/agx_nir_lower_tilebuffer.c`
(`store_memory`, `load_memory`, `handle_for_rt`),
`asahi/lib/agx_bg_eot.c`, `asahi/lib/agx_nir_prolog_epilog.c`,
`asahi/vulkan/hk_cmd_buffer.c` (`hk_usc_upload_spilled_rt_descs`),
`asahi/vulkan/hk_cmd_draw.c` (`hk_build_bg_eot`) and
`asahi/vulkan/hk_image_view.c` (the EMRT descriptors). Nothing of Mesa is
copied. No Apple file is in the repo or in CI (C2).

## What a spilled attachment is

A render target that does not fit the 64 bytes of a sample is spilled.
Its end-of-tile program has no store for it and its background program
no load. The fragment program of a draw (its epilog) and the background
program's clear write it with an `imgw` of dimension `2d_array` at the
pixel and the layer. The PBE descriptor of that `imgw` comes from the
heap: the base is the uniform pair `u0`, which `hk_usc_upload_spilled_rt_descs`
fills with a table of a texture and a PBE descriptor per attachment, and
the offset is `(2 * rt + 1) * 24`. The store is guarded by a bounds check
against the texture descriptor at `2 * rt * 24`, read with `load`, and is
followed by image barriers and `flush_memory_to_texture`.

## What was built

- **The store by address in a fragment program** (`translate/image.rs`,
  `translate/texel.rs`). An `imgw` whose PBE descriptor is from the heap
  is taken in a fragment program and stored by address, as GZ16e stores a
  kernel's multisampled image. It sets `Interface::stores`. Any other
  `imgw` in a fragment program is refused by name. The image barriers and
  `flush_memory_to_texture` are taken in a fragment program.
- **The offset of the PBE descriptor after control flow** (F1,
  `translate/bindless.rs`, `constant_in_reach`).
- **The words of a 32-bit float target** (F2, `Bindings::float_targets`,
  `Tx::store_class`).
- **The images of the spilled targets** (`draw::heap_pbes`,
  `draw::spilled_images`). The device reads each PBE descriptor at the
  base that the word list puts into `u0` and decodes it into an image by
  address, for the fragment programs of the draws (`draw::build`) and for
  the background program (`background::background`). `compute.rs` reads
  the descriptors of GZ16e through the same `heap_pbes`. A fragment
  program that loads a spilled target (blending into it, Mesa's
  `load_memory`) is refused by name (F5).
- **The address table of the background program** (`vulkan.rs`). A
  background program that clears a spilled target takes the address table
  and the zero page in its push constants (`Background::push`), as a
  draw's shaders do. Its pipeline layout has the push constant range.
  `fragmentStoresAndAtomics` is enabled where the device has it, and a
  draw or a background program that stores is refused by name where it
  does not.
- **The order of the stores** (`vulkan.rs`). A memory barrier from the
  fragment shader's writes orders the background program's stores before
  the draws, and every store before the host reads guest memory at the
  end of the job.
- **The debug log of the programs** (`draw::log_program`). A refused
  program, a program that stores, the descriptor table of a spilled store,
  its PBE descriptors and its uniforms are printed at the debug level, in
  pieces of 24 lines that the log keeps whole. The corpus of the harness
  is cut from this log.
- **`gs3-vk eight32`** (`scripts/asahi-mesa/gs3-vk.c`). It renders one
  triangle into eight linear RGBA32F attachments of 100 by 70, each with a
  clear colour and a triangle colour of its own, and checks the floats of
  each point exactly. 128 bytes a pixel do not fit 64, so the driver keeps
  attachments 0 to 3 in the tilebuffer and spills 4 to 7.

## Proofs

- The GS3 seam, `s1_apple.rs`:
  `eight_rgba32f_attachments_on_mesa_honeykrisp_spill_and_are_rendered`,
  run by `measure/gz26b3/run.sh seam` on helios, on renderD129 through
  RADV's ICD alone, under `win3d-gpu-AMD1.lock`: passed in 8 s.
  `gs3-vk eight32`: `maxColorAttachments 8`, `0 of 88 points are wrong`.
  No Xid and no device lost.
- The harness, `spill_tests.rs`:
  `mesas_spilled_render_targets_are_written_by_address_as_the_frame_wants`.
  The corpus `vmlab-hv-agx/tests/corpus/vk_spill.jsonl` holds the
  background program and the fragment program of the seam, with the
  descriptor table and the uniforms that the device read for them
  (`run.sh debug`). For each program: the four PBE descriptors are traced
  to `u0 + (2 * rt + 1) * 24` for rt 4 to 7; without images by address the
  translation is refused by name; with them, at five pixels, the executor
  writes the clear colour (background) or the triangle colour (fragment)
  of each spilled target into the pixel's 16 bytes of its image in guest
  memory and no other word, gives targets 0 to 3 as float outputs of the
  same colours, and a pixel past the image writes nothing.
- `cargo test -q -p vmlab-hv-devices --lib apple::agx` on helios: 317
  passed, 0 failed, before the refusal of F5 was added.

## Findings

- **F1. The offset of a spilled store follows control flow.** The PBE
  offset is an `ldimm` before the `if` of the bounds check, or a `mov` of
  a uniform register that the preamble filled, inside that `if`. Both come
  after the stores of earlier targets, so after control flow, where the
  trace of GZ23 knows nothing. The trace now also takes the last write of
  the register when it is a constant and every thread that runs the
  `imgw` has run it: the part has no loop, and from the write to the read
  the `if`s open at least as many levels as the `pop_exec`s close, with no
  `else` of the write's level.
- **F2. Mesa writes a 32-bit float target as `i32` words.** The tilebuffer
  form of `r32g32b32a32_float` is `r32_uint`. The background program's
  clear copies the words of the clear colour and the epilog stores the
  words of the shader's floats, both with `st_tile ... i32`. Before this
  card such an output had the class `Uint`, which the device refuses for
  a float target. A `st_tile` of `i32` into a float target is now that
  target's float output with those bits. This holds for every 32-bit float
  target, not only for a spilled one.
- **F3. The order of stores by address inside a render pass.** The host
  does not order the fragment shader writes of two draws, or of two
  primitives of one draw, to the same pixel of a spilled target. Mesa
  orders them with the pixel interlock (`begin_invocation_interlock`),
  which the translation drops. The background program's stores are
  ordered before the draws by a barrier. Overlapping draws into a spilled
  target are left for a later card (`VK_EXT_fragment_shader_interlock`,
  or a rendering per draw).
- **F4. RAM that is not imported.** The address table of a draw maps only
  imported RAM (GD4), so a spilled store into RAM that the device copies
  is dropped, as a vertex shader's store of GZ18b is. Helios imports all
  of guest RAM by udmabuf.
- **F5. A load of a spilled target is refused.** Blending into a spilled
  target, or a fragment program that reads one, samples its texture
  descriptor. The host would sample a copy from before the render pass.
  Such a program is refused by name.

## What is left

GZ26b4 (card #1901) took every item of this list. Its section follows.

## GZ26b4: the order, copy mode, blending and multisampled targets

Mesa (mesa-26.3.1, fec8830e) was read for facts only (D3), as above, and
also `compiler/agx_nir_lower_texture.c`
(`agx_nir_lower_multisampled_image_store`). The rest is what the programs
of the seams show in their disassembly. Nothing of Mesa is copied.

- **F3, the order of overlapping draws** (`vulkan.rs`, `draw.rs`). Mesa
  orders the stores by address with the pixel interlock. The host orders
  a fragment shader's writes after those of the earlier draws of its
  rendering only, so a draw whose fragment shader stores is drawn one
  primitive at a time (`Plan::split`, as a draw that reads the tile, with
  its strips as lists). Between two primitives that store, the rendering
  ends, a barrier from the fragment shader's writes and the attachment
  writes to every later read (`store_barrier`) runs, and a rendering that
  loads every attachment begins. An occlusion query of such a draw is
  refused by name: its count would span renderings.
- **F4, copy mode** (`vulkan.rs`). A job whose background program or draws
  store by address and whose guest RAM is not imported copies every page
  of its context that is not imported, once for the job, as a compute job
  does (GD4's fallback, `MAX_COPY_PAGES`). The draws read their vertices
  from the copies and see the clear and the earlier stores. After the job
  the words that the stores changed are written back to guest RAM
  (`write_back_copies`, shared with the compute jobs). A job whose context
  has more pages that are not imported than `MAX_COPY_PAGES` fails as a
  whole, as a compute job does. Before GZ26b4 such a draw ran and read
  zeros.
- **F5, blending** (`draw::spilled_images`, `translate/sample.rs`,
  `translate/texel.rs`). Mesa's `load_memory` is an `smpi ... rw` of the
  texture descriptor 24 bytes before the target's PBE descriptor in the
  table. The device names the image by address of the PBE descriptor at
  that texture slot too, and the fetch in a fragment program reads it by
  address, so the load reads what the earlier stores wrote. The refusal of
  GZ26b3 is gone.
- **Multisampled spilled targets**. The PBE of a multisampled spilled
  target is the buffer form of GZ16e (2D linear, 16384 wide, with its
  sample count in software bits). The background program and the
  fragment program of `samples32` loop over the samples, test each
  against `internal_coverage_mask`, and store each sample with an `imgw`
  of the `2d` form.
  - `internal_coverage_mask` (sr 60) in a fragment program is the bit of
    the invocation's sample. The translation runs one invocation per
    sample (`translate/mod.rs`).
  - Inside a loop, a constant offset or level reaches its read when every
    loop that holds the read also holds the write (no backward `jmp_any`
    targets an instruction after the write and at or before the read), and
    no `jmp_any` or `while` comes between them, besides the rule of F1 for
    the `if`s (`bindless::constant_in_reach`). A unit test in
    `bindless_tests.rs` checks a loop that holds the read and not the
    write.
  - A kernel whose preamble loads its image descriptors with state stores
    (`load ts0, du0, 0`) takes them from there (`compute.rs`). Mesa runs
    such a kernel on the multisampled images of the frame.
- **Two traces after control flow** (`bindless.rs`). The offset of a
  texture descriptor in the memory form (`smpi` with no state slot) falls
  back to `constant_in_reach`, as an `imgw`'s does (an `ldimm` after a
  `pop_exec` had been taken for a computed offset). The level register of
  an image load (`lod_min`) has the same fallback (`Found::levels`).
- **`gs3-vk blend32` and `samples32`** (`scripts/asahi-mesa/gs3-vk.c`).
  `blend32` is `eight32` with `ONE + ONE` blending of every attachment,
  and it checks clear plus triangle. `samples32` is `eight32` with 4
  samples in optimal tiling, and it checks every sample of each point.
  Their seams are in `s1_apple.rs`, run by `measure/gz26b4/run.sh` on
  lavapipe in a container.

### Proofs of GZ26b4

- F3 and F4: `render_tests.rs`,
  `overlapping_draws_into_a_spilled_render_target_keep_their_order_in_each_import_mode`.
  Two overlapping draws write one spilled target by address, in both
  orders, with guest RAM imported and with the copy fallback. Where the
  draws overlap the pixel has the later draw's colour.
- F5, the seam:
  `eight_rgba32f_attachments_on_mesa_honeykrisp_blend_into_their_spilled_memory`
  (`run.sh debug blend32`) on lavapipe at 1fe84de6d:
  `gs3-vk: blend32: 0 of 88 points are wrong`, no warning of the renderer.
- F5, the harness: `spill_tests.rs`,
  `mesas_blend_into_a_spilled_render_target_loads_it_by_address`, on the
  corpus `vk_spill_blend.jsonl`, which `measure/gz26b4/cut.py` cut from
  the log of that seam. The loads take the texture descriptors at
  `u0 + 2 * rt * 24` for rt 4 to 7. Without images by address the
  translation is refused. With them, at four pixels, every target is
  clear plus triangle, and only the words of the spilled pixels are
  written.
- Multisampled, the seam:
  `eight_multisampled_rgba32f_attachments_on_mesa_honeykrisp_spill_every_sample`
  (`run.sh debug samples32`) on lavapipe at 065c0427b:
  `gs3-vk: samples32: 0 of 88 points are wrong`, each of the 4 samples of
  each point checked. Attachment 0 is in the tilebuffer, and 1 to 7 are
  spilled.
- Multisampled, the harness: `spill_tests.rs`,
  `mesas_multisampled_spilled_render_targets_are_written_a_sample_at_a_time`,
  on the corpus `vk_spill_ms.jsonl` (the background program and the
  fragment program of that seam). The PBE offsets are traced inside the
  sample loop to `u0 + (2 * rt + 1) * 24` for rt 1 to 7. Without images
  by address the translation is refused. With them, at four pixels and for
  each sample, each run writes that sample of each spilled target, 16
  bytes at its place in the tiling, and no other byte.
- `cargo test -q -p vmlab-hv-devices --lib apple::agx` on lavapipe in
  the container (`run.sh lavapipe`) at 2d1508ec7: 323 passed, 0 failed.

### What is left after GZ26b4

- Mesa runs a kernel on the multisampled images of `samples32` that
  samples a texture of dimension 8 (2D multisampled). The renderer refuses
  it by name (`a texture: dimension 8, multisampled`) and the queue moves
  on. The seam passes without it. This card did not establish what the
  kernel does. A multisampled texture in a kernel is left for a later
  card.
- The RADV check under `win3d-gpu-AMD1.lock` was optional and was not
  run. Every proof above is on lavapipe.

## Commands

```sh
# on helios, in the checkout of the branch
cd hv
cargo test -q -p vmlab-hv-devices --lib apple::agx::spill_tests
cargo test -q -p vmlab-hv-devices --lib apple::agx
bash docs/plans/phase-asahi/measure/gz26b3/run.sh assets
bash docs/plans/phase-asahi/measure/gz26b3/run.sh seam
bash docs/plans/phase-asahi/measure/gz26b3/run.sh debug
# GZ26b4: VMLAB_TARGET_ROOT names the virgl cache of `just ci::hv-lint`
bash docs/plans/phase-asahi/measure/gz26b4/run.sh lavapipe
bash docs/plans/phase-asahi/measure/gz26b4/run.sh seam blend32
bash docs/plans/phase-asahi/measure/gz26b4/run.sh seam samples32
python3 docs/plans/phase-asahi/measure/gz26b4/cut.py <debug log> blend_ <out.jsonl>
```

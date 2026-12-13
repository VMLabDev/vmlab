## GZ31h: the sample, part 4 (card #2088)

Codes `P1` to `P6` and `S1` to `S8` are new and belong to this section. No
model code changed. No Apple file is in the repo or in CI (C2).

- **P1. What ran.** `binding_model`, `renderpasses` (without
  `dynamic_rendering`), `renderpasses.dynamic_rendering` and `robustness` at
  one case in 40, as the card asks, in that order: all of the sample of each,
  8,062 cases (3,662 of 146,471, 1,300 of 51,982, 686 of 27,425 and 2,414 of
  96,531).
- **P2. Where.** On helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2088`, on the code at `54bdf2bce` (`next` at the
  start of the card), on RADV `renderD129` with RADV's ICD alone, under
  `win3d-gpu-AMD1.lock` and `timeout 1800` per run, by
  `measure/gz28/run.sh <list> <from> 300 40`, slice after slice, by the
  helper `b2088-run.sh` on helios (`b2087-run.sh` of GZ31g). No device was
  lost and no line of any run names one or an Xid.
- **P3. The assets were built, not copied.** No `b<n>/assets` of an earlier
  card was left on helios (`b2087` was gone), so `run.sh assets` built them
  in `b2088/assets`. GitHub answered the Asahi kernel's tarball with HTTP 429
  (as in D4); it was fetched once more from `codeload.github.com`, and its
  sha256 is the pinned one. They stay in `b2088/assets` for the next card.
- **P4. The lines** of each group are in
  `measure/gz31/gz31h-<group>.txt.gz` (the `@R`, `@T` and `@H` lines, the
  `@H` lines at the level INFO that are not channel errors left out, as
  GZ31 did).
- **P5. No case was skipped and none was without a result.** No slice
  ended at the timeout, no case gave NoResult and no line of the console was
  cut by the kernel (no `@C` line, GZ31n).
- **P6. Every failure is a Fail.** No case gave a QualityWarning or another
  result.

### The time per case

| Group | Cases | Pass | Fail | NotSupported | Time per case | Case time | Wall time |
|---|---|---|---|---|---|---|---|
| binding_model | 3,662 | 1,918 | 282 | 1,462 | 1.38 s | 84 min | 101 min |
| renderpasses | 1,300 | 684 | 27 | 589 | 0.77 s | 17 min | 21 min |
| renderpasses.dynamic_rendering | 686 | 372 | 14 | 300 | 0.79 s | 9 min | 11 min |
| robustness | 2,414 | 160 | 38 | 2,216 | 0.50 s | 20 min | 30 min |

The time per case is the host time of `@T`. The wall time is that of the
runs (each also builds and boots once, and waits for the lock if another
card holds it). The slowest case of `binding_model` was 5.9 s
(`binding_model.buffer_device_address.set3.depth3.basessbo.convertchecku64.nostore.single.scalar.comp`),
of `renderpasses` 4.2 s
(`renderpasses.renderpass1.suballocation.formats.r16_snorm.input.clear.dont_care.clear_draw`),
of `renderpasses.dynamic_rendering` 4.1 s
(`renderpasses.dynamic_rendering.primary_cmd_buff.random.seed28_multiview`),
of `robustness` 4.0 s
(`robustness.robustness2.bind.template.r32f.dontunroll.volatile.storage_image.fmt_qual.null_descriptor.samples_1.1d.frag`).

### `binding_model`

The groups three levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| binding_model.buffer_device_address.capture_replay_stress | 1 | 1 | 0 | 0 |
| binding_model.buffer_device_address.set0 | 17 | 17 | 0 | 0 |
| binding_model.buffer_device_address.set15 | 16 | 0 | 0 | 16 |
| binding_model.buffer_device_address.set3 | 51 | 51 | 0 | 0 |
| binding_model.buffer_device_address.set31 | 17 | 0 | 0 | 17 |
| binding_model.buffer_device_address.set7 | 16 | 16 | 0 | 0 |
| binding_model.descriptor_buffer.sparse_binding_buffer | 46 | 0 | 0 | 46 |
| binding_model.descriptor_buffer.sparse_residency_buffer | 45 | 0 | 0 | 45 |
| binding_model.descriptor_buffer.traditional_buffer | 45 | 0 | 0 | 45 |
| binding_model.descriptor_copy.compute | 3 | 3 | 0 | 0 |
| binding_model.descriptor_copy.graphics | 2 | 0 | 2 | 0 |
| binding_model.descriptor_copy.graphics_uab | 2 | 1 | 1 | 0 |
| binding_model.descriptor_update.acceleration_structure | 2 | 0 | 0 | 2 |
| binding_model.descriptor_update.samplerless | 2 | 2 | 0 | 0 |
| binding_model.descriptorset_random.sets16 | 175 | 0 | 0 | 175 |
| binding_model.descriptorset_random.sets32 | 175 | 0 | 0 | 175 |
| binding_model.descriptorset_random.sets4 | 353 | 13 | 94 | 246 |
| binding_model.descriptorset_random.sets8 | 175 | 6 | 39 | 130 |
| binding_model.dynamic_offset.two_pipelines_separate_offsets_pc_first_different_sets | 1 | 1 | 0 | 0 |
| binding_model.mutable_descriptor.multiple | 1 | 0 | 1 | 0 |
| binding_model.mutable_descriptor.multiple_arrays | 5 | 0 | 5 | 0 |
| binding_model.mutable_descriptor.multiple_arrays_mixed | 5 | 0 | 5 | 0 |
| binding_model.mutable_descriptor.one_array | 5 | 0 | 5 | 0 |
| binding_model.mutable_descriptor.single | 307 | 60 | 39 | 208 |
| binding_model.mutable_descriptor.single_and_array | 7 | 0 | 5 | 2 |
| binding_model.mutable_descriptor.single_nonmutable | 28 | 22 | 3 | 3 |
| binding_model.shader_access.primary_cmd_buf | 1147 | 928 | 44 | 175 |
| binding_model.shader_access.secondary_cmd_buf | 1013 | 797 | 39 | 177 |
| **all** | 3662 | 1918 | 282 | 1462 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 82 | apple/agx@N: the renderer: draw N: the fragment shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 47 | apple/agx@N: the renderer: draw N: the fragment shader at X: preamble offset X: smpi: rw outside a fetch of a kernel |
| model | Fail | 32 | apple/agx@N: the renderer: the kernel of the launch at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 22 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 18 | apple/agx@N: the renderer: draw N: the vertex shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 16 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: smpi: rw outside a fetch of a kernel |
| model | Fail | 14 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 13 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: preamble offset X: smpi: rw outside a fetch of a kernel |
| model | Fail | 11 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the kernel of the launch at X: preamble offset X: smpf: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 8 | apple/agx@N: the renderer: draw N: the fragment shader at X: a storage image of state slot N, which no state store fills |
| model | Fail | 5 | apple/agx@N: the renderer: the image at X (slot N): no entry at level N |
| model | Fail | 4 | apple/agx@N: the renderer: draw N: the descriptor of a texture at a computed offset at X: no entry at level N |
| model | Fail | 4 | apple/agx@N: the renderer: the kernel of the launch at X: preamble offset X: smpf: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 3 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the image at X (slot N): no entry at level N |
| model | Fail | 1 | apple/agx@N: the renderer: the kernel of the launch at X: the descriptor of a texture at a computed offset at X: no entry at level N |
| model | Fail | 1 | apple/agx: GX16: draw N took N sample(s) of textures at computed offsets its probe did not see (rung N of GD18): they gave zero |
| model | Fail | 1 | apple/agx@N: the renderer: the kernel of the launch at X: no texture word and no state store names state slot N |

By group, each line with and without the `channel error` prefix:

| First line of vmlab-hv | Cases | Groups |
|---|---|---|
| draw N: the fragment shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet | 96 | `descriptorset_random.sets4` 49, `sets8` 25, `mutable_descriptor.single` 9, `shader_access` 10, `mutable_descriptor.single_nonmutable` 3 |
| draw N: the fragment shader at X: preamble offset X: smpi: rw outside a fetch of a kernel | 60 | `shader_access` 48 (24 each of `primary_cmd_buf` and `secondary_cmd_buf`), `descriptorset_random` 9, `descriptor_copy.graphics` 2, `descriptor_copy.graphics_uab` 1 |
| the kernel of the launch at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet | 54 | `mutable_descriptor` 30, `descriptorset_random` 17, `shader_access` 7 |
| draw N: the vertex shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet | 18 | `shader_access` 18 |
| draw N: the fragment shader at X: main offset X: smpi: rw outside a fetch of a kernel | 16 | `descriptorset_random` 16 |
| the kernel of the launch at X: preamble offset X: smpf: a descriptor offset that the preamble computes, which no rung of GD18 takes yet | 15 | `mutable_descriptor.multiple_arrays`, `multiple_arrays_mixed` and `one_array` 5 each |
| the image at X (slot N): no entry at level N | 8 | `mutable_descriptor.single` 6, `descriptorset_random.sets4` 2 |
| draw N: the fragment shader at X: a storage image of state slot N, which no state store fills | 8 | `descriptorset_random` 8 |
| draw N: the descriptor of a texture at a computed offset at X: no entry at level N | 4 | `descriptorset_random` 4 |
| the kernel of the launch at X: the descriptor of a texture at a computed offset at X: no entry at level N | 1 | `descriptorset_random.sets4` |
| GX16: draw N took N sample(s) of textures at computed offsets its probe did not see (rung N of GD18): they gave zero | 1 | `descriptorset_random.sets4` |
| the kernel of the launch at X: no texture word and no state store names state slot N | 1 | `descriptorset_random.sets4` |

Every failure of `binding_model` has a line of vmlab-hv.
`descriptorset_random.sets16` and `sets32`, `descriptor_buffer` and
`buffer_device_address.set15` and `set31` are all NotSupported.

### `renderpasses` (without `dynamic_rendering`)

The groups three levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| renderpasses.renderpass1.custom_resolve | 7 | 0 | 0 | 7 |
| renderpasses.renderpass1.dedicated_allocation | 194 | 169 | 4 | 21 |
| renderpasses.renderpass1.depth_stencil_write_conditions | 2 | 1 | 0 | 1 |
| renderpasses.renderpass1.dithering | 2 | 0 | 0 | 2 |
| renderpasses.renderpass1.fragment_density_map | 8 | 0 | 0 | 8 |
| renderpasses.renderpass1.suballocation | 279 | 208 | 12 | 59 |
| renderpasses.renderpass2.custom_resolve | 1 | 0 | 0 | 1 |
| renderpasses.renderpass2.dedicated_allocation | 121 | 99 | 4 | 18 |
| renderpasses.renderpass2.depth_stencil_resolve | 450 | 58 | 0 | 392 |
| renderpasses.renderpass2.dithering | 2 | 0 | 0 | 2 |
| renderpasses.renderpass2.fragment_density_map | 25 | 0 | 0 | 25 |
| renderpasses.renderpass2.multiview_per_view | 3 | 0 | 0 | 3 |
| renderpasses.renderpass2.nested_command_buffers | 1 | 1 | 0 | 0 |
| renderpasses.renderpass2.suballocation | 205 | 148 | 7 | 50 |
| **all** | 1300 | 684 | 27 | 589 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 13 | (no line of vmlab-hv) |
| model | Fail | 7 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the background program: texture slot N is not the load of a stored render target |
| model | Fail | 7 | apple/agx@N: the renderer: the background program: texture slot N is not the load of a stored render target |

The 14 failures with a line are all `attachment` (8) and
`attachment_allocation` (6) cases ("Result verification failed"), in both
`renderpass1` and `renderpass2`; 71 such cases of the sample pass. The 13
with no line are all `multisample_resolve` cases, "Empty sample mask didn't
produce correct pixels" (or "pixel values"), 13 of the 84 that pass or
fail; 12 of the 13 resolve into a mip level above 0.

### `renderpasses.dynamic_rendering`

The groups three levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| renderpasses.dynamic_rendering.complete_secondary_cmd_buff | 84 | 22 | 1 | 61 |
| renderpasses.dynamic_rendering.graphics_pipeline_library | 150 | 109 | 4 | 37 |
| renderpasses.dynamic_rendering.partial_secondary_cmd_buff | 102 | 42 | 1 | 59 |
| renderpasses.dynamic_rendering.primary_cmd_buff | 350 | 199 | 8 | 143 |
| **all** | 686 | 372 | 14 | 300 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 5 | (no line of vmlab-hv) |
| model | Fail | 5 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the background program: texture slot N is not the load of a stored render target |
| model | Fail | 3 | apple/agx@N: the renderer: the background program: texture slot N is not the load of a stored render target |
| model | Fail | 1 | apple/agx@N: the renderer: a render of N layers with a depth or stencil buffer, which the renderer does not draw yet (GZ26b2b) |

The same two causes as in `renderpasses`: the 8 of the background program
are `attachment_allocation.grow` and `grow_shrink` cases ("Result
verification failed"), the 5 with no line `multisample_resolve` ("Empty
sample mask didn't produce correct pixels"). The one of GZ26b2b is
`primary_cmd_buff.unused_attachments.comb.depth_stencil.pipe_1_frag_1_layers_4_mask_0x05_formats_0xffffffff_handles_0xffffffff_depth_yes_def_valid_stencil_yes_def_valid`.

### `robustness`

The groups three levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| robustness.bind_index_buffer2.offset_0 | 1 | 1 | 0 | 0 |
| robustness.buffer_access.compute | 5 | 3 | 1 | 1 |
| robustness.buffer_access.fragment | 5 | 3 | 1 | 1 |
| robustness.buffer_access.through_pointers | 15 | 11 | 0 | 4 |
| robustness.buffer_access.vertex | 6 | 0 | 0 | 6 |
| robustness.image_robustness.bind | 148 | 51 | 12 | 85 |
| robustness.image_robustness.push | 149 | 51 | 12 | 86 |
| robustness.pipeline_robustness.image_robustness | 3 | 0 | 0 | 3 |
| robustness.pipeline_robustness.robustness2 | 20 | 1 | 2 | 17 |
| robustness.pipeline_robustness_buffer_access.compute | 2 | 1 | 0 | 1 |
| robustness.pipeline_robustness_buffer_access.fragment | 2 | 1 | 0 | 1 |
| robustness.pipeline_robustness_buffer_access.vertex | 2 | 0 | 0 | 2 |
| robustness.robustness2.64b_indexing | 9 | 0 | 0 | 9 |
| robustness.robustness2.bind | 1167 | 37 | 10 | 1120 |
| robustness.robustness2.push | 878 | 0 | 0 | 878 |
| robustness.vertex_access.r32g32_uint | 1 | 0 | 0 | 1 |
| robustness.vertex_access.r64_sint | 1 | 0 | 0 | 1 |
| **all** | 2414 | 160 | 38 | 2216 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 22 | (no line of vmlab-hv) |
| model | Fail | 5 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel |
| model | Fail | 3 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel |
| model | Fail | 2 | apple/agx@N: the renderer: draw N: the fragment shader at X, texture N: a texture of dimension D1 sampled as SPIR-V Dim N |
| model | Fail | 2 | apple/agx@N: the renderer: the kernel of the launch at X, texture N: a texture of dimension D1 sampled as SPIR-V Dim N |
| model | Fail | 1 | apple/agx@N: the renderer: the image at X (slot N): no entry at level N |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet |
| model | Fail | 1 | apple/agx@N: the renderer: the kernel of the launch at X, texture N: a texture of one sample fetched as a multisampled texture |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X, texture N: a texture of dimension D1 sampled as SPIR-V Dim N arrayed |

By group, each line with and without the `channel error` prefix:

| First line of vmlab-hv | Cases | Groups |
|---|---|---|
| (no line of vmlab-hv) | 22 | `image_robustness` 18 (9 each of `bind` and `push`), `pipeline_robustness.robustness2.bind` 2, `robustness2.bind.template` 2 |
| draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel | 8 | `image_robustness` 6 (storage images of `r32i` and `r32ui` with a format qualifier), `robustness2.bind.template` 2 |
| a texture of dimension D1 sampled as SPIR-V Dim N (2 or 3), arrayed or not | 5 | `robustness2.bind.template`, each a `null_descriptor` case of a sampled image |
| the image at X (slot N): no entry at level N | 1 | `buffer_access.compute.texel_copy` |
| draw N: the fragment shader at X: preamble offset X: smpi: a descriptor offset that the preamble computes, which no rung of GD18 takes yet | 1 | `buffer_access.fragment.texel_copy` |
| the kernel of the launch at X, texture N: a texture of one sample fetched as a multisampled texture | 1 | `robustness2.bind.template`, a `null_descriptor` case of `samples_4` |

The 22 failures with no line all end in "Fail". 18 are the compute cases of
`image_robustness` of two image types: every `1d` storage image and every
`cube_array` sampled image of the sample, 9 each, and no other compute case
of that group fails. The other 4 are compute cases of storage and uniform
buffers. `robustness2.push` (878 cases) is all NotSupported, and
`robustness2.bind` is 1,120 NotSupported of 1,167.

### The causes for the leader to card

By first line of vmlab-hv, all four groups together, each with and without
the `channel error` prefix:

- **S1. A descriptor offset that the preamble computes** ("a descriptor
  offset that the preamble computes, which no rung of GD18 takes yet",
  `translate/bindless.rs`, `smpi` and `smpf`): 184, 183 of `binding_model`
  (`descriptorset_random` 91, `mutable_descriptor` 57, `shader_access` 35)
  and 1 of `robustness`. The largest cause of the sample; in fragment,
  vertex and compute shaders.
- **S2. A read-write image access outside a kernel** ("smpi: rw outside a
  fetch of a kernel", `translate/sample.rs`): 76 of `binding_model`, 48 of
  them `shader_access`, all in fragment shaders.
- **S3. The background program loads a texture slot that is no stored
  render target** ("the background program: texture slot N is not the load
  of a stored render target", `background.rs`): 22, 14 of `renderpasses`
  and 8 of `renderpasses.dynamic_rendering`, all `attachment` and
  `attachment_allocation` cases.
- **S4. Wrong results with no line in a multisample resolve**: 18, 13 of
  `renderpasses` and 5 of `renderpasses.dynamic_rendering`, all
  `multisample_resolve`, "Empty sample mask didn't produce correct pixels".
- **S5. Wrong results with no line in compute robustness**: 22 of
  `robustness`, 18 of them the `1d` storage images and `cube_array` sampled
  images of `image_robustness` (S5 is not shown to be one cause).
- **S6. Smaller lines of `binding_model`'s random descriptor sets and
  mutable descriptors**: an unmapped image address or texture descriptor
  ("no entry at level N", 13, with 1 of `robustness`, M3 of GZ31g), a
  storage image of a state slot no state store fills (8, `draw.rs`), GX16's
  unseen computed sample (1) and a state slot no texture word names (1,
  `compute.rs`).
- **S7. A memory barrier in a fragment shader** ("memory_barrier: a memory
  barrier outside a kernel", `translate/mod.rs`, M4 of GZ31g): 8 of
  `robustness`.
- **S8. A null descriptor in robustness**: 6 of `robustness2`, the null
  descriptor of a sampled image read as another dimension (5,
  `sampling.rs`) or as a multisampled texture (1). One more of
  `renderpasses.dynamic_rendering` is the layered depth/stencil render of
  GZ26b2b.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (`b2088/assets` is kept):

```
GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 300 40
python3 hv/docs/plans/phase-asahi/measure/gz28/table.py hv/docs/plans/phase-asahi/measure/gz31/gz31h-binding_model.txt.gz 3
```

Each next slice starts at `<from>` plus 40 times the cases of the slice
before. `b2088-run.sh 40 <group>...` on helios runs the slices one after
the other and resumes from `b2088/next-<group>`.

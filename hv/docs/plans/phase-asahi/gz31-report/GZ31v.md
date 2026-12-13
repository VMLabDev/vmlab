## GZ31v: compute robustness with no line (S5), null descriptors (S8), the memory barrier of S7 and the smaller lines of `binding_model` (S6, card #2128)

Codes `V1` to `V13` belong to this section; `S1` to `S8` are those of
GZ31h. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **V1. The cases.** The 37 cases of `robustness` whose first line in
  GZ31h was not S1's (S5's 22, S7's 8, S8's 6 and the one "no entry at
  level N" of `buffer_access.compute.texel_copy`), the 23 of S6 in
  `binding_model`, and the one of GZ26b2b in
  `renderpasses.dynamic_rendering`, in `measure/gz31v/cases-<group>.txt`.
- **V2. Before.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2128`, on lavapipe in the archlinux container
  (`GZ28_LAVAPIPE=1`, `vulkan-swrast 1:26.3.1-3`), at `c01de25fb` (the
  `next` the card started from and the case lists), with the assets of
  `/home/vmlab/src/stc/gpu-assets` copied. `robustness`: 31 pass and 6
  fail. Every case of S5 and of S7 passes, and so does the `texel_copy`
  case. The 6 that fail are S8's, each with its line. `binding_model`: 8
  pass and 15 fail. `renderpasses.dynamic_rendering`: the one case fails
  with GZ26b2b's line. The lines are in
  `measure/gz31v/lavapipe-before-<group>.txt.gz`.
- **V3. S7 is fixed in `next`.** GZ31p (#2113, P3) made Mesa's memory
  barrier sequence in a fragment shader the host's `OpMemoryBarrier`. No
  case of the 8 logs the line now, and all 8 pass on lavapipe. Nothing was
  left to fix.
- **V4. The cause of S5, by reading.** All 22 pass on lavapipe before any
  change, so the cause is not in the translation alone and could not be
  shown on this card, which used no GPU. Mesa's Vulkan driver leaves the
  bounds of an image access to the hardware, which reads zero and writes
  nothing outside the image: a texel fetch or image load at a layer or
  level outside the view, and any access of a texel buffer or a
  multisampled store outside its image, is sent to the coordinate 0xFFF0
  (`agx_nir_lower_texture.c`, `lower_image_load_robustness`,
  `lower_robustness`, and `libagx_lower_txf_robustness` in
  `libagx/texture.cl`, "hardware-level robustness2 behaviour"). The
  translation keeps that coordinate, and the host device was created with
  no robustness feature, so the host's result there was undefined.
  Lavapipe reads zero. A GPU that clamps an array layer (a cube array's
  layers) or reads past the one row of a 1D image's 2D host image gives
  other texels: the 18 cases of `image_robustness` are the `1d` storage
  images and `cube_array` sampled images, which are exactly these
  accesses.
- **V5. The fix of S5.** The host device is created with
  `robustImageAccess2` (`VK_EXT_robustness2`) where it has it, else with
  `robustImageAccess` (Vulkan 1.3), and with neither only where it has
  neither (`vulkan::robust_images`, `Features::robust_images`). Test:
  `render_tests::the_host_device_bounds_image_accesses_with_the_strongest_robustness_it_has`.
  The 4 compute cases of storage and uniform buffers (`pipeline_robustness`
  2, `robustness2` 2) read buffers by address, which no host feature
  bounds. They pass on lavapipe, and their RADV failure is not traced.
- **V6. The cause of S8.** Mesa writes a null descriptor of a sampled
  image as one R8 texel at the zero page (`AGX_ZERO_PAGE_ADDRESS`, `1 <<
  32`) with every channel the constant 0, of dimension 1D whatever the
  binding declares (`agx_set_null_texture`). The model compared that
  dimension with the SPIR-V declaration and refused a 3D, cube or cube
  array binding, and a multisampled one.
- **V7. The fix of S8.** `sampling::null_texture` takes a texture at the
  zero page whose channels are all the constant 0 as a null descriptor and
  shapes it as the binding declares: one texel a layer in the GPU tiling
  (six layers for a cube, so the layers stay in the zero page), four
  samples for a multisampled binding, of the class the binding samples.
  `draw::sampled` and the table of computed textures take it so, and
  write its descriptor again in that shape, so the texture cache, which
  keys a conversion by the descriptor, keeps one host image per shape.
  Test:
  `sampling_tests::a_null_descriptor_reads_zero_in_any_dimension_and_as_a_multisampled_texture`
  (every dimension, arrayed or not, multisampled, and each class: the
  host image and its view, every channel `ZERO`, the texels in the zero
  page, and the descriptor written again decodes to the same texture).
- **V8. After.** The same three lists at `d84dbbd86` (the two fixes), in
  `measure/gz31v/lavapipe-<group>.txt.gz`. The device tests of
  `apple::agx` on lavapipe (`b2128-devlvp.sh apple::agx::`) at
  `d84dbbd86`: 443 passed, 0 failed, 1 ignored.

| Cases | Before: pass | Before: fail | After: pass | After: fail |
|---|---|---|---|---|
| S5 (`robustness`, no line) | 22 | 0 | 22 | 0 |
| S7 (`robustness`, a memory barrier) | 8 | 0 | 8 | 0 |
| S8 (`robustness2`, a null descriptor) | 0 | 6 | 2 | 4 |
| `buffer_access.compute.texel_copy` (no entry at level 0) | 1 | 0 | 1 | 0 |
| S6 (`binding_model`) | 8 | 15 | 8 | 15 |
| GZ26b2b (`renderpasses.dynamic_rendering`) | 0 | 1 | 0 | 1 |

  The 4 of S8 that still fail: `samples_4.2d.comp` stops at the next
  refusal, "the texture at 0x100000000: a multisampled texture in a
  kernel". The `3d`, `cube` and `cube_array` `.frag` cases fail with no
  line. A sweep of the `r32f` null sampled images of every dimension
  (`measure/gz31v/cases-null-sweep.txt`, at `3e7a6edde`, which differs
  from `d84dbbd86` only in the class of a null texture that a binding
  samples as an integer) passes every `comp` case and the `1d`, `1d_array`,
  `2d` and `2d_array` `.frag` cases, and fails the `3d`, `cube` and
  `cube_array` `.frag` cases (`lavapipe-null-sweep-robustness.txt.gz`; the
  `vert` cases are NotSupported). The fragment program of the `3d` case
  has a `query_lod` of the slot. That is the first candidate, not shown.
- **V9. S6 and GZ26b2b, by count.** The 23 cases at `c01de25fb`: 8 pass
  at the start already: the 6 of `mutable_descriptor` and the 2 of
  `descriptorset_random` whose image had no entry at level 0, fixed by M3
  of GZ31p. Of the 15 that fail, both before and after:
  - 8 `descriptorset_random` fragment shaders, "a storage image of state
    slot N, which no state store fills" (`draw::storage_images`), and 1
    kernel, "no texture word and no state store names state slot N"
    (`compute::descriptor`), are one cause, from the debug log of one of
    each (`GZ28_LOG=warn,vmlab_hv_devices::apple::agx=debug`). The
    preamble loads an index from a buffer, computes the offset of an
    element of an array of storage images from it (`load r0, du0, 61`;
    `imul r0, r0, 48`; `iadd r1, r0, 120`) and copies the PBE descriptor
    at that offset into a state slot (`load ts0, du2, r1`), which an
    `imgw` then writes. A state store at an offset the preamble computes
    is taken by the probe and the table (GZ28v) only for a sample. An
    image write or a load through such a slot is not: the probe puts no
    key for it, and the real draw has no descriptor for the slot. Not
    fixed. A fix gives the probe a key of an image slot and takes the
    slot's one descriptor from it.
  - 5 draws and 1 kernel, "the descriptor of a texture at a computed
    offset at X: no entry at level N", or GX16's line in one of them
    after: U1 of GZ31t, a computed load whose offset is a texel of a
    computed load (rung 3 of GD18). GX16's case of GZ31h is one of these
    6.
  - 1, GZ26b2b's "a render of 4 layers with a depth or stencil buffer,
    which the renderer does not draw yet": the renderer still draws no
    layered depth or stencil buffer. Not changed.

### The causes for the leader to card

- **V10. An image write through a state slot that a state store fills at
  an offset the preamble computes** (V9, 9 cases of
  `descriptorset_random`): the probe and the table of GZ28v for `imgw` and
  `rw` loads.
- **V11. A null descriptor of a 3D or cube sampled image in a fragment
  shader** (V8, 3 of `robustness2`): wrong results with no line. The
  first candidate is the `query_lod` of the slot.
- **V12. A multisampled texture in a kernel** (V8, 1 of `robustness2`,
  a null descriptor of `samples_4`).
- **V13. S5 on a GPU.** V5's fix is in the model for every driver, and
  the 22 cases pass on lavapipe before and after it. They were not rerun
  on RADV.

### Commands

On helios, as vmlab, with the assets at `/home/vmlab/src/stc/b2128/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2128 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31v/cases-<group>.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh <group> 0 100000 1
```

`b2128-after.sh apple::agx::` on helios brings `b2128/src` to the newest
`card-2128`, runs the device tests of that filter on lavapipe and then
the three lists.


## GZ31t: a read-write image access in a fragment shader (S2, card #2126)

Codes `T1` to `T7` belong to this section. No Apple file is in the repo or
in CI (C2). The card ran on lavapipe only, in the container of MD15: no
host GPU and no lock.

- **T1. The cases.** The 76 cases of S2 of GZ31h are 48 of
  `shader_access`, 25 of `descriptorset_random` and 3 of
  `descriptor_copy` (`measure/gz31t/cases-binding_model.txt`). 63 have
  the line at the level WARN; 13 of `shader_access` have it only with the
  `channel error` prefix.
- **T2. The cause of the preamble's line** (60 cases). The debug log of
  six of the cases (`GZ28_LOG=warn,vmlab_hv_devices::apple::agx::draw=debug`,
  each of the six failed with its line of S2) shows Mesa's Vulkan driver
  loading a storage image or a storage texel buffer in the fragment
  shader's preamble in the memory form: `smpi ..., du8, r1, ss0, r2, r0l,
  rw, 2d, ..., lod_min`, the descriptor at the descriptor set's base in a
  uniform pair plus an offset the preamble puts in a register, at one
  texel for every pixel. GZ28e named a fragment shader's storage images by
  address for state slots only (`draw::storage_images`, through
  `compute::image_slots`), so the load of a slot of the memory form
  (`MEMORY_SLOT`) had no image by address and was refused.
- **T3. The fix of T2.** `translate::memory_image_loads` gives the slots of
  the memory form that a program loads with `rw`, at a base and an offset
  the trace knows. `draw::storage_images` names each of those by address
  too, from the descriptor that `slot_descriptors` already read at that
  slot. The translation then reads the texel from guest memory as it does
  for a state slot (GZ28e, GZ31j). Test:
  `spill_tests::a_fragment_shaders_preamble_loads_storage_images_in_the_memory_form_by_address`,
  the preamble of `shader_access.*.storage_image.fragment.*` as Mesa
  wrote it (two loads of `du8` and `du10`, their sum passed to the main
  part in uniforms) with one texel instead of four: the slots
  `memory_image_loads` gives, the refusal without images by address, and
  with them the pixel's colour, the sum of the two texels at (6, 0) in
  guest memory, at three pixels.
- **T4. The cause of the main part's line** (16 cases, all
  `descriptorset_random`). The load is in the main part, in the memory
  form at an offset that the thread computes (rung 2 of GD18, GZ24): an
  element of an array of storage images. A kernel takes such a load as a
  fetch of the table's host copy. A fragment shader refused it before the
  probe could run.
- **T5. The fix of T4.** In a fragment shader, a load (`rw`) in the
  memory form at a computed offset takes the probe and the table as a
  sample does (`sample.rs`): the probe puts its key and loads nothing, and
  the real draw fetches the texel from the table's element of its key.
  It reads the host copy, as a kernel's does, so a store of the same draw
  into that image before the load is not seen. A vertex shader's stays
  refused. Test:
  `computed::tests::a_fragment_shaders_image_load_at_a_computed_offset_fetches_from_the_table`,
  the load as Mesa wrote it in `descriptorset_random`: the refusal without
  a probe, the three keys of four runs of the probe, and the fetch of the
  element of each key at the coordinate and level 0, with no miss.
- **T6. The assets** were copied from `/home/vmlab/src/stc/gpu-assets`.
- **T7. The rerun.** The 76 cases were rerun on helios on 2026-12-12 in
  the work folder `/home/vmlab/src/stc/b2126`, on lavapipe in the
  archlinux container (`GZ28_LAVAPIPE=1`), at `d04d7b2e8`. 51 pass and 25
  fail. No case has the line of S2, and no case that passes logs a line
  of vmlab-hv at the level WARN or INFO. 131 s of case time, the slowest
  case 5.4 s. The lines are in
  `measure/gz31t/lavapipe-binding_model.txt.gz`. Two earlier reruns of
  the 63 cases with the WARN line, at `1901b2b89` (the fix of T3 alone)
  and `505c9bae1` (both fixes, the code of `d04d7b2e8`), passed the same
  38 of them; at `1901b2b89` 21 of `descriptorset_random` still had the
  main part's line, and at `505c9bae1` none had a line of S2.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| binding_model.descriptor_copy | 3 | 3 | 0 |
| binding_model.descriptorset_random | 25 | 1 | 24 |
| binding_model.shader_access | 48 | 47 | 1 |
| **all** | 76 | 51 | 25 |

The first line of vmlab-hv of the 25 failures after the fix:

| First line of vmlab-hv | Cases |
|---|---|
| draw N: the descriptor of a texture at a computed offset at X: no entry at level N | 18 |
| draw N: the fragment shader at X: textures at computed offsets of two classes, Float and Sint (or Sint and Float), which one table of one image type does not hold | 4 |
| draw N: the fragment shader at X: main offset X: smpi: the table of computed textures sampled as two kinds of image | 1 |
| draw N: the fragment shader at X: main offset X: imgw: a PBE descriptor from the heap with no image by address (a multisampled store, GZ16e, or a spilled render target, GZ26b3) | 1 |
| draw N: the fragment shader at X: the loaded image of slot N: a loaded image: level N of a mipmapped 3D image | 1 |

### The causes for the leader to card

- **U1. A computed load whose offset is a texel of a computed load** (18,
  `descriptorset_random`). The program of
  `sets4.dynindexed.noubo.nosbo.nosampledimg.storageimghigh.*` (the debug
  log of T2) chains its loads: the offset of each storage image load is
  the texel of the load before it times 48 plus a uniform (`imadd $r6,
  $r8.sx, 48, 48`). The probe gives zero for a load at a computed offset,
  so it puts keys that the real draw does not take, and the descriptor at
  such a key does not map (`draw::read_table`). This is rung 3 of GD18
  (GX16): the probe cannot follow a texture choice that depends on what
  the program itself loads.
- **U2. A table of two classes** (5, `descriptorset_random`). The
  computed loads of one draw read images of the float class and the sint
  class, or two image types, which one table of one image type does not
  hold (`draw::table_class`, `computed.rs`).
- **U3. An `imgw` in the memory form in a fragment shader** (1,
  `descriptorset_random.sets8.unifindexed.*`): a PBE descriptor from the
  descriptor set at a known offset, which a fragment shader takes by
  address only for a spilled render target (`draw::spilled_images`).
- **U4. A storage image view of level 1 of a mipmapped 3D image** (1,
  `shader_access.secondary_cmd_buf.bind.storage_image.fragment.multiple_descriptor_sets.multiple_contiguous_descriptors.3d_base_mip`),
  refused by `WrittenImage::from_texture`.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`/home/vmlab/src/stc/b2126/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2126 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31t/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

The helper `b2126-lvp.sh` on helios runs that command, and
`b2126-sum.py` gives the first line of each failure.


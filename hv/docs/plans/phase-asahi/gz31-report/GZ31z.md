## GZ31z: computed tables of two classes, one table per module, `imgw` by address in a fragment shader, a 3D base-mip storage view, and a stale load (card #2136)

Codes `Z1` to `Z10` belong to this section. Its sources are U2 to U4 of
GZ31t and the review notes N1 and N2 of #2125 and of #2126. U1 of GZ31t is
rung 3 of GD18 (GX16) by design and is left. No Apple file is in the repo
or in CI (C2). The card ran on lavapipe only, in the container of MD15:
no host GPU and no lock.

- **Z1. U2 of GZ31t and N2 of #2125 are one limit.** Rung 2 (GZ24) gave a
  draw one table of one SPIR-V image type and one class, so the computed
  samples of one module had to read textures of one class
  (`draw::table_class`) and one type (`computed.rs`'s "sampled as two
  kinds of image"). `descriptorset_random` indexes an array of float
  images and one of integer images, or of two types, in one shader. The 5
  cases of N2 of #2125 (3 of two classes, 2 of two types) and the 5 of U2
  (4 and 1) are 10 distinct cases.
- **Z2. The fix of Z1: a tag a key, and one array a type.** Each computed
  sample puts its key with a **tag** in bits 48 to 62
  (`translate::key_tag`): the stage, the part and the offset of the
  sample. The renderer reads the class of each tag's textures from their
  descriptors (`draw::table_classes`, `Bindings::table_classes`), and the
  sample takes its elements as an image of that class. The module declares
  one array of each image type it samples, all at `TABLE_BINDING` and of
  one length (aliased descriptors of `VK_EXT_descriptor_indexing`), and
  names the type of each tag (`Interface::table_tags`), so element `i` is
  a view of the type of the tag of key `i` (`draw::table_parts`). So one
  table holds textures of several classes and types, and the limit of one
  table per module is gone with it. A descriptor that two samples of two
  types read is two keys and two elements. One sample whose keys are of
  two classes is still refused by name, and so is a sample past byte 8,191
  of its part, whose offset the tag does not hold
  (`translate::TAG_PART_BYTES`). The samplers of a table take the class of
  its textures when they have one, else float.
- **Z3. U3 of GZ31t: an `imgw` at a PBE descriptor offset the program
  computes.** The debug log of `sets8.unifindexed.*` shows the preamble
  computing the offset into a uniform (`mov r1, u26`, then `imgw
  r8_r9_r10_r11, du22, r1, r6, 0, 2d`), so the trace knows no offset and
  GZ16e's heap image had none. The rerun showed the same line in 12 of the
  50 cases, kernels among them. The fix (`bindless.rs`,
  `computed.rs::imgw_computed`, `draw::computed_pbes`) takes it as rung 2:
  the probe puts the key of the PBE descriptor with a tag that marks it a
  PBE's (`translate::key_is_pbe`), the renderer reads the 32 bytes at each
  such key and makes an image by address of each at a slot from
  `COMPUTED_PBE_SLOT` (`Bindings::computed_pbes`), and the real draw or
  launch writes the image of its key, one selection a key, and counts a
  miss where none is its key (GX16). PBE keys are not in the sorted keys
  of the table. A kernel with one reaches all its images by address, as a
  kernel with a heap PBE does (GZ16e).
- **Z4. U4 of GZ31t: a storage view of level 1 of a mipmapped 3D image.**
  `WrittenImage::from_texture` refused it, as `decode_pbe` refuses a PBE
  descriptor of such a view, whose depth is the level's. A texture
  descriptor names the image's base width, height and depth with the
  view's first level (`hk_image_view.c`'s `pack_texture`: `depth` is the
  layout's depth for a 3D view, read for facts under D3), so the level of
  the miptree is the view's, and the refusal is lifted.
- **Z5. N1 of #2126: a load that would read a stale copy.** A fragment
  shader's load (`rw`) at a computed offset reads the table's host copy,
  made before the draw. `draw::table_parts` refuses, by name, such a load
  of an image that the shader also writes by address (its storage images,
  its spilled render targets, its heap PBEs and the computed PBEs of Z3,
  `draw::written_images`): "a load at a computed offset of the image at X,
  which the program also writes". A kernel keeps the old behaviour (GZ31t
  T5): its written images are host storage images, and the card asked for
  the fragment shader's load.
- **Z6. N2 of #2126.** A slot of the memory form with no descriptor now
  says "a storage image loaded in the memory form (slot N), whose
  descriptor no trace read", not "state slot N, which no state store
  fills" (`draw::storage_images`).
- **Z7. Tests.** `computed::tests::one_table_holds_textures_of_two_classes_and_two_image_types`
  (two samples of one descriptor put two tagged keys; the real draw
  declares an array of float 2D images and one of sint 2D arrays at one binding and samples
  element 0 and 1), `a_sample_past_the_bytes_a_tag_holds_is_refused_by_name`,
  `an_imgw_at_an_offset_the_program_computes_takes_the_probe_and_its_image`
  (Z3 in a kernel: the refusal without a probe, the key with its PBE tag,
  the write of the key's texel through the address table and a miss for
  another key), `probe_set_tests::a_table_takes_a_class_per_tag_and_refuses_one_tag_of_two`,
  `each_element_of_a_table_is_a_view_of_the_type_of_its_tag` (a 2D view
  and a 2D array view in one table),
  `a_computed_load_of_an_image_the_program_writes_is_refused` (Z5),
  `image_tests::a_loaded_view_of_a_later_level_of_a_mipmapped_3d_image_is_its_level`
  (Z4), and the refusal text of Z6 in
  `spill_tests::a_fragment_shaders_preamble_loads_storage_images_in_the_memory_form_by_address`.
  The tests of rung 2 that build keys by hand take the tag
  (`computed_tests.rs`'s `tagged`, `vk_sample.rs`'s pick harness, whose
  sample and border twin are two tags now).
- **Z8. The rerun (N1 of #2125).** 50 cases of `binding_model`, all
  `descriptorset_random` but U4's: the 35 whose first line in GZ31s was
  S2's, the 10 of Z1, the 4 with the `imgw` line in GZ31s and GZ31t, and
  U4's (`measure/gz31z/cases-<set>.txt`, all in
  `cases-binding_model.txt`). On helios on 2026-12-12, in
  `/home/vmlab/src/stc/b2136` (assets copied from `gpu-assets`), on
  lavapipe in its container (`vulkan-swrast 1:26.3.1-3`, `mesa
  1:26.3.1-3`, `vulkan-icd-loader 1.4.363.0-1`), in one start of `deqp-vk`
  (GZ31x), on `acbae3a62` and again on `ba1f29e29` (merged with `next`),
  with the same result and the same first line in each case: 21 pass and
  29 fail. The second run took 32.6 s of case time, the slowest case 2.8 s
  (U4's). No case was without a result and no line was cut by the kernel.
  The lines of the second run are in
  `measure/gz31z/lavapipe-binding_model.txt.gz` (the `@H` lines at INFO
  that are not channel errors left out). Before, all 50 failed.

| Set | Cases | Pass | Fail |
|---|---|---|---|
| S2 of GZ31s (N1 of #2125) | 35 | 15 | 20 |
| Z1 (U2 of GZ31t, N2 of #2125) | 10 | 2 | 8 |
| U3 of GZ31t and GZ31s's `imgw` | 4 | 3 | 1 |
| U4 of GZ31t | 1 | 1 | 0 |
| **all** | 50 | 21 | 29 |

| First line of vmlab-hv of a failure | Cases |
|---|---|
| draw N: the descriptor of a texture at a computed offset at X: no entry at level N (U1 of GZ31t) | 18 |
| the kernel or draw N: the PBE descriptor at a computed offset at X: no entry at level N | 4 |
| the kernel or draw N, computed texture N: a Texture whose Channels is X, or with bits of byte 8 that no field has | 3 |
| draw N, computed texture N: a load at a computed offset of the image at X, which the program also writes (Z5) | 2 |
| draw N: the PBE descriptor at a computed offset at X: a written image: a linear image with mipmaps | 1 |
| GX16: draw N took 64 sample(s) of textures at computed offsets its probe did not see | 1 |

- **Z9. What the 29 failures stop at.** None has the line of Z1, of U3,
  of U4 or of S2 now. 2 are the refusal of Z5 by name, which is the
  card's fix. The other 27 are in `dynindexed` and `runtimesize` cases,
  whose descriptor offsets come from what the program loads, and are rung
  3 (GX16, U1 of GZ31t): the probe gives zero for a load at a computed
  offset, so it puts keys the real draw does not take. Each of the 4 PBE
  keys that do not map is 2^32 past an address of the job's memory
  (`0x30ff5dff28`, where the job's descriptors are at `0x2fff...`): a
  32-bit offset below zero, as an index computed from a loaded zero less a
  constant gives. The 4 keys that read no
  texture or PBE descriptor (a channels field or a bit that no descriptor
  has, a linear PBE with mipmaps) are of the same cases and taken to be of
  the same cause, which the logs do not show as directly.
- **Z10. Limits.** A key's tag holds a sample's offset up to byte 8,191
  of its part. The model's SPIR-V executor names an image by its binding
  and element only (`exec.rs`), so it does not tell two aliased arrays
  apart; the test of Z2 checks each array's type in `table_tags` instead.

```
GZ28_DIR=/home/vmlab/src/stc/b2136 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 \
  GZ28_CASES=<checkout>/hv/docs/plans/phase-asahi/measure/gz31z/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

The helper `b2136-lvp.sh <tag> [cases]` on helios runs that command from
a work checkout of the branch, `b2136-sum.py` gives the first line of each
case, and `b2136-prog.py` the messages of one case (the debug log of Z3
took `GZ28_LOG=warn,vmlab_hv_devices::apple::agx::draw=debug`).


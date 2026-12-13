## GZ32n: the rerun of the GZ31 sample on next, part 1, on lavapipe (card #2174)

Codes `N1` to `N8` and `B1` to `B7` are new and belong to this section.
No model code changed. No Apple file is in the repo or in CI (C2).

### The cases that went back from Pass

128 cases of `api` passed in their last record and fail now. Each fails
again in a start of `deqp-vk` of its own (N5) except 9. All 128 are in
`measure/gz32n/back-from-pass.txt` with their first line of vmlab-hv in the
run and alone. Every one of their last records is a RADV run (GZ31's
`api.txt.gz`, GZ31b's `image_clearing.txt.gz`, GZ31e's `c6-rerun.txt.gz`
and `c2-gz31e.txt.gz`). No case of the other seven groups went back from
Pass.

| Cases | Alone | First line of vmlab-hv, alone |
|---|---|---|
| 49 | Fail | the renderer: render target N: R8_SRGB, which llvmpipe (LLVM N.N.N, N bits) does not render to () |
| 29 | Fail | the renderer: render target N: R8G8_SRGB, which llvmpipe ... does not render to () |
| 26 | Fail | the renderer: a render pass of N samples, which llvmpipe ... does not give every colour framebuffer (TYPE_1 / TYPE_4 / TYPE_8) (GZ26b2c) |
| 5 | Fail | the renderer: llvmpipe ... samples no image of R8_SRGB |
| 3 | Fail | the renderer: llvmpipe ... samples no image of R8G8_SRGB |
| 7 | Fail | (no line of vmlab-hv), "CopiesAndBlitting test" |
| 9 | Pass | (5 with the line of 2 samples above, 1 with the line of R8G8_SRGB, 3 with none) |

The 112 cases of the first five rows are the host's: vmlab-hv refuses the
render or the sampled image by name because llvmpipe has no such
attachment or image, as GZ26b2c and GZ31i describe, and RADV has them.
They are no regression of the model. The 16 others, by name:

- The 7 copies into `b10g11r11_ufloat_pack32`, no line of vmlab-hv, Fail
  alone too (B1):
  `api.copy_and_blit.copy_commands2.image_to_image.all_formats.color.2d_to_2d.r32_sfloat.b10g11r11_ufloat_pack32.general_general`,
  `api.copy_and_blit.core.image_to_image.all_formats.color.2d_to_2d.r16g16_sfloat.b10g11r11_ufloat_pack32.optimal_general`,
  `...r16g16_snorm.b10g11r11_ufloat_pack32.optimal_general`,
  `...r16g16_unorm.b10g11r11_ufloat_pack32.optimal_general`,
  `...r8g8b8a8_srgb.b10g11r11_ufloat_pack32.optimal_general`,
  `...r8g8b8a8_unorm.b10g11r11_ufloat_pack32.optimal_general` (these five
  of `core`) and
  `api.copy_and_blit.dedicated_allocation.image_to_image.all_formats.color.2d_to_2d.r32_sfloat.b10g11r11_ufloat_pack32.general_optimal`.
- The 9 that pass alone (N6):
  `api.copy_and_blit.core.depth_stencil_msaa_copy.array_to_array.s8_uint_S_2_bit`,
  `...core.depth_stencil_msaa_copy.partial.d32_sfloat_D_2_bit`,
  `...core.depth_stencil_msaa_copy.whole.d32_sfloat_optimal_general_D_2_bit`,
  `...core.depth_stencil_msaa_copy.whole.s8_uint_optimal_optimal_S_2_bit`,
  `...dedicated_allocation.depth_stencil_msaa_copy.array_to_array.s8_uint_S_2_bit`
  (each refused as a render pass of 2 samples in the run, "Result image is
  incorrect" or "Color value mismatch"),
  `api.copy_and_blit.dedicated_allocation.blit_image.simple_tests.mirror_xy.linear`
  (GD6's solid tile in the run),
  `api.image_clearing.core.clear_color_attachment.single_layer.r8g8_srgb_64x11_clamp_input`,
  `api.image_clearing.dedicated_allocation.clear_color_image.2d.optimal.multiple_layers.r16g16_sfloat_33x128`
  and `...multiple_layers.r16g16_uint_33x128` (no line, "Color value
  mismatch! Ref:(0, 0, 0, 0)").

- **N1. What ran.** The sample of GZ31 for each group of the card, with
  the same rate and start as its baseline: `api` at one case in 20 from 0
  (GZ31, 16,112 cases), `memory`, `ssbo` and `ubo` at one in 20 (GZ31f,
  314, 612 and 662), `pipeline.monolithic` at one in 200 (GZ31f, 1,491),
  `image` and `synchronization` at one in 40 (GZ31g, 3,395 and 1,621) and
  `spirv_assembly` at one in 80 (GZ31q, 771): 24,978 cases. A group was
  split into streams at a multiple of its rate (`api` at one in 80 from
  0, 20, 40 and 60, `image` at one in 80 from 0 and 40,
  `pipeline.monolithic` at one in 400 from 0 and 200), which is the same
  set of cases, in slices of 400 to 1,000, each slice in one start of
  `deqp-vk` (`GZ28_BATCH=0`, GZ31x), thirteen streams side by side.
- **N2. Where.** On helios on 2026-12-13, 13:36 to 14:17, in the work
  folder `/home/vmlab/src/stc/b2174`, on the code at `52a0474b4` (`next`
  at the start of the card; the commits after it change only this
  report and `measure/gz32n/`), on lavapipe in the throwaway archlinux
  container (`GZ28_LAVAPIPE=1`: `vulkan-swrast` and `mesa` 26.3.1-3,
  `vulkan-icd-loader` 1.4.363.0-1, LLVM 23.1.5), with no host GPU, no
  render node and no lock (MD15). The assets are a copy of
  `/home/vmlab/src/stc/gpu-assets`. Every slice exited 0; no case was
  without a result, none was run again after a start ended (`@N`) and
  no kernel line cut a line of the console (`@C`).
- **N3. The last recorded result** of a case is that of the last file
  that has it in the list `RECORDS` of `measure/gz32n/compare.py`: the
  baseline files first (GZ31, GZ31f, GZ31g, GZ31q, on RADV but GZ31q),
  then the files of each card that ran it again since, in card order, on
  RADV or on lavapipe. Runs of the code before a fix (`before`) and runs
  with a pinned budget of a render's steps are left out. Most of `api`
  was last recorded on RADV, so a comparison there is also one of the
  host (N4).
- **N4. The host differs for `api`.** Of the 16,112 cases of `api`,
  15,622 have a record, most from GZ31 on RADV. The other 490 are of
  `api.copy_and_blit.core.blit_image`: 500 cases of GZ31's sample there
  are not at a multiple of 20 of the list (a slice of GZ31 resumed after
  a timeout at another offset), so the two samples differ in 500 names
  each, and 10 of the 490 have a record of another card. Every group but
  `api` was compared to a sample of the same cases.
- **N5. The failures were run again alone.** The 226 failures of `api`
  and the 24 of `pipeline.monolithic` ran again by name, one start of
  `deqp-vk` a case (`GZ28_BATCH=1`), on the same code and container. The
  lines are in `measure/gz32n/rerun-<group>.txt.gz`. In `api` 216 failed
  again and 10 passed (the 9 above and
  `image_clearing.dedicated_allocation.clear_color_attachment.single_layer.a2r10g10b10_unorm_pack32_64x11_clamp_input_sample_count_2`,
  X6 of GZ31x); every failure of `pipeline.monolithic` failed again.
- **N6. A start of many cases is not one of one case.** Two effects of
  the batch mode, X6 and X7 of GZ31x and X3's attribution:
  - 10 cases of `api` pass alone and fail in a start of many. In 7 of
    them a render of 2 samples or of an `R8G8_SRGB` target is refused
    alone too, so the case reads memory that the refused render never
    wrote, which in a start of many holds what an earlier case left (X6
    and X7). The other 3 (`mirror_xy.linear` and the two
    `clear_color_image` cases of `r16g16`) have no line alone; why they
    fail in a start of many was not looked into.
  - Lines of vmlab-hv can land on another case of the same start. 6 of
    the 24 failures of `pipeline.monolithic` have no line in the run and
    a refusal of llvmpipe alone; of the 67 of `api` with no line in the
    run, 56 have one alone (52 a refusal of llvmpipe, 4 GZ26b2b's). 4
    passing cases of `pipeline.monolithic` carry a refusal of llvmpipe,
    a case of `r8_snorm` that of `R8G8_SRGB`. The tables below of the
    first line are taken from the runs alone (N5) where they differ.
- **N7. The lines** of each group are in `measure/gz32n/<group>.txt.gz`
  (the `@R`, `@T`, `@S` and `@H` lines, the `@H` lines at the level INFO
  that are not channel errors left out, as GZ31 did).
  `measure/gz32n/compare.py <measure dir> <depth> <lines>...` gives the
  tables, and `measure/gz32n/times.py <lines>...` the times.
- **N8. Time.** The thirteen streams took 41 minutes of wall time, most of
  it the builds of each slice and the reading of `api`'s list of 322,237
  names; the cases took 42 minutes of case time in all.

### The results per group

| Group | Cases | Pass | Fail | NotSupported | Back from Pass | Fail to Pass | Last recorded (Pass / Fail / NotSupported) |
|---|---|---|---|---|---|---|---|
| api | 16,112 | 5,109 | 226 | 10,777 | 128 | 36 | 5,103 / 132 / 10,387 of 15,622 |
| memory | 314 | 247 | 0 | 67 | 0 | 0 | 247 / 0 / 67 |
| ssbo | 612 | 609 | 0 | 3 | 0 | 0 | 609 / 0 / 3 |
| ubo | 662 | 501 | 0 | 161 | 0 | 0 | 501 / 0 / 161 |
| image | 3,395 | 1,377 | 1 | 2,017 | 0 | 0 | 1,377 / 1 / 2,017 |
| synchronization | 1,621 | 361 | 0 | 1,260 | 0 | 0 | 361 / 0 / 1,260 |
| spirv_assembly | 771 | 356 | 0 | 415 | 0 | 20 | 336 / 20 / 415 |
| pipeline.monolithic | 1,491 | 624 | 24 | 843 | 0 | 14 | 610 / 38 / 843 |
| **all** | 24,978 | 9,184 | 251 | 15,543 | 128 | 70 | 9,144 / 191 / 15,153 of 24,488 |

No case gave another result than Pass, Fail and NotSupported, and no
case changed from or to NotSupported. Against the first baseline of each
group (before every fix since): `memory` was 246 / 1 / 67, `image`
1,219 / 159 / 2,017, `synchronization` 300 / 61 / 1,260,
`spirv_assembly` 316 / 40 / 415, `pipeline.monolithic` 614 / 34 / 843
and `api` 3,397 / 1,934 / 10,781 (on RADV).

- The 20 of `spirv_assembly` that pass now are `type.vec3` and
  `type.vec4` cases of `_frag` (R1 of GZ31q) that last failed in GZ31y's
  run: GZ32l's render in parts runs them.
- The 14 of `pipeline.monolithic` are `vertex_input` cases that last
  failed in GZ31k's run.
- The 36 of `api` are 33 of `image_clearing` and 3 of `copy_and_blit`.

`api` one level deeper:

| Group | Cases | Pass | Fail | NotSupported | Back from Pass | Fail to Pass |
|---|---|---|---|---|---|---|
| api.copy_and_blit.copy_commands2 | 1,939 | 456 | 63 | 1,420 | 29 | 0 |
| api.copy_and_blit.core | 9,374 | 2,730 | 59 | 6,585 | 31 | 3 |
| api.copy_and_blit.dedicated_allocation | 1,568 | 479 | 54 | 1,035 | 31 | 0 |
| api.copy_and_blit (the other five) | 117 | 3 | 0 | 114 | 0 | 0 |
| api.image_clearing.core | 1,119 | 410 | 20 | 689 | 14 | 13 |
| api.image_clearing.dedicated_allocation | 1,119 | 395 | 29 | 695 | 23 | 20 |
| api.external | 28 | 11 | 1 | 16 | 0 | 0 |
| api (the other 18 groups) | 848 | 625 | 0 | 223 | 0 | 0 |

### The failures by first line of vmlab-hv

The 251 failures of the run, the first line taken from the runs alone
(N5) for `api` and `pipeline.monolithic`; `image` has the one failure of
the last record. The rows with llvmpipe in them are the host's.

| Group | Result alone | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| api | Fail | 83 | the renderer: render target N: E5B9G9R9_UFLOAT_PACK32, which llvmpipe ... does not render to (...) |
| api | Fail | 51 | the renderer: render target N: R8_SRGB, which llvmpipe ... does not render to () |
| api | Fail | 29 | the renderer: render target N: R8G8_SRGB, which llvmpipe ... does not render to () |
| api | Fail | 30 | the renderer: a render pass of N samples, which llvmpipe ... does not give every colour framebuffer (...) (GZ26b2c) |
| api | Fail | 5 | the renderer: llvmpipe ... samples no image of R8_SRGB |
| api | Fail | 3 | the renderer: llvmpipe ... samples no image of R8G8_SRGB |
| api | Fail | 6 | the renderer: a render of N layers with a depth or stencil buffer, which the renderer does not draw yet (GZ26b2b) |
| api | Fail | 8 | (no line of vmlab-hv): 7 copies into `b10g11r11_ufloat_pack32` and `core.image_to_image...b10g11r11_ufloat_pack32.e5b9g9r9_ufloat_pack32.optimal_general` |
| api | Fail | 1 | (no line of vmlab-hv): `external.memory.opaque_fd...send_over_socket`, "Failed to create socket pair" |
| api | Pass | 10 | (N6) |
| pipeline.monolithic | Fail | 7 | the renderer: llvmpipe ... samples no image of R8G8_SRGB |
| pipeline.monolithic | Fail | 6 | the renderer: llvmpipe ... samples no image of R8_SRGB |
| pipeline.monolithic | Fail | 5 | the renderer: a render pass of N samples, which llvmpipe ... (GZ26b2c) |
| pipeline.monolithic | Fail | 3 | the renderer: render target N: R8G8_SRGB, which llvmpipe ... does not render to () |
| pipeline.monolithic | Fail | 1 | the renderer: render target N: R8_SRGB, which llvmpipe ... does not render to () |
| pipeline.monolithic | Fail | 1 | the renderer: draw N: the fragment shader at X: the loaded image of slot N: a loaded image: compressed |
| pipeline.monolithic | Fail | 1 | the renderer: sample locations X at N sample(s), set by the program: the renderer draws only the standard locations, with no VK_EXT_sample_locations on the host (GH16, GX18) |
| image | Fail | 1 | (no line of vmlab-hv): `queue_transfer.2d.16x15x16.e5b9g9r9_ufloat_pack32`, R3 of GZ31r |

Each line is shown without the prefix `apple/agx@N:` and, where it has
one, `a channel error on pipe N (slot N, value X):`, which the tables of
`compare.py` keep apart.

### The causes for the leader to card

- **B1. Copies into `b10g11r11_ufloat_pack32` on lavapipe, no line**: 7
  cases of `api.copy_and_blit.*.image_to_image` that passed on RADV in
  GZ31e and fail on lavapipe alone ("CopiesAndBlitting test"), the only
  cases back from Pass with no named cause. Like the `e5b9g9r9` copies of
  R3 of GZ31r the format is a small float that Mesa copies through
  floats; that the host's conversion of the copy's random bytes differs
  between llvmpipe and RADV is a first guess. A run of the 7 on RADV, and
  one with `GZ28_PRINT=1` for the differing texels, decides between the
  host and the model.
- **B2. A compressed texture in a fragment shader's read-write load**
  ("a loaded image: compressed", `WrittenImage::from_texture` in
  `image.rs`): 1 case,
  `pipeline.monolithic.multisample.misc.multi_subpass.r8g8b8a8_unorm_r16g16b16a16_sfloat_r32g32b32a32_uint_d16_unorm.random_52`.
  It failed in GZ31k on an earlier refusal (`smpi` of a multisampled
  dimension), so the fixes since moved it to this one; the model refuses
  a texture with an acceleration buffer as a storage image of the host.
- **B3. A layered render with a depth or stencil buffer** (GZ26b2b): 6
  cases of `api.image_clearing` (`partial_clear_depth_stencil_attachment`
  and `clear_depth_stencil_attachment` of `multiple_layers` and
  `cube_layers`), the model's; each failed in its last record too
  (GZ31e on RADV, GZ31x).
- **B4. The batch mode's attribution of lines and order** (N6): 10 cases
  of `api` that pass alone, and lines on the wrong case in a start of
  many. It is of the runner (`s1_apple.rs`), not of the model; a rerun
  alone of the failures, as N5, gives the true first line.
- **B5. The host's formats and samples on lavapipe**: `R8_SRGB`,
  `R8G8_SRGB` and `E5B9G9R9_UFLOAT_PACK32` attachments, `R8_SRGB` and
  `R8G8_SRGB` sampled images and render passes of 2 samples: 201 of
  `api`, 22 of `pipeline.monolithic`. vmlab-hv refuses them by name, as
  it should on this host; they run on RADV.
- **B6. Known and left**: the `e5b9g9r9` copy of `image.queue_transfer`
  and `b10g11r11` to `e5b9g9r9` of `api` (R3 of GZ31r, Mesa's own
  expected failures), sample locations of the program (GH16, GX18) and
  the socket pair of `external.memory.opaque_fd` in the guest, each as
  in its last record.
- **B7. Not run on this card**: RADV. The 112 cases back from Pass by
  the host's refusals (B5) and B1 need a RADV run to say that the model
  still passes them there; this card may not use the host GPU.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 1000 80
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_NAMES=<absolute path of measure/gz32n/names-fail-api.txt> hv/docs/plans/phase-asahi/measure/gz28/run.sh api
python3 hv/docs/plans/phase-asahi/measure/gz32n/compare.py hv/docs/plans/phase-asahi/measure 2 hv/docs/plans/phase-asahi/measure/gz32n/api.txt.gz
```

Each next slice of a stream starts at `<from>` plus `<every>` times the
cases of the slice before. On helios `b2174/b2174-run.sh <every> <start>
<slice> <list>` runs the slices of one stream and resumes from
`b2174/next-<list>-<start>`, `b2174/b2174-go.sh` starts one detached,
`b2174/b2174-names.sh <list> <names> <label>` runs the second command and
`b2174/b2174-pack.sh <list> [<files>]` makes the `.txt.gz` of N7.


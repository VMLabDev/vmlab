## GZ32o: the rerun of the GZ31 sample on `next`, part 2, on lavapipe (card #2175)

Codes `T1` to `T8` and `Q1` to `Q5` belong to this section. No model code
changed. No Apple file is in the repo or in CI (C2).

**Went back from Pass: no case, once lavapipe's sample counts are taken
out.** 18 cases of the sample fail now whose last recorded result was
Pass. All 18 are cases of 2 samples, and their first line is llvmpipe's
limit, not a change of the model (T5, T6):

- Last recorded Pass on lavapipe, and Pass again in a start of their own
  (T6), so not a regression: the batch reads memory that a refused render
  did not write (GZ31x's X6 and X7):
  - `rasterization.interpolation_multisample_2_bit.non_strict_lines`
    (GZ31k): "the renderer: a render pass of N samples, which llvmpipe
    ... does not give every colour framebuffer (GZ26b2c)".
  - `renderpasses.renderpass1.suballocation.multisample_resolve.r16_uint.max_attachments_8_samples_2`
    (GZ31u): the same line as a channel error.
  - `renderpasses.dynamic_rendering.primary_cmd_buff.suballocation.multisample_resolve.r16_unorm.max_attachments_4_samples_2`
    (GZ31u): the same line as a channel error.
- Last recorded Pass on RADV (GZ31h), and Fail on lavapipe in a start of
  their own too, each with the line of GZ26b2c (as a channel error but one):
  - `renderpasses.renderpass2.depth_stencil_resolve.`, all
    `samples_2.d32_sfloat_s8_uint`: `image_2d_17_1` with
    `depth_average_stencil_min_testing_stencil`,
    `depth_min_stencil_zero_testing_stencil` and (`_separate_layouts`)
    `depth_average_stencil_max_testing_stencil`; `image_2d_32_32`
    (`_separate_layouts`) with
    `compatibility_depth_average_stencil_zero_testing_stencil` and
    `depth_max_stencil_zero_testing_stencil`; `image_2d_49_13` with
    `depth_min_stencil_max_testing_stencil` and (`_separate_layouts`)
    `depth_max_stencil_zero_testing_stencil`; `image_2d_5_1` with
    `depth_min_stencil_max_testing_stencil`; `image_2d_8_32` with
    `depth_min_stencil_max_testing_stencil` and (`_separate_layouts`)
    `depth_max_stencil_zero_testing_stencil`. In the batch four of them
    had no line (T5).
  - `renderpasses.dynamic_rendering.graphics_pipeline_library.suballocation.multisample.b8g8r8a8_srgb.samples_2`
    and `.r8g8_unorm.samples_2` ("Compare failed for sample 0").
  - `renderpasses.dynamic_rendering.partial_secondary_cmd_buff.depth_stencil_resolve.samples_2.d32_sfloat_s8_uint.depth_max_stencil_min_testing_stencil`,
    and of `primary_cmd_buff.depth_stencil_resolve.samples_2.d32_sfloat_s8_uint`
    `depth_min_stencil_max_testing_depth` and (`_separate_layouts`)
    `depth_min_stencil_min_testing_depth`.

- **T1. What ran.** The sample of GZ31f (`rasterization`,
  `fragment_operations` and `clipping`, one case in 20) and of GZ31h
  (`binding_model`, `renderpasses`, `renderpasses.dynamic_rendering` and
  `robustness`, one case in 40): the same cases, 8,840, each group's set
  of case names equal to its baseline's. Each was run by
  `measure/gz28/run.sh <list> <from> 300 <every>` with
  `GZ28_LAVAPIPE=1 GZ28_BATCH=0` (one start of `deqp-vk` a slice of 300,
  GZ31x), slice after slice. `binding_model` ran as two streams of one in
  80, from 0 and from 40, which together are its one in 40.
- **T2. Where.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2175`, on the code at `52a0474b4` (`next` at the
  start of the card), on lavapipe in the throwaway archlinux container
  (MD15: `vulkan-swrast` and `mesa` 1:26.3.1-3, `vulkan-icd-loader`
  1.4.363.0-1), no host GPU and no lock. The assets are a copy of
  `/home/vmlab/src/stc/gpu-assets`; `run.sh assets` checked them (it
  built the Mesa userland and the Asahi kernel image again into
  `b2175/assets`).
- **T3. The baseline is RADV, the rerun lavapipe.** GZ31f and GZ31h ran on
  RADV. The last recorded result of a case is that of the baseline, or of
  the last card that reran it (GZ31k, GZ31t, GZ31u, GZ31v, GZ31z, GZ32a to
  GZ32c, GZ32e, GZ32g to GZ32i; their `before` runs and GZ31k's runs at
  `next` left out). Every NotSupported of the baseline is NotSupported
  again and no other case is (the guest's driver decides it, not the
  host).
- **T4. The lines** of each group are in
  `measure/gz32o/gz32o-<group>.txt.gz` (the `@R`, `@T`, `@S`, `@K` and
  `@H` lines, the `@H` lines at the level INFO that are not channel
  errors left out). `measure/gz32o/changes-<group>.txt` lists each case
  whose result word differs from its last recorded one: the two words,
  the file of the last record, the result and the first line now.
- **T5. A line can miss its case in a batch.** Four of the 2-sample
  `depth_stencil_resolve` cases of `renderpasses` gave Fail with no line
  in the batch (`@T` 0.0 s) and the line of GZ26b2c in a start of their
  own. In a start of many cases the lines of vmlab-hv go with the case
  whose `Test case` line came last (GZ31x's X3).
- **T6. The 18 cases back from Pass, again one start a case**
  (`GZ28_BATCH=1`, `GZ28_NAMES=measure/gz32o/cases-rerun-<group>.txt`):
  the three last recorded on lavapipe pass, the 15 last recorded on RADV
  fail with the line of GZ26b2c. The lines are in
  `measure/gz32o/gz32o-rerun-one-a-start.txt.gz`.
- **T7. Every case gave a result.** No case gave NoResult, no line of the
  console was cut (no `@C`), and no start was ended by a case (no `@N`).
- **T8. One slice exited 101 with all its results.** `binding_model` from
  24,000 (one in 80) recorded its 300 cases, then the runner failed on
  the guest kernel's call traces (`serial.rs:34`): an RCU stall with an
  NMI backtrace (Q5). The stream was resumed from the next slice.

### The results per group

| Group | Cases | Pass | Fail | NotSupported | Baseline Pass / Fail | Back from Pass | Fail to Pass | Fail as last recorded |
|---|---|---|---|---|---|---|---|---|
| rasterization | 754 | 157 | 1 | 596 | 155 / 3 | 1 | 0 | 0 |
| fragment_operations | 8 | 5 | 0 | 3 | 5 / 0 | 0 | 0 | 0 |
| clipping | 16 | 16 | 0 | 0 | 2 / 14 | 0 | 0 | 0 |
| binding_model | 3,662 | 2,130 | 70 | 1,462 | 1,918 / 282 | 0 | 126 | 70 |
| renderpasses | 1,300 | 673 | 38 | 589 | 684 / 27 | 11 | 0 | 27 |
| renderpasses.dynamic_rendering | 686 | 327 | 59 | 300 | 372 / 14 | 6 | 0 | 53 |
| robustness | 2,414 | 198 | 0 | 2,216 | 160 / 38 | 0 | 1 | 0 |

"Baseline" is GZ31f or GZ31h on RADV. The last three columns compare with
the last recorded result (T3): "Fail to Pass" are cases no card had rerun
since the baseline that pass now, "Fail as last recorded" are failures
that were failures at their last record too.

Against the baseline alone: `clipping`'s 14 failures pass (GZ31k),
`rasterization`'s 3 pass (GZ31k), `robustness`'s 38 pass (S5, S7 and S8 of GZ31h:
GZ31v and GZ32c), `binding_model`'s 212 of 282 pass (S1, S2 and S6 of
GZ31h: GZ31s, GZ31t, GZ31v and the cards of computed tables after them), and in `renderpasses` and
`renderpasses.dynamic_rendering` the 22 of the background program (S3,
GZ31u) and the 4-sample multisample resolves (S4) pass. What fails there
now is of 2 samples (Q1).

| Group | Starts | Case time (`@T`) | Mean `@T` | Wall time | Slowest case |
|---|---|---|---|---|---|
| rasterization | 3 | 32 s | 0.04 s | 361 s | 4.9 s |
| fragment_operations | 1 | 5 s | 0.60 s | 112 s | 3.5 s |
| clipping | 1 | 18 s | 1.11 s | 178 s | 7.0 s |
| binding_model | 14 | 993 s | 0.27 s | 2,713 s | 31.7 s |
| renderpasses | 5 | 229 s | 0.18 s | 754 s | 5.4 s |
| renderpasses.dynamic_rendering | 3 | 125 s | 0.18 s | 380 s | 5.9 s |
| robustness | 9 | 121 s | 0.05 s | 870 s | 4.9 s |

The wall time is the sum of the slices' `run.sh` (each builds, boots and
reads the case list). Eight streams ran at once, and their first slices
shared one build. All seven groups took about 50 minutes of wall time, against
the hours of GZ31f and GZ31h. The slowest case is
`binding_model.descriptorset_random.sets8.unifindexed.noubo.nosbo.nosampledimg.storageimghigh.iublimithigh.uab.frag.noia.0`.

### The failures by first line of vmlab-hv

`binding_model` (all `descriptorset_random` but two):

| Cases | First line of vmlab-hv in the case | Groups |
|---|---|---|
| 53 | the descriptor of a texture at a computed offset at X: no entry at level N (draw 49, kernel 4) | `sets4` 31, `sets8` 22 |
| 6 | the PBE descriptor at a computed offset at X: no entry at level N (draw 3, kernel 3) | `sets4` |
| 3 | computed texture N: a Texture whose Channels is X, which has no name in Channels (draw 2, kernel 1) | `sets4` |
| 2 | draw N: the vertex shader at X, computed texture N: a key of tag X, which no sample of the program has | `shader_access.primary_cmd_buf` 1, `secondary_cmd_buf` 1 |
| 2 | draw N: the fragment shader at X: the PBE descriptor at a computed offset at X: a written image: a linear image with mipmaps | `sets4` |
| 2 | GX16: draw N took N sample(s) of textures at computed offsets its probe did not see (rung N of GD18): they gave zero | `sets4` |
| 1 | smpi: a sample at a computed offset at byte N of its part, past the N a key's tag holds | `sets8` |
| 1 | the kernel of the launch at X, computed texture N: a Texture with bits X of byte N set, which no field has | `sets4` |

Each of the 70 failed in GZ31h too. 39 of them had S1's line there, 23
S2's, 2 the state slot of S6, and the other 6 already the line of now or
of GX16.

`renderpasses`, `renderpasses.dynamic_rendering` and `rasterization`:

| Cases | First line of vmlab-hv in the case |
|---|---|
| 91 | a render pass of N samples, which llvmpipe (LLVM N.N.N, N bits) does not give every colour framebuffer (GZ26b2c), 86 of them as a channel error (`renderpasses` 33, `dynamic_rendering` 57, `rasterization` 1) |
| 4 | (no line of vmlab-hv) in the batch, the line above in a start of their own (T5) |
| 2 | a texture of `R16G16B16A16_SINT` or `_SNORM` of N samples, which llvmpipe has no host image of (GZ26b2d) |
| 1 | a render of N layers with a depth or stencil buffer, which the renderer does not draw yet (GZ26b2b), as in GZ31h |

`fragment_operations`, `clipping` and `robustness` failed no case.

### The causes for the leader to card

- **Q1. llvmpipe has no colour framebuffer and no image of 2 samples**
  (GZ26b2c, GZ26b2d; `vulkan.rs`): 97 cases, every failure of
  `renderpasses` (38), of `renderpasses.dynamic_rendering` but one (58) and
  of `rasterization` (1), the 4 with no line of T5 among them. A limit of the
  host, not of the model: these cases can be judged only on a GPU with
  2-sample images (RADV). It covers the 15 cases back from Pass on RADV.
- **Q2. A computed descriptor at an address that is not mapped** ("the
  descriptor of a texture at a computed offset at X: no entry at level
  N", and the PBE descriptor's): 59 of `binding_model`, all
  `descriptorset_random` (`sets4` 37, `sets8` 22), in fragment shaders and
  kernels. First look: `draw::read_table` (`draw.rs`) reads the descriptor
  at each key the probe found, and one key whose address has no entry
  (all at `0x30ffe…` to `0x30fff…`, level 1) refuses the whole draw. The
  key's address (`translate::key_address`) is outside every mapping: a
  key the probe computed from an index past the array the set binds, or
  a wrong address from the key. Before, these cases stopped earlier, at
  S1 and S2, which are fixed.
- **Q3. The smaller lines of computed textures**: 11 of `binding_model`
  (the rows of 3, 2, 2, 2, 1 and 1 above): a texture word with an unnamed
  Channels value or with bits no field has (`cmdbuf.rs`), a key whose tag
  no sample of the vertex program has (`draw.rs`), a written image that is
  linear with mipmaps (`image.rs`), GX16's unseen samples (`vulkan.rs`) and
  a computed sample past its key's tag (`translate/sample.rs`). Most
  likely garbage descriptors of the same wrong keys as Q2; the two of
  `shader_access` are vertex shaders and not of `descriptorset_random`.
- **Q4. A layered render with a depth or stencil buffer** (GZ26b2b): 1 of
  `renderpasses.dynamic_rendering`, the same case as in GZ31h.
- **Q5. A long render on lavapipe stops a vCPU.** The renderer runs on the
  thread of the vCPU that rang the doorbell (the lines name `vcpu-N`), so
  a render of tens of seconds (`binding_model`'s slowest cases, 17 to 32
  s) holds that vCPU. The guest's kernel logged 63 GPU timeouts (56 in
  `binding_model`) and once an RCU stall with an NMI backtrace ("these
  CPUS still haven't responded to the NMI: 4"), which the runner fails on
  (T8). Each case still gave its result, but the stall alone fails the
  run. Not seen on RADV in GZ31h, where no case took more than 5.9 s.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets`:

```
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh rasterization 0 300 20
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 300 80
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 40 300 80
GZ28_LAVAPIPE=1 GZ28_BATCH=0 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh robustness 0 300 40
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32o/cases-rerun-renderpasses.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh renderpasses 0 '' 1
python3 hv/docs/plans/phase-asahi/measure/gz28/table.py hv/docs/plans/phase-asahi/measure/gz32o/gz32o-binding_model.txt.gz 3
```

Each next slice starts at `<from>` plus `<every>` times the cases of the
slice before. On helios `b2175-go.sh <every> <from> 300 <list> <cases of
the list>` runs a stream of slices detached, `b2175-pack.sh <list>` makes
the file of T4, and `b2175-compare.py <measure dir> <file> <prefix>`
compares it with the last recorded results.


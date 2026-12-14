## GZ34b: the GZ33d and GZ33o samples on RADV, on `next` (card #2270)

Codes `E1` to `E8` and `Q1` to `Q3` are new and belong to this section.
No model code changed. No Apple file is in the repo or in CI (C2).

**Result.** The GZ33d sample of 23 groups (5,214 cases, all but
`subgroups` and `reconvergence`, which GZ33k ran on RADV) and the whole
GZ33o sample (40,033 cases of 34 groups) ran on RADV, and every case gave
a result. 71 cases pass on lavapipe and do not pass on RADV in a start
of many. 14 of them are the `multiview` cases of `15_15_15_15` that fail
in a start of many on lavapipe too and pass alone on both. The other 57
also fail alone. 48 failed with T5 of GZ33t (a line wider than RADV's 8
pixels, refused by name) on the code the samples ran on. GZ34a (#1928)
replaced T5 while the samples ran, so these cases ran again alone on
`next` after it (E7). There, 47 fail with GZ34a's A4 refusal (a wide
line that is not a Bresenham line), and 1 passes. The other 9 have no line of vmlab-hv and are new causes that
only the GPU shows: Q1, a message passed through a storage image in a
kernel (6 cases), Q2, a `D32_SFLOAT_S8_UINT` depth that a draw writes
or clamps (2), and Q3, one advanced blend of 8 attachments (1). Every
other RADV failure fails on lavapipe too, with a cause already named.
They fail the same way on `next` after GZ34a to GZ34d (E7).
GZ33o's N1, N2 and N3 pass on RADV, so they are limits of lavapipe. The
five 2-sample `early_fragment` cases that GZ34c could not judge on
lavapipe pass on RADV on `next` (E8).
The longest call of the GZ32x line was 17.8 s, past GQ19 O2's 15 s, in
a `binding_model` kernel that is as slow on lavapipe (E6).

### How it ran

- **E1. Where.** On helios on 2026-12-14 (host time, UTC+10), 11:44 to
  14:50, in the work folder `/home/vmlab/src/stc/b2270`, on the code at
  `b242f3be0` (`next` at `856496820` and the helpers of this card), on
  RADV `renderD129` (`RADV RAPHAEL_MENDOCINO`) with the RADV ICD alone
  (`vulkan-radeon` and `mesa` 26.2.6-1, `vulkan-icd-loader`
  1.4.363.0-1.1), under `win3d-gpu-AMD1.lock` with `timeout 1800` for
  each run (`measure/gz28/run.sh`). 79 runs, each one hold of the lock.
  The longest run took 564 s of wall time, all 79 together 184 minutes,
  so no run waited long for the lock. No device was lost, and no log
  names a lost device or an Xid. The assets are a copy of
  `/home/vmlab/src/stc/gpu-assets`, and the image of `deqp-vk` was built
  again in the copy with GZ33d's case lists
  (`hv/scripts/asahi-deqp-vk.sh`), because `gpu-assets` does not have
  them yet. The CTS build in the copy was reused. `next` moved while
  the samples ran: #1925, #1926, #1928 (GZ34a), #1931 (GZ34c) and #1933
  merged between 11:44 and 14:50 and change the agx crates (`draw.rs`,
  `frag.rs`, `compute.rs`, the new `translate/lines.rs`). The workspace
  of this card did not see them until after the samples, so all 79 runs
  are of `856496820`, and E7 runs the RADV-only failures again on
  `next` after them.
- **E2. The samples.** The same cases as GZ33d and GZ33o, from the same
  case lists: GZ33d's groups one in `ceil(N / 300)` from case 0, GZ33o's
  groups from half a step later (the `From` of GZ33o's tables, and 110
  with a step of 200 for `pipeline.monolithic`). The queue is
  `measure/gz34b/queue.txt`, made by `measure/gz34b/slices.sh`: one
  start of `deqp-vk` a slice (`GZ28_BATCH=0`, #2131), a slice of at most
  400 cases of the sample for the GZ33d groups and 100 to 4,000 for the
  GZ31 groups. `measure/gz34b/queue.sh` ran the lines one after the
  other, never side by side, and `measure/gz34b/run.sh` each line.
- **E3. Left out.** The GZ33d sample of `subgroups` and `reconvergence`
  (598 cases): GZ33k ran it on RADV with the same results as lavapipe,
  case for case. GZ33o's `subgroups` and `reconvergence` ran.
- **E4. The failures alone.** Every failure but the 48 InternalError
  of `wsi.headless.maintenance1` and `info.device_extensions` (K9 of
  GZ33n) ran again one start of `deqp-vk` a case (`GZ28_BATCH=1`),
  165 cases (`measure/gz34b/names-fail.txt`). A case's result and first
  line below are those of its run alone.
- **E5. The records.** A case's lavapipe record is its result in GZ33d or
  GZ33o, the run alone over the run in a start of many. Its RADV record
  is GZ33n's list, GZ33k and GZ33n. None of the cases has a RADV record
  but `info.device_extensions`. The first line of vmlab-hv leaves out
  the WARN of a long call (`one call on the thread ...`), as D5 of GZ33d.
  `python3 measure/gz34b/compare.py measure 1 <sample files> -- <rerun
  files>` makes the tables.
- **E6. The longest calls of the GZ32x line.** 193 calls took more than
  1 s, in 184 cases (the runs alone counted too). Two took more than 7.3 s, both in one case of
  `binding_model`, a kernel past the 10 s deadline of a job (GD32): 14.4
  s in the start of many and 17.8 s alone. On lavapipe the same case took
  14.2 s and 18.8 s (GZ33o), so its time is not the host GPU's. The
  17.8 s call is past the 15 s of GQ19's O2, the signal for GZ32y.

  | Call | Jobs | Thread | Case | Result |
  |---|---|---|---|---|
  | 17.777 s | 1 | vcpu-6 | `binding_model.descriptorset_random.sets4.unifindexed.ubolimitlow.sbolimitlow.sampledimghigh.lowimgsingletex.noiub.uab.comp.noia.0` (alone) | Fail |
  | 14.427 s | 1 | vcpu-6 | the same case, in a start of many | Fail |
  | 7.205 s | 1 | vcpu-5 | `reconvergence.subgroup_uniform_control_flow_ballot.compute.nesting2.4.46` | Pass |
  | 5.093 s | 1 | vcpu-4 | `ssbo.layout.random.8bit.nested_structs_arrays_instance_arrays.9` | Pass |
  | 5.071 s | 1 | vcpu-7 | `descriptor_indexing.sampled_image_with_lod` | Pass |
  | 5.048 s | 1 | vcpu-5 | `reconvergence.subgroup_uniform_control_flow_elect.compute.nesting4.3.3` | Pass |
  | 4.920 s | 1 | vcpu-5 | `reconvergence.subgroup_uniform_control_flow_elect.compute.nesting2.4.24` | Pass |
  | 4.877 s | 1 | vcpu-5 | `descriptor_indexing.sampled_image_after_bind_with_lod_lifetime` | Pass |
  | 4.876 s | 1 | vcpu-5 | `descriptor_indexing.sampled_image_in_loop_with_lod` | Pass |
  | 4.876 s | 1 | vcpu-5 | `descriptor_indexing.combined_image_sampler_after_bind_with_lod_lifetime` | Pass |

  The guest logged no RCU stall in `reconvergence` or `subgroups`, as in
  GZ33k (C3 of GZ33d is a lavapipe case).

- **E7. The RADV-only failures again, on `next`.** After a merge of
  `origin/next` at `4e3ded064` (#1936, with GZ34a, GZ34c and GZ34d), at
  `bdfedf62e`, the 57 cases that pass on lavapipe and fail alone on RADV
  (48 of T5, 9 of Q1 to Q3, `measure/gz34b/names-next.txt`) ran again
  one start of `deqp-vk` a case on RADV, 15:15 to 15:26, 7 runs
  (`n-*` in `runs.txt`, lines in `measure/gz34b/rerun-next.txt.gz`). No
  lost device, no Xid.
  - 47 of the 48 fail with GZ34a's A4 refusal by name: `the renderer: a
    draw of lines W pixels wide, past the 8 of AMD Ryzen 9 9950X 16-Core
    Processor (RADV RAPHAEL_MENDOCINO)'s lineWidthRange, which are not
    Bresenham lines, the only lines drawn in parts (GZ34a)`, W from 9 to
    16, 41 of them as a channel error. They are the 46 of
    `dynamic_state` and
    `rasterization.primitives.no_stipple.non_strict_line_strip_with_adjacency_wide`.
  - `rasterization.primitives.no_stipple.bresenham_line_strip_with_adjacency_wide_factor_large`
    passes: a Bresenham line, drawn in parts (A1 of GZ34a).
  - The 9 cases of Q1, Q2 and Q3 fail as before, with the same messages
    of `deqp-vk` and no line of vmlab-hv.
- **E8. The 2-sample `early_fragment` cases of GZ34c, on `next`.** The
  board lead asked for them on `renderD129`. They ran in E7's runs, the
  9 cases of `fragment_operations.early_fragment` with `samples_2` in the
  case list, one start a case. The five that GZ34c names pass:
  `samplemask_early_fragment_tests_depth_samples_2`,
  `samplemask_no_early_fragment_tests_depth_samples_2`,
  `sample_count_early_fragment_tests_depth_samples_2`,
  `sample_count_early_fragment_tests_depth_samples_2_maintenance5` and
  `sample_count_early_fragment_tests_depth_alpha_to_coverage_samples_2_maintenance5`.
  The other 4 (`*early_and_late_fragment_tests*`) are NotSupported
  (`VK_AMD_shader_early_and_late_fragment_tests is not supported`), a
  fact of the guest driver.

### The sample of GZ33d

The case time is the sum of `@T` and `@S` (host time, the build and the
boot not counted). The results are those of the start of many.

| Group | Cases | Pass | Fail | NotSupported | Other | Case time | lavapipe: Pass there, not here | lavapipe: Pass here, not there | No lavapipe record |
|---|---|---|---|---|---|---|---|---|---|
| compute | 300 | 56 | 0 | 244 | 0 | 0.2 min | 0 | 0 | 0 |
| depth | 8 | 0 | 0 | 8 | 0 | 0.0 min | 0 | 0 | 0 |
| descriptor_indexing | 110 | 110 | 0 | 0 | 0 | 3.0 min | 0 | 0 | 0 |
| device_group | 12 | 6 | 0 | 6 | 0 | 0.1 min | 0 | 0 | 0 |
| draw | 299 | 202 | 0 | 97 | 0 | 3.4 min | 0 | 1 | 0 |
| drm_format_modifiers | 289 | 147 | 0 | 142 | 0 | 0.1 min | 0 | 0 | 0 |
| dynamic_state | 224 | 122 | 17 | 85 | 0 | 0.2 min | 17 | 0 | 0 |
| geometry | 199 | 179 | 0 | 20 | 0 | 0.7 min | 0 | 0 | 0 |
| glsl | 300 | 257 | 0 | 43 | 0 | 1.3 min | 0 | 2 | 0 |
| graphicsfuzz | 253 | 253 | 0 | 0 | 0 | 0.7 min | 0 | 0 | 0 |
| imageless_framebuffer | 6 | 4 | 0 | 2 | 0 | 0.1 min | 0 | 0 | 0 |
| info | 19 | 16 | 1 | 2 | 0 | 0.0 min | 0 | 0 | 0 |
| memory_model | 299 | 34 | 4 | 261 | 0 | 0.5 min | 4 | 6 | 0 |
| multiview | 224 | 175 | 5 | 44 | 0 | 0.4 min | 5 | 0 | 0 |
| query_pool | 300 | 298 | 0 | 2 | 0 | 0.8 min | 0 | 1 | 0 |
| shader_object | 300 | 58 | 0 | 242 | 0 | 0.3 min | 0 | 0 | 0 |
| sparse_resources | 298 | 131 | 0 | 167 | 0 | 1.0 min | 0 | 47 | 0 |
| synchronization2 | 300 | 66 | 0 | 234 | 0 | 0.5 min | 0 | 0 | 0 |
| tessellation | 276 | 97 | 0 | 179 | 0 | 1.7 min | 0 | 0 | 0 |
| texture | 299 | 107 | 0 | 192 | 0 | 1.7 min | 0 | 0 | 0 |
| transform_feedback | 300 | 31 | 0 | 269 | 0 | 0.2 min | 0 | 3 | 0 |
| wsi | 299 | 0 | 0 | 275 | 24 | 0.1 min | 0 | 0 | 0 |
| ycbcr | 300 | 242 | 0 | 58 | 0 | 0.2 min | 0 | 1 | 0 |
| **all** | 5,214 | 2,591 | 27 | 2,572 | 24 | 17.2 min | 26 | 61 | 0 |

The 61 that pass here and failed on lavapipe are the fixes since GZ33d
(C1 and C2 in `sparse_resources`, C4, C6, C7, C9 and C10) and C5, a
limit of lavapipe.

### The sample of GZ33o

| Group | Cases | Pass | Fail | NotSupported | Other | Case time | lavapipe: Pass there, not here | lavapipe: Pass here, not there | No lavapipe record |
|---|---|---|---|---|---|---|---|---|---|
| api | 16,112 | 5,480 | 3 | 10,629 | 0 | 11.1 min | 0 | 216 | 0 |
| binding_model | 3,662 | 2,091 | 86 | 1,485 | 0 | 6.9 min | 0 | 2 | 0 |
| clipping | 15 | 15 | 0 | 0 | 0 | 0.1 min | 0 | 0 | 0 |
| compute | 300 | 50 | 0 | 250 | 0 | 0.1 min | 0 | 0 | 0 |
| draw | 298 | 211 | 1 | 86 | 0 | 3.3 min | 1 | 0 | 0 |
| drm_format_modifiers | 288 | 142 | 0 | 146 | 0 | 0.1 min | 0 | 0 | 0 |
| dynamic_state | 224 | 118 | 29 | 77 | 0 | 0.4 min | 29 | 0 | 0 |
| fragment_operations | 8 | 6 | 0 | 2 | 0 | 0.1 min | 0 | 1 | 0 |
| glsl | 299 | 260 | 1 | 38 | 0 | 1.2 min | 1 | 1 | 0 |
| graphicsfuzz | 252 | 252 | 0 | 0 | 0 | 0.8 min | 0 | 0 | 0 |
| image | 3,395 | 1,299 | 0 | 2,096 | 0 | 1.5 min | 0 | 0 | 0 |
| memory | 313 | 247 | 0 | 66 | 0 | 0.6 min | 0 | 0 | 0 |
| memory_model | 298 | 32 | 2 | 264 | 0 | 0.4 min | 2 | 0 | 0 |
| multiview | 223 | 176 | 9 | 38 | 0 | 0.4 min | 9 | 0 | 0 |
| pipeline.monolithic | 1,490 | 787 | 3 | 700 | 0 | 1.5 min | 1 | 16 | 0 |
| query_pool | 299 | 297 | 0 | 2 | 0 | 0.8 min | 0 | 0 | 0 |
| rasterization | 754 | 154 | 2 | 598 | 0 | 0.4 min | 2 | 1 | 0 |
| reconvergence | 298 | 298 | 0 | 0 | 0 | 2.6 min | 0 | 0 | 0 |
| renderpasses.dynamic_rendering | 686 | 398 | 0 | 288 | 0 | 1.8 min | 0 | 48 | 0 |
| renderpasses | 1,300 | 694 | 0 | 606 | 0 | 1.5 min | 0 | 40 | 0 |
| robustness | 2,413 | 203 | 0 | 2,210 | 0 | 0.8 min | 0 | 0 | 0 |
| shader_object | 300 | 61 | 0 | 239 | 0 | 0.3 min | 0 | 0 | 0 |
| sparse_resources | 298 | 135 | 0 | 163 | 0 | 0.9 min | 0 | 0 | 0 |
| spirv_assembly | 1,541 | 695 | 0 | 846 | 0 | 1.2 min | 0 | 0 | 0 |
| ssbo | 611 | 608 | 0 | 3 | 0 | 2.4 min | 0 | 0 | 0 |
| subgroups | 300 | 91 | 3 | 206 | 0 | 1.0 min | 0 | 0 | 0 |
| synchronization | 1,621 | 360 | 0 | 1,261 | 0 | 1.2 min | 0 | 0 | 0 |
| synchronization2 | 299 | 58 | 0 | 241 | 0 | 0.4 min | 0 | 0 | 0 |
| tessellation | 276 | 98 | 0 | 178 | 0 | 1.0 min | 0 | 0 | 0 |
| texture | 299 | 125 | 0 | 174 | 0 | 0.6 min | 0 | 2 | 0 |
| transform_feedback | 300 | 37 | 0 | 263 | 0 | 0.1 min | 0 | 0 | 0 |
| ubo | 662 | 403 | 0 | 259 | 0 | 0.8 min | 0 | 0 | 0 |
| wsi | 299 | 0 | 0 | 275 | 24 | 0.1 min | 0 | 0 | 0 |
| ycbcr | 300 | 178 | 0 | 122 | 0 | 0.2 min | 0 | 0 | 0 |
| **all** | 40,033 | 16,059 | 139 | 23,811 | 24 | 46.5 min | 45 | 327 | 0 |

The 327 that pass here and failed on lavapipe are the 322 host limits of
lavapipe that GZ33o counts (GZ26b2c, B5 of GZ32n), N1, N2 and N3 of
GZ33o, and 2 `binding_model` kernels. `image.astc_sample.sample_alias`
(N4 of GZ33o) is NotSupported now (`not in the deqp-vk binary`).

### Pass on lavapipe, not on RADV

On the code of the samples (`856496820`): the 48 cases of T5 of GZ33t, all of them failing alone with the line
`the renderer: a draw of lines W pixels wide, past the 8 of AMD Ryzen 9
9950X 16-Core Processor (RADV RAPHAEL_MENDOCINO)'s lineWidthRange, which
would draw them 8 pixels wide (GZ33t)` (W from 9 to 16), most of them as
a channel error: 46 of `dynamic_state` (17 of the GZ33d sample and 29 of
GZ33o, the `line_width`, `rs_state.line_width` and `image` tests of each
way to build a pipeline) and 2 of `rasterization.primitives.no_stipple`
(GZ33o). On `next` after GZ34a, 47 of them fail with GZ34a's A4
refusal and `bresenham_line_strip_with_adjacency_wide_factor_large`
passes (E7):

  `dynamic_state.fast_linked_library.image.copy`,
  `dynamic_state.fast_linked_library.line_width.dyna_static.strip14_strip13`,
  `dynamic_state.monolithic.image.blit`,
  `dynamic_state.monolithic.image.resolve`,
  `dynamic_state.monolithic.line_width.dyna_static.list10_strip9`,
  `dynamic_state.monolithic.line_width.static_dyna.strip11_list12`,
  `dynamic_state.monolithic.rs_state.line_width`,
  `dynamic_state.pipeline_library.image.copy`,
  `dynamic_state.pipeline_library.line_width.dyna_static.strip14_strip13`,
  `dynamic_state.shader_object_linked_binary.image.copy`,
  `dynamic_state.shader_object_linked_binary.line_width.dyna_static.strip14_strip13`,
  `dynamic_state.shader_object_linked_spirv.image.copy`,
  `dynamic_state.shader_object_linked_spirv.line_width.dyna_static.strip14_strip13`,
  `dynamic_state.shader_object_unlinked_binary.image.copy`,
  `dynamic_state.shader_object_unlinked_binary.line_width.dyna_static.strip14_strip13`,
  `dynamic_state.shader_object_unlinked_spirv.image.clear`,
  `dynamic_state.shader_object_unlinked_spirv.line_width.static_dyna.strip15_strip16`,
  `dynamic_state.fast_linked_library.image.blit`,
  `dynamic_state.fast_linked_library.image.resolve`,
  `dynamic_state.fast_linked_library.line_width.dyna_static.list10_strip9`,
  `dynamic_state.fast_linked_library.line_width.static_dyna.strip11_list12`,
  `dynamic_state.fast_linked_library.rs_state.line_width`,
  `dynamic_state.monolithic.image.clear`,
  `dynamic_state.monolithic.line_width.static_dyna.strip15_strip16`,
  `dynamic_state.pipeline_library.image.blit`,
  `dynamic_state.pipeline_library.image.resolve`,
  `dynamic_state.pipeline_library.line_width.dyna_static.list10_strip9`,
  `dynamic_state.pipeline_library.line_width.static_dyna.strip11_list12`,
  `dynamic_state.pipeline_library.rs_state.line_width`,
  `dynamic_state.shader_object_linked_binary.image.blit`,
  `dynamic_state.shader_object_linked_binary.image.resolve`,
  `dynamic_state.shader_object_linked_binary.line_width.dyna_static.list10_strip9`,
  `dynamic_state.shader_object_linked_binary.line_width.static_dyna.strip11_list12`,
  `dynamic_state.shader_object_linked_binary.rs_state.line_width`,
  `dynamic_state.shader_object_linked_spirv.image.blit`,
  `dynamic_state.shader_object_linked_spirv.image.resolve`,
  `dynamic_state.shader_object_linked_spirv.line_width.dyna_static.list10_strip9`,
  `dynamic_state.shader_object_linked_spirv.line_width.static_dyna.strip11_list12`,
  `dynamic_state.shader_object_linked_spirv.rs_state.line_width`,
  `dynamic_state.shader_object_unlinked_binary.image.blit`,
  `dynamic_state.shader_object_unlinked_binary.image.resolve`,
  `dynamic_state.shader_object_unlinked_binary.line_width.dyna_static.list10_strip9`,
  `dynamic_state.shader_object_unlinked_binary.line_width.static_dyna.strip11_list12`,
  `dynamic_state.shader_object_unlinked_binary.rs_state.line_width`,
  `dynamic_state.shader_object_unlinked_spirv.image.copy`,
  `dynamic_state.shader_object_unlinked_spirv.line_width.dyna_static.strip14_strip13`,
  `rasterization.primitives.no_stipple.bresenham_line_strip_with_adjacency_wide_factor_large`,
  `rasterization.primitives.no_stipple.non_strict_line_strip_with_adjacency_wide`.

The other 23, with their results and the first line of the run alone:

| Sample | Case | RADV, start of many | RADV, alone | First line of vmlab-hv (alone) |
|---|---|---|---|---|
| GZ33d | `memory_model.message_passing.ext.u32.coherent.atomic_atomic.atomicrmw.device.payload_local.image.guard_local.buffer.comp` | Fail | Fail | (none) |
| GZ33d | `memory_model.message_passing.ext.u32.coherent.fence_fence.atomicwrite.device.payload_local.image.guard_local.physbuffer.comp` | Fail | Fail | (none) |
| GZ33d | `memory_model.message_passing.ext.u32.noncoherent.atomic_atomic.atomicrmw.device.payload_local.image.guard_local.buffer.comp` | Fail | Fail | (none) |
| GZ33d | `memory_model.message_passing.ext.u32.noncoherent.fence_fence.atomicwrite.device.payload_local.image.guard_local.physbuffer.comp` | Fail | Fail | (none) |
| GZ33d | `multiview.draw_indexed.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33d | `multiview.dynamic_rendering.draw_indirect_indexed.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33d | `multiview.dynamic_rendering.input_instance.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33d | `multiview.renderpass2.draw_indirect_indexed.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33d | `multiview.renderpass2.secondary_cmd_buffer.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33o | `draw.dynamic_rendering.primary_cmd_buff.depth_clamp.d32_sfloat_s8_uint_depth_bias_clamp_input_positive` | Fail | Fail | (none) |
| GZ33o | `glsl.builtin_var.fragdepth.point_list_d32_sfloat_s8_uint` | Fail | Fail | (none) |
| GZ33o | `memory_model.message_passing.ext.u32.coherent.atomic_atomic.atomicwrite.queuefamily.payload_local.image.guard_nonlocal.workgroup.comp` | Fail | Fail | (none) |
| GZ33o | `memory_model.message_passing.ext.u32.noncoherent.atomic_atomic.atomicwrite.queuefamily.payload_local.image.guard_nonlocal.workgroup.comp` | Fail | Fail | (none) |
| GZ33o | `multiview.draw_indirect_indexed.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33o | `multiview.dynamic_rendering.draw_indirect.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33o | `multiview.dynamic_rendering.secondary_cmd_buffer.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33o | `multiview.instanced.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33o | `multiview.renderpass2.draw_indirect.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33o | `multiview.renderpass2.input_attachments.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33o | `multiview.renderpass2.instanced.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33o | `multiview.secondary_cmd_buffer.no_queries.15_15_15_15` | Fail | Pass | (none) |
| GZ33o | `multiview.view_mask_iteration.15_15_15_15_general_layout` | Fail | Pass | (none) |
| GZ33o | `pipeline.monolithic.blend_operation_advanced.ops.color_attachments_8_blend_overlap_uncorrelated_ext_27_r8g8b8a8_unorm` | Fail | Fail | (none) |

The 14 `multiview` cases are not a difference of the host: on lavapipe
they fail in a start of many too and pass alone (GZ33d's note, GZ33o).

### The RADV failures by cause

One line a first line of vmlab-hv in the run alone, with the cases of
both samples. Not counted: the 48 InternalError of `wsi` (`deqp-vk`'s
headless platform) and `info.device_extensions` (K9 of GZ33n).

| Cases | Alone | Fails on lavapipe | First line of vmlab-hv (numbers masked) | Cause |
|---|---|---|---|---|
| 48 | 48 fail | 0 | `the renderer: a draw of lines N pixels wide, past the N of ... (RADV RAPHAEL_MENDOCINO)'s lineWidthRange, which would draw them N pixels wide (GZ33t)` | T5 of GZ33t, named. Replaced by GZ34a: on `next`, 47 fail with `... lineWidthRange, which are not Bresenham lines, the only lines drawn in parts (GZ34a)` (A4 of GZ34a, named) and 1 passes (E7) |
| 78 | 78 fail | 78 | `rung N of GD18 (GX16): N key(s) at a N-bit descriptor offset below zero, ...` (draws and kernels, at a `sample` or an `imgw`, of the main part or the preamble) | K1 of GZ33n (O2 of GZ32t), named |
| 3 | 3 fail | 3 | `GX16: draw N took N sample(s) of textures ...`, `the launch at X took N sample(s) of descriptors at computed offsets its probe did not see` | K1 of GZ33n (GX16), named |
| 4 | 4 fail | 4 | `computed texture N: a Texture whose Channels / Swizzle A / Type is X, which has no name`, `the PBE descriptor at a computed offset at X: a linear stride of N bytes for rows of N` | K2 and K3 of GZ33n (O5 of GZ32t), named |
| 1 | 1 fails | 1 | `a job past its deadline of host time (JOB_DEADLINE_NS, GD32)` | GD32 (GZ32w), named (E6) |
| 3 | 3 fail | 3 | `main offset X: quad` and `shuffle: an instruction of the quad in a fragment program, refused (GX15, MD18: GQ13 O1)` | C8 of GZ33d, named |
| 1 | 1 fails | 1 | `sample locations X at N sample(s), set by the program ... (GH16, GX18)` | K4 of GZ33n, named |
| 1 | 1 fails | 1 | (none), `Incorrect multisampled rendering for color attachment 1, 2, 3` (`multi_renderpass...random_132`) | the open `multi_renderpass` failures (GZ33c, GZ33j), named |
| 3 | 3 fail | 3 | (none), `CopiesAndBlitting test` (`image_to_image ... r16g16_{unorm,snorm,sfloat}.e5b9g9r9_ufloat_pack32.general_general`) | R3 of GZ31r (no fault), named |
| 6 | 6 fail | 0 | (none), `Fail` (`memory_model.message_passing ... payload_local.image ...comp`) | **Q1, new**, the same on `next` (E7) |
| 2 | 2 fail | 0 | (none), `Depth value mismatch, expected: 1, got: 11921.6` and `gl_FragDepth point_list failed` (`d32_sfloat_s8_uint`) | **Q2, new**, the same on `next` (E7) |
| 1 | 1 fails | 0 | (none), `Image mismatch` (`blend_operation_advanced ... color_attachments_8 ... uncorrelated_ext_27`) | **Q3, new**, the same on `next` (E7) |
| 14 | 14 pass | 14 in a start of many | (none), `Fail` (`multiview.*15_15_15_15`) | GZ33d's note (the cases before them), named |

The lines are in `measure/gz34b/gz33d-sample.txt.gz`,
`gz33o-sample.txt.gz` (the starts of many) and `rerun.txt.gz` (the runs
alone).

### The new causes, for the leader to card

Each of Q1, Q2 and Q3 also fails alone on `next` at `bdfedf62e` (E7).

- **Q1. A message passed through a storage image in a kernel** (6 cases,
  fail alone, pass on lavapipe, no line of vmlab-hv):
  `memory_model.message_passing.ext.u32.{coherent,noncoherent}.*.payload_local.image.*.comp`,
  4 of the GZ33d sample (`atomic_atomic.atomicrmw.device ... guard_local.buffer`
  and `fence_fence.atomicwrite.device ... guard_local.physbuffer`) and 2
  of GZ33o (`atomic_atomic.atomicwrite.queuefamily ... guard_nonlocal.workgroup`).
  The payload is in an image and the guard in a buffer or workgroup
  memory. First look: T2 of GZ33t on an image. A kernel's image load
  that is neither `Volatile` nor `Coherent` takes the compute unit's
  cache on RADV (ACO's `scope_is_device`), so a reader that saw the
  guard can still read the old payload. Check the access of a kernel's
  image loads and stores in the translator.
- **Q2. A `D32_SFLOAT_S8_UINT` depth on RADV** (2 cases, fail alone,
  pass on lavapipe, no line of vmlab-hv):
  `draw.dynamic_rendering.primary_cmd_buff.depth_clamp.d32_sfloat_s8_uint_depth_bias_clamp_input_positive`
  (`Depth value mismatch, expected: 1, got: 11921.6`) and
  `glsl.builtin_var.fragdepth.point_list_d32_sfloat_s8_uint`. 32 other
  `d32_sfloat_s8_uint` cases of the samples pass, so the format alone is
  not the cause. First look: a depth outside 0 to 1 that the program
  writes or biases, with depth clamp, into a host `D32_SFLOAT_S8_UINT`
  (the clamp and `depthClampRange`, or the host's unrestricted depth).
- **Q3. One advanced blend of 8 attachments** (1 case, fails alone,
  passes on lavapipe, no line of vmlab-hv):
  `pipeline.monolithic.blend_operation_advanced.ops.color_attachments_8_blend_overlap_uncorrelated_ext_27_r8g8b8a8_unorm`
  (`Image mismatch`). 17 other `blend_operation_advanced` cases of the
  sample pass, among them `color_attachments_8` and
  `blend_overlap_uncorrelated` ones. First look: the precision of the
  blend equation of operation 27 of the test on RADV against the
  reference's threshold.

Also for the leader: GZ33o's N1 (`depth_clip_enable_true_to_false_explicit`),
N2 (`early_fragment_tests_depth`) and N3 (`point_size_2048`) pass on
RADV, so they are limits or faults of lavapipe, not of vmlab-hv on a
GPU. E6 is GQ19's O2 signal for GZ32y. The 47 wide non-Bresenham
lines of E7 (46 of them `dynamic_state`) are what GZ34a's A4 still
refuses on RADV, and the leader may want them for that open point.

### Commands

On helios, as vmlab, `measure/gz34b/setup.sh` makes `b2270`: it clones
the branch into `b2270/src`, copies the assets and builds the image of
`deqp-vk` again. Then, from `b2270`:

```
src/hv/docs/plans/phase-asahi/measure/gz34b/slices.sh d compute:203:0:400 ...   # GZ33d's sample on queue.txt
src/hv/docs/plans/phase-asahi/measure/gz34b/slices.sh o compute:203:101:400 ... # GZ33o's
src/hv/docs/plans/phase-asahi/measure/gz34b/queue.sh                            # the lines, one run.sh each
src/hv/docs/plans/phase-asahi/measure/gz34b/fetch.sh <name> '<tag regex>'       # pack.sh into b2270/out
python3 hv/docs/plans/phase-asahi/measure/gz34b/compare.py hv/docs/plans/phase-asahi/measure 1 \
  hv/docs/plans/phase-asahi/measure/gz34b/gz33o-sample.txt.gz -- hv/docs/plans/phase-asahi/measure/gz34b/rerun.txt.gz
```

`measure/gz34b/queue.txt` holds every line, `runs.txt` lists every run
with its exit status, wall time, commit and output file.

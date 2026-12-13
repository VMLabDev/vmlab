## GZ33o: a second sample of every dEQP-VK group of GZ31 and GZ33d at a shifted start, on lavapipe (card #2245)

Codes `D1` to `D6` and `N1` to `N4` are new and belong to this section.
No model code changed. No Apple file is in the repo or in CI (C2).
Software Vulkan ran only in the lavapipe container (MD15). This card did
not use the host GPU.

**Result.** All 34 groups that the GZ31 sample and GZ33d sampled with a
step above one ran again with the same step from a start about half a
step later: 40,033 cases, none of them in an earlier sample. 15,768
Pass, 430 Fail, 23,810 NotSupported, 24 InternalError and 1 NoResult.
322 of the 430 failures are the known host limits of lavapipe. Of the
other 108, run again one start of `deqp-vk` a case, 99 still fail and 9
pass. 96 of the 99 are causes already named. Three are new (N1 to N3),
one case each. A fourth, N4, is in the case list but not in the
`deqp-vk` binary, so it gives no result. That is a fault of the case
list, not of vmlab-hv.

### How it ran

- **D1. Where.** On helios on 2026-12-14 (helios time), in the work
  folder `/home/vmlab/src/stc/b2245`, on the code at `a7374f7f8` (`next`
  at `677a84b64` and the helpers of this card), on lavapipe in the
  throwaway archlinux container (MD15: `vulkan-swrast` and `mesa`
  1:26.3.1-3, `vulkan-icd-loader` 1.4.363.0-1, llvmpipe of LLVM 23.1.5).
  The assets are a copy of `/home/vmlab/src/stc/gpu-assets`. The image of
  `deqp-vk` was built again in the copy (`hv/scripts/asahi-deqp-vk.sh`),
  because `gpu-assets` does not have the case lists of GZ33d. Each list
  has the count of cases that GZ31 and GZ33d give.
- **D2. The sample.** A group that GZ31 or GZ33d sampled one in `<every>`
  from case 0 ran one in the same `<every>` from case `<every>/2`, rounded
  down (`measure/gz28/run.sh <group> <from> 500 <every>`, slices of 500
  cases of the sample, `GZ28_LAVAPIPE=1`, `GZ28_BATCH=0`: one start of
  `deqp-vk` a slice, #2131). The steps are those of the earlier samples:
  20 for `api`, `memory`, `ssbo`, `ubo`, `rasterization`,
  `fragment_operations` and `clipping` (GZ31, GZ31f), and 40 for `image`,
  `synchronization`, `spirv_assembly`, `binding_model`, `renderpasses`,
  `renderpasses.dynamic_rendering` and `robustness` (GZ31g, GZ31h). For the
  groups of GZ33d the step is `ceil(N / 300)`. `pipeline.monolithic`
  started at 110 with a step of 200. That misses GZ31f (0, 200, ...),
  GZ31 (one in 20 from 0) and GZ33d. `spirv_assembly` from 20 also misses
  GZ31q's one in 80. `measure/gz33o/queue.sh` makes the 97 slices.
  `measure/gz33o/run.sh` is one worker. Four workers ran side by side,
  then six, each with its own container. The queue took 101 minutes of
  wall time, 05:36 to 07:17.
- **D3. Never run before.** No case name of the sample
  (`measure/gz33o/cases.txt.gz`) is among the `@R` lines of
  `measure/gz31/` or `measure/gz33d/`, or in `measure/gz33d/cases.txt.gz`.
  `comm -12` of the two sorted lists is empty.
- **D4. Left out.** `depth`, `descriptor_indexing`, `device_group`,
  `geometry`, `imageless_framebuffer` and `info` ran whole in GZ33d (a step
  of 1), so they have no case that was not run. The groups that GZ33d left
  out (NotSupported by the driver, `renderpass`, the seven other folders
  of `pipeline`) stay out.
- **D5. The rerun.** The 108 failures that are not the host limits of
  lavapipe, and the NoResult case (`measure/gz33o/names-fail.txt`), ran
  again one start a case (`GZ28_BATCH=1`, `measure/gz33o/rerun.sh`), from
  06:59 to 07:25. Each case then has its own lines of vmlab-hv and of the
  guest kernel.
- **D6. What `summary.py` would miss.** As in D5 of GZ33d, the WARN `one
  call on the thread vcpu-N ran N jobs in N s` is the first pipeline build
  of a start. Where it is the first line of a failure, the cause below
  comes from the next line or from the message of `deqp-vk`. Two
  `renderpasses` failures with that first line are GZ26b2c on their next
  line, so they count as host limits.

### The sample

The case time is the sum of `@T` and `@S` (host time, the build and the
boot not counted). `From` is the first case of the list in the sample.

The groups of GZ33d:

| Group | One in | From | Cases | Pass | Fail | NotSupported | InternalError | NoResult | Case time | Per case |
|---|---|---|---|---|---|---|---|---|---|---|
| compute | 203 | 101 | 300 | 50 | 0 | 250 | 0 | 0 | 0.2 min | 0.05 s |
| draw | 103 | 51 | 298 | 212 | 0 | 86 | 0 | 0 | 4.2 min | 0.84 s |
| drm_format_modifiers | 5 | 2 | 288 | 142 | 0 | 146 | 0 | 0 | 0.3 min | 0.06 s |
| dynamic_state | 3 | 1 | 224 | 147 | 0 | 77 | 0 | 0 | 0.3 min | 0.09 s |
| glsl | 80 | 40 | 299 | 260 | 1 | 38 | 0 | 0 | 2.4 min | 0.49 s |
| graphicsfuzz | 3 | 1 | 252 | 252 | 0 | 0 | 0 | 0 | 1.5 min | 0.37 s |
| memory_model | 58 | 29 | 298 | 34 | 0 | 264 | 0 | 0 | 0.8 min | 0.17 s |
| multiview | 3 | 1 | 223 | 176 | 9 | 38 | 0 | 0 | 0.6 min | 0.16 s |
| query_pool | 61 | 30 | 299 | 297 | 0 | 2 | 0 | 0 | 1.1 min | 0.22 s |
| reconvergence | 21 | 10 | 298 | 298 | 0 | 0 | 0 | 0 | 17.8 min | 3.58 s |
| shader_object | 808 | 404 | 300 | 61 | 0 | 239 | 0 | 0 | 0.5 min | 0.09 s |
| sparse_resources | 64 | 32 | 298 | 135 | 0 | 163 | 0 | 0 | 1.8 min | 0.37 s |
| subgroups | 131 | 65 | 300 | 91 | 3 | 206 | 0 | 0 | 9.9 min | 1.99 s |
| synchronization2 | 272 | 136 | 299 | 58 | 0 | 241 | 0 | 0 | 0.7 min | 0.15 s |
| tessellation | 4 | 2 | 276 | 98 | 0 | 178 | 0 | 0 | 3.2 min | 0.69 s |
| texture | 94 | 47 | 299 | 123 | 2 | 174 | 0 | 0 | 1.2 min | 0.24 s |
| transform_feedback | 446 | 223 | 300 | 37 | 0 | 263 | 0 | 0 | 0.2 min | 0.05 s |
| wsi | 120 | 60 | 299 | 0 | 0 | 275 | 24 | 0 | 0.1 min | 0.02 s |
| ycbcr | 208 | 104 | 300 | 178 | 0 | 122 | 0 | 0 | 0.4 min | 0.08 s |
| **all** | | | 5,450 | 2,649 | 15 | 2,762 | 24 | 0 | 47.4 min | 0.52 s |

The groups of GZ31:

| Group | One in | From | Cases | Pass | Fail | NotSupported | InternalError | NoResult | Case time | Per case |
|---|---|---|---|---|---|---|---|---|---|---|
| api | 20 | 10 | 16,112 | 5,264 | 219 | 10,629 | 0 | 0 | 24.9 min | 0.09 s |
| binding_model | 40 | 20 | 3,662 | 2,089 | 88 | 1,485 | 0 | 0 | 19.9 min | 0.33 s |
| clipping | 20 | 10 | 15 | 15 | 0 | 0 | 0 | 0 | 0.2 min | 1.00 s |
| fragment_operations | 20 | 10 | 8 | 5 | 1 | 2 | 0 | 0 | 0.1 min | 0.79 s |
| image | 40 | 20 | 3,395 | 1,299 | 0 | 2,095 | 0 | 1 | 3.5 min | 0.06 s |
| memory | 20 | 10 | 313 | 247 | 0 | 66 | 0 | 0 | 0.6 min | 0.12 s |
| pipeline.monolithic | 200 | 110 | 1,490 | 772 | 18 | 700 | 0 | 0 | 8.5 min | 0.34 s |
| rasterization | 20 | 10 | 754 | 155 | 1 | 598 | 0 | 0 | 0.6 min | 0.05 s |
| renderpasses | 40 | 20 | 1,300 | 654 | 40 | 606 | 0 | 0 | 3.5 min | 0.16 s |
| renderpasses.dynamic_rendering | 40 | 20 | 686 | 350 | 48 | 288 | 0 | 0 | 2.6 min | 0.23 s |
| robustness | 40 | 20 | 2,413 | 203 | 0 | 2,210 | 0 | 0 | 2.1 min | 0.05 s |
| spirv_assembly | 40 | 20 | 1,541 | 695 | 0 | 846 | 0 | 0 | 4.2 min | 0.16 s |
| ssbo | 20 | 10 | 611 | 608 | 0 | 3 | 0 | 0 | 4.8 min | 0.47 s |
| synchronization | 40 | 20 | 1,621 | 360 | 0 | 1,261 | 0 | 0 | 2.5 min | 0.09 s |
| ubo | 20 | 10 | 662 | 403 | 0 | 259 | 0 | 0 | 2.0 min | 0.18 s |
| **all** | | | 34,583 | 13,119 | 415 | 21,048 | 0 | 1 | 80.0 min | 0.14 s |

In batch mode `spirv_assembly` takes 0.16 s a case. On RADV, with one
start a case, it took 18 s (L6 of GZ31g), so that time was the start of
`deqp-vk`. `sparse_resources` has no failure in this sample. C1 and C2
of GZ33d came from `image_sparse_residency.mutable` and
`shader_intrinsics.*_sparse_read`, and the shifted start takes none of
those cases.

### The host limits of lavapipe, by count

322 failures: `api` 216, `renderpasses` 40, `renderpasses.dynamic_rendering`
48, `pipeline.monolithic` 15, `texture` 2 and `glsl` 1. Each names
GZ26b2c (a render pass of 2 samples, a multisampled texture with no host
image) or one of B5 of GZ32n (`R8_SRGB`, `R8G8_SRGB` and
`E5B9G9R9_UFLOAT_PACK32` as attachments or sampled images). They were not
run again.

### The other failures, by cause

The cause comes from the rerun alone (D5). The lines are in
`measure/gz33o/rerun-<group>.txt.gz`.

Causes already named:

| Cases | Alone | Cause | Code |
|---|---|---|---|
| 78 | 78 fail | `binding_model.descriptorset_random.sets4.*`: rung 3 of GD18 refuses keys at a 32-bit descriptor offset below zero (60 draws and 10 kernels at a sample, 4 at a preamble's sample, 4 at an `imgw`) | O2 of GZ32t (GX16) |
| 4 | 4 fail | the same `sets4` cases with a garbage texture or PBE word at a rung-3 key: a `Texture` whose `Type`, `Swizzle A` or `Channels` has no name (one each), and a PBE descriptor with a linear stride of N bytes for rows of N | O5 of GZ32t |
| 3 | 3 fail | GX16: a draw or a launch took samples at computed offsets that its probe did not see | GX16, O5 of GZ32t |
| 3 | 3 fail | `binding_model.descriptorset_random.sets4.unifindexed.*.comp`: a job past `JOB_DEADLINE_NS` (10 s of host time) on llvmpipe | GD32 (GZ32w) |
| 3 | 3 fail | `subgroups.clustered.graphics.*` and `quad.graphics.*`: quad and shuffle instructions in a fragment program, refused | GX15 (MD18: GQ13 O1), C8 of GZ33d |
| 3 | 3 fail | `api.copy_and_blit.core.image_to_image...r16g16_{unorm,snorm,sfloat}.e5b9g9r9_ufloat_pack32.general_general` (`CopiesAndBlitting test`, no line of vmlab-hv): the copy goes through floats, so a shared-exponent word comes back in its canonical form. This was not checked case by case. | R3 of GZ31r (no fault) |
| 1 | 1 fails | `pipeline.monolithic.multisample.sample_locations_ext...samples_4...`: sample locations set by the program | GH16, GX18 |
| 1 | 1 fails | `pipeline.monolithic.multisample.misc.multi_renderpass...r32g32b32a32_uint_d16_unorm.random_132` (`Incorrect multisampled rendering for color attachment 1, 2, 3`) | the open `multi_renderpass` failures after R6 of GZ32r (GZ33c, GZ33j) |
| 2 | 2 fail | `renderpasses.*.max_attachments_8_samples_2` and `depth_stencil_resolve.samples_2.d16_unorm...`: GZ26b2c on the line after the build line (D6) | GZ26b2c, host limit |
| 9 | 9 pass | `multiview.*.no_queries.15_15_15_15` (8) and `view_mask_iteration.15_15_15_15_general_layout`: `Fail` in a start of many, pass alone | GZ33d's note (they depend on the cases before them) |

Also already named and not counted as failures:

- C3 of GZ33d, guest RCU stalls under long compute jobs: the runs of
  `subgroups` and `reconvergence` ended with the runner's panic at
  `tests/asahi/serial.rs:34` on the kernel's call traces (7 and 3
  `rcu_sched detected stalls`). Every case gave a result. The longest
  calls of the GZ32x line were 71.6 s
  (`subgroups.arithmetic.compute.subgroupmul_i8vec4`) and 65.9 s
  (`reconvergence.workgroup_uniform_control_flow_elect.compute.nesting4.0.23`).
- The 24 InternalError of `wsi.headless.maintenance1.*`
  (`setVisible() called on window not supporting it`), from `deqp-vk`'s
  headless platform, as in GZ33d.

### The new causes, for the leader to card

- **N1. A depth clip that a dynamic state turns off after the pipeline
  is bound** (`pipeline.monolithic`, 1 case, fails alone):
  `extended_dynamic_state.after_pipelines.depth_clip_enable_true_to_false_explicit`,
  `Incorrect value found in attachments`. The only line of vmlab-hv is
  the build line. First look: since GZ31k M2 the renderer reads depth
  clip and clamp from the `Cull` word of a draw, and the host pipeline
  takes `depthClipEnable` from it. In this case the pipeline has depth
  clip on, and dynamic state turns it off after the bind. Check what the
  driver writes for that change, and whether the host pipeline's key
  sees it (`draw::raster`, `vulkan.rs`).
- **N2. `early_fragment_tests` with depth** (`fragment_operations`, 1
  case, fails alone): `early_fragment.early_fragment_tests_depth`,
  `Value out of range`, no line of vmlab-hv but the build line. The
  fragment shader declares `early_fragment_tests`, so the depth test must
  run before it, and a fragment that the test rejects must leave no side
  effect. First look: where the model or the host runs the depth test for
  a program with side effects (as GZ33c and GZ33j did for stores by
  address). The open point of GZ33j, a plain `store` to global memory not
  gated by the tests, may be the same cause.
- **N3. A point of 2048 pixels** (`rasterization`, 1 case, fails alone):
  `primitive_size.points.point_size_2048`, `Incorrect rasterization`, no
  line of vmlab-hv but the build line. The guest driver states a
  `pointSizeRange` up to 511.9375 (`hk_physical_device.c` of the Mesa in
  the assets), and llvmpipe's largest point is 256 (`LP_MAX_POINT_WIDTH`).
  First look: the host clamps a point larger than its own limit, and the
  renderer gives no line for it. That is likely a host limit of lavapipe
  that vmlab-hv does not refuse by name. A RADV run would tell.
- **N4. A case in the case list that the `deqp-vk` binary lacks**
  (`image`, 1 case): `image.astc_sample.sample_alias` gives NoResult in a
  batch and alone. `deqp-vk --deqp-case=` prints `Passed: 0/0`, and no
  case runs. This is not a fault of vmlab-hv. It is the difference
  between the must-pass list of the image and its binary. The fix is in
  `hv/scripts/asahi-deqp-vk.sh` (leave the name out) or in the runner,
  which could count a start of 0 cases as NotSupported.

### Commands

On helios, as vmlab, `measure/gz33o/setup.sh` makes `b2245`: it clones
the branch into `b2245/src`, copies the assets and builds the image again.
Then, from `b2245`:

```
src/hv/docs/plans/phase-asahi/measure/gz33o/queue.sh compute:203 ... pipeline.monolithic:200:110 ... api:20
src/hv/docs/plans/phase-asahi/measure/gz33o/run.sh &     # one worker, as many as wanted
src/hv/docs/plans/phase-asahi/measure/gz33o/rerun.sh binding_model ...   # names-fail.txt, one start a case
python3 hv/docs/plans/phase-asahi/measure/gz33o/summary.py \
  hv/docs/plans/phase-asahi/measure/gz33o/<group>.txt.gz ...
```

`measure/gz33o/<group>.txt.gz` holds the `@R`, `@T`, `@S`, `@H`, `@K`,
`@C` and `@N` lines of the group's slices. The `@H` lines at INFO that
are not channel errors are left out. `runs.txt` and `reruns.txt` list
each run with its exit status and wall time. `cases.txt.gz` lists the
40,033 cases of the sample.

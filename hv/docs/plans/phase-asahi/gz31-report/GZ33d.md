## GZ33d: a first sample of the dEQP-VK groups that GZ31 never ran, on lavapipe (card #2217)

Codes `D1` to `D5` and `C1` to `C10` are new and belong to this section.
No model code changed. No Apple file is in the repo or in CI (C2).

**Result.** 25 groups of `vk-default` that the GZ31 sample did not run
and that the Asahi driver exposes ran, about 300 cases a group, 5,812
cases in all: 2,941 Pass, 73 Fail, 2,774 NotSupported and 24
InternalError. Every case gave a result. Run again one start of
`deqp-vk` a case, 64 of the 73 failures stay. The 6 of `multiview` and 3
of `sparse_resources` pass alone. The failures have 10 causes (C1 to
C10). C1, two layouts of one image in a launch, is 36 of the 64. Two
groups (`subgroups`, `reconvergence`) end with a panic of the runner:
the guest kernel stalls while a compute job of 24 to 36 s holds a vCPU
(C3).

### How it ran

- **D1. Where.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2217`, on the code at `3f8f51871` (`next` at
  `b20a3dae8` and the case lists of this card), on lavapipe in the
  throwaway archlinux container (MD15: `vulkan-swrast` and `mesa`
  26.3.1-3, `vulkan-icd-loader` 1.4.363.0-1, llvmpipe of LLVM 23.1.5).
  No host GPU was used. The assets are a copy of
  `/home/vmlab/src/stc/gpu-assets`. The image of `deqp-vk` was built
  again in the copy (`hv/scripts/asahi-deqp-vk.sh`) only for the new
  case lists. The CTS build in the copy was reused.
- **D2. The sample.** For each group `<g>` of N cases,
  `measure/gz28/run.sh <g> 0 '' <every>` with `every = ceil(N / 300)`,
  `GZ28_LAVAPIPE=1` and `GZ28_BATCH=0` (one start of `deqp-vk` for the
  slice, #2131). This is GZ31's `_EVERY` method from case 0. A group of
  300 cases or fewer ran whole. `measure/gz33d/run.sh` is the helper
  (`b2217-run.sh` on helios). Two helpers ran side by side, each with its
  own container. The 25 groups took 62 minutes of wall time, 22:33 to
  23:35.
- **D3. The rerun.** The 73 failed cases (`measure/gz33d/names-fail.txt`)
  ran again one start a case (`GZ28_BATCH=1`, `measure/gz33d/rerun.sh`),
  so that each case has its own lines of vmlab-hv and of the guest
  kernel. `subgroups` and `reconvergence` also ran again whole and alone
  (no other run on the host) for C3. Their results were the same.
- **D4. The case lists.** `hv/scripts/asahi-deqp-vk.sh` now writes the
  whole list of each of the 25 groups, from the top level and the
  folders of `vk-default`, without duplicates. The lists that GZ28 had
  already written for `texture`, `glsl`, `query_pool`, `geometry`,
  `tessellation` and `descriptor_indexing` come out the same.
- **D5. What `table.py` would miss.** In one start, the `@H` and `@K`
  lines go with the case whose `Test case` line came last (X3 of GZ31x).
  The WARN `one call on the thread vcpu-N ran N jobs in N s` is the
  first pipeline build of a start (A1 of GZ33a). Where it is the first
  line of a failed case, the cause below is taken from the case's next
  line or from the message of `deqp-vk`.

### The groups left out

- **NotSupported by the driver** (`hk_physical_device.c` of the Mesa in
  the assets does not state the extension, or states it `false`):
  `ray_query`, `ray_tracing_pipeline`, `mesh_shader`,
  `fragment_shading_rate`, `fragment_shading_barycentric`,
  `fragment_shader_interlock`, `conditional_rendering`, `dgc`,
  `cooperative_vector`, `video`, `image_processing`, `tensor`,
  `data_graph` and `protected_memory`.
- **Not run by `deqp-vk`**: `renderpass`, the old names (D1 of GZ31).
- **Already sampled or run**: the 15 groups of GZ31. Of `pipeline`, only
  `pipeline.monolithic` was sampled. Its other seven folders
  (`fast_linked_library`, `pipeline_library`, the four
  `shader_object_*` and `no_queues`, 566,771 cases) run the same tests
  with another way to build the pipeline (D2 of GZ31). They are left for
  a later card.

### The sample

The case time is the sum of `@T` and `@S` (host time, the build and the
boot not counted, about 30 s a run).

| Group | Cases in the list | One in | Cases | Pass | Fail | NotSupported | InternalError | Case time | Per case |
|---|---|---|---|---|---|---|---|---|---|
| compute | 60,806 | 203 | 300 | 56 | 0 | 244 | 0 | 0.2 min | 0.05 s |
| depth | 8 | 1 | 8 | 0 | 0 | 8 | 0 | 0.0 min | 0.21 s |
| descriptor_indexing | 110 | 1 | 110 | 110 | 0 | 0 | 0 | 5.8 min | 3.16 s |
| device_group | 12 | 1 | 12 | 6 | 0 | 6 | 0 | 0.1 min | 0.38 s |
| draw | 30,740 | 103 | 299 | 201 | 1 | 97 | 0 | 3.4 min | 0.68 s |
| drm_format_modifiers | 1,441 | 5 | 289 | 147 | 0 | 142 | 0 | 0.2 min | 0.03 s |
| dynamic_state | 671 | 3 | 224 | 139 | 0 | 85 | 0 | 0.2 min | 0.05 s |
| geometry | 199 | 1 | 199 | 179 | 0 | 20 | 0 | 0.8 min | 0.23 s |
| glsl | 23,927 | 80 | 300 | 255 | 2 | 43 | 0 | 1.5 min | 0.30 s |
| graphicsfuzz | 757 | 3 | 253 | 253 | 0 | 0 | 0 | 0.9 min | 0.20 s |
| imageless_framebuffer | 6 | 1 | 6 | 4 | 0 | 2 | 0 | 0.1 min | 0.77 s |
| info | 19 | 1 | 19 | 16 | 1 | 2 | 0 | 0.0 min | 0.08 s |
| memory_model | 17,300 | 58 | 299 | 32 | 6 | 261 | 0 | 0.7 min | 0.13 s |
| multiview | 670 | 3 | 224 | 174 | 6 | 44 | 0 | 0.4 min | 0.10 s |
| query_pool | 18,256 | 61 | 300 | 297 | 1 | 2 | 0 | 0.9 min | 0.18 s |
| reconvergence | 6,253 | 21 | 298 | 298 | 0 | 0 | 0 | 9.6 min | 1.94 s |
| shader_object | 242,363 | 808 | 300 | 58 | 0 | 242 | 0 | 0.3 min | 0.06 s |
| sparse_resources | 19,042 | 64 | 298 | 81 | 50 | 167 | 0 | 1.1 min | 0.23 s |
| subgroups | 39,299 | 131 | 300 | 96 | 2 | 202 | 0 | 11.3 min | 2.26 s |
| synchronization2 | 81,435 | 272 | 300 | 66 | 0 | 234 | 0 | 0.6 min | 0.11 s |
| tessellation | 1,103 | 4 | 276 | 97 | 0 | 179 | 0 | 3.6 min | 0.78 s |
| texture | 28,069 | 94 | 299 | 107 | 0 | 192 | 0 | 1.9 min | 0.39 s |
| transform_feedback | 133,681 | 446 | 300 | 28 | 3 | 269 | 0 | 0.2 min | 0.04 s |
| wsi | 35,868 | 120 | 299 | 0 | 0 | 275 | 24 | 0.1 min | 0.02 s |
| ycbcr | 62,325 | 208 | 300 | 241 | 1 | 58 | 0 | 0.3 min | 0.06 s |
| **all** | 804,360 | | 5,812 | 2,941 | 73 | 2,774 | 24 | 44.1 min | 0.45 s |

The most common NotSupported messages are facts of the guest driver,
not of vmlab-hv: `cooperativeMatrix` (219 of 244 in `compute`),
`VK_EXT_primitives_generated_query` (242 of 269 in
`transform_feedback`), `Format unsupported for tiling` (136) and more
colour attachments than `maxColorAttachments` (104) in `shader_object`,
`Exclusive compute queue not supported` (123 of 192 in `texture`),
partitioned subgroup operations and required subgroup sizes (124 of 202
in `subgroups`), non-device-local memory and
`VK_EXT_shader_atomic_float` (174 of 261 in `memory_model`), and one
queue family in `synchronization2`. In `wsi` every case is
NotSupported (no display, no XCB or Xlib surface) or InternalError.

### The causes

One cause a line, with the cases of the sample, the cases that still
fail one start a case, and a first look at where the fault is. The
lines and outputs are in `measure/gz33d/<group>.txt.gz` (the sample) and
`measure/gz33d/rerun-<group>.txt.gz` (D3).
`python3 measure/gz33d/summary.py <files>` makes the tables.

- **C1. Two layouts of one image in a launch** (`sparse_resources`, 36
  cases, 36 alone). `the renderer: the image at X (slot N): two
  descriptors of one launch name it with two layouts or formats`, most
  of them as a channel error. In one start, one case had no line of its
  own (its line went with the case before it), and alone it has the
  line. All are
  `image_sparse_residency.mutable.*`: a mutable-format image that one
  kernel reads and writes through views of two formats (for example
  `r32_uint` and `r16g16_snorm`). The renderer gives an image one host
  layout a launch. Fault in the model's renderer (`vmlab-hv-agx`).
- **C2. `sparse` on a load of a written image** (`sparse_resources`, 9
  cases, 9 alone). `the kernel of the launch at X: main offset X: smpi:
  sparse on a load of a written image`, 2 as a channel error. All are
  `shader_intrinsics.*_sparse_read.*` (`Residency comparison failed`).
  The translator refuses a residency query on an image load. Fault in
  the translator of kernels.
- **C3. Guest RCU stalls under long compute jobs** (`subgroups`,
  `reconvergence`, no failed case, the runner panics). The guest kernel
  logs `rcu_sched detected stalls` and a CPU that does not answer the
  NMI for 10 s, and the runner fails on the call traces
  (`tests/asahi/serial.rs:34`). Every case still gave a result. The
  calls of the GZ32x line in these runs took 24 to 36 s on one vCPU
  thread: `reconvergence.maximal.compute.nesting6.6.8` 36.0 s,
  `nesting6.2.6` 30.5 s, `subgroups.arithmetic.compute.subgroupmax_float`
  up to 30.0 s, `subgroupexclusivemul_i64vec4` 27.9 s. 16 jobs in
  `subgroups` passed the 10 s deadline of a job. The same happened with
  each group alone on the host. Fault: a job runs on the vCPU thread that
  rang the doorbell (GD35), so that CPU of the guest is held as long as
  llvmpipe runs the kernel. On lavapipe, a compute kernel of these
  groups is long enough for the guest to see a stall.
- **C4. `memory_model` message passing and write-after-read through
  `physbuffer` or workgroup memory** (6 cases, 6 alone). The cases fail
  with `Fail`. No line of vmlab-hv except the start's first-build line.
  All use `atomicwrite` with a fence, `payload_local` or
  `guard_local` in a buffer by device address (`physbuffer`) or in
  workgroup memory, in a fragment or a compute shader. A wrong result,
  not a refusal. First look: the model's atomics or barriers on a
  buffer by address or on local memory.
- **C5. A render pass of 2 samples that llvmpipe does not give every
  colour framebuffer** (`draw` 1, `glsl` 2, 3 alone). `a render pass of
  N samples, which llvmpipe ... does not give every colour framebuffer
  (GZ26b2c)`, then `a texture of R8G8B8A8_UNORM of N samples, which
  llvmpipe ... has no host image of`. A known limit of the host on
  lavapipe (GZ26b2c), not seen on RADV. Cases:
  `draw.dynamic_rendering.primary_cmd_buff.multiple_interpolation.separate.no_sample_decoration.2_samples`,
  `glsl.derivate.dfdyfine.fbo_msaa2.vec3_highp`,
  `glsl.builtin_var.fragcoord_msaa_input.2_bit_no_sample_shading_centroid_interpolation`.
- **C6. Sparse memory aliasing** (`sparse_resources`, 5 cases, 2 alone).
  `image_sparse_memory_aliasing.*` fails with `Failed` and no line of
  vmlab-hv. `2d.rg16_snorm.503_137_1` and `2d.rgba8_snorm.503_137_1`
  fail alone, the other three pass alone. First look: the contents of
  memory bound to two sparse images, and in one start also what an
  earlier case left in that memory.
- **C7. Transform feedback results** (3 cases, 3 alone).
  `simple.draw_outside_endqueryindexed_streamid_0_1_131072` (item 1
  received 0, expected 1), `simple.winding_triangle_list_10_ptsz`
  (vertex data) and `simple_fast_gpl.xfb_pointsize_4_512` (item 2
  received 0, expected 6.10352e-05). No line of vmlab-hv. First look: the
  model's transform feedback writes (counters and the point size).
- **C8. Quad and shuffle instructions in a fragment program, refused**
  (`subgroups`, 2 cases, 2 alone). The known GX15 refusal (MD18: GQ13 O1):
  `clustered.graphics.subgroupclusteredadd_uint8_t` and
  `quad.graphics.subgroupquadbroadcast_nonconst_bvec3`.
- **C9. An occlusion query of a draw that writes a spilled render target
  by address** (`query_pool.concurrent_queries.primary_command_buffer`,
  1 case, 1 alone). `Query result verification failed`, with the GZ26b4
  line: the renderer draws such a draw a primitive at a time.
- **C10. One case each, no line of vmlab-hv** (2 cases, 2 alone).
  `ycbcr.conversion.g8_b8_r8_3plane_420_unorm.chroma_reconstruction.linear.default_linear_midpoint_cosited_tiling_linear`
  (`Result comparison failed`): first look, the linear filter of a
  3-plane 4:2:0 image with cosited chroma in the model's sampler.
  `info.device_extensions` (`VK_KHR_swapchain_maintenance1 is missing
  dependency`): a fact of the guest driver, which states
  `KHR_swapchain_maintenance1` without one that it depends on. No fault
  of vmlab-hv.

Not a cause: the 24 InternalError of `wsi`
(`wsi.headless.maintenance1.*`, `setVisible() called on window not
supporting it`) are of `deqp-vk`'s headless platform, and the 6
`multiview` failures (`*.15_15_15_15`, `Fail`) and 3 of C6 pass one
start a case. In one start they depend on the cases before them.

### Commands

On helios, as vmlab, `measure/gz33d/setup.sh` (`b2217-setup.sh`) clones
the branch into `b2217/src`, copies the assets and builds the image
again. Then:

```
b2217-run.sh geometry multiview ...     # measure/gz33d/run.sh, the sample of each group
b2217-rerun.sh sparse_resources ...     # measure/gz33d/rerun.sh, the failures one start a case
python3 hv/docs/plans/phase-asahi/measure/gz33d/summary.py \
  hv/docs/plans/phase-asahi/measure/gz33d/[a-q]*.txt.gz ...
```

`measure/gz33d/cases.txt.gz` lists the 5,812 cases of the sample.

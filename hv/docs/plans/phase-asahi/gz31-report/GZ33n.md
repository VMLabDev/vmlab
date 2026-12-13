## GZ33n: the GZ31 sample and the open causes of GZ33d on RADV, on `next` (card #2244)

Codes `H1` to `H6` and `K1` to `K9` are new and belong to this section.
No model code changed. No Apple file is in the repo or in CI (C2).

**Result.** All of the GZ31 sample ran on RADV: 33,818 cases of 15
lists, the same cases as GZ32n and GZ32o. **No case went back from Pass
on RADV.** 630 cases of the sample had Fail as their last RADV record.
558 of them pass now, and the other 72 still fail. Each of the 72 fails
again in a start of `deqp-vk` of its own, with the same first line of
vmlab-hv. 61 of the 72 are one cause, GD18's probe in
`binding_model.descriptorset_random` (K1). Of the 17 GZ33d cases of C4,
C6, C7, C9 and C10, 14 pass on RADV. The 2 fragment cases of C4 fail
with no line of vmlab-hv (K8), and `info.device_extensions` is a fact
of the guest driver (K9). The longest call of the GZ32x line was 15.365
s, past the 15 s of GQ19's O2 (H6).

### How it ran

- **H1. Where.** On helios on 2026-12-14, 05:34 to 08:07, in the work
  folder `/home/vmlab/src/stc/b2244`, on the code at `677a84b64` (`next`
  at the start of the card), on RADV `renderD129` with the RADV ICD
  alone, under `win3d-gpu-AMD1.lock` with `timeout 1800` for each run
  (`measure/gz28/run.sh`). 62 runs, each run is one hold of the lock. The
  longest run took 288 s of wall time. No device was lost, and no log
  names a lost device or an Xid. The assets are a copy of
  `/home/vmlab/src/stc/gpu-assets`. The image of `deqp-vk` was built
  again in the copy with GZ33d's case lists (`hv/scripts/asahi-deqp-vk.sh`),
  because `gpu-assets` does not have them yet.
- **H2. The sample.** Each list ran at the rate and from the start of its
  baseline, as GZ32n's N1 and GZ32o's T1 give them: `api`, `memory`,
  `ssbo`, `ubo`, `rasterization`, `fragment_operations` and `clipping` at
  one case in 20, `image`, `synchronization`, `binding_model`,
  `renderpasses`, `renderpasses.dynamic_rendering` and `robustness` at one
  in 40, `spirv_assembly` at one in 80 and `pipeline.monolithic` at one in
  200. A list was split into streams at a multiple of its rate (`api` at
  one in 80 from 0, 20, 40 and 60, `image` and `binding_model` at one in
  80 from 0 and 40, `pipeline.monolithic` at one in 400 from 0 and 200),
  which is the same set of cases. Each stream ran in slices of 200 to
  1,400 cases, each slice in one start of `deqp-vk` (`GZ28_BATCH=0`,
  GZ31x). The streams ran one after the other, never side by side. The
  queue is `measure/gz33n/queue.txt`, run by `measure/gz33n/queue.sh`
  (`b2244-queue.sh` on helios), and each line by `measure/gz33n/run.sh`.
- **H3. The causes of GZ33d.** The 17 cases of C4, C6, C7, C9 and C10
  (`measure/gz33n/names-c.txt`) ran first, one start of `deqp-vk` a case
  (`GZ28_BATCH=1`), as GZ33d's rerun did.
- **H4. The failures alone.** The 72 failures of the sample
  (`measure/gz33n/names-fail.txt` and `names-fail-api.txt`) ran again one
  start a case. All 72 fail again, and each case's first line of
  vmlab-hv alone is the same as in its start of many.
- **H5. The records.** A case's last RADV record is the last result of
  the RADV files of `measure/gz33n/compare.py`: the baselines of GZ31,
  GZ31f, GZ31g and GZ31h, then the RADV runs of the cards since (GZ31a to
  GZ31j, GZ31w, GZ32a, GZ32p). Its lavapipe record is GZ32n, GZ32o or
  GZ33d, the run alone over the run in a start of many. The first line of
  vmlab-hv leaves out the WARN of a long call (`one call on the thread
  ...`), which names a time and not a fault (D5 of GZ33d). Every slice gave
  a result for every case: no `NoResult`, no `@N` line and no `@C` line.
- **H6. The longest calls of the GZ32x line.** 117 calls took more than 1
  s, in 111 cases. Only one took more than 6.8 s. Its job took 15.37 s
  on the host, past its deadline of 10 s (GZ32w), and the case still
  passed. That is the signal that GQ19's O2 names for GZ32y: a call past
  15 s in a rerun.

  | Call | Jobs | Thread | Case | Result |
  |---|---|---|---|---|
  | 15.365 s | 2 | vcpu-5 | `binding_model.descriptorset_random.sets8.unifindexed.ubolimitlow.sbolimitlow.sampledimghigh.outimgtexlow.noiub.uab.frag.noia.0` | Pass |
  | 6.765 s | 2 | vcpu-5 | `binding_model.descriptorset_random.sets4.unifindexed.noubo.sbolimitlow.sampledimglow.storageimghigh.iublimitlow.nouab.frag.ialimitlow.0` | Pass |
  | 5.795 s | 1 | vcpu-6 | `binding_model.buffer_device_address.set3.depth3.basessbo.convertchecku64.nostore.single.scalar.comp` | Pass |
  | 4.513 s | 2 | vcpu-2 | `image.host_image_copy.large_images.memory_to_image_r10x6_unorm_pack16_4096_4096` | Pass |
  | 4.255 s | 2 | vcpu-6 | `binding_model.descriptorset_random.sets8.dynindexed.noubo.nosbo.sampledimghigh.outimgonly.noiub.uab.frag.noia.0` | Pass |
  | 4.196 s | 2 | vcpu-6 | `binding_model.descriptorset_random.sets8.unifindexed.noubo.nosbo.sampledimghigh.outimgonly.noiub.uab.frag.noia.0` | Pass |
  | 4.028 s | 1 | vcpu-4 | `ssbo.corner_case.long_shader_bitwise_and` | Pass |
  | 3.897 s | 1 | vcpu-6 | `binding_model.buffer_device_address.set3.depth3.basessbo.load.nostore.single.scalar.comp` | Pass |
  | 3.794 s | 1 | vcpu-4 | `ssbo.phys.layout.unsized_struct_array.per_block_buffer.scalar_instance_array_comp_access_store_cols` | Pass |
  | 3.621 s | 1 | vcpu-6 | `ssbo.phys.layout.3_level_array.std430.mat4` | Pass |

### Went back from Pass on RADV

None. Of the 32,647 cases of the sample with a RADV record, none that
passed there fails now. The 1,171 without one are 500 of `api` (N4 of
GZ32n: GZ31's sample of `copy_and_blit.core.blit_image` is at other
offsets) and 671 of `spirv_assembly`, whose sample at one in 80 was
recorded on lavapipe only (GZ31q). Against lavapipe, 1 case passes there
and fails here (`rasterization.primitives.no_stipple.bresenham_lines_with_adjacency_wide`,
K6), and 335 fail there and pass here, the limits of llvmpipe that GZ32n
and GZ32o name (2 samples, `R8_SRGB` and `R8G8_SRGB`).

### The sample

The case time is the sum of `@T` and `@S` (host time, the build and the
boot not counted). The wall time is that of the runs, with the build, the
boot and the wait for the lock.

| List | Cases | Pass | Fail | NotSupported | Case time | Wall time | RADV: Fail to Pass | No RADV record | lavapipe: Pass there, not here | lavapipe: Pass here, not there |
|---|---|---|---|---|---|---|---|---|---|---|
| api | 16,112 | 5,333 | 2 | 10,777 | 11.8 min | 43 min | 42 | 500 | 0 | 214 |
| pipeline.monolithic | 1,491 | 647 | 1 | 843 | 2.4 min | 17 min | 15 | 0 | 0 | 23 |
| image | 3,395 | 1,377 | 1 | 2,017 | 3.0 min | 16 min | 158 | 0 | 0 | 0 |
| memory | 314 | 247 | 0 | 67 | 0.4 min | 2 min | 0 | 0 | 0 | 0 |
| ssbo | 612 | 609 | 0 | 3 | 2.9 min | 4 min | 0 | 0 | 0 | 0 |
| ubo | 662 | 501 | 0 | 161 | 0.8 min | 2 min | 0 | 0 | 0 | 0 |
| binding_model | 3,662 | 2,133 | 67 | 1,462 | 10.9 min | 26 min | 215 | 0 | 0 | 3 |
| synchronization | 1,621 | 361 | 0 | 1,260 | 1.8 min | 7 min | 61 | 0 | 0 | 0 |
| spirv_assembly | 771 | 356 | 0 | 415 | 1.0 min | 3 min | 0 | 671 | 0 | 0 |
| renderpasses | 1,300 | 711 | 0 | 589 | 2.3 min | 5 min | 25 | 0 | 0 | 37 |
| renderpasses.dynamic_rendering | 686 | 386 | 0 | 300 | 2.2 min | 4 min | 10 | 0 | 0 | 58 |
| robustness | 2,414 | 198 | 0 | 2,216 | 1.1 min | 5 min | 16 | 0 | 0 | 0 |
| rasterization | 754 | 157 | 1 | 596 | 0.4 min | 2 min | 2 | 0 | 1 | 0 |
| fragment_operations | 8 | 5 | 0 | 3 | 0.1 min | 1 min | 0 | 0 | 0 | 0 |
| clipping | 16 | 16 | 0 | 0 | 0.2 min | 1 min | 14 | 0 | 0 | 0 |
| **all** | 33,818 | 13,037 | 72 | 20,709 | 41.2 min | 137 min | 558 | 1,171 | 1 | 335 |

No result changed between Pass and NotSupported against the RADV
record. The 558 that pass now were last recorded as Fail in GZ31h's
`binding_model` (215), GZ31g's `image` (158) and `synchronization`
(61), GZ31c's `api` (34), GZ31h's `renderpasses` (25), `robustness`
(16) and `renderpasses.dynamic_rendering` (10), GZ31f's
`pipeline.monolithic` (15), `clipping` (14) and `rasterization` (2), and
GZ31e's `c6-rerun` (8).

### The causes of GZ33d on RADV

None of the 17 cases has a RADV record: GZ33d ran on lavapipe, and
GZ33k (#2235) ran C1, C2, C3 and C5 only. The lavapipe record is GZ33d's
run alone, where all 17 failed.

| Cause of GZ33d | Cases | Pass on RADV | Fail on RADV | First line of vmlab-hv on RADV |
|---|---|---|---|---|
| C4, `memory_model` `write_after_read` (compute) | 4 | 4 | 0 | |
| C4, `memory_model` `message_passing` `...guard_local.physbuffer.frag` | 2 | 0 | 2 | (none), `Fail` |
| C6, `image_sparse_memory_aliasing` | 5 | 5 | 0 | |
| C7, `transform_feedback` | 3 | 3 | 0 | |
| C9, `query_pool.concurrent_queries.primary_command_buffer` | 1 | 1 | 0 | |
| C10, `ycbcr` 3-plane 4:2:0 linear cosited | 1 | 1 | 0 | |
| C10, `info.device_extensions` | 1 | 0 | 1 | (none), `Extension VK_KHR_swapchain_maintenance1 is missing dependency` |

The fixes since GZ33d are GZ33f (C6), GZ33g (C4), GZ33h (C7) and GZ33i
(C9, C10). Their cards ran on lavapipe. GZ33g's G6 (the order of the
SIMD groups of a kernel with an exchange) holds on RADV too. Its G7 (a
fragment shader's memory barrier is also an atomic) is the fix for
lavapipe, which removes the barriers of a fragment shader. On RADV the 2
fragment cases still fail (K8).

### The causes of the failures

One cause a line, by the first line of vmlab-hv alone (H4), with the
count of the sample. Every one of the 72 failed in its last RADV record
too, and all but K6 fail on lavapipe too. The lines are in
`measure/gz33n/<list>.txt.gz`, `<list>-<every>-<from>.txt.gz` (the
streams) and `rerun.txt.gz` (H4).
`python3 measure/gz33n/compare.py measure <depth> <files>` makes the
tables.

- **K1. GD18's probe loads zero where a draw computes a descriptor's
  offset from a value it loaded** (61, all `binding_model.descriptorset_random`,
  45 of `sets4` and 16 of `sets8`). `the renderer: draw N: rung N of GD18
  (GX16): N key(s) at a N-bit descriptor offset below zero, the first X of
  the sample at byte N of the main part: an offset the program computes
  from a value it loaded at a computed offset, which the probe loads as
  zero (the real draw loads what the descriptor holds), so the probe's
  keys are not the draw's; the table is not read`, as a channel error.
  By where the first key is: `sample` of the main part 43 of draws and 3
  of kernels, `sample` of the preamble 6 of draws and 1 of a kernel,
  `imgw` of the main part 3 of draws and 3 of kernels. 2 more have
  `GX16: draw N took N sample(s) of textures at computed offsets its
  probe did not see (rung N of GD18): they gave zero`. Fault in the model
  (GD18's probe, `vmlab-hv-agx`).
- **K2. A texture descriptor at a computed offset that does not decode**
  (4, `binding_model.descriptorset_random`). `computed texture N: a
  Texture whose Channels is X, which has no name in Channels` (2 of draws,
  1 of a kernel) and `a Texture with bits X of byte N set, which no field
  has` (1 of a kernel). Like K1, a descriptor read at an offset the
  program computes. First look: a read at the wrong offset, with K1.
- **K3. A written image by a PBE descriptor at a computed offset, linear
  with mipmaps** (2, `binding_model.descriptorset_random`). `the fragment
  shader at X: the PBE descriptor at a computed offset at X: a written
  image: a linear image with mipmaps`. A refusal of the model by name.
- **K4. Sample locations set by the program** (1,
  `pipeline.monolithic.multisample.sample_locations_ext.draw.stencil.samples_4.separate_renderpass_load_op_clear_dynamic_secondary_cmd_buf`).
  `the renderer draws only the standard locations, with no
  VK_EXT_sample_locations on the host (GH16, GX18)`. Known refusal.
- **K5. An image of `e5b9g9r9_ufloat_pack32`, no line of vmlab-hv** (2).
  `api.copy_and_blit.core.image_to_image.all_formats.color.2d_to_2d.b10g11r11_ufloat_pack32.e5b9g9r9_ufloat_pack32.optimal_general`
  (`CopiesAndBlitting test`), the copy that E2 of GZ31e left as not
  found, and `image.queue_transfer.2d.16x15x16.e5b9g9r9_ufloat_pack32`
  (`Transfer queue test`). First look: the bits of an `e5b9g9r9` image
  written or copied by a kernel.
- **K6. Wide Bresenham lines with adjacency on RADV** (1,
  `rasterization.primitives.no_stipple.bresenham_lines_with_adjacency_wide`,
  `Incorrect rasterization`, no line of vmlab-hv). It failed on RADV in
  GZ31f too, and passes on lavapipe (GZ32o). First look: how the model
  draws a wide line on a host whose line rasterization differs.
- **K7. A socket pair in the guest** (1,
  `api.external.memory.opaque_fd.suballocated.device_only.send_over_socket`,
  `Failed to create socket pair at vktApiExternalMemoryTests.cpp`). A fact
  of the guest's userland in the image, not of vmlab-hv.
- **K8. C4's fragment cases on RADV** (the 2 `memory_model.message_passing.ext.u32.*.atomic_fence.atomicwrite.device.payload_local.buffer.guard_local.physbuffer.frag`
  of GZ33d, `Fail`, no line of vmlab-hv). They pass on lavapipe after
  GZ33g. First look: the order of a load by address after the guard in a
  fragment shader on RADV, where G4 of GZ33g found the cause on lavapipe.
- **K9. `info.device_extensions`** (C10 of GZ33d). The guest driver states
  `KHR_swapchain_maintenance1` without one it depends on. No fault of
  vmlab-hv.

For the leader to card: K1 with K2 (63 cases, one look at GD18's probe of
a computed descriptor offset), K8, K5, K6 and K3. K4 is a known refusal,
and K7 and K9 are not faults of vmlab-hv. H6 is GQ19's O2 signal for
GZ32y.

### Commands

On helios, as vmlab, `measure/gz33n/setup.sh` (`b2244-setup.sh`) clones
the branch into `b2244/src`, copies the assets and builds the image of
`deqp-vk` again. Then:

```
b2244-queue.sh                    # measure/gz33n/queue.sh: the lines of b2244/queue.txt, one run of run.sh each
b2244-run.sh <tag> <list> <from> <count> <every> [<names> [<batch>]]
python3 hv/docs/plans/phase-asahi/measure/gz33n/compare.py \
  hv/docs/plans/phase-asahi/measure 0 hv/docs/plans/phase-asahi/measure/gz33n/api-80-*.txt.gz ...
```

`measure/gz33n/runs.txt` lists every run with its exit status, wall
time, commit and output file.

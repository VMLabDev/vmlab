## GZ33k: the GZ33d sample on RADV, C3 and C5, and C1 and C2 again (card #2235)

Codes `K1` to `K7` belong to this section. Its sources are C3 and C5 of
GZ33d (#2217) and the fixes of GZ33e (#2224) and GZ33f (#2225). No model
code changed. No Apple file is in the repo or in CI (C2).

**Result.** On RADV no call of the GZ33d sample of `subgroups` and
`reconvergence` comes near the job deadline of GZ32w: the longest is
5.6 s (36.0 s on lavapipe), no call passes 10 s or 15 s, no job is
answered past its deadline, the guest logs no stall, and the runner
passes. The results are those of lavapipe, case for case. The 3 cases of
C5 pass on RADV. The 45 cases of C1 and C2 pass on RADV, in one start of
`deqp-vk` and one start a case. No case fails only on RADV.

### How it ran

- **K1. Where.** On helios on 2026-12-14 (host time, UTC+10), 03:52 to
  04:05, in the work folder `/home/vmlab/src/stc/b2235`, on the code at
  `d69d2ba83` (`next` at `0feb57d51` and the helpers of this card). The
  host GPU is `renderD129`, the AMD iGPU of the Ryzen 9 9950X (PCI
  `1002:13c0`, `amdgpu`), which vmlab-hv names "RADV
  RAPHAEL_MENDOCINO", through RADV's ICD alone (`vulkan-radeon` and `mesa`
  26.2.6-1, `vulkan-icd-loader` 1.4.363.0-1.1). Each run held
  `win3d-gpu-AMD1.lock` through `measure/gz28/run.sh`, under its
  `timeout 1800`. No run waited for the lock. The longest hold was 172 s
  (`reconvergence`), all six together 7.3 minutes. No Xid and no lost
  device.
- **K2. The assets.** A copy of `/home/vmlab/src/stc/gpu-assets`, with
  the image of `deqp-vk` built again in the copy
  (`hv/scripts/asahi-deqp-vk.sh`) for the case lists of GZ33d, which
  `gpu-assets` does not have yet. The CTS build in the copy was reused.
- **K3. The runs.** `measure/gz33k/run.sh` (`b2235-run.sh` on helios)
  runs `measure/gz28/run.sh` on RADV. Slice 1 is the sample of GZ33d
  (D2): `subgroups` one case in 131 and `reconvergence` one in 21, from
  case 0, one start of `deqp-vk` a group (`GZ28_BATCH=0`), as GZ33d ran it.
  Slice 2 is the 3 cases of C5 (`measure/gz33k/names-c5.txt`) one start
  a case, as GZ33d's rerun ran them. Slice 3 is the 36 cases of C1
  (`gz33e/names-c1.txt`) and the 9 of C2 (`gz33f/names-c2.txt`) together
  (`names-c1c2.txt`), once in one start and once one start a case. Every
  run gave every case a result, no line was cut by the guest kernel, and
  each run's test passed.
- **K4. The tables.** `python3 measure/gz33k/calls.py <files>` gives a
  run's results, its long calls with their case, the counts past 10 s
  and 15 s, the jobs past the deadline, the guest kernel's stall lines
  and each failed case with its first line. A call is counted from the
  GZ32x line, which only a call over 1 s has. The lines are in
  `measure/gz33k/radv-<run>.txt.gz`. The lavapipe columns are
  `calls.py` over `gz33d/<group>.txt.gz`.

### Slice 1: `subgroups` and `reconvergence` (C3)

| | `reconvergence`, lavapipe | `reconvergence`, RADV | `subgroups`, lavapipe | `subgroups`, RADV |
|---|---|---|---|---|
| Cases | 298 | 298 | 300 | 300 |
| Pass / Fail / NotSupported | 298 / 0 / 0 | 298 / 0 / 0 | 96 / 2 / 202 | 96 / 2 / 202 |
| Case time | 9.6 min | 2.5 min | 11.3 min | 1.0 min |
| Calls over 1 s | 139 | 4 | 64 | 10 |
| Calls over 10 s | 3 | 0 | 16 | 0 |
| Calls over 15 s | 2 | 0 | 15 | 0 |
| Jobs past the deadline (10 s) | 3 | 0 | 16 | 0 |
| Longest call | 36.0 s | 5.6 s | 30.0 s | 1.8 s |
| Guest stall lines | 8 | 0 | 67 | 0 |
| The runner | panics (`serial.rs:34`) | passes | panics | passes |

- **K5. The longest calls, the same cases.** On RADV:
  `reconvergence.maximal.compute.nesting6.6.8` 5.555 s (36.0 s on
  lavapipe), `nesting6.2.6` 4.657 s (30.5 s),
  `subgroup_uniform_control_flow_elect.compute.nesting2.0.25` 1.510 s and
  `maximal.compute.nesting5.1.9` 1.352 s (11.7 s). In `subgroups`:
  `arithmetic.compute.subgroupexclusivemul_i64vec4` 1.768 s and 1.746 s
  (27.9 s), `vote.graphics.subgroupallequal_float16_t` 1.493 s (2 jobs)
  and `ballot_broadcast.compute.subgroupbroadcast_nonconst_u8vec4`
  1.248 s and 1.175 s. `arithmetic.compute.subgroupmax_float`, whose
  calls took up to 30.0 s on lavapipe, has no call over 1 s on RADV. The
  longest call is 6.5 times shorter in `reconvergence` and 17 times in
  `subgroups` (30.0 s against 1.8 s), and the case time of the groups 3.8
  and 11 times. On RADV, C3 does not occur in this sample: the guest
  sees no stall because no call holds a vCPU near 10 s. The fault of C3
  (a job runs on the vCPU thread that rang the doorbell, GD35) is still
  in the code. A kernel 2 times longer than `nesting6.6.8` would pass
  the deadline on RADV as well.
- **K6. The same lines on both.** The 2 failures of `subgroups` are C8
  of GZ33d on both, with the same first line (`quad`/`shuffle`: an
  instruction of the quad in a fragment program, refused, GX15). The
  guest kernel's 81 channel errors of pipe type 1 in `subgroups` and the
  2 of pipe type 2 in `reconvergence` (`Error type: Aborted`) are on
  both. In one start they go with the last case (D5 of GZ33d) and come
  from earlier ones: the GX15 refusals of `subgroups`, and in
  `reconvergence` the refused launch of
  `subgroup_uniform_control_flow_elect.compute.nesting4.7.10` ("a thread
  of the launch ... ran past its 8388608 steps of one submission
  (#1882)", once on RADV, twice on lavapipe, which had a smaller budget
  the second time). That case passes on both.

### Slices 2 and 3: C5, C1 and C2

| Cases | GZ33d, lavapipe, one start | GZ33d, lavapipe, alone | after the fix, lavapipe | RADV, one start | RADV, one start a case |
|---|---|---|---|---|---|
| C5: `draw...no_sample_decoration.2_samples` | Fail | Fail | (no fix) | | Pass |
| C5: `glsl.derivate.dfdyfine.fbo_msaa2.vec3_highp` | Fail | Fail | (no fix) | | Pass |
| C5: `glsl.builtin_var.fragcoord_msaa_input.2_bit_no_sample_shading_centroid_interpolation` | Fail | Fail | (no fix) | | Pass |
| C1: `image_sparse_residency.mutable.*` (36) | 36 Fail | 36 Fail | 36 Pass (GZ33e, both ways) | 36 Pass | 36 Pass |
| C2: `shader_intrinsics.*_sparse_read.*` (9) | 9 Fail | 9 Fail | 9 Pass (GZ33f, alone) | 9 Pass | 9 Pass |

- **K7. No line but the start's.** In slices 2 and 3 the only WARN of
  vmlab-hv is one call of 1.2 to 1.8 s in each run, the first build of a
  pipeline (A1 of GZ33a). The C5 lines of lavapipe (GZ26b2c: "a render
  pass of N samples, which llvmpipe ... does not give every colour
  framebuffer") do not appear on RADV: C5 is the host limit of lavapipe
  that GZ33d named it. The guest kernel logs no channel error and no
  stall in either slice.

### What stays

- GQ19 (row GZ32y, the renderer on a thread of its own): on RADV the
  sample's longest call is 5.6 s, so the stall of C3 is a lavapipe fact
  in this sample. The fault behind it stays (K5).
- C4, C6 to C10 of GZ33d were not run on RADV. The card did not ask for
  them.

### Commands

On helios, as vmlab, `b2235-setup.sh` (`measure/gz33k/setup.sh`) makes
the work folder, the clone of the branch, the copy of the assets and the
image of `deqp-vk`. Then, with the names files copied into `b2235/`:

```
b2235-run.sh s1-reconvergence reconvergence 21
b2235-run.sh s1-subgroups subgroups 131
b2235-run.sh s2-glsl glsl 1 names-c5.txt 1
b2235-run.sh s2-draw draw 1 names-c5.txt 1
b2235-run.sh s3-batch0 sparse_resources 1 names-c1c2.txt 0
b2235-run.sh s3-batch1 sparse_resources 1 names-c1c2.txt 1
python3 hv/docs/plans/phase-asahi/measure/gz33k/calls.py \
  hv/docs/plans/phase-asahi/measure/gz33k/radv-*.txt.gz \
  hv/docs/plans/phase-asahi/measure/gz33d/{reconvergence,subgroups}.txt.gz
```

## GZ32a: the device time of a render at its whole budget on RADV (GU25, GR25), and S5 on RADV (V13, card #2142)

Codes `A1` to `A8` belong to this section. Its sources are Y7 to Y9 of
GZ31y, V13 of GZ31v, and GU25, GR25 and GQ16 of `GS1-GPU.md`. No Apple
file is in the repo or in CI (C2). The cases ran on the host GPU,
`renderD129` (RADV `RAPHAEL_MENDOCINO`, Mesa and `vulkan-radeon`
26.2.6-1, `vulkan-icd-loader` 1.4.363.0-1.1, kernel 7.3.1), each run
under `flock win3d-gpu-AMD1.lock` with `timeout 1800`, through
`measure/gz28/run.sh` with RADV's ICD alone. No device was lost: no line
of any run names a lost device, a ring timeout or an Xid, and every case
gave a result.

- **A1. What changed.** `VMLAB_HV_AGX_RENDER_STEPS`
  (`cdm::RENDER_STEPS_ENV`, `cdm::pinned_render_steps`), read by
  vmlab-hv when the renderer opens its device, pins the budget of a
  render's steps for a measurement: every render runs under that many
  steps (held to 1 and `MAX_RENDER_STEPS`) and `next_budget` does not
  size it. Unset, as in every machine vmlab starts, nothing changes. A
  value that is not a count is warned about and pins nothing. The card
  named `set_step_budget`, but that setter is a kernel thread's, and it
  and `set_render_steps` exist in unit tests only, which do not run
  dEQP. Test:
  `cdm_tests::a_pinned_render_budget_is_a_count_of_steps_within_the_renders_most`.
  `MAX_RENDER_STEPS`, `MAX_THREAD_STEPS`, `SUBMISSION_BOUND_NS` and
  `next_budget` do not change.
- **A2. What ran (GU25).** The 37 `type.*_frag` cases of R1 of GZ31y by
  name (`measure/gz32a/names-37.txt`), on helios on 2026-12-13, work
  folder `/home/vmlab/src/stc/b2142`, code at `9e843877a`, the debug
  lines of `apple::agx::vulkan` on. One run a budget, one machine a run,
  and one start of `deqp-vk` a case (`GZ28_BATCH=1`), with the budget
  pinned at 1, 2, 4, 6 and 8 tenths of 2^32 steps and then at the whole
  2^32. A case went on to the next budget while its render was refused
  and no render of it had passed `SUBMISSION_BOUND_NS` (100 ms) on the
  device. A case whose render passed was not raised further, because a
  render that passes takes the same steps under any larger budget. The
  run at the whole budget took all 37 again. The six runs took 729 s at
  most, each under one hold of the lock. The lines are in
  `measure/gz32a/radv-budget-<n>-tenths.txt.gz`. A first run of the 37
  in one start of `deqp-vk` gave the same steps, but there the host's
  lines of a render reach the `.txt` one case late, so its lines are
  not used.
- **A3. 30 of the 37 pass at the whole budget on RADV, and 7 are still
  past it**: the same 30 and 7 as on lavapipe (Y5), each of the 7
  refused by the render's count. Every case that passes counts the same
  steps as on lavapipe, to the step. RADV gives no other result than
  lavapipe for any of the 37: each case that passes there passes here.
- **A4. No render passed `SUBMISSION_BOUND_NS` on RADV**, at any budget,
  so the rule that stops the raising never stopped a case. The renders
  that pass at the whole budget took 5.9 ms to 57.5 ms on the device
  (`vec2.i64.clamp_frag`, 2,648,702,976 steps). A render refused at its
  whole budget of 2^32 steps took 54.5 ms to 75.3 ms (the `vec4` insert
  cases of 16 bits): about 57 to 79 million steps a millisecond in
  8,192 fragments. A render refused at a budget took close to the time
  in proportion to that budget, from 3.9 to 7.4 ms at a tenth. This is
  GU25's first half on RADV. Lavapipe took 6 to 62 times as long for
  the same renders (Y7: 108 ms to 1,432 ms).
- **A5. The host's time of a render** is its device's time and under
  1.5 ms more, except the first render of a start of `deqp-vk`, which
  took 440 ms to 677 ms on the host for under 58 ms on the device:
  RADV's start-up of the device (G16 of GZ27i). `next_budget` takes the
  device's time (#1928), so the start-up sizes no budget.
- **A6. GR25 and Y9: `next_budget` need not size the budget down after a
  slow render that passes on RADV.** It leaves the budget after a render
  that passes in more than half the bound, and doubles it after one in
  less. On RADV no render that passes can take longer than a render that
  takes the whole budget, and the longest of those was 75.3 ms, under
  the bound. The 12 times the bound of Y9 is lavapipe's alone. And a
  refusal at the whole budget sizes the next budget to 2^32 × 100 ms
  over 54.5 to 75.3 ms, more than 2^32, so it stays at 2^32: in one
  machine on RADV the budget does not fall from case to case as it did
  on lavapipe (Y6). Nothing in the code changed for this. The answer
  holds for these 37 renders of 8,192 fragments, whose steps are mostly
  arithmetic. A render whose steps are mostly accesses through the
  address table (about 9 ns a step, G2 of `GZ27-REPORT.md`) is slower a
  step and was not measured.
- **A7. For GQ16** (no card made): on RADV the 7 that need a render in
  parts are the 7 of lavapipe. Their whole budget took at most 75 ms, so
  on this GPU a render of 2^32 steps is bounded by `MAX_RENDER_STEPS`,
  not by the time of a submission. GU25's second half, one thread of a
  draw at 2^23 steps, is still not measured: no fragment of the 37
  reaches it (the most is 458,240 steps, Y5).
- **A8. V13: S5 on RADV.** The 22 cases of S5 (V1, the 18 `1d` storage
  and `cube_array` sampled images of `image_robustness`, the 2 of
  `pipeline_robustness.robustness2` and the 2 buffer cases of
  `robustness2`, `measure/gz32a/cases-s5.txt`) at `9e843877a`, which has
  V5's fix, on `renderD129`, one start of `deqp-vk` a case, the budget
  not pinned: **all 22 pass**, in 65 s. The lines are in
  `measure/gz32a/radv-s5-robustness.txt.gz`. The RADV failure of the 4
  buffer cases that V5 names did not occur.

The table of the 37. Each budget's cell is the render's result and its
time on RADV's device in ms; *–* is a budget not run, because the case
had passed under a smaller one. The budgets are 429,496,729,
858,993,459, 1,717,986,918, 2,576,980,377, 3,435,973,836 and
4,294,967,296 steps; the limit of the count is the budget in whole
chunks of 256 steps. *Steps at the full budget*: the render's count,
"past" where the count refused it. *Lavapipe*: the result and the device
time in ms at the full budget, from GZ31y's table.

| Case (`type.`) | 1/10 | 2/10 | 4/10 | 6/10 | 8/10 | Full budget | Steps at the full budget | Lavapipe (GZ31y) |
|---|---|---|---|---|---|---|---|---|
| `vec2.i16.bit_field_s_extract_offset8_count64_frag` | refused, 5.4 | pass, 9.7 | – | – | – | pass, 9.7 | 754,974,720 | Pass, 361.5 |
| `vec2.i32.bit_field_s_extract_offset64_count64_frag` | refused, 5.8 | pass, 10.0 | – | – | – | pass, 9.7 | 744,488,960 | Pass, 110.3 |
| `vec2.i64.bit_field_insert_offset8_count16_frag` | refused, 7.0 | refused, 14.4 | pass, 20.6 | – | – | pass, 20.7 | 1,199,570,944 | Pass, 183.7 |
| `vec2.i64.clamp_frag` | refused, 7.4 | refused, 17.5 | refused, 35.5 | refused, 53.1 | pass, 56.9 | pass, 57.5 | 2,648,702,976 | Pass, 363.4 |
| `vec2.i8.bit_field_insert_offset16_count16_frag` | refused, 3.9 | refused, 8.4 | pass, 9.6 | – | – | pass, 10.1 | 1,042,284,544 | Pass, 149.5 |
| `vec2.i8.bit_field_u_extract_offset64_count16_frag` | refused, 3.9 | pass, 7.3 | – | – | – | pass, 7.2 | 811,597,824 | Pass, 130.7 |
| `vec2.u16.bit_field_s_extract_offset8_count64_frag` | refused, 5.5 | pass, 10.2 | – | – | – | pass, 9.9 | 754,974,720 | Pass, 131.3 |
| `vec2.u32.bit_field_u_extract_offset32_count64_frag` | refused, 5.7 | pass, 9.7 | – | – | – | pass, 9.7 | 738,197,504 | Pass, 108.5 |
| `vec2.u64.bit_field_u_extract_offset16_count16_frag` | refused, 6.6 | refused, 13.9 | pass, 16.0 | – | – | pass, 16.2 | 979,369,984 | Pass, 161.9 |
| `vec2.u8.bit_field_s_extract_offset64_count8_frag` | refused, 4.0 | refused, 7.8 | pass, 7.7 | – | – | pass, 7.9 | 859,832,320 | Pass, 135.6 |
| `vec3.i16.bit_field_s_extract_offset32_count32_frag` | refused, 6.7 | refused, 12.8 | refused, 25.4 | pass, 26.0 | – | pass, 26.0 | 1,721,761,792 | Pass, 510.0 |
| `vec3.i16.div_frag` | pass, 5.8 | – | – | – | – | pass, 6.1 | 304,087,040 | Pass, 169.4 |
| `vec3.i16.shift_right_logical_shift32_frag` | pass, 5.9 | – | – | – | – | pass, 5.9 | 268,435,456 | Pass, 154.4 |
| `vec3.i32.bit_field_s_extract_offset16_count32_frag` | refused, 6.5 | refused, 12.9 | pass, 24.9 | – | – | pass, 24.6 | 1,709,178,880 | Pass, 197.0 |
| `vec3.i64.bit_field_insert_offset16_count8_frag` | refused, 4.8 | refused, 9.1 | refused, 22.2 | refused, 30.9 | refused, 45.3 | refused, 54.5 | 4,295,987,712 (past) | Fail, 344.6 |
| `vec3.i64.bit_field_u_extract_offset64_count8_frag` | refused, 4.7 | refused, 11.1 | refused, 22.0 | refused, 33.3 | pass, 43.2 | pass, 42.9 | 3,349,151,744 | Pass, 519.0 |
| `vec3.i64.sub_frag` | refused, 6.7 | pass, 8.1 | – | – | – | pass, 8.4 | 553,648,128 | Pass, 357.5 |
| `vec3.i8.bit_field_s_extract_offset8_count8_frag` | refused, 5.2 | refused, 10.7 | refused, 23.2 | pass, 27.0 | – | pass, 27.0 | 1,956,642,816 | Pass, 705.3 |
| `vec3.i8.shift_right_arithmetic_shift16_frag` | pass, 5.9 | – | – | – | – | pass, 6.2 | 306,184,192 | Pass, 379.2 |
| `vec3.u16.bit_field_s_extract_offset32_count32_frag` | refused, 6.7 | refused, 12.6 | refused, 25.5 | pass, 26.0 | – | pass, 25.8 | 1,721,761,792 | Pass, 660.3 |
| `vec3.u32.bit_field_s_extract_offset8_count32_frag` | refused, 6.5 | refused, 12.4 | refused, 24.5 | pass, 24.9 | – | pass, 24.8 | 1,721,761,792 | Pass, 363.8 |
| `vec3.u64.bit_field_s_extract_offset32_count8_frag` | refused, 4.7 | refused, 10.9 | refused, 22.3 | refused, 33.5 | pass, 43.4 | pass, 43.6 | 3,384,803,328 | Pass, 504.0 |
| `vec3.u64.sgreaterthanequal_frag` | refused, 6.5 | pass, 8.3 | – | – | – | pass, 8.3 | 559,939,584 | Pass, 347.0 |
| `vec3.u8.bit_field_s_extract_offset16_count64_frag` | refused, 4.8 | refused, 10.5 | refused, 23.0 | pass, 27.3 | – | pass, 27.4 | 2,004,877,312 | Pass, 702.8 |
| `vec3.u8.mod_frag` | pass, 9.7 | – | – | – | – | pass, 9.6 | 360,710,144 | Pass, 506.6 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | refused, 6.3 | refused, 12.1 | refused, 24.2 | refused, 42.5 | refused, 54.0 | refused, 75.3 | 4,296,015,872 (past) | Fail, 1390.5 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | refused, 6.1 | refused, 11.6 | refused, 23.3 | refused, 40.5 | refused, 51.8 | refused, 71.9 | 4,296,015,872 (past) | Fail, 576.3 |
| `vec4.i32.ulessthan_frag` | pass, 8.0 | – | – | – | – | pass, 8.2 | 343,932,928 | Pass, 306.4 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | refused, 5.0 | refused, 9.3 | refused, 22.6 | refused, 31.3 | refused, 45.7 | refused, 54.9 | 4,295,946,752 (past) | Fail, 523.3 |
| `vec4.i64.shift_right_arithmetic_shift8_frag` | refused, 5.8 | refused, 11.6 | pass, 12.2 | – | – | pass, 12.2 | 899,678,208 | Pass, 387.1 |
| `vec4.i8.bit_field_s_extract_offset32_count64_frag` | refused, 5.4 | refused, 10.9 | refused, 22.9 | refused, 36.2 | refused, 49.4 | pass, 55.9 | 3,753,902,080 | Pass, 1161.9 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | refused, 6.0 | refused, 12.1 | refused, 24.3 | refused, 42.3 | refused, 54.1 | refused, 75.3 | 4,296,015,872 (past) | Fail, 1431.6 |
| `vec4.u32.bit_field_s_extract_offset32_count16_frag` | refused, 5.7 | refused, 13.4 | refused, 27.1 | refused, 41.2 | pass, 50.0 | pass, 50.0 | 3,103,784,960 | Pass, 501.3 |
| `vec4.u32.min_frag` | pass, 8.1 | – | – | – | – | pass, 8.3 | 343,932,928 | Pass, 316.2 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | refused, 5.0 | refused, 9.8 | refused, 19.3 | refused, 28.7 | refused, 41.2 | refused, 60.5 | 4,296,770,048 (past) | Fail, 557.9 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | refused, 6.0 | refused, 10.9 | refused, 22.2 | refused, 40.8 | refused, 51.2 | refused, 66.6 | 4,296,125,440 (past) | Fail, 1340.5 |
| `vec4.u8.bitwise_and_frag` | pass, 8.8 | – | – | – | – | pass, 8.8 | 356,515,840 | Pass, 407.1 |

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_BATCH=1 VMLAB_HV_AGX_RENDER_STEPS=<steps> GZ28_DIR=<work folder> GZ28_NAMES=<names> GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
GZ28_BATCH=1 GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32a/cases-s5.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh robustness
```

On helios `b2142/b2142-level.sh <label> <steps> [<names>]` runs the
first for the names in `b2142/level-<label>.txt`, and `b2142-s5.sh` the
second.


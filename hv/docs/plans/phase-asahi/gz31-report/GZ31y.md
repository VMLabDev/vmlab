## GZ31y (design row GZ31s): the count of a render alone bounds the steps of its draws (card #2135)

Codes `Y1` to `Y9` belong to this section. Its source is the subsection
"The step budget of a draw that loops in every fragment" of `GS1-GPU.md`
(O6, GD28, GF53, GF54, GU24, GU25). The design calls the row GZ31s; the
board had used that name for #2125. No Apple file is in the repo or in CI
(C2). The cases ran on lavapipe only, in the container of MD15.

- **Y1. What changed (GD28).** `cdm::render_thread_budget`, the share of
  the render's budget by pixels, is gone with `Plan::counted_invocations`.
  Each thread of a draw that counts its steps takes
  `cdm::MAX_THREAD_STEPS` (2^23), and the render's count bounds the
  render (#1908). The two refusals keep their words: the count's ("the
  threads of draw N ran past the N steps of their render", #1908) and one
  thread's ("a thread of draw N ran past its N steps", #1889).
  `MAX_RENDER_STEPS`, `MAX_THREAD_STEPS`, `SUBMISSION_BOUND_NS` and
  `next_budget` do not change. The debug line of a render whose draws
  count their steps gains "N counted steps of a limit of N", and
  ", refused" when it was (GU24). A test may lower a thread's budget
  (`set_draw_thread_steps`).
- **Y2. Tests.** On the executor,
  `a_draw_of_few_fragments_is_bounded_by_its_render_not_by_a_share`
  (`translate/kernel_tests.rs`): the loop of 909 steps, refused at the old
  share of 500 steps, runs whole under 2^23 in 651 invocations and the
  652nd is stopped by the render's count. On a device,
  `a_draw_of_few_fragments_past_the_old_share_is_drawn_and_one_past_the_count_is_refused`
  (`render_tests.rs`): under a render budget of 500 steps a pixel the
  looping triangle is drawn, and sixteen layers of it are refused by the
  count, by name, with no refusal of one thread.
  `a_draw_whose_fragment_shader_loops_past_its_budget_is_refused_by_name`
  now lowers the budget of a thread, not of the render. In `cdm_tests.rs`,
  `a_thread_of_a_draw_takes_a_kernel_threads_most_and_the_count_bounds_the_render`
  and the rewritten
  `a_render_at_a_high_resolution_takes_no_more_steps_than_its_budget`.
  The device tests ran on llvmpipe (LLVM 23.1.5) in the container: the
  filter `loop` 9 passed, `few_fragments` 1 passed. The CI host has no
  Vulkan device, so there they return early.
- **Y3. What ran.** The 37 `type.*_frag` cases of R1 of GZ31q by name
  (`GZ28_NAMES`), on helios on 2026-12-12, work folder
  `/home/vmlab/src/stc/b2135`, code at `442ded88b`, lavapipe in the
  archlinux container (`vulkan-swrast` and `mesa` 26.3.1-3,
  `vulkan-icd-loader` 1.4.363.0-1), the debug lines of
  `apple::agx::vulkan` on. First all 37 in one machine, in 843 s. Then
  the 22 that the first run gave a budget below the full one, each alone
  in a machine of its own (three streams side by side), so that each ran
  at the full budget. The lines are in
  `measure/gz31/gz31y-lavapipe-one-machine.txt.gz` and
  `measure/gz31/gz31y-lavapipe-full-budget.txt.gz`. No case gave no
  result.
- **Y4. The fragments (GU24)** are 8,192 in each case, four triangles of
  2,048 (GF51): the counted steps of the 30 renders that passed all
  divide by 8,192 chunks of 256 steps (their greatest common divisor in
  chunks is 8,192), and every fragment of a case runs the same loop. The
  steps of a fragment below are the counted ones; each fragment also
  takes fewer than 256 steps that are not counted.
- **Y5. 30 of the 37 pass at the full budget**, against the 31 or 32 of
  GF53. The 7 others are refused by the render's count, none by a
  thread's budget, and no fragment came near 2^23 steps (the most is
  458,240). The 5 `vec4` insert cases are refused, as GF53 has it, and
  `vec2.i64.clamp_frag` passes at 323,328 steps a fragment. Two more are
  refused than GF53 estimated: `vec3.i64.bit_field_insert_offset16_count8`
  and `vec4.i64.bit_field_u_extract_offset16_count64`, each past 524,288
  steps a fragment, the full budget's share of 8,192 fragments.
- **Y6. In one machine the budget falls from case to case** (GF54). In
  the first run 14 of the first 15 cases passed at the full budget. The
  15th, `vec3.i64` insert, was refused by the count at 345 ms on the
  device, which sized the next budget to 1,246,395,476 steps. Each later
  refusal sized the next budget down again, to 68,781,824 steps at the
  lowest, and only 3 of the 22 cases after the first refusal passed. A refusal by the count has now taken the
  whole budget, as `next_budget` assumes, so the first cause of GF54 is
  gone. The second is not: lavapipe's device time includes its start-up
  (G16), for example 18.7 ms for 70.9 million steps and 145.2 ms for
  125.3 million in the same run.
- **Y7. No render stayed under `SUBMISSION_BOUND_NS` at the full budget
  on lavapipe.** The renders of the 37 at the full budget took 108 ms to
  1,432 ms on the device. A render that passes in more than half the
  bound leaves the budget as it is (`next_budget`), so the renders that
  passed, in 108 ms to 1,162 ms, did not size the budget down; only a
  refusal does. A render refused at its whole budget took 345 ms to
  1,432 ms (GU25, the first half, on lavapipe).
- **Y8. GQ15 and the device.** The board lead decided O1 (recorded in
  `GS1-GPU.md`). The card allows the check on `renderD129` only once
  every render stays under `SUBMISSION_BOUND_NS` on lavapipe, and by Y7
  none of the 37 did. So no case and no test ran on the host GPU, no lock
  was taken, and GU25 on RADV stays open: the device time of a render at
  its whole budget in 8,192 threads, and of one thread of a draw at 2^23
  steps, which none of the 37 reaches (Y5).
- **Y9. For the leader** (no card made). First, GZ31t (GQ16): 7 of the
  37 need a render in parts, 2 more than GF53 says. Second, GR25 seen on
  lavapipe: a render that passes in up to 12 times the bound leaves the
  budget. Whether that holds on RADV, and so whether `next_budget` should
  size the budget down after a slow render that passes, needs the check
  of Y8 under rules that allow it.

The table of the 37. *Steps*: the render's count, in steps. *A fragment*:
those steps over the 8,192 fragments. *Device*: the render's time on
lavapipe's device. The result and the device time are at the full budget
of 4,294,967,296 steps: from the first run for its first 15 cases, from
the runs of one case a machine for the other 22. *One machine*: the
result and the budget of that case in the first run.

| Case (`type.`) | Steps | A fragment | Device (ms) | Full budget | One machine |
|---|---|---|---|---|---|
| `vec2.i16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | 92,160 | 361.5 | Pass | Pass under 4,294,967,296 |
| `vec2.i32.bit_field_s_extract_offset64_count64_frag` | 744,488,960 | 90,880 | 110.3 | Pass | Pass under 4,294,967,296 |
| `vec2.i64.bit_field_insert_offset8_count16_frag` | 1,199,570,944 | 146,432 | 183.7 | Pass | Pass under 4,294,967,296 |
| `vec2.i64.clamp_frag` | 2,648,702,976 | 323,328 | 363.4 | Pass | Pass under 4,294,967,296 |
| `vec2.i8.bit_field_insert_offset16_count16_frag` | 1,042,284,544 | 127,232 | 149.5 | Pass | Pass under 4,294,967,296 |
| `vec2.i8.bit_field_u_extract_offset64_count16_frag` | 811,597,824 | 99,072 | 130.7 | Pass | Pass under 4,294,967,296 |
| `vec2.u16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | 92,160 | 131.3 | Pass | Pass under 4,294,967,296 |
| `vec2.u32.bit_field_u_extract_offset32_count64_frag` | 738,197,504 | 90,112 | 108.5 | Pass | Pass under 4,294,967,296 |
| `vec2.u64.bit_field_u_extract_offset16_count16_frag` | 979,369,984 | 119,552 | 161.9 | Pass | Pass under 4,294,967,296 |
| `vec2.u8.bit_field_s_extract_offset64_count8_frag` | 859,832,320 | 104,960 | 135.6 | Pass | Pass under 4,294,967,296 |
| `vec3.i16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | 210,176 | 510.0 | Pass | Pass under 4,294,967,296 |
| `vec3.i16.div_frag` | 304,087,040 | 37,120 | 169.4 | Pass | Pass under 4,294,967,296 |
| `vec3.i16.shift_right_logical_shift32_frag` | 268,435,456 | 32,768 | 154.4 | Pass | Pass under 4,294,967,296 |
| `vec3.i32.bit_field_s_extract_offset16_count32_frag` | 1,709,178,880 | 208,640 | 197.0 | Pass | Pass under 4,294,967,296 |
| `vec3.i64.bit_field_insert_offset16_count8_frag` | 4,295,639,040 | past 524,288 | 344.6 | Fail, refused by the count | Fail under 4,294,967,296 |
| `vec3.i64.bit_field_u_extract_offset64_count8_frag` | 3,349,151,744 | 408,832 | 519.0 | Pass | Fail under 1,246,395,392 |
| `vec3.i64.sub_frag` | 553,648,128 | 67,584 | 357.5 | Pass | Pass under 754,720,768 |
| `vec3.i8.bit_field_s_extract_offset8_count8_frag` | 1,956,642,816 | 238,848 | 705.3 | Pass | Fail under 754,720,768 |
| `vec3.i8.shift_right_arithmetic_shift16_frag` | 306,184,192 | 37,376 | 379.2 | Pass | Pass under 327,153,152 |
| `vec3.u16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | 210,176 | 660.3 | Pass | Fail under 327,153,152 |
| `vec3.u32.bit_field_s_extract_offset8_count32_frag` | 1,721,761,792 | 210,176 | 363.8 | Pass | Fail under 387,906,304 |
| `vec3.u64.bit_field_s_extract_offset32_count8_frag` | 3,384,803,328 | 413,184 | 504.0 | Pass | Fail under 420,896,000 |
| `vec3.u64.sgreaterthanequal_frag` | 559,939,584 | 68,352 | 347.0 | Pass | Fail under 352,923,904 |
| `vec3.u8.bit_field_s_extract_offset16_count64_frag` | 2,004,877,312 | 244,736 | 702.8 | Pass | Fail under 277,533,184 |
| `vec3.u8.mod_frag` | 360,710,144 | 44,032 | 506.6 | Pass | Fail under 209,567,488 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | 4,295,942,144 | past 524,288 | 1390.5 | Fail, refused by the count | Fail under 123,269,376 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | 4,295,936,000 | past 524,288 | 576.3 | Fail, refused by the count | Fail under 84,921,344 |
| `vec4.i32.ulessthan_frag` | 343,932,928 | 41,984 | 306.4 | Pass | Fail under 88,117,248 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | 4,295,649,280 | past 524,288 | 523.3 | Fail, refused by the count | Fail under 107,495,168 |
| `vec4.i64.shift_right_arithmetic_shift8_frag` | 899,678,208 | 109,824 | 387.1 | Pass | Fail under 94,251,264 |
| `vec4.i8.bit_field_s_extract_offset32_count64_frag` | 3,753,902,080 | 458,240 | 1161.9 | Pass | Fail under 76,993,024 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | 4,295,942,144 | past 524,288 | 1431.6 | Fail, refused by the count | Fail under 68,781,824 |
| `vec4.u32.bit_field_s_extract_offset32_count16_frag` | 3,103,784,960 | 378,880 | 501.3 | Pass | Fail under 368,605,696 |
| `vec4.u32.min_frag` | 343,932,928 | 41,984 | 316.2 | Pass | Pass under 383,365,632 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | 4,296,489,984 | past 524,288 | 557.9 | Fail, refused by the count | Fail under 383,365,632 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | 4,296,032,256 | past 524,288 | 1340.5 | Fail, refused by the count | Fail under 235,968,768 |
| `vec4.u8.bitwise_and_frag` | 356,515,840 | 43,520 | 407.1 | Pass | Fail under 158,262,528 |

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 37 names> GZ28_TIMEOUT=3600 GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<one name> GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
```

The 37 names are the `type.*_frag` cases of
`gz31q-spirv_assembly-rerun-lavapipe.txt.gz`. On helios `b2135-lvp.sh`
runs the first, `b2135-each.sh <stream> 3` the second for each case of
`b2135/full-names.txt`, `b2135-table.py` reads a `.txt` into the rows,
and `b2135-devlvp.sh <filter>` runs the device tests on lavapipe.


## GZ32l (design row GZ31t): a render past its step budget runs in parts by screen regions (card #2165)

Codes `P1` to `P12` belong to this section. Its sources are GD29 to GD31,
GF55, GU26 to GU28, GQ14 and GQ16 of `GS1-GPU.md`, and Y5 of GZ31y, A3
of GZ32a, K4 of GZ32i and L2 of GZ32j. GQ14 was answered by the operator
(O1, `MAX_RENDER_PARTS` = 4,096) and GQ16 by the board lead (O1); both
answers are recorded in `GS1-GPU.md`. No Apple file is in the repo or in
CI (C2). Lavapipe ran in the archlinux container of MD15 (`vulkan-swrast`
and `mesa` 26.3.1-3). On helios on 2026-12-13, work folder
`/home/vmlab/src/stc/b2165`. The renderer's code of every measured run is
that of `254253ef0`; the commits after it change tests and documents only.

- **P1. What changed.**
  - `cdm.rs`: the parts as values before the submission.
    `Region` (a rectangle of the render area, `clip` cuts a scissor to
    it), `render_part` (whole rows when a part starts a row and one fits,
    else a run within one row, as `part` cuts a launch),
    `first_render_part` (the budget at `MAX_THREAD_STEPS` a pixel, 512 at
    2^32), `thread_most_steps` and `next_render_part` (the budget at twice
    the most steps of one thread so far, at most eight times the part
    before), and `MAX_RENDER_PARTS` = 4,096.
  - The translator (`translate/kernel.rs`): a new word of the status
    buffer, `DRAW_STATUS_MOST` at byte 16, which each thread raises to its
    own count of chunks by an atomic maximum beside its add to the count,
    once a chunk. The buffer is `DRAW_STATUS_BYTES` (32).
  - `draw.rs`: `Plan::render_parts`, the two cases of GD30 and GD31 as a
    value: `FromTheStart` when a fragment program stores, `AfterRefusal`
    when none does, and `Never` with its reason.
  - `vulkan.rs`: `record_and_wait` runs the renderings once a region,
    each part one submission, the render area, the background program's
    scissor and every draw's scissor cut to the region, the host images
    kept between the parts, the write-back's read once after the last.
    After each part the status words are read and cleared (the most of a
    thread is kept), the part's device time sizes the next budget as any
    render's does (`next_budget`, not when the budget is pinned), the
    limit of the count is written again, and the host's occlusion queries
    of the part are added. A render that no fragment program of which
    stores runs whole first; when the count refuses it, its targets, its
    depth and stencil and the host images are loaded again and it runs in
    parts. A render past `MAX_RENDER_PARTS` parts is refused by name.
  - `MAX_RENDER_STEPS`, `MAX_THREAD_STEPS`, `SUBMISSION_BOUND_NS` and
    `next_budget` do not change.
  - `measure/gz28/run.sh` passes `VMLAB_HV_AGX_RENDER_STEPS` into the
    lavapipe container, which it did not before.
- **P2. GF55 checked.** Vulkan promises the order of primitives for the
  framebuffer operations of one pixel and sample (rasterization order)
  and no order between the fragments of different pixels; the stores of
  a fragment shader have no order of their own, which the model already
  makes by drawing a storing draw a primitive at a time (GZ26b4). A part
  keeps the order of the draws and of the primitives inside it. The order
  of the M1's tiles is not measured on hardware: what this repo models is
  Mesa's form of a render, the background program, the draws and the
  end-of-tile program for each tile (GF13).
- **P3. GU26 on lavapipe: a render in parts gives the bytes of the whole
  render.** Test
  `render_tests::a_render_in_parts_gives_the_bytes_of_the_whole_render`
  runs each scene whole and then in parts of 37 pixels (runs within a
  row), of one row (100) and of three rows and 11 pixels, and compares
  every byte of the scene's pages past the USC page: a 2-by-2 quad whose
  level of detail comes from derivatives (`lod_scene`, cut in two by
  every size of part), a 4-sample colour target (`spill_ms_scene`), a
  4-sample depth and stencil target (`ms_zs_scene`) and a line 4 pixels
  wide (`raster_scene`). 12 renders in 4 to 210 parts each: 0 bytes
  differ. RADV: P9.
- **P4. The tests of the parts.** `cdm_tests`:
  `the_parts_of_a_render_cover_each_pixel_once_at_every_size_and_budget`
  (7 sizes of the area from 1 by 1 to 1000 by 3, 6 budgets from 1 step to
  2^32, 4 values of the most of a thread, and two large areas),
  `a_render_part_is_sized_from_the_most_steps_of_a_thread`,
  `a_scissor_is_cut_to_the_region_of_a_part` and
  `a_render_runs_in_parts_after_a_refusal_from_the_start_or_never`.
  `kernel_tests::the_most_chunks_of_one_thread_are_the_word_beside_the_renders_count`
  for the translator. On a device:
  `a_storing_fragment_loop_past_its_budget_stores_each_element_once_in_parts`
  (two overlapping storing loops under a pinned budget of 2 million
  steps: the render runs once, in parts, and each element of the
  spilled target holds the colour of the last draw that covers it, the
  same bytes as under the whole budget), and
  `a_looping_draw_past_its_renders_budget_is_drawn_in_parts_after_the_refusal`
  (the looping triangle, which stores nothing, under 400,000 steps: whole,
  refused, then drawn in 73 parts). Two older tests of overdraw now pin
  their budget and expect the refusal in a part: sixteen layers over the
  same pixels pass the steps a part is sized for (GR26).
- **P5. The 37 cases of R1 on lavapipe: all 37 pass, at the full budget
  and at a tenth of it.** The budget pinned (`VMLAB_HV_AGX_RENDER_STEPS`)
  at 4,294,967,296 and at 429,496,729 steps, one start of `deqp-vk` a
  case. At the full budget the 7 that the count refused before (A3 of
  GZ32a) pass in 27 to 65 parts; at a tenth in 257 to 768. Every case
  counts the same steps under both budgets. No render was refused. The runs took 792 s and 761 s. The lines are
  in `measure/gz32l/lavapipe-full-budget.txt.gz` and
  `lavapipe-tenth-budget.txt.gz`; `measure/gz32l/table.py` makes the
  table below from them.
- **P6. Every one of the 37 now runs in parts, from the start**, because
  each fragment program stores (GF50): at least 4 parts at the full
  budget (512 pixels, then 4,096, then the rest) where a case ran in one
  submission before. The device time of the parts of the 30 that passed
  before is about what their one render took on lavapipe in GZ31y.
- **P7. GU27: the guest's driver waits 100 s for a job, and the model
  answers `Timeout` after 2 s.** The Asahi kernel driver
  (`drivers/gpu/drm/asahi/queue/mod.rs` of AsahiLinux/linux, branch
  `asahi` at `201be96df565`, read for facts under D3) makes each queue's
  DRM scheduler with a timeout of 100,000 ms and a hang limit of 0;
  `timed_out` logs that "things will probably break" and gives
  `NoDevice`. 4,096 parts of up to 100 ms are 409.6 s, which does not
  fit: the number that does is 1,000 parts (100 s), less the guest's own
  time. But the model halts sooner: `queue.rs` answers the guest with
  `Timeout` for a job past `JOB_TIMEOUT_NS` (2 s of host time), which is
  about 20 parts of 100 ms. On lavapipe 3 of the 37 jobs at the full
  budget (2.08 s to 2.43 s) and 4 at a tenth (2.37 s to 3.29 s) passed
  2 s; the model halted with `Timeout`, and each case still passed, as
  four of F5 of `GZ27-REPORT.md` did. **`MAX_RENDER_PARTS` stays 4,096**:
  the operator's reason for it, the bound of the host GPU that one job
  may hold, as `MAX_RESUMES` for a kernel, holds, and a lower bound would
  change no case, because the 2 s of `JOB_TIMEOUT_NS` end a job first.
  Nothing else changed for this; P11.
- **P8. GU28: what a part repeats and what it cannot.** Each part repeats
  the draws issued one primitive at a time (`MAX_SPLIT_PRIMITIVES`,
  GZ26b4), the barriers of a draw that reads the tile, and the
  background program for its region. Left refused by name, as
  `Plan::render_parts` gives `Never`: a render with a vertex program
  that stores, whose vertex stage would store once a part, which also
  covers the renderings that resume (GZ30a, `Plan::resumes_before`); a
  render whose only counting programs are vertex programs; the probe of
  a computed texture (GZ24), whose sets are one render's (the real pass
  after it may run in parts); and a thread past `MAX_THREAD_STEPS`
  (GD31). The occlusion query of a storing draw was already refused
  (GZ26b4); the queries of a render that stores nothing are added over
  its parts.
- **P9. RADV.** **RADV (`renderD129`, `RAPHAEL_MENDOCINO`, Mesa and
  `vulkan-radeon` 26.2.6-1, `vulkan-icd-loader` 1.4.363.0-1.1, kernel
  7.3.1), the 7 at the full budget, under `flock win3d-gpu-AMD1.lock`
  with `timeout 1800` (`run.sh`'s own path, RADV's ICD alone), one hold
  of 162 s: all 7 pass**, in the same parts as on lavapipe (27 to 65)
  and counting the same steps to the step. No line names a lost device,
  a ring timeout or an Xid. The longest part took 56.1 ms on the device,
  under `SUBMISSION_BOUND_NS`; the parts of a case took 305 ms to
  1,820 ms in all, and no job passed `JOB_TIMEOUT_NS`, the heaviest
  (`vec4.u64.bit_field_insert_offset8_count64`) at 1.87 s on the host,
  close to it. That is about 4 to 8 times what a render of the same steps
  took whole in GZ32a (A4: 2^32 steps in 54.5 ms to 75.3 ms): 9 ms to
  28 ms a part on average. Each part runs the vertex stage, the
  background program and the four renderings of the corner triangles
  again (GF52), and parts at the top and bottom hold few fragments; the
  share of each is not measured. The lines are in
  `measure/gz32l/radv-7-full-budget.txt.gz`. The parts tests ran on the
  same device under the lock too (filters `in_parts`,
  `overdraw_of_a_looping`, `past_the_old_share`): 9 passed, 0 failed.
  The bytes test gave 0 bytes that differ in each of the 12 renders,
  with the same counts of parts as on lavapipe (210, 70, 24 for the cut
  quad and the wide line, 32, 11, 4 for the two multisampled targets).
  The looping triangle drew in 73 parts with no zero pixel, so L5 of
  #2164 did not show here, and the storing loop ran in 12 parts.
- **P10. The 7 are heavier than GF53 estimated.** Their counts over
  all the parts, over the 8,192 fragments of A4 of GZ32a, are 0.77 to
  1.91 million steps a fragment (`vec4.u64.bit_field_insert_offset8_count64`
  the most, 15.6 thousand million steps in all, 3.6 times the budget),
  where GF53 estimated at most 1,024,000. A part is sized at twice the
  most of one thread, so the heaviest render takes about 1,100 pixels a
  part and 65 parts, where GD30 estimated about 33 for the heaviest.
  `cdm_tests::a_render_part_is_sized_from_the_most_steps_of_a_thread`
  gives 16 parts for a thread of 458,240 steps (Y5).
- **P11. For the leader to card:** `JOB_TIMEOUT_NS` (2 s) against a
  render in parts. The model answers `Timeout` to a job that the host
  rendered whole, and on a host whose renders are slow (lavapipe, P7) a
  render in parts passes it. Raising it to the guest's 100 s, or
  counting device time only, is a design question that this card does
  not answer.
  Card #2172 (GZ32m) answers it: GD32 and GQ17 of the subsection "The
  time of a job that runs in parts, and a part the count refuses" of
  `GS1-GPU.md`.
- **P12. Left open.** GR26 stands: a part grown on empty or light
  pixels can reach heavy or overdrawn ones and be refused by the count;
  the tests of overdraw show it.
  Card #2172 (GZ32m): GD33 and GD34 of the same subsection.

The 37 on lavapipe: the result, the parts, the steps the count took over
all the parts, the device time of all the parts and of the longest in
ms, and whether the job passed `JOB_TIMEOUT_NS`.

| Case (`type.`) | Steps | Full: result, parts | Full: device ms, longest | Full: past 2 s | Tenth: result, parts | Tenth: device ms, longest | Tenth: past 2 s |
|---|---|---|---|---|---|---|---|
| `vec2.i16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | Pass, 5 | 398.6, 256.8 | no | Pass, 31 | 391.6, 235.4 | no |
| `vec2.i32.bit_field_s_extract_offset64_count64_frag` | 744,488,960 | Pass, 5 | 130.0, 68.7 | no | Pass, 31 | 125.7, 56.4 | no |
| `vec2.i64.bit_field_insert_offset8_count16_frag` | 1,199,570,944 | Pass, 7 | 439.7, 334.9 | no | Pass, 53 | 436.0, 264.6 | no |
| `vec2.i64.clamp_frag` | 2,648,702,976 | Pass, 12 | 372.1, 104.1 | no | Pass, 130 | 792.1, 93.2 | no |
| `vec2.i8.bit_field_insert_offset16_count16_frag` | 1,042,284,544 | Pass, 6 | 179.2, 66.4 | no | Pass, 45 | 185.4, 59.1 | no |
| `vec2.i8.bit_field_u_extract_offset64_count16_frag` | 811,597,824 | Pass, 5 | 150.9, 55.5 | no | Pass, 35 | 157.0, 51.6 | no |
| `vec2.u16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | Pass, 5 | 161.7, 74.7 | no | Pass, 31 | 151.2, 16.8 | no |
| `vec2.u32.bit_field_u_extract_offset32_count64_frag` | 738,197,504 | Pass, 5 | 114.2, 59.7 | no | Pass, 31 | 137.3, 62.0 | no |
| `vec2.u64.bit_field_u_extract_offset16_count16_frag` | 979,369,984 | Pass, 6 | 196.3, 99.1 | no | Pass, 39 | 243.2, 114.0 | no |
| `vec2.u8.bit_field_s_extract_offset64_count8_frag` | 859,832,320 | Pass, 6 | 156.6, 62.8 | no | Pass, 39 | 189.1, 79.5 | no |
| `vec3.i16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | Pass, 9 | 513.3, 167.9 | no | Pass, 87 | 576.6, 82.4 | no |
| `vec3.i16.div_frag` | 304,087,040 | Pass, 4 | 273.3, 110.4 | no | Pass, 15 | 167.3, 71.6 | no |
| `vec3.i16.shift_right_logical_shift32_frag` | 268,435,456 | Pass, 4 | 157.7, 73.3 | no | Pass, 13 | 168.3, 70.4 | no |
| `vec3.i32.bit_field_s_extract_offset16_count32_frag` | 1,709,178,880 | Pass, 8 | 208.2, 69.7 | no | Pass, 66 | 288.3, 69.4 | no |
| `vec3.i64.bit_field_insert_offset16_count8_frag` (one of the 7) | 6,316,621,824 | Pass, 27 | 509.3, 132.4 | no | Pass, 257 | 871.6, 126.1 | no |
| `vec3.i64.bit_field_u_extract_offset64_count8_frag` | 3,349,151,744 | Pass, 14 | 355.6, 115.0 | no | Pass, 130 | 542.8, 100.9 | no |
| `vec3.i64.sub_frag` | 553,648,128 | Pass, 4 | 143.3, 98.7 | no | Pass, 24 | 172.1, 110.0 | no |
| `vec3.i8.bit_field_s_extract_offset8_count8_frag` | 1,956,642,816 | Pass, 9 | 525.1, 149.9 | no | Pass, 87 | 613.1, 78.3 | no |
| `vec3.i8.shift_right_arithmetic_shift16_frag` | 306,184,192 | Pass, 4 | 163.5, 74.1 | no | Pass, 15 | 215.0, 97.2 | no |
| `vec3.u16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | Pass, 9 | 444.2, 169.2 | no | Pass, 87 | 502.8, 22.0 | no |
| `vec3.u32.bit_field_s_extract_offset8_count32_frag` | 1,721,761,792 | Pass, 9 | 224.0, 73.6 | no | Pass, 87 | 273.5, 66.8 | no |
| `vec3.u64.bit_field_s_extract_offset32_count8_frag` | 3,384,803,328 | Pass, 14 | 348.1, 110.6 | no | Pass, 130 | 532.4, 96.6 | no |
| `vec3.u64.sgreaterthanequal_frag` | 559,939,584 | Pass, 4 | 144.2, 98.0 | no | Pass, 24 | 168.8, 103.8 | no |
| `vec3.u8.bit_field_s_extract_offset16_count64_frag` | 2,004,877,312 | Pass, 9 | 519.9, 173.3 | no | Pass, 87 | 622.7, 80.4 | no |
| `vec3.u8.mod_frag` | 360,710,144 | Pass, 4 | 208.0, 106.0 | no | Pass, 17 | 242.8, 119.4 | no |
| `vec4.i16.bit_field_insert_offset8_count16_frag` (one of the 7) | 8,011,120,640 | Pass, 33 | 2206.9, 233.6 | yes | Pass, 512 | 3231.4, 137.9 | yes |
| `vec4.i32.bit_field_insert_offset64_count16_frag` (one of the 7) | 7,969,177,600 | Pass, 33 | 792.5, 117.8 | no | Pass, 512 | 1482.6, 102.6 | no |
| `vec4.i32.ulessthan_frag` | 343,932,928 | Pass, 4 | 109.7, 71.5 | no | Pass, 17 | 127.6, 77.7 | no |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` (one of the 7) | 6,354,370,560 | Pass, 27 | 559.9, 125.3 | no | Pass, 257 | 978.8, 129.1 | no |
| `vec4.i64.shift_right_arithmetic_shift8_frag` | 899,678,208 | Pass, 6 | 190.4, 120.7 | no | Pass, 39 | 223.4, 126.1 | no |
| `vec4.i8.bit_field_s_extract_offset32_count64_frag` | 3,753,902,080 | Pass, 16 | 1055.3, 215.3 | no | Pass, 257 | 1504.1, 97.4 | no |
| `vec4.u16.bit_field_insert_offset8_count16_frag` (one of the 7) | 8,011,120,640 | Pass, 33 | 2076.9, 236.4 | yes | Pass, 512 | 2924.3, 33.1 | yes |
| `vec4.u32.bit_field_s_extract_offset32_count16_frag` | 3,103,784,960 | Pass, 13 | 350.4, 77.0 | no | Pass, 130 | 664.5, 82.9 | no |
| `vec4.u32.min_frag` | 343,932,928 | Pass, 4 | 111.4, 73.2 | no | Pass, 17 | 133.7, 83.3 | no |
| `vec4.u64.bit_field_insert_offset8_count64_frag` (one of the 7) | 15,644,753,920 | Pass, 65 | 1244.1, 199.6 | no | Pass, 768 | 2292.6, 162.6 | yes |
| `vec4.u8.bit_field_insert_offset64_count32_frag` (one of the 7) | 8,724,152,320 | Pass, 38 | 2331.2, 239.1 | yes | Pass, 514 | 3093.6, 152.1 | yes |
| `vec4.u8.bitwise_and_frag` | 356,515,840 | Pass, 4 | 239.4, 91.1 | no | Pass, 17 | 242.1, 84.0 | no |

The 7 on RADV at the full budget: the parts, the device time of all the
parts and of the longest, and the render pass on the host, in ms.

| Case (`type.`) | Result | Parts | Device, all | Device, longest | Render pass, host |
|---|---|---|---|---|---|
| `vec3.i64.bit_field_insert_offset16_count8_frag` | Pass | 27 | 308.0 | 22.3 | 1528.1 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | Pass | 33 | 640.0 | 36.7 | 662.0 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | Pass | 33 | 626.4 | 36.0 | 646.7 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | Pass | 27 | 305.0 | 22.3 | 329.5 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | Pass | 33 | 640.0 | 36.8 | 647.4 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | Pass | 65 | 1819.9 | 56.1 | 1871.7 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | Pass | 38 | 722.8 | 37.1 | 748.9 |

The render pass of the first case on the host holds RADV's start-up of
the device (A5 of GZ32a).

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_BATCH=1 VMLAB_HV_AGX_RENDER_STEPS=<steps> GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32a/names-37.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
GZ28_BATCH=1 VMLAB_HV_AGX_RENDER_STEPS=4294967296 GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32l/names-7.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
hv/docs/plans/phase-asahi/measure/gz32l/table.py <work folder>/results/<run>.txt
```

On helios `b2165-37.sh <label> <steps> [<names>] [radv]` runs the first
two, `b2165-dev.sh` builds the device tests and `b2165-lvp-set.sh` and
`b2165-radv-set.sh <tag> <filter>...` run them on lavapipe and on RADV.


## GZ32v (design row GZ32o): a render that stores nothing starts again in smaller parts when a part is refused (card #2195)

Codes `I1` to `I7` belong to this section. Its sources are GD33, GD34,
GR26 and GU29 of the subsection "The time of a job that runs in parts,
and a part the count refuses" of `GS1-GPU.md`, and P4, P5 and P12 of
GZ32l. The design calls the row GZ32o; the board used GZ32o for #2175, so
it calls this card GZ32v. No Apple file is in the repo or in CI (C2).
Lavapipe ran in the archlinux container of MD15 (`vulkan-swrast` and
`mesa` 26.3.1-3, `vulkan-icd-loader` 1.4.363.0-1). On helios on
2026-12-13, work folder `/home/vmlab/src/stc/b2195`. No case ran on the
host GPU.

- **I1. What changed.**
  - `cdm.rs`: `MAX_RENDER_STARTS` = 4, `render_divisor` (2, 4, 8 and
    16 for the starts 0 to 3), `first_render_part_of` (the first start's
    first part as `first_render_part` sizes it, each later start's at the
    budget over the most steps of one thread so far times its divisor) and
    `next_render_part_of` (`next_render_part` at a start's divisor).
    `next_render_part` is the first start's, unchanged.
  - `vulkan.rs`: a part refused by the render's count before the last no
    longer ends the job inside `record_and_wait`. It returns the refusal
    with its part number (`Rendered::refused`), the budget sized from the
    refused part as any refused render's is. The render loop counts its
    runs and its starts in parts. A render that stores nothing
    (`AfterRefusal`) starts again after a refused whole render (GD30, as
    before) and after a refused part, until it has made
    `MAX_RENDER_STARTS` starts in parts: the targets, the depth and
    stencil and the host images are loaded again and the host's queries
    made again, as the first new start did, and the parts are sized from
    the most steps of one thread so far, read from the status word that
    no part clears (`steps_most`). Past the fourth start the refusal
    names it: "at the last of its 4 starts in parts (MAX_RENDER_STARTS,
    GD33)". The deadline of GD32 is checked before each start, so it runs
    over all of them. A render that stores (`FromTheStart`) keeps the
    refusal, and its line gains the parts that ran and stored before the
    refused one (GD34, `stored_parts`): "; parts 0 to 4 of the render ran
    before it, and their stores are in guest RAM (GD34)".
- **I2. The tests.** `cdm_tests`:
  `each_start_in_parts_after_a_refused_part_sizes_its_parts_smaller` (the
  divisors, the first start equal to GZ32l's, each later start half the
  parts of the one before, and at the fourth start a part of sixteen
  layers of the most steps under the budget, at four budgets and three
  most steps), and the cover test of P4 now at each of the four starts.
  On a device (`render_tests.rs`), the two tests of overdraw of P4
  turned:
  `a_draw_of_few_fragments_past_the_old_share_is_drawn_and_one_past_the_count_is_drawn_in_smaller_parts`
  (sixteen layers of the looping triangle under 3.5 million steps: 3
  runs, the whole render, a start refused in a part and a start of 9
  parts, with the bytes of the linear target equal to the sixteen layers
  drawn whole under 2^32 steps) and
  `overdraw_of_a_looping_draw_starts_again_in_smaller_parts_up_to_its_last_start`
  (sixteen layers under 7 million steps drawn with the bytes of the whole
  render; sixty-four layers past even the fourth start's parts, refused
  by the count by name after 5 runs). New:
  `a_storing_fragment_loop_refused_in_a_part_keeps_the_refusal_and_names_the_parts_that_stored`
  (I3). On lavapipe in the container the device sets `overdraw`,
  `past_the_old_share`, `storing_fragment_loop` and `in_parts` (12
  tests) and `agx::cdm_tests` (46) pass on `4203f04d9`.
- **I3. The storing test is not under sixteen layers**, as the design's
  row asks. The spilled-target scene holds two draws: a third draw's
  words (`FS_WORDS` + 0x40 a draw) would reach the vertex shader's code
  at `VS_CODE`. It uses the two overlapping storing loops of GZ32l under
  200,000 steps, which that test's doc names as refused in a part: the
  render ran once, was refused in part 5, and the line names parts 0 to
  4.
- **I4. The 37 cases of R1 on lavapipe: all 37 pass, at the full budget
  and at a tenth of it, with no change.** The budget pinned
  (`VMLAB_HV_AGX_RENDER_STEPS`) at 4,294,967,296 and at 429,496,729
  steps, one start of `deqp-vk` a case, the code of `4203f04d9`. Every
  case runs in the same parts and counts the same steps as in the table
  of GZ32l, at both budgets (compared row by row: 0 rows differ). No line
  names GD33, GD34, a refusal by the count (`#1908`) or by a thread
  (`#1889`), `Timeout` or the deadline. Each of the 37 stores (P6 of
  GZ32l), so GD33 cannot apply to them. The runs took 773 s and 867 s.
  The lines are in `measure/gz32v/lavapipe-full-budget.txt.gz` and
  `lavapipe-tenth-budget.txt.gz`; `measure/gz32l/table.py` makes the
  table below from them.
- **I5. GU29 for the lists this card ran:** no case of the 37 was
  refused in a part, at either budget. No other list was run.
- **I6. What is left of GR26:** a render that stores and whose part is
  refused keeps the refusal (GD34), now with the parts that stored named;
  a render that stores nothing and is past sixteen layers of overdraw is
  refused after its fourth start, by name. B3 and B4 of GS1 are not
  built.
- **I7. Not measured:** the host time of a render that starts again.
  Each start runs the render from the first part, so a job of four starts
  may take up to about five times one run; the deadline of GD32 bounds it.

The 37 on lavapipe: the steps the count took over all the parts, the
result and the parts, the device time of all the parts and of the
longest in ms.

| Case (`type.`) | Steps | Full: result, parts | Full: device ms, longest | Tenth: result, parts | Tenth: device ms, longest |
|---|---|---|---|---|---|
| `vec2.i16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | Pass, 5 | 429.8, 292.6 | Pass, 31 | 439.1, 266.1 |
| `vec2.i32.bit_field_s_extract_offset64_count64_frag` | 744,488,960 | Pass, 5 | 111.0, 56.1 | Pass, 31 | 150.9, 61.5 |
| `vec2.i64.bit_field_insert_offset8_count16_frag` | 1,199,570,944 | Pass, 7 | 209.1, 107.6 | Pass, 53 | 247.1, 105.8 |
| `vec2.i64.clamp_frag` | 2,648,702,976 | Pass, 12 | 397.8, 107.4 | Pass, 130 | 605.9, 97.6 |
| `vec2.i8.bit_field_insert_offset16_count16_frag` | 1,042,284,544 | Pass, 6 | 174.1, 69.9 | Pass, 45 | 225.6, 70.2 |
| `vec2.i8.bit_field_u_extract_offset64_count16_frag` | 811,597,824 | Pass, 5 | 164.8, 61.3 | Pass, 35 | 191.1, 62.2 |
| `vec2.u16.bit_field_s_extract_offset8_count64_frag` | 754,974,720 | Pass, 5 | 150.2, 73.9 | Pass, 31 | 181.9, 20.4 |
| `vec2.u32.bit_field_u_extract_offset32_count64_frag` | 738,197,504 | Pass, 5 | 111.4, 57.3 | Pass, 31 | 134.6, 61.5 |
| `vec2.u64.bit_field_u_extract_offset16_count16_frag` | 979,369,984 | Pass, 6 | 169.5, 84.7 | Pass, 39 | 205.6, 91.9 |
| `vec2.u8.bit_field_s_extract_offset64_count8_frag` | 859,832,320 | Pass, 6 | 153.2, 58.1 | Pass, 39 | 173.8, 61.6 |
| `vec3.i16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | Pass, 9 | 507.2, 167.9 | Pass, 87 | 565.5, 72.8 |
| `vec3.i16.div_frag` | 304,087,040 | Pass, 4 | 172.7, 82.5 | Pass, 15 | 184.6, 80.9 |
| `vec3.i16.shift_right_logical_shift32_frag` | 268,435,456 | Pass, 4 | 169.2, 79.9 | Pass, 13 | 163.0, 71.0 |
| `vec3.i32.bit_field_s_extract_offset16_count32_frag` | 1,709,178,880 | Pass, 8 | 203.6, 69.5 | Pass, 66 | 289.0, 68.6 |
| `vec3.i64.bit_field_insert_offset16_count8_frag` | 6,316,621,824 | Pass, 27 | 511.5, 136.2 | Pass, 257 | 912.7, 139.9 |
| `vec3.i64.bit_field_u_extract_offset64_count8_frag` | 3,349,151,744 | Pass, 14 | 319.5, 97.6 | Pass, 130 | 547.5, 113.0 |
| `vec3.i64.sub_frag` | 553,648,128 | Pass, 4 | 142.3, 97.6 | Pass, 24 | 190.3, 121.0 |
| `vec3.i8.bit_field_s_extract_offset8_count8_frag` | 1,956,642,816 | Pass, 9 | 512.0, 150.9 | Pass, 87 | 619.8, 86.7 |
| `vec3.i8.shift_right_arithmetic_shift16_frag` | 306,184,192 | Pass, 4 | 168.6, 79.6 | Pass, 15 | 172.5, 78.1 |
| `vec3.u16.bit_field_s_extract_offset32_count32_frag` | 1,721,761,792 | Pass, 9 | 437.5, 167.2 | Pass, 87 | 489.0, 20.7 |
| `vec3.u32.bit_field_s_extract_offset8_count32_frag` | 1,721,761,792 | Pass, 9 | 232.3, 83.6 | Pass, 87 | 267.4, 64.0 |
| `vec3.u64.bit_field_s_extract_offset32_count8_frag` | 3,384,803,328 | Pass, 14 | 360.0, 116.6 | Pass, 130 | 524.8, 101.3 |
| `vec3.u64.sgreaterthanequal_frag` | 559,939,584 | Pass, 4 | 151.1, 106.0 | Pass, 24 | 157.8, 98.0 |
| `vec3.u8.bit_field_s_extract_offset16_count64_frag` | 2,004,877,312 | Pass, 9 | 569.2, 185.5 | Pass, 87 | 602.0, 77.5 |
| `vec3.u8.mod_frag` | 360,710,144 | Pass, 4 | 228.7, 120.2 | Pass, 17 | 212.7, 97.8 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | 8,011,120,640 | Pass, 33 | 2372.5, 249.8 | Pass, 512 | 2986.3, 120.9 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | 7,969,177,600 | Pass, 33 | 788.8, 113.6 | Pass, 512 | 1278.7, 90.4 |
| `vec4.i32.ulessthan_frag` | 343,932,928 | Pass, 4 | 107.6, 70.7 | Pass, 17 | 114.1, 70.6 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | 6,354,370,560 | Pass, 27 | 554.5, 126.8 | Pass, 257 | 914.6, 117.3 |
| `vec4.i64.shift_right_arithmetic_shift8_frag` | 899,678,208 | Pass, 6 | 209.7, 126.0 | Pass, 39 | 201.1, 114.4 |
| `vec4.i8.bit_field_s_extract_offset32_count64_frag` | 3,753,902,080 | Pass, 16 | 1072.7, 217.1 | Pass, 257 | 1588.1, 105.0 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | 8,011,120,640 | Pass, 33 | 2130.1, 236.6 | Pass, 512 | 2993.6, 32.4 |
| `vec4.u32.bit_field_s_extract_offset32_count16_frag` | 3,103,784,960 | Pass, 13 | 385.5, 88.8 | Pass, 130 | 589.1, 76.2 |
| `vec4.u32.min_frag` | 343,932,928 | Pass, 4 | 127.5, 86.3 | Pass, 17 | 115.5, 71.7 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | 15,644,753,920 | Pass, 65 | 1218.9, 190.0 | Pass, 768 | 2031.7, 155.1 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | 8,724,152,320 | Pass, 38 | 2455.7, 229.4 | Pass, 514 | 3084.9, 123.7 |
| `vec4.u8.bitwise_and_frag` | 356,515,840 | Pass, 4 | 279.8, 134.0 | Pass, 17 | 251.5, 90.1 |

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (hard links of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_BATCH=1 VMLAB_HV_AGX_RENDER_STEPS=<steps> GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32a/names-37.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
hv/docs/plans/phase-asahi/measure/gz32l/table.py <work folder>/results/lavapipe-<run>.txt
```

On helios `b2195/bin/cases.sh <label> <steps>` runs the first,
`devbuild.sh` builds the device tests and `sets.sh <filter>=<tag>...`
runs them on lavapipe in the container (`devlvp.sh`).


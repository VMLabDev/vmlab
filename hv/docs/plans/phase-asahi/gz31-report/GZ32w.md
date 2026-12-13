## GZ32w (design row GZ32n): a job deadline in host time, checked before each submission (card #2196)

Codes `W1` to `W7` belong to this section. Its sources are GD32, GQ17,
GQ18, GR28 and GR29 of the subsection "The time of a job that runs in
parts, and a part the count refuses" of `GS1-GPU.md`, and P7 and P11 of
GZ32l. GQ17 was answered by the operator (O2, 10 s) and GQ18 by the board
lead (O1, 4,096 stays); both answers are recorded in `GS1-GPU.md`. The
design calls the row GZ32n; the board used GZ32n for #2174, so it calls
this card GZ32w. No Apple file is in the repo or in CI (C2). Lavapipe ran
in the archlinux container of MD15 (`vulkan-swrast` and `mesa` 26.3.1-3,
`vulkan-icd-loader` 1.4.363.0-1). On helios on 2026-12-13, work folder
`/home/vmlab/src/stc/b2196`. No case ran on the host GPU.

- **W1. What changed.**
  - `queue.rs`: `JOB_DEADLINE_NS` = 10 s replaces `JOB_TIMEOUT_NS` (2 s).
    A new `RenderError::Late`, answered `Timeout` as `RenderError::Lost`
    is. The check after the job is gone: a job whose renderer returns
    `Ok` is answered `Ok` whatever it took, with one warning line when it
    ran past the deadline, and one debug line a job with its host time.
  - `vulkan.rs`: the renderer notes the start of each job (`run`), and
    `Gpu::deadline_checked` compares it with the deadline before each
    part of a render after the first and before the run in parts that
    follows a refused whole render (GD30). Past it the job ends with
    `Late` and no write-back. A test setter, `set_job_deadline`, pins the
    deadline as `set_step_budget` pins a budget.
  - `vulkan_kernels.rs`: the same check before each submission of a
    compute job after its first, over all its launches and waits: the
    parts of a launch (#1882), its resumes (#1912) and the last wait.
    `resumes` is counted once the resumed submission ran, not when it
    was recorded.
  - `cdm.rs`: `MAX_RENDER_PARTS` and `MAX_RESUMES` stay 4,096 (GQ18);
    their comments call them the second bound under the deadline, not
    "about seven minutes" (GF61).
  - `measure/gz32w/table.py`: the table of W3 from the lines of a run.
- **W2. The tests.** At the engine (`tests.rs`):
  `a_job_that_returns_ok_after_three_seconds_retires_with_no_timeout`
  (the test that expected `Timeout` before, turned: 3 s and 10 s plus
  1 ns of the test's clock, each retires `Ok` with its stamp and no
  halt) and
  `a_job_that_the_renderer_stops_late_gives_timeout_and_retires_after_resume`.
  On a device (`render_tests.rs`), the deadline pinned to zero:
  `a_render_in_parts_past_its_deadline_stops_after_its_first_part` (a
  wide line in parts of 37 pixels: the note names part 1, "6963 of its
  7000 pixels not drawn", and the bytes of the scene's pages are those
  before the job) and
  `a_launch_that_resumes_past_its_deadline_stops_after_its_first_submission`
  (Mesa's `loop` under a budget of 9 steps, with guest RAM imported and
  with GD4's copies: `Late` before submission 1, no submission resumed,
  and with the copies no word of `OUT` written). On lavapipe in the
  container: the 2 device tests pass; the tests of the parts (filter
  `in_parts`, 8), of the resumes (`goes_on_in_the_next_submission`, 1)
  and the engine's (`agx::tests::`, 33) pass on the last commit.
- **W3. The 7 heavy cases of GZ32l on lavapipe: 14 runs pass, and every
  job is answered `Ok`.** The budget pinned at 4,294,967,296 and at
  429,496,729 steps, one start of `deqp-vk` a case, the debug lines of
  `vmlab_hv_devices::apple::agx` on. Each case has 3 jobs; 42 jobs in
  all, none `Late`, none past the deadline, and no line names `Timeout`.
  The longest job took 6.03 s on the host. Under the old check after the
  job 4 of the 7 at the full budget and 4 at a tenth passed 2 s and
  would have been answered `Timeout` with their bytes in guest RAM. The
  lines are in `measure/gz32w/lavapipe-7-full-budget.txt.gz` and
  `lavapipe-7-tenth-budget.txt.gz`.
- **W4. The host times are longer than in GZ32l**, up to 6.03 s against
  3.29 s there (P7) for the same parts. The merge bar of this card ran
  on helios during both runs; the load is the likely cause and was not
  measured apart. At 10 s the margin of the slowest case is 4 s.
- **W5. What `Late` leaves** (GR28) is as GD32 says and the two device
  tests show: no write-back, so a render that stores nothing and a
  launch on GD4's copies leave guest RAM as it was. A launch on imported
  guest RAM may have stored in the submissions before.
- **W6. Not done on this card:** GU30 (the guest's other vCPUs during a
  job, and when the guest warns of a stalled CPU) and GU31 (the host
  time of the five jobs of F5). The card asked for the 7 of GZ32l only.
- **W7. For the leader:** GZ32o (GD33, GD34) is unchanged by this card,
  and the deadline of GD32 now runs over its starts.

The 7 on lavapipe: the result, the parts of the render, the device time
of all its parts in ms, the answers of the case's jobs, the longest job
on the host in ms, the jobs past the deadline and the lines naming
`Timeout`.

| Case (`type.`) | Full: result | Parts | Device ms | Answers | Longest job ms | Past 10 s | Timeout |
|---|---|---|---|---|---|---|---|
| `vec3.i64.bit_field_insert_offset16_count8_frag` | Pass | 27 | 864.1 | Ok 3 | 1763.7 | 0 | 0 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | Pass | 33 | 2262.9 | Ok 3 | 2283.7 | 0 | 0 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | Pass | 33 | 943.5 | Ok 3 | 1356.1 | 0 | 0 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | Pass | 27 | 556.9 | Ok 3 | 575.9 | 0 | 0 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | Pass | 33 | 2144.8 | Ok 3 | 3368.5 | 0 | 0 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | Pass | 65 | 1197.8 | Ok 3 | 2000.3 | 0 | 0 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | Pass | 38 | 2278.6 | Ok 3 | 2294.8 | 0 | 0 |

| Case (`type.`) | Tenth: result | Parts | Device ms | Answers | Longest job ms | Past 10 s | Timeout |
|---|---|---|---|---|---|---|---|
| `vec3.i64.bit_field_insert_offset16_count8_frag` | Pass | 257 | 1033.2 | Ok 3 | 1848.1 | 0 | 0 |
| `vec4.i16.bit_field_insert_offset8_count16_frag` | Pass | 512 | 3031.8 | Ok 3 | 3088.4 | 0 | 0 |
| `vec4.i32.bit_field_insert_offset64_count16_frag` | Pass | 512 | 1342.7 | Ok 3 | 1379.1 | 0 | 0 |
| `vec4.i64.bit_field_u_extract_offset16_count64_frag` | Pass | 257 | 928.6 | Ok 3 | 960.7 | 0 | 0 |
| `vec4.u16.bit_field_insert_offset8_count16_frag` | Pass | 512 | 5232.6 | Ok 3 | 5516.9 | 0 | 0 |
| `vec4.u64.bit_field_insert_offset8_count64_frag` | Pass | 768 | 2740.7 | Ok 3 | 2856.6 | 0 | 0 |
| `vec4.u8.bit_field_insert_offset64_count32_frag` | Pass | 514 | 5721.3 | Ok 3 | 6032.0 | 0 | 0 |

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (hard links of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_BATCH=1 VMLAB_HV_AGX_RENDER_STEPS=<steps> GZ28_DIR=<work folder> GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz32l/names-7.txt GZ28_LOG=info,vmlab_hv_devices::apple::agx=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
hv/docs/plans/phase-asahi/measure/gz32w/table.py <work folder>/results/lavapipe-<run>.txt
```

On helios `b2196/bin/cases.sh <label> <steps>` runs the first,
`devbuild.sh` builds the device tests and `devsets.sh <filter>=<tag>...`
runs them on lavapipe in the container.


## GZ32k: the early end of a fragment loop with a live load on RADV (L5 of GZ32j, card #2164)

Codes `M1` to `M7` belong to this section. Its source is L5 to L8 of
GZ32j and N1 and N2 of #2161's review. No Apple file is in the repo or
in CI (C2). The host GPU was `renderD129` (RADV `RAPHAEL_MENDOCINO`,
Mesa and `vulkan-radeon` 26.2.6-1, `vulkan-icd-loader` 1.4.363.0-1.1,
kernel 7.3.1), one `flock win3d-gpu-AMD1.lock` hold a run of the test,
each under 30 s. Lavapipe ran in the archlinux container of MD15
(`vulkan-swrast` and `mesa` 26.3.1-3). On helios on 2026-12-13, work
folder `/home/vmlab/src/stc/b2164`, the code before at `b802e0b52`
(`next`) and after at `6c9b69f7c`. No line of any run names a lost
device, a ring timeout or an Xid.

- **M1. The cause: the translation read `r0l` before anything wrote
  it.** The register file of a translated module is a `Private` array
  with no initializer, and SPIR-V leaves each of its elements undefined
  until a store. The translation starts a part with control flow with
  its execution flag set (`structured` in `translate/flow.rs`) but did
  not set `r0l`, the counter that the flow instructions compute the
  flag from. Mesa's compiler writes `mov r0l, 0` before a program's
  first control flow (`begin_cf`, `emit_first_cf` of `agx_compile.c`,
  read for the fact under D3), so a program from Mesa never showed it.
  The loops of the device tests (`LOOP_101` and the loops built on it,
  `endless_loop` and `chain_loop`) start at `ldimm r1, 0` without that
  `mov`, so their `while` read an undefined `r0l`.
- **M2. Why it looked like L5.** Where the undefined `r0l` was not 0,
  `while r2, 0, 1, ine` left the thread inactive (a counter at or past
  the nest keeps its value), the loop ended at its first pass, and,
  where the value was past 1, the loop's closing `pop_exec 1` left it
  inactive too, so the thread ran nothing more: no colour (the `mov r4, u8` and on of the
  uniform colour run only while the flag is set), no step past a budget,
  so no status word and no note. The pixel kept the colour output's
  start value, 0. Which value RADV's compiler left in the undefined
  register depended on the code around the loop: with no load, or with
  a load that nothing reads, it was 0 in every render measured; with a
  live load in the loop it was mostly not 0, also in a loop of one pass
  whose load never runs, as L6 found. Lavapipe read 0. Neither the page
  that a load keeps (`device_address`, #1882) nor the address table
  played a part.
- **M3. The fix:** `structured` stores 0 to `r0l` where it sets the
  flag, so the two start in agreement whatever the register file holds.
  A program that writes `r0l` itself, as Mesa's do, writes it after
  this store, so no program from Mesa translates to another result.
- **M4. The test on the executor:**
  `translate::kernel::tests::a_loop_runs_whole_whatever_r0l_starts_at`
  gives the translated module of `LOOP_101` and its store a register
  file whose `r0l` starts at 1, `0x0101`, `0x8000` and `0xffff` (an
  initializer that stands for what RADV left there; the other halves
  start at 0, because the store reads `r0h`, which the program does not
  write either), and asserts
  that the loop runs its 101 passes and stores its count, and that a
  budget a step short still sets the status word. Without M3's store,
  by the flow rules of `flow.rs`, the module would store nothing and set
  no status at the three values past 1 (the symptom of L5), and store 0
  in place of 101 at 1; this was not run on the old code. The
  executor alone cannot show the defect: it reads an element of the
  register file that nothing stored as 0, as lavapipe does.
- **M5. The proof on RADV:** the test of #2161,
  `one_thread_of_a_draw_whose_steps_load_through_the_address_table_is_stopped_by_its_own_budget`,
  failed in 5 of 5 runs at `b802e0b52`, each at its first render ("the
  fragment job is refused: []": the loop ended with no note), and passed
  in 20 of 20 runs in a row at `6c9b69f7c`, every render refused by its
  thread's budget by name and none by the render's count
  (`measure/gz32k/radv-before-5-runs.txt.gz`,
  `measure/gz32k/radv-thread-budget-20-runs.txt.gz`). On lavapipe it and
  the test of GZ32i pass at `6c9b69f7c`
  (`measure/gz32k/lavapipe-thread-budget.txt.gz`).
- **M6. GZ32j's table again, with no early end:** one thread of a draw
  at 2^23 steps of loads through the address table took 85.95 ms on
  RADV's device in a draw of one fragment and 91.58 ms in a draw of 64,
  9 % and 8 % under `SUBMISSION_BOUND_NS` (100 ms). The draw of 64 now
  runs every thread to its budget; L2's 85.69 ms for it came from renders
  in which some threads may have ended early. The host's time reached
  109.4 ms in one render of 64 fragments at 2^23; `next_budget` takes the
  device's (#1928). The device's time over the 20 runs varied by under
  0.1 ms at each budget. No budget changed.
- **M7. Left open:** none of L5. N1 and N2 of #2161's review asked for
  the cause of L5 and the test of #2161 passing on RADV, which M1 and M5
  give.

The thread at each budget on RADV over the 20 runs at `6c9b69f7c`: the
render's time on the device (the mean, and the least and the most) and
on the host (the mean and the most), in ms. No render ended early.

| A thread's budget | Steps | 1 fragment, device | 1 fragment, host | 64 fragments, device | 64 fragments, host |
|---|---|---|---|---|---|
| 1/10 | 838,860 | 8.61 (8.61 to 8.62) | 17.2, at most 26.0 | 9.17 (9.17 to 9.18) | 20.9, at most 26.6 |
| 2/10 | 1,677,721 | 17.20 (17.20 to 17.21) | 28.0, at most 36.9 | 18.33 (18.32 to 18.34) | 26.5, at most 33.6 |
| 4/10 | 3,355,443 | 34.40 (34.39 to 34.42) | 42.3, at most 51.5 | 36.65 (36.63 to 36.67) | 46.6, at most 55.6 |
| 6/10 | 5,033,164 | 51.59 (51.57 to 51.62) | 62.4, at most 70.7 | 54.96 (54.94 to 54.99) | 64.6, at most 73.8 |
| 8/10 | 6,710,886 | 68.77 (68.75 to 68.81) | 80.0, at most 86.5 | 73.28 (73.26 to 73.32) | 82.2, at most 91.3 |
| 2^23 | 8,388,608 | 85.95 (85.94 to 86.02) | 93.4, at most 97.1 | 91.58 (91.56 to 91.63) | 100.0, at most 109.4 |
| Lavapipe, 2^23 | 8,388,608 | 9.4 | 9.4 | 72.3 | 72.4 |

How to run it again: `b2164-setup.sh [<commit>]` makes the work folder
and a clone of `card-2164`, `b2164-devbuild.sh x [<suffix>]` builds the
test binary of `vmlab-hv-devices` as `dev/devices-tests<suffix>`,
`b2164-repeat.sh <filter> <runs> <suffix>` runs it on `renderD129` under
the lock once a run, `b2164-devlvp.sh <filter> <name>` on lavapipe in the
container, and `b2164-pack.sh` gathers the lines of the logs above.


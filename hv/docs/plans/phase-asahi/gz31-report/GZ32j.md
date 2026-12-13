## GZ32j: one thread of a draw at 2^23 steps of loads through the address table, on RADV (the open point of GZ32i, card #2161)

Codes `L1` to `L8` belong to this section. Its source is K4 and K7 of
GZ32i. No Apple file is in the repo or in CI (C2). The host GPU was
`renderD129` (RADV `RAPHAEL_MENDOCINO`, Mesa and `vulkan-radeon`
26.2.6-1, `vulkan-icd-loader` 1.4.363.0-1.1, kernel 7.3.1), each run
under `flock win3d-gpu-AMD1.lock` with `timeout 1800`, RADV's ICD alone;
every hold took under 2 minutes. Lavapipe ran in the archlinux container
of MD15 (`vulkan-swrast` and `mesa` 26.3.1-3). On helios on 2026-12-13,
work folder `/home/vmlab/src/stc/b2161`, code at `9a27531ff`. No line of
any run names a lost device, a ring timeout or an Xid. The account
`vmlab` cannot read the kernel log, so a page fault of the GPU could not
be looked for.

- **L1. What changed.** A device test,
  `render_tests::one_thread_of_a_draw_whose_steps_load_through_the_address_table_is_stopped_by_its_own_budget`,
  beside the test of GZ32i, which now shares its loop over the budgets
  and the two scissors (`one_thread_of_a_draw_at_its_budgets`). Its
  fragment shader is `chain_loop`: `r2` the index of a word, `dr4` the
  USC page, and a loop whose head is GZ32i's `iadd r1, r1.sx, 0`, whose
  `while r2, 0, 1, ine` holds while the word loaded last is not 0, and
  whose body is three `load r2, dr4, r2, i32, x`. Two words, one in the
  USC page and one in the eighth page, each hold the index of the other,
  so each load's address is the word the load before it read, and each
  load reads the other page than in the pass before. Three loads, an odd
  count under `KEPT_PAGES` (four), keep a place each, so every load walks
  the two levels of the table, and none starts before the one before it
  ends. A pass counts 98 steps: 32 a load (`MEMORY_STEPS`) and one each
  for the `iadd` and the `while`. The words never read 0, so only the
  thread's budget ends the loop; a chain that broke would end it and the
  job would not be refused, which the test asserts. A test with no device,
  `the_chain_loop_decodes_as_its_doc_says`, decodes the loop. No time is
  asserted. `MAX_THREAD_STEPS`, `MEMORY_STEPS`, `SUBMISSION_BOUND_NS` and
  `next_budget` do not change.
- **L2. The answer: one thread of a draw at 2^23 steps of such loads took
  85.7 ms on RADV's device, in a draw of one fragment and of 64.** That is
  14 % under `SUBMISSION_BOUND_NS` (100 ms). The host's time was 96.6 ms
  and 99.6 ms; `next_budget` takes the device's (#1928). The time grows in
  proportion to the steps, 10.2 ns a step, the rate of GZ32i's integer
  loop (10.3 ns, 86.2 ms at 2^23). A load costs about 330 ns (a pass
  about 1.0 us), the 300 ns of an access that walks the table in a
  kernel (G2 of `GZ27-REPORT.md`), and `MEMORY_STEPS` counts it as 32
  steps of about 10 ns, so the weight already holds the cost. The table
  below; the lines are in `measure/gz32j/radv-thread-budget-retried.txt.gz`.
- **L3. No budget changed.** The bound holds for both kinds of loop
  measured. The 37 cases of R1 were not run again, because no budget
  changed.
- **L4. On lavapipe** the test passes: one thread at 2^23 steps took
  10.5 ms in a draw of one fragment and 72.1 ms in a draw of 64
  (`measure/gz32j/lavapipe-thread-budget.txt.gz`, with GZ32i's test in
  the same run).
- **L5. A defect on RADV: a fragment shader with a live load in a loop
  ends at once in most renders, and its pixel is 0.** The test failed on
  RADV at 2 tenths, after a render at a tenth that took 8.6 ms
  (`radv-thread-budget-test.txt.gz`). The table of L2 comes from a debug
  copy of the test that runs a budget again, at most 8 times, until a
  thread's budget refuses it (`debug-tests.rs.txt`). Of 46 renders, 34
  ended early: 12 to 14 us on the device, no note, the pixel inside the
  scissor `[0, 0, 0, 0]` and every pixel outside the clear colour. The
  shader's colour comes from uniforms (`mov r4, u8` and on), so these
  read 0 too, not only the loads. Lavapipe never ended early.
- **L6. What the defect is not.** With the loop's body an `iadd`, or a
  load into `r3` that nothing reads, 0 of 8 renders ended early; with one
  live load a pass 8 of 8 did, also when the word names itself and no
  load changes page (`radv-variants.txt.gz`). A load of the word 0.5
  into the blue of the colour gave `[255, 0, 128, 255]` in 8 of 8
  renders when it stood before the loop, and `[0, 0, 0, 0]` in 1 to 3 of
  4 when it stood inside, on a loop of 1, 3 or 40 passes (in the loop of
  1 pass the load never runs); lavapipe drew
  every one right (`radv-probe-uniform.txt.gz`,
  `lavapipe-probe-uniform.txt.gz`). A `clflush` of the words before the
  job changed nothing, nor did keeping every scene's guest RAM alive
  (`radv-clflush.txt.gz`, `radv-no-clflush.txt.gz`). A word in the fourth
  or the sixth page first looked like a word the GPU could not read; the
  repeats show the same early end in any page.
- **L7. Left open: L5.** Its cause is not known. The kept page of an
  access in a loop (`device_address`, #1882) is the one thing that a load
  in a loop translates to and a load before it does not. Until L5 is
  fixed, the test of L1 fails on RADV; it passes on lavapipe, and in CI,
  where no device makes it return early.
- **L8. For the leader to card:** L5, on `renderD129` under the lock,
  with the probe of L6.

The thread at each budget on RADV: the render's time on the device and on
the host in ms, and the renders before it that ended early (L5).

| A thread's budget | Steps | 1 fragment, device | 1 fragment, host | early ends | 64 fragments, device | 64 fragments, host | early ends |
|---|---|---|---|---|---|---|---|
| 1/10 | 838,860 | 8.58 | 10.5 | 4 | 8.58 | 11.7 | 0 |
| 2/10 | 1,677,721 | 17.15 | 21.0 | 7 | 17.15 | 30.8 | 4 |
| 4/10 | 3,355,443 | 34.29 | 36.2 | 0 | 34.28 | 45.7 | 5 |
| 6/10 | 5,033,164 | 51.42 | 59.9 | 2 | 51.42 | 68.3 | 4 |
| 8/10 | 6,710,886 | 68.55 | 76.1 | 1 | 68.56 | 71.5 | 2 |
| 2^23 | 8,388,608 | 85.69 | 96.6 | 4 | 85.69 | 99.6 | 1 |
| Lavapipe, 2^23 | 8,388,608 | 10.5 | 10.6 | 0 | 72.1 | 72.1 | 0 |

How to run it again: `b2161-setup.sh` makes the work folder and a clone
of `card-2161`, `b2161-devbuild.sh` builds the test binary of
`vmlab-hv-devices`, `b2161-devradv.sh <filter> <name>` runs it on
`renderD129` under the lock, and `b2161-devlvp.sh <filter> <name>` on
lavapipe in the container.


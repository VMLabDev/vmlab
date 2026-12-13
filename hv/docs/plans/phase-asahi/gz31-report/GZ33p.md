## GZ33p: where the "correct" transform feedback data of M5 of GZ33m came from (card #2248)

Codes `P1` to `P7` belong to this section. Its source is the open item M5
of GZ33m (#2242) and note N2 of its review. No Apple file is in the repo
or in CI (C2). The deqp-vk and Mesa sources were read for facts only
(D3). Nothing of them is copied. Software Vulkan ran only in the lavapipe
container (MD15). This card did not use the host GPU.

**Result.** No bytes came from anywhere. Before the fix of #2242 every
primitive of both transform feedback buffers was zero, in all 12 cases of
T8. The "correct first primitives" were the primitives that the print of
the run did not show: `s1_apple` printed only the last 80 lines of the
case's `.qpa` log, and the first failing primitives were cut off. No job
writes data that it should not write, no host buffer reaches the guest
without a clear, and there is no data of another job to show. Nothing in
the model needed a fix. The print now says how many lines it leaves out.

- **P1. What M5 said.** In GZ33m's run `dbg1` (`a97071158`, b2242
  `results/transform_feedback-0-20261214-045257.log`), `line_strip_3`
  logged failures for primitives 54 to 127 of 128, and `triangle_strip_1`
  for 182 to 255 of 256. The worker read the primitives before them as
  correct data, although the log said that the only draw that writes the
  transform feedback was dropped.
- **P2. The count gives it away.** Both cases logged exactly 74
  `Primitive ... failed` lines. With `GZ28_PRINT=1`,
  `deqp_vk_cases_each_give_a_result` prints the `.qpa` log as `grep -v ...
  | tail -n 80`, and a failing case ends with 6 lines after its messages
  (the result and the closing tags): 74 + 6 = 80. The two cases fail at
  different primitives only because a triangle is 3 vertices and a line 2.
  The cut has the same size in both.
- **P3. Where the data could be written.** In Mesa 26.3.1 (the userland
  of the image) the transform feedback of a geometry shader is stored
  only by the rasterization shader that `poly_nir_lower_gs.c` makes
  (`create_gs_rast_shader`): the compute kernels before it (the vertex
  shader as compute, the count, the prefix sum, the `pre_gs` program and
  the main geometry kernel) write counts, offsets and the index buffer,
  not vertex data. The model dropped that rasterization draw ("a draw
  whose every scissor is empty is dropped", "0 of its 1 draws are
  drawn"). So no job could store it.
- **P4. A scan of guest RAM.** A measure build of next `0ed89f10a`
  (`measure/gz33p/scan.patch`, not committed to the code) searched all of
  guest RAM before and after each job for six patterns of 2 or 3
  vertices: primitive 1 and the first primitive of the second buffer of
  each case, and primitives 53 and 54 of `line_strip_3`. In `line_strip_3`
  none of the six was in guest RAM before or after any of its three jobs
  (compute, vertex, fragment). In `triangle_strip_1` its own patterns
  were not found after any of its jobs. The four `line_strip_3` patterns
  were found at `0x804ead370` to `0x804eadb50` before its first job. They
  are the reference that the deqp-vk process of the case before built on
  the CPU for its check, left in guest memory that the guest freed. That
  is the guest's own data, not a GPU buffer, and no job of the next case
  reads or writes it.
- **P5. The whole log.** With the print widened to 600 lines
  (`measure/gz33p/tail600.patch`) and no other change:

  | Run | Commit | Cases | Failing primitives |
  | --- | --- | --- | --- |
  | `base-two` | `9a2aa4b88`, the base of #2242 | `line_strip_3`, `triangle_strip_1` | 128 of 128, 256 of 256 |
  | `print1` | `0ed89f10a` (next, with the scan) | the same 2 | 128 of 128, 256 of 256 |
  | `next-lot` | `0ed89f10a` (next) | the 12 of T8 | each line case 128 of 128, each triangle case 256 of 256 |

  Every failing primitive found `(0, 0, 0, 0)` in each vertex. `count.sh`
  gives the runs of failing primitives of a log: one run each, from 0 to
  the last.
- **P6. The change.** The print of the `.qpa` log in
  `deqp_vk_cases_each_give_a_result` (`s1_apple.rs`, both the one-case and
  the batch start) is one command, `QPA_END`. It still prints the last 80
  lines, behind a line "(the first N of the M lines of the .qpa log are
  not printed)" when the log has more.
  The run `branch-two` at `5a4d43a16` (this branch, next without the fix
  of #2242) printed "(the first 84 of the 164 lines of the .qpa log are
  not printed)" for `line_strip_3` and "(the first 212 of the 292 lines
  ...)" for `triangle_strip_1`, then the same failures from primitive 54
  and 182 that M5 described. This is a measure harness, outside the merge
  bar, so its test is this run.
- **P7. Other reports.** A report that read a print of a case with more
  than 74 messages may have read a cut log the same way. This card did not
  check the earlier reports.

The helper scripts are in `measure/gz33p/`: `setup.sh` (the work folder
b2248 at a commit, with a patch), `rerun.sh` (cases of a names file on
lavapipe, one start a case, printed), `series.sh` (the runs `base-two` and
`next-lot`), `count.sh` (the failing primitives of a printed log),
`names-two.txt`, `names-lot.txt` (the 12 cases of T8, as in GZ33m), and
the two measure patches.

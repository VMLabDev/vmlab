## GZ33s: a point larger than the host's largest point, and a case the deqp-vk binary lacks (card #2254)

Codes `S1` to `S8` belong to this section. Its source is N3 and N4 of
GZ33o (#2245). No Apple file is in the repo or in CI (C2). The deqp-vk
and Mesa sources were read for facts only (D3). Nothing of them is copied.
Software Vulkan ran only in the lavapipe container (MD15). This card did
not use the host GPU.

**Result.** N3 was a host limit that vmlab-hv did not name. The renderer
now checks the point size that a draw of points writes against the host's
largest point (`pointSizeRange[1]`, read from the host device) and refuses
the render by name. On lavapipe the six `primitive_size.points` cases with
a size above 256 still fail, and each now has the refusal as its line of
vmlab-hv. The two cases of 128 and 256 pass. N4 was a fault of the runner:
a start of `deqp-vk` that ran to its end without running a case of its
case file now records that case as `NotSupported (not in the deqp-vk
binary)`. Both cases of `image.astc_sample` are such cases, alone and in a
start of many.

### N3: the point size

- **S1. What the test draws.** `PointSizeTestInstance`
  (`vktRasterizationTests.cpp` at the pin of the image) writes its size
  into a uniform buffer that the vertex shader reads into `gl_PointSize`,
  and expects a point of `min(size, pointSizeRange[1])` pixels. The guest
  driver states 511.9375 and clamps the size in the shader, so the AGX
  vertex program writes 511.95 for every size of 512 and more (the
  refusals below show the value). llvmpipe's `pointSizeRange[1]` is 256
  (`LP_MAX_POINT_WIDTH`), and lavapipe draws the point at 256 pixels
  without a word. The test counts the pixels of the point and fails with
  `Incorrect rasterization`. The size is a run-time value, so no check at
  translation can see it.
- **S2. The check.** A vertex shader of a draw that writes `PointSize`
  (`translate::Interface::checks_point_size`) takes the push constants of
  `STEPS_PUSH_BYTES`. At its end, where the status word at
  `PUSH_DRAW_STATUS` has an address, it compares the size it wrote with
  the float at `DRAW_STATUS_POINT_LIMIT` of the status buffer, and a
  larger size raises `DRAW_STATUS_POINT` to its bits (an atomic maximum).
  The renderer gives the status buffer only to a draw of points, or of
  triangles in the polygon mode `Point` (`Plan::checks_points`), writes
  the host's `pointSizeRange[1]` into it, and after the submission refuses
  the render with `draw N wrote a point size of S, past L, the largest
  point of <host>, which would clamp it (N3 of GZ33o)`. A host without
  `vertexPipelineStoresAndAtomics` refuses such a draw by name before it
  runs. A draw of another topology, and a background program, do not
  check. On RADV (`pointSizeRange[1]` 8191.875) no size of the guest's
  driver passes the limit, so the check never refuses there.
- **S3. Tests.**
  `a_point_size_past_the_hosts_largest_point_is_raised_in_the_status_word`
  (`vmlab-hv-agx`, on the module interpreter) runs a vertex program that
  writes 600: with no status address nothing is written, with a limit of
  256 the word is the bits of 600, with a limit of 8191.875 it stays 0.
  `a_point_past_the_hosts_largest_point_is_refused_by_name`
  (`render_tests`, a Vulkan device) draws a point of 9 pixels and checks
  its pixels, then a point of twice the host's largest and checks the
  refusal. On lavapipe in the container it passed
  (`measure/gz33s/lvp-test.sh point_past`, exit 0, `the host's largest
  point: 256`), and every test of `apple::agx::` passed there too: 499
  passed, 0 failed, 1 ignored (`lvp-test.sh apple::agx::`, exit 0). On
  helios, without a Vulkan device, the render test prints `SKIP`.
- **S4. The rerun.** The eight `rasterization.primitive_size.points.*`
  cases, one start of `deqp-vk` a case (`GZ28_BATCH=1`), on lavapipe, at
  `2be3bdeb3`, in 130 s (`measure/gz33s/rerun-rasterization.txt.gz`):

  | Case | Result | First line of vmlab-hv |
  | --- | --- | --- |
  | `point_size_128` | Pass | no refusal |
  | `point_size_256` | Pass | no refusal |
  | `point_size_512` | Fail (Incorrect rasterization) | `draw 0 wrote a point size of 511.95, past 256, the largest point of llvmpipe (LLVM 23.1.5, 256 bits), which would clamp it (N3 of GZ33o)` |
  | `point_size_1024` | Fail (Incorrect rasterization) | the same |
  | `point_size_2048` | Fail (Incorrect rasterization) | the same |
  | `point_size_4096` | Fail (Incorrect rasterization) | the same |
  | `point_size_8192` | Fail (Incorrect rasterization) | the same |
  | `point_size_10000` | Fail (Incorrect rasterization) | the same |

  The refused fragment job takes a channel error, and the guest reads the
  render target that the job did not write, so `deqp-vk` still says
  `Fail`. The cause of each failure is now named by vmlab-hv: a host limit
  of lavapipe, as GZ33o's first look said.

### N4: the case the binary lacks

- **S5. What the runner did.** `image.astc_sample.sample_alias` is in the
  must-pass list `vk-default` of the pin, and `deqp-vk` of the image has
  no such case: `--deqp-case=` and a case file both run nothing and print
  `Test run totals` with `Passed: 0/0`. Alone, the runner found no result
  and recorded `NoResult`. In a start of many (`GZ28_BATCH=0`) it was
  worse: the start ran the other cases, `settle_start` took the start as
  ended by its last case that ran (GZ33o's `image.txt.gz` has `@N
  dEQP-VK.image.astc_sample.sample_alias
  dEQP-VK.image.device_scope_access.comp_draw.2d.r8g8_snorm`), and the next
  start of the one case gave `NoResult` again.
- **S6. The fix.** A start ran to its end when its output has the line
  `Test run totals:` (`deqp_start_finished`), which a crash or a hang does
  not print. In such a start, when no case ended it, each case of the case
  file that it did not run is recorded as `NotSupported (not in the
  deqp-vk binary)`, after the cases that ran, with no `@N` line and no
  lines of vmlab-hv. A start of one case that ran none and printed its
  totals gives the same (`deqp_one_result`). A start without its totals is
  settled as before. The runner keeps the case lists as the must-pass
  list gives them, so a case that a later binary has runs again with no
  change to `asahi-deqp-vk.sh`.
- **S7. Tests.** `a_case_the_deqp_vk_binary_lacks_is_named_not_supported`
  (`s1_apple`, no machine) covers the totals, a start of one absent case,
  a start of three with the middle one absent (the case before it is not
  blamed), the same start without totals, and a lost device, which still
  ends the start. The earlier tests of `settle_start` pass with
  `finished` false.
- **S8. The rerun.** The case list has a second absent case,
  `image.astc_sample.host_copy_into_image`. The four cases of
  `image.astc_sample` and `image.general_layout.astc_sample`
  (`measure/gz33s/names-n4.txt`) on lavapipe:

  | Run | Commit | Result |
  | --- | --- | --- |
  | one start a case (`rerun-image-alone.txt.gz`) | `2be3bdeb3` | both `astc_sample.*` `NotSupported (not in the deqp-vk binary)`, both `general_layout.astc_sample.*` `NotSupported (VK_EXT_astc_decode_mode is not supported ...)` |
  | one start of all four (`rerun-image-batch.txt.gz`) | `cadbeb62f` | the same four results, one `@S` line, no `@N` line |

  A first batch run at `2be3bdeb3` ended with a panic of the runner (an
  index past the GPU lines of the cases that ran, for the absent cases).
  `cadbeb62f` gives an absent case no lines of its own and gives the
  kernel's ring to the last case that ran.

### Commands

On helios, as vmlab, `measure/gz33s/setup.sh` makes `b2254`: it clones the
branch into `b2254/src`, copies `gpu-assets` (its case lists have both
groups, so the image was not built again), runs the unit tests of S3 and
S7 and builds vmlab-hv. Then, from `b2254`:

```
./lvp-test.sh point_past            # S3, lavapipe in the container
./lvp-test.sh apple::agx::          # every agx device test on lavapipe
./rerun.sh rasterization 1 $PWD/names-n3.txt n3
./rerun.sh image 1 $PWD/names-n4.txt n4-alone
./rerun.sh image 0 $PWD/names-n4.txt n4-batch
```

`rerun.sh` calls `measure/gz28/run.sh` with `GZ28_LAVAPIPE=1` and the
names file. lavapipe was `vulkan-swrast` and `mesa` 1:26.3.1-3 and
`vulkan-icd-loader` 1.4.363.0-1, llvmpipe of LLVM 23.1.5.

## GZ31x: a slice of cases in one start of `deqp-vk` (R4 of GZ31q, card #2131)

Codes `X1` to `X8` are new and belong to this section. No model code
changed. No Apple file is in the repo or in CI (C2).

- **X1. What changed.** The runner of GZ28
  (`deqp_vk_cases_each_give_a_result` in `s1_apple.rs`) runs the cases of
  a slice in one start of `deqp-vk`, from a case file
  (`--deqp-caselist-file`) that it writes in the guest, and still gives
  one `@R` and one `@T` line a case. `VMLAB_HV_TEST_APPLE_<row>_BATCH`
  is the count of cases a start: 1, or unset, is the old mode of one start
  a case, and 0 runs the whole slice in one start. `measure/gz28/run.sh`
  passes `GZ28_BATCH`, 0 by default; `GZ28_BATCH=1` gives the old mode.
  `@T` of a case is now the host time from its `Test case` line to the
  next; a new line `@S <first case> <seconds>` is the start of `deqp-vk`
  before its first case. `table.py` reads `@R` and `@H` only and is
  unchanged.
- **X2. A case that ends its start.** `deqp-vk` ends its session after a
  `DeviceLost` result (`--deqp-terminate-on-device-lost` is on by
  default, `tcuTestSessionExecutor.cpp`) and after a `ResourceError`. The
  runner (`settle_start`) records the cases of a start up to the first one
  with no result (a crash) or with `DeviceLost`, `ResourceError`, `Crash`
  or `Timeout`; that case is named on stderr, each case of the start that
  did not run, or ran after it, gets a line `@N <case> <the case that
  ended the start>`, and a new start runs them. A start that ran fewer
  cases than it was given with none of these was ended by its last case.
  A start that ran no case records its first case with no result, so each
  start moves on. The runner did not know the result word `DeviceLost`
  before (a lost device gave `NoResult`); it does now. Unit tests:
  `a_start_of_deqp_vk_is_settled_case_by_case`,
  `the_cases_of_a_start_of_deqp_vk_are_read_in_order` and
  `a_case_file_is_written_in_short_lines`. No case of the four runs of X4
  lost the device or crashed `deqp-vk`, so the restart ran in the unit
  tests only.
- **X3. What a case of a start keeps.** The lines of vmlab-hv (`@H`) go
  with the case whose `Test case` line came last before them, and the
  kernel's ring (`dmesg -c`, `@K`), read after the start, with the case
  that ended it, or the last. `VMLAB_HV_TEST_APPLE_<row>_IMAGES` needs the
  old mode and says so. `_PRINT` prints each start's output and the end of
  its `.qpa` log.
- **X4. What ran.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2131`, on the code at `ee7306963`, on lavapipe in
  the throwaway archlinux container (`GZ28_LAVAPIPE=1`: `vulkan-swrast`
  and `mesa` 26.3.1-3, `vulkan-icd-loader` 1.4.363.0-1), no host GPU, no
  render node and no lock (MD15). The assets are a copy of
  `/home/vmlab/src/stc/gpu-assets`. `spirv_assembly 0 100 80` (100 cases,
  the first 100 of GZ31q's sample) and `api 0 300 1000` (300 cases, one in
  1,000 of 322,237), each with `GZ28_BATCH=1` and with `GZ28_BATCH=0`,
  the four runs side by side. The lines (`@R`, `@T`, `@S`, `@N`) are in
  `measure/gz31/gz31x-<group>-one-a-start.txt.gz` and
  `measure/gz31/gz31x-<group>-one-start.txt.gz`.

### The times

| Cases | Mode | Starts | Wall time of the run | Case time (`@T`) | Start (`@S`) | Mean `@T` |
|---|---|---|---|---|---|---|
| 100 of `spirv_assembly` | one start a case | 100 | 1,967 s | 1,919.5 s | (in `@T`) | 19.20 s |
| 100 of `spirv_assembly` | one start | 1 | 68 s | 7.9 s | 19.0 s | 0.08 s |
| 300 of `api` | one start a case | 300 | 295 s | 161.8 s | (in `@T`) | 0.54 s |
| 300 of `api` | one start | 1 | 144 s | 27.5 s | 0.8 s | 0.09 s |

The wall time is that of `run.sh` (the build, the boot, the case list read
from the image, and for one start the case file written, a line of names
at a time). R4 holds: a case of `spirv_assembly` took 17.1 to 24.7 s
alone, and the start that takes it is 19.0 s once; the 100 cases ran in
68 s of wall time instead of 1,967 s, 29 times faster. The start of
`deqp-vk` for `api` is short (0.8 s), and its cases ran in 144 s instead
of 295 s; the rest of the 144 s is the boot and the case list of 322,237
names.

### The results

- **X5. `spirv_assembly`: the same.** The 100 cases give the same result
  both ways: 65 Pass and 35 NotSupported. `opfma.fp16.vec3.rte.denorm_preserve.float_controls`,
  the one Fail of these cases in GZ31q, passes both ways: GZ31p (#2113)
  fixed it after GZ31q ran.
- **X6. `api`: one case differs, and not by the mode.** 299 of the 300
  give the same result both ways (91 Pass, 205 NotSupported and 3 Fail).
  `api.image_clearing.dedicated_allocation.clear_color_attachment.single_layer.a2r10g10b10_unorm_pack32_64x11_clamp_input_sample_count_2`
  passes in a start of its own and fails in the start of 300 ("Color value
  mismatch! Ref:(0, 0, 0, 0) ... Color:(0.599218, 0.608993, 0.14565,
  1)"). In both runs vmlab-hv refused the render with a channel error:
  llvmpipe has no colour framebuffer and no image of 2 samples (GZ26b2c,
  GZ26b2d). So the case reads memory that the refused render never wrote,
  whose content depends on what ran before in the process. Run alone in
  one start (`GZ28_NAMES`, `GZ28_BATCH=0`) it passes again. It is
  lavapipe's sample count, not the mode: on a host with 2 samples the
  render runs.
- **X7. Cases that read memory no render wrote** can differ between the
  two modes in the same way: in one start a case's memory can hold what
  an earlier case wrote, where a fresh process has zeroes. X6 is the only
  such case in these 400.
- **X8. The order.** In one start `deqp-vk` runs the cases in the order
  of its test tree, not of the case file; the runner records them in the
  order they ran, and the `@R` lines are the same set.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets`:

```
GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_BATCH=1 hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 100 80
GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_BATCH=0 hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 100 80
GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_BATCH=1 hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 300 1000
GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> GZ28_BATCH=0 hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 300 1000
```

The helper `b2131-measure.sh <list> <from> <count> <every>` on helios ran
the two modes of one group side by side, and `b2131-compare.py <old>
<new>` compared their `@R` lines.


## GZ32i: one thread of a draw at 2^23 steps on RADV (GU25's second half), and the null-descriptor cases of GZ32c on RADV (card #2157)

Codes `K1` to `K7` belong to this section. Its sources are A7 of GZ32a,
W7 of GZ32c (V13 of GZ31v), and GU25 of `GS1-GPU.md`. No Apple file is in
the repo or in CI (C2). The host GPU was `renderD129` (RADV
`RAPHAEL_MENDOCINO`, Mesa and `vulkan-radeon` 26.2.6-1,
`vulkan-icd-loader` 1.4.363.0-1.1, kernel 7.3.1), each run under
`flock win3d-gpu-AMD1.lock` with `timeout 1800`, RADV's ICD alone; the
longest hold took 84 s. Lavapipe ran in the archlinux container of MD15
(`vulkan-swrast` and `mesa` 26.3.1-3). On helios on 2026-12-13, work
folder `/home/vmlab/src/stc/b2157`, code at `86c9b6328`. No device was
lost: no line of any run names a lost device, a ring timeout or an Xid,
and every case and every render gave a result.

- **K1. What changed.** A device test,
  `render_tests::one_thread_of_a_draw_at_up_to_a_threads_most_steps_is_stopped_by_its_own_budget`,
  and a test-only reader of the last render's time on the host and on the
  device (`VulkanRenderer::last_render_time`). The test draws the looping
  triangle of GZ31y (#2135) with its loop made endless (`endless_loop`:
  `LOOP_101` with its `iadd r1, r1.sx, 1` made `iadd r1, r1.sx, 0`), under
  a scissor of one pixel and then of 8 by 8 pixels inside the triangle.
  Each thread runs until a thread's budget stops it, so the render's time
  is the time of one thread at that budget. The budget is a tenth of 2^23
  and then 2, 4, 6, 8 and 10 tenths (`set_draw_thread_steps`), the
  render's budget the whole `MAX_RENDER_STEPS`, so the count of the few
  fragments never refuses first. Each job is refused by one thread's
  budget, by name ("a thread of draw 0 ran past its N steps", #1889), and
  never by the render's count (#1908). The raising stops after a render
  past `SUBMISSION_BOUND_NS`. The test asserts no time; it prints a
  `GZ32i` line a render. On a host with no Vulkan device it returns early.
  `MAX_RENDER_STEPS`, `MAX_THREAD_STEPS`, `SUBMISSION_BOUND_NS` and
  `next_budget` do not change.
- **K2. GU25's second half on RADV: one thread of a draw at 2^23 steps
  took 86.2 ms on the device in a draw of one fragment, and 88.9 ms in a
  draw of 64.** Three runs gave 86.1 to 86.2 ms and 88.9 to 89.0 ms. The
  time grows in proportion to the steps, about 10.3 ns a step for a
  thread of a draw, from 8.6 ms at a tenth. The host's time was the
  device's and 2 to 22 ms more; the first run's last render of 64
  fragments took 107.1 ms on the host. `next_budget` takes the device's
  time (#1928). The lines are in `measure/gz32i/radv-thread-budget.txt.gz`
  (the first run) and `radv-thread-budget-again.txt.gz` (the third; the
  second's log was overwritten by it, its two lines at 2^23 are in the
  table).
- **K3. On lavapipe** one thread at 2^23 steps took 18.3 ms in a draw of
  one fragment. In a draw of 64 the render passed `SUBMISSION_BOUND_NS`
  at 8 tenths (130.9 ms), so the raising stopped there and 2^23 did not
  run (`measure/gz32i/lavapipe-thread-budget.txt.gz`). The first render
  of a start of the test, at a tenth, took 45.3 ms with lavapipe's
  start-up (G16).
- **K4. The thread budget fits in a submission on this GPU, by 11 %.**
  `MAX_THREAD_STEPS` (2^23) of a thread of a draw took at most 89.0 ms of
  the 100 ms of `SUBMISSION_BOUND_NS` on RADV's device. The steps of this
  loop are integer arithmetic. A thread of a kernel took 4.2 ns a step at
  2^23 (G16 of GZ27i, 35 ms), so a step of a draw's thread is about 2.5
  times as slow on this GPU. The doc of `MAX_THREAD_STEPS` bounds a thread
  whose every step walks the address table at about 9 ns a step (79 ms),
  measured on a kernel (G2 of `GZ27-REPORT.md`). Such an access in a
  draw's thread was not measured; if it is as much slower as an
  arithmetic step is, a thread of such accesses would pass the bound.
  No bound in the code changed.
- **K5. W7 and V13 on RADV: the 4 cases of W1 pass**
  (`measure/gz32c/cases-robustness.txt`, one start of `deqp-vk` a case, in
  39 s, `measure/gz32i/radv-gz32c-robustness.txt.gz`).
- **K6. The 37 cases of `measure/gz31v/cases-robustness.txt` all pass on
  RADV, and all pass on lavapipe** at the same code, one start of
  `deqp-vk` a case each (RADV in 84 s,
  `measure/gz32i/radv-gz31v-robustness.txt.gz`; lavapipe in 110 s,
  `measure/gz32i/lavapipe-gz31v-robustness.txt.gz`). RADV gives no other
  result than lavapipe for any of them. With A8 of GZ32a, V13 of GZ31v
  is answered for these cases.
- **K7. Left open.** The time on RADV of a draw's thread whose steps are
  accesses through the address table (K4).

The thread at each budget on RADV, from the first run: the render's time
on the device and on the host in ms.

| A thread's budget | Steps | 1 fragment, device | 1 fragment, host | 64 fragments, device | 64 fragments, host |
|---|---|---|---|---|---|
| 1/10 | 838,860 | 8.6 | 10.7 | 8.9 | 12.5 |
| 2/10 | 1,677,721 | 17.2 | 24.3 | 17.8 | 26.0 |
| 4/10 | 3,355,443 | 34.5 | 46.3 | 35.6 | 57.3 |
| 6/10 | 5,033,164 | 51.7 | 56.7 | 53.3 | 65.3 |
| 8/10 | 6,710,886 | 68.9 | 88.7 | 71.1 | 86.5 |
| 2^23 | 8,388,608 | 86.2 | 97.9 | 88.9 | 107.1 |
| 2^23, second run | 8,388,608 | 86.2 | 89.4 | 88.9 | 90.4 |
| 2^23, third run | 8,388,608 | 86.1 | 89.9 | 89.0 | 90.5 |
| Lavapipe, 2^23 | 8,388,608 | 18.3 | 18.3 | not run (130.9 at 8/10) | – |

The 37 cases (`dEQP-VK.robustness.` left out of each name): the result
and the case's time in s. *W1*: one of the 4 cases of GZ32c, which also
ran alone on RADV (K5) and passed.

| Case | Lavapipe | RADV |
|---|---|---|
| `buffer_access.compute.texel_copy.r32g32b32a32_uint.oob_storage_read.range_3_texels` | Pass, 3.6 | Pass, 3.5 |
| `image_robustness.bind.notemplate.r32f.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 2.1 | Pass, 1.8 |
| `image_robustness.bind.notemplate.r32i.dontunroll.nonvolatile.storage_image.fmt_qual.img.samples_1.1d.frag` | Pass, 1.8 | Pass, 1.5 |
| `image_robustness.bind.notemplate.r32i.dontunroll.volatile.storage_image.fmt_qual.img.samples_1.2d.frag` | Pass, 1.5 | Pass, 1.6 |
| `image_robustness.bind.notemplate.r32i.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.9 |
| `image_robustness.bind.notemplate.r32ui.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.1 | Pass, 1.8 |
| `image_robustness.bind.notemplate.r32ui.unroll.nonvolatile.storage_image.fmt_qual.img.samples_1.cube.frag` | Pass, 2.3 | Pass, 2.0 |
| `image_robustness.bind.notemplate.rg32f.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.8 |
| `image_robustness.bind.notemplate.rg32i.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 2.1 | Pass, 1.0 |
| `image_robustness.bind.notemplate.rg32ui.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.9 |
| `image_robustness.bind.notemplate.rgba32f.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.2 | Pass, 1.1 |
| `image_robustness.bind.notemplate.rgba32i.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.9 |
| `image_robustness.bind.notemplate.rgba32ui.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.1 | Pass, 1.0 |
| `image_robustness.push.notemplate.r32f.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.0 | Pass, 0.8 |
| `image_robustness.push.notemplate.r32i.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.1 | Pass, 0.9 |
| `image_robustness.push.notemplate.r32i.unroll.nonvolatile.storage_image.fmt_qual.img.samples_1.cube.frag` | Pass, 2.5 | Pass, 2.0 |
| `image_robustness.push.notemplate.r32ui.dontunroll.nonvolatile.storage_image.fmt_qual.img.samples_1.1d.frag` | Pass, 1.7 | Pass, 1.4 |
| `image_robustness.push.notemplate.r32ui.dontunroll.volatile.storage_image.fmt_qual.img.samples_1.2d.frag` | Pass, 1.7 | Pass, 1.4 |
| `image_robustness.push.notemplate.r32ui.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 1.0 |
| `image_robustness.push.notemplate.rg32f.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.2 | Pass, 0.8 |
| `image_robustness.push.notemplate.rg32i.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.9 |
| `image_robustness.push.notemplate.rg32ui.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.1 | Pass, 0.8 |
| `image_robustness.push.notemplate.rgba32f.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.8 |
| `image_robustness.push.notemplate.rgba32i.dontunroll.nonvolatile.sampled_image.no_fmt_qual.img.samples_1.cube_array.comp` | Pass, 1.1 | Pass, 0.8 |
| `image_robustness.push.notemplate.rgba32ui.dontunroll.volatile.storage_image.no_fmt_qual.img.samples_1.1d.comp` | Pass, 1.0 | Pass, 0.9 |
| `pipeline_robustness.robustness2.bind.notemplate.rgba32f.dontunroll.nonvolatile.storage_buffer.readwrite.no_fmt_qual.len_32.samples_1.1d.comp` | Pass, 1.2 | Pass, 0.8 |
| `pipeline_robustness.robustness2.bind.notemplate.rgba32f.dontunroll.nonvolatile.uniform_buffer.no_fmt_qual.len_32.samples_1.1d.comp` | Pass, 1.1 | Pass, 0.8 |
| `robustness2.bind.template.r32f.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_4.2d.comp` (W1) | Pass, 1.4 | Pass, 1.2 |
| `robustness2.bind.template.r32i.unroll.nonvolatile.storage_image.fmt_qual.null_descriptor.samples_1.1d.frag` | Pass, 1.8 | Pass, 1.7 |
| `robustness2.bind.template.r32ui.dontunroll.volatile.storage_image.fmt_qual.null_descriptor.samples_1.cube_array.frag` | Pass, 1.7 | Pass, 1.6 |
| `robustness2.bind.template.r32ui.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_1.cube_array.frag` (W1) | Pass, 2.4 | Pass, 2.1 |
| `robustness2.bind.template.rg32f.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_1.cube.frag` (W1) | Pass, 2.9 | Pass, 2.0 |
| `robustness2.bind.template.rg32i.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_1.cube.comp` | Pass, 1.7 | Pass, 1.5 |
| `robustness2.bind.template.rg32ui.dontunroll.volatile.storage_buffer_dynamic.readonly.no_fmt_qual.null_descriptor.samples_1.1d.comp` | Pass, 1.2 | Pass, 1.1 |
| `robustness2.bind.template.rgba32f.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_1.3d.frag` (W1) | Pass, 3.6 | Pass, 2.2 |
| `robustness2.bind.template.rgba32i.unroll.nonvolatile.sampled_image.no_fmt_qual.null_descriptor.samples_1.3d.comp` | Pass, 2.3 | Pass, 1.5 |
| `robustness2.bind.template.rgba32ui.dontunroll.volatile.storage_buffer.readwrite.no_fmt_qual.null_descriptor.samples_1.1d.comp` | Pass, 1.3 | Pass, 1.2 |

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy of `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_BATCH=1 GZ28_DIR=<work folder> GZ28_CASES=<absolute path of a case file> hv/docs/plans/phase-asahi/measure/gz28/run.sh robustness 0 100000 1
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_DIR=<work folder> GZ28_CASES=<absolute path of a case file> hv/docs/plans/phase-asahi/measure/gz28/run.sh robustness 0 100000 1
VMLAB_HV_TEST_REQUIRE_VULKAN=1 VMLAB_HV_TEST_AGX_RENDER_NODE=/dev/dri/renderD129 VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
  flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 <vmlab-hv-devices test binary> one_thread_of_a_draw --nocapture
```

On helios `b2157-cases.sh <case file> [lvp]` runs the first or the
second, `b2157-devbuild.sh` builds the test binary of `vmlab-hv-devices`,
`b2157-devradv.sh <filter> <label>` runs its tests on `renderD129` and
`b2157-devlvp.sh <filter> <label>` on lavapipe in the container.


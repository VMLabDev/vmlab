## GZ31o: two views of one storage image in one job (M1), and the write-back after a launch that saves itself (M2, card #2112)

Codes `P1` to `P7` belong to this section, and `M1` and `M2` are those of
GZ31g. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **P1. The cause of M1.** A compute job holds one host storage image for
  each image its launches name, found by the address of the view and its
  level (`vulkan_kernels.rs`, `host_image`). Mesa copies into an image
  through a view in a format of its own (a `D2Array` view of `uint` kind,
  as the debug lines of the rerun showed: `R8G8B8A8_UINT` for an
  `r8g8b8a8_unorm` image), and the next launch of the same job, deqp-vk's
  load or store, names the image in the test's format. A second view with
  other channels was refused by name ("two descriptors in one job ...").
- **P2. The same cause behind most of M2's image cases.** The check
  compared the layout and the channels only. A second view with the same
  channels and another kind (`r16g16_uint` read as `r16g16_snorm`), or
  another dimension, took the host image of the first view and its
  format, and the kernel read or wrote the texels in the wrong format:
  "Image comparison failed" with no line of vmlab-hv.
- **P3. The fix of M1.** `WrittenImage::aliases` says that two
  descriptors view the same texels in two forms: the same level, spans of
  guest memory that meet, and any field that differs. `compute::run`
  keeps the descriptors of the images the job holds. Before a launch that
  names another view of one of them, it waits for the launches before it
  and forgets the images, so the first view is written back to guest
  memory and the second is read from there. A write through one view is
  then seen through the other. The same view again, and a view of another
  level, need neither. In `host_image` any field that differs is now
  refused by name ("two descriptors of one launch ..."), which only two
  views in one launch can reach. That was not seen in the rerun.
- **P4. The cause of M2's `synchronization` cases.** deqp-vk's
  synchronization kernels run one thread that loops over the whole
  storage image. Such a kernel's threads save themselves (#1912), so its
  launch is submitted as it is recorded and leaves no command buffer. The
  wait after it returned at once when no command buffer was left, so the
  images the launch wrote were never copied out and written back, and
  neither were GD4's copies. The copy or the launch after it, or the next
  job, read the image as it was before. The debug lines of
  `op.single_queue.barrier.write_image_compute_read_copy_image_to_buffer`
  showed the image written by the launch and no write-back of it before
  the copy.
- **P5. The fix of M2.** `Dispatches` notes a submission of a part since
  the last wait. The wait then begins an empty command buffer, copies the
  written images out, and writes them and the copies back as usual.
- **P6. Tests.**
  `cdm_tests::a_launch_with_another_view_of_a_held_image_follows_its_write_back`
  runs five launches of one image: the same view twice, a view of another
  kind, one of other channels, and one of level 1. It checks
  `WrittenImage::aliases` and the waits and forgets of `compute::run`
  between them (no device). Two tests on a device now cover P5.
  `render_tests::a_kernel_writes_an_image_back_in_its_layout` also runs
  each case with a save area for every launch (a test switch, so that each
  launch is submitted as it is recorded). `render_tests::a_loop_past_its_budget_of_steps_goes_on_in_the_next_submission`
  also runs with `OUT` in GD4's copies. On lavapipe in the container, both
  fail without P5 and pass with it (`b2112-unit.sh`, on `93269ed00`).
  The tests of `apple::agx` on lavapipe in the container, with
  `VMLAB_HV_TEST_REQUIRE_VULKAN` set, on `93269ed00`: 436 passed, 0
  failed, 1 ignored.
- **P7. Left.** `image.queue_transfer.2d.16x15x16.e5b9g9r9_ufloat_pack32`
  of M2 still fails ("Transfer queue test") with no line. It failed the
  same way before, and it is not a storage-image case. Nine `format_reinterpret`
  cases of M1 passed on lavapipe before the fix, where they failed on
  RADV; the format of each is packed (`e5b9g9r9`, `r4g4b4a4`,
  `b5g6r5`). This was not traced. The fixes change no rule of the model
  for a GPU, and nothing was measured on one: this card did not use the
  host GPU.

**The rerun.** The 192 cases of M1 and M2 as GZ31g found them on RADV
(`measure/gz31o/cases.txt`; 88 and 43 of `image`, 6 and 55 of
`synchronization`). Before: on `54bdf2bce` (the `next` the card started
from). With P3 alone: on `befb65224`. After: on `93269ed00`. All ran on
helios on 2026-12-12, in `/home/vmlab/src/stc/b2112` (assets built there,
the kernel copied from `b2088/assets` after a download was refused with
HTTP 429), on lavapipe (Mesa 26.3.1, `vulkan-swrast 1:26.3.1-3`) in its
container. The lines are in `measure/gz31o/lavapipe-before-<group>.txt.gz`,
`lavapipe-m1-<group>.txt.gz` and `lavapipe-<group>.txt.gz`. The after
runs took 351 s for the 131 cases of `image` and 178 s for the 61 of
`synchronization`, each with a build and a boot. No case was left without
a result.

| Cases | Before: pass | Before: fail | P3 alone: pass | P3 alone: fail | After: pass | After: fail |
|---|---|---|---|---|---|---|
| M1, `image` | 9 | 79 | 88 | 0 | 88 | 0 |
| M1, `synchronization` | 0 | 6 | 0 | 6 | 6 | 0 |
| M2, `image` | 0 | 43 | 42 | 1 | 42 | 1 |
| M2, `synchronization` | 0 | 55 | 0 | 55 | 55 | 0 |
| all | 9 | 183 | 130 | 62 | 191 | 1 |

Before, the 79 and the 6 failed on the refusal of M1, and the 43 and the
55 with no line. With P3 alone the 6 of M1's `synchronization` lost the
refusal and failed with no line, as the 55 did.

```
GZ28_DIR=/home/vmlab/src/stc/b2112 GZ28_LAVAPIPE=1 GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz31o/cases.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh image 0
GZ28_DIR=/home/vmlab/src/stc/b2112 GZ28_LAVAPIPE=1 GZ28_NAMES=hv/docs/plans/phase-asahi/measure/gz31o/cases.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh synchronization 0
```


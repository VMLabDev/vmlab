## GZ31u: the background program's load of an attachment that is not stored (S3), and the empty sample mask of a multisample resolve (S4, card #2127)

Codes `V1` to `V7` belong to this section. Its sources are S3 and S4 of
GZ31h. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **V1. The cause of S3.** Mesa's `hk_build_bg_eot` loads every colour
  attachment of load op `LOAD` from texture slot `2 * rt`, whether the
  render pass stores it or not, and its end-of-tile program stores only
  the attachments of store op `STORE` (or with a resolve). Since F3 of
  GZ26b, the load of an attachment that is not stored is bound to an image
  of no contents and its write is discarded. That image took one class for
  all such loads, the class of the discarded writes, and when the
  discarded writes had more than one class (an `r32_uint` attachment and
  an `r8g8b8a8_unorm` one, both loaded and neither stored) the class was
  none, and the program was refused with "texture slot N is not the load
  of a stored render target". The `attachment` and `attachment_allocation`
  cases have random formats and load and store ops, so it was those.
- **V2. The fix of S3** (`background.rs`). Each load of an attachment that
  is not stored takes the class the discarded number already has (the
  number `discard_map` gave its write), else the class of the first
  discarded write, else float, and the host makes that image of that
  class. What the load samples is never seen, as its write is discarded,
  so only the class of the image and of the sample must agree.
- **V3. The cause of S4.** The cases write four colour attachments of one
  format. Every failing case of 4 samples is of a format of 8 or more tile
  bytes a sample (`r16g16b16a16`, `r32g32`, `r32g32b32a32`, and
  `a2b10g10r10_uint`, which the tile keeps as four `i16`). Mesa's
  tilebuffer layout (`agx_build_tilebuffer_layout`) spills an attachment
  that would make a tile of 16 by 16 pixels larger than
  `MAX_BYTES_PER_TILE` (32,767 bytes): of 8-byte samples at 4 samples the
  fourth (32 bytes times 256 pixels times 4 samples), of 16-byte samples
  more. The fragment program writes a spilled target by address with
  `imgw`, one sample at a time, only where
  `internal_coverage_mask` has the sample (`store_memory` of
  `agx_nir_lower_tilebuffer.c`). The deqp shader writes `gl_SampleMask`
  from a push constant, which the program applies with `sample_mask` at
  its start. The translator gave `internal_coverage_mask` as the
  invocation's sample bit, without the samples `sample_mask` killed, so a
  mask of 0 still wrote the spilled target, and so did every mask without
  sample 0 into sample 0. The cases of 4-byte formats spill nothing and
  passed. A debug log of one failing and one passing case showed the
  difference: the failing case's draws "store" through a PBE descriptor,
  and the program of the test's draw (`r16g16b16a16_uint`) stores three
  tile offsets with `st_tile` and the fourth target with `imgw`, after a
  read of `internal_coverage_mask` that follows `sample_mask r0l, r0h`.
- **V4. The fix of S4** (`translate/frag.rs`, `coverage`). In a fragment
  program `internal_coverage_mask` is the invocation's sample bit less the
  killed mask of `sample_mask` (GH5). `input_sample_mask`, the
  rasteriser's coverage, stays the sample's bit.
- **V5. Tests.** `render_tests::loads_of_two_unstored_attachments_of_different_classes_are_discarded`
  loads an `r32_uint` attachment from slot 0 into tile offset 0 and an
  `r8g8b8a8_unorm` one from slot 2 into offset 4, with render target 2 the
  only one stored, and checks that each load is bound to the number of its
  discarded write, of its class; before, it was refused.
  `translate::kernel::tests::the_coverage_mask_drops_the_samples_sample_mask_killed`
  runs `sample_mask 255, 0` and `sample_mask 4, 0` before a read of
  `internal_coverage_mask` and of `input_sample_mask` in the executor:
  the first gives 0 for a killed sample and the sample's bit for a live
  one, the second the sample's bit. The tests of `apple::agx` on lavapipe
  (`b2127-devlvp.sh apple::agx`) on `7b96286a5`: 441 passed, 0 failed, 1
  ignored.
- **V6. The cases of 2 samples are not shown.** llvmpipe has no image of 2
  samples ("a texture of ... of 2 samples, which llvmpipe ... has no host
  image of", GZ26b2c), so every 2-sample case of the lists fails on
  lavapipe before and after, the 6 of S4 among them (S4's 18 of GZ31h are
  12 of 4 samples and 6 of 2). The 2-sample cases of S4 are of 16-byte
  formats, which spill at 2 samples too, so they are of the same cause;
  they need a GPU with 2-sample images, and this card used none.
- **V7. The fix is in the model for every driver.** Neither fix depends on
  the host.

**The rerun.** Before: on `de0f66f15` (the `next` the card started from,
with the case lists). After: on `7b96286a5`. Both ran on helios on
2026-12-12, in `/home/vmlab/src/stc/b2127` (assets copied from
`gpu-assets`), on lavapipe (Mesa 26.3.1, `vulkan-swrast 1:26.3.1-3`) in its
container. The cases are the 28 of GZ31h with S3's line (22 failures and 6
that passed with it), the 18 of S4, and the 125 `multisample_resolve`
cases of GZ31h that passed, as a check (`measure/gz31u/cases-<group>.txt`,
by set in `cases-s3-`, `cases-s4-` and `cases-s4-pass-<group>.txt`). The
lines are in `measure/gz31u/lavapipe-before-<group>.txt.gz` and
`measure/gz31u/lavapipe-<group>.txt.gz`. The after runs took 256 s and
165 s.

| Cases | Before: pass | Before: fail | After: pass | After: fail |
|---|---|---|---|---|
| S3 | 6 | 22 | 28 | 0 |
| S4 of 4 samples | 0 | 12 | 12 | 0 |
| S4 of 2 samples (V6) | 0 | 6 | 0 | 6 |
| passing `multisample_resolve` of GZ31h, 4 samples | 49 | 0 | 49 | 0 |
| passing `multisample_resolve` of GZ31h, 2 samples (V6) | 3 | 73 | 3 | 73 |

After, no line of vmlab-hv names the background program, and no case
changed from pass to fail. The only lines at WARN are the 2-sample limits
of llvmpipe and one slow job.

```
GZ28_DIR=/home/vmlab/src/stc/b2127 GZ28_LAVAPIPE=1 GZ28_PRINT=1 \
  GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31u/cases-renderpasses.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh renderpasses 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2127 GZ28_LAVAPIPE=1 GZ28_PRINT=1 \
  GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31u/cases-renderpasses.dynamic_rendering.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh renderpasses.dynamic_rendering 0 100000 1
```

The debug log of V3 is `GZ28_LOG=info,vmlab_hv_devices::apple::agx=debug`
with `GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31u/diag-s4.txt`.


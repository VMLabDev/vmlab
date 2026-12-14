## GZ33z: `frag_side_effects` with `depth_never`, the tests at the `zs_emit` only, and plain writes of a killed sample (open points of GZ33r) (card #2266)

Codes `Z1` to `Z9` belong to this section. No Apple file is in the repo or
in CI (C2). Mesa's `agx_nir_lower_frag_sidefx.c`,
`agx_nir_lower_sample_mask.c`, `agx_nir_lower_sample_intrinsics.c`,
`hk_cmd_draw.c`, `hk_nir_lower_descriptors.c` and
`nir_lower_helper_writes.c`, and dEQP's
`vktRasterizationFragShaderSideEffectsTests.cpp`, were read for facts
only (D3). Nothing of them is copied. Software Vulkan ran only in the
lavapipe container (MD15). This card did not use the host GPU.

### `depth_never`

- Z1. The cause. The shader of
  `rasterization.frag_side_effects.*.depth_never` writes 1 into a storage
  buffer and a colour, under a depth test of `NEVER`. Every fragment
  must fail the test, so no colour is written, and the store must still
  happen. For a draw whose depth test is `NEVER` and whose shader writes
  memory, Mesa's Vulkan driver makes the AGX's depth function `ALWAYS`
  (`force_never_in_shader`, `hk_cmd_draw.c`) and its `zs_emit` writes
  the depth `NaN + FragCoord.z` (`insert_z_write`,
  `agx_nir_lower_frag_sidefx.c`, "to work around the hardware discarding
  depth=NEVER"). So the AGX fails a NaN depth under `ALWAYS`. The model
  gave the host the test `ALWAYS` and `FragDepth` NaN, which the host
  passes, so the colour was written: the gated store, the `imgw` and the
  `atomic` were not the cause.
- Z2. The fix (`translate/frag.rs`). A `zs_emit` of a NaN depth fails
  the samples it names: the program keeps them in a private mask and
  drops them from `SampleMask`, so the host writes no colour and no
  depth for them, and the program goes on, so a write to memory before
  or after the `zs_emit` happens, as the late tests of Vulkan want. The
  program's own tests (GZ33c) fail a NaN depth too, whatever the compare
  function, so an `imgw` after it stores nothing, and the coverage
  (`internal_coverage_mask`) drops those samples. NaN is tested on the
  bits, `(bits & 0x7fffffff) > 0x7f800000`, as `OpIsNan` needs the
  host's `SignedZeroInfNanPreserve` (GZ32d). Assumption: the AGX fails a
  NaN depth under every compare function and with any depth buffer.
  Mesa writes one only in this draw, so no other case was seen.
- Z3. The test is
  `a_nan_depth_of_a_zs_emit_fails_its_samples_and_keeps_the_side_effects`
  (`vmlab-hv-agx`, `translate/frag_tests.rs`). A `store` of 7 and an
  `atomic` add of 5 before and after a `zs_emit` of NaN write, and the
  `SampleMask` the program writes drops the sample. After a `zs_emit` of
  0.25 the sample is kept.

### The tests at the `zs_emit` only

- Z4. Rule 5 of `agx_nir_lower_sample_mask.c`: a `zs_emit` triggers the
  tests, and a `sample_mask` in the same program only discards. The model
  ran the tests at a `sample_mask` too (GZ33j), at the depth the program
  had so far, so a store by address could be held back by a test the AGX
  does not run. The fix: a `sample_mask` in a program with a `zs_emit`
  runs no tests (`FragState::tests_at_zs_emit`).
- Z5. The test is
  `a_store_by_address_in_a_program_with_a_zs_emit_waits_for_its_tests_only`
  (`vmlab-hv-devices`, `apple/agx/spill_tests.rs`). Under a `GREATER`
  test over 0.5, a `sample_mask 255, 255` at `FragCoord.z` 0.25 ahead of
  a `zs_emit` of 0.75 stores (before the fix it did not), and a
  `zs_emit` of 0.25 does not store, with the `sample_mask` before or
  after the `zs_emit`.

### N2 of #2253: a plain write of a killed sample

- Z6. The facts. The AGX predicates a plain store of a thread with no
  live sample: `agx_nir_lower_frag_sidefx.c` says "the hardware will
  predicate simple writes for us", and lowers only atomics with
  `nir_lower_helper_writes`, which guards them in software on the same
  condition (and plain stores too under sample shading). A discard is a
  `sample_mask` of no live sample (`demote_samples`). So yes, the AGX
  gates a plain write on the final coverage at the write: a sample that
  a `sample_mask` killed, by a failed test or by a discard, writes
  nothing.
- Z7. The fix (`frag.rs`, `memory.rs`, `kernel.rs`, `texel.rs`). In a
  program with a `sample_mask`, a plain `store`, an `atomic` and an
  `imgw` by address happen only while the invocation has a live sample:
  one of `SampleMask`'s input (the invocation's samples) that no
  `sample_mask` killed so far (`Tx::has_live_sample`). A NaN depth of a
  `zs_emit` (Z2) does not count, as its tests are late. The executor
  gives `SampleMask`'s input as the bit of its one sample.
- Z8. The tests are `a_plain_store_and_an_atomic_wait_for_a_live_sample`
  (`frag_tests.rs`): after a `sample_mask 255, 0` neither the `store`
  nor the `atomic` writes, with or without tests, and before it both
  do. `the_coverage_mask_drops_the_samples_sample_mask_killed`
  (`kernel_tests.rs`, S4 of GZ31h) changes with the fix: a killed sample
  stores no coverage mask at all, and a live one stores it as before.

### The reruns on lavapipe

- Z9. At `e2b92cc39` (`next`, before) and `e4243c728` (this card's code;
  the commits after it change only the layout of tests and this file),
  each list in one start of deqp-vk (`GZ28_BATCH=0`):

| Run | Pass | Fail | NoResult | NotSupported |
| --- | --- | --- | --- | --- |
| `fragment_operations`, 151 cases, before | 106 | 5 | 5 | 35 |
| `fragment_operations`, 151 cases, this card | 106 | 5 | 5 | 35 |
| `frag_side_effects`, 20 cases, before | 16 | 2 | 0 | 2 |
| `frag_side_effects`, 20 cases, this card | 18 | 0 | 0 | 2 |

  `color_at_beginning.depth_never` and `color_at_end.depth_never` go
  from Fail to Pass. Every other case has the same result before and
  after, so no case goes back. The two `NotSupported` are
  `depth_bounds` (no `depthBounds` on lavapipe).

  The eight `early_fragment` cases of R8 of GZ33r, each alone and
  printed (`GZ28_BATCH=1`, `GZ28_PRINT=1`), by their `.qpa` result, are
  as at GZ33r: `early_fragment_tests_depth` and `_stencil` pass,
  `discard_early_fragment_tests_depth` and `_stencil` and
  `samplemask_early_fragment_tests_depth_samples_4` pass (the harness
  counts them NoResult, R8 of GZ33r),
  `samplemask_early_fragment_tests_depth_samples_2` fails with "Value
  out of range", `samplemask_no_early_fragment_tests_depth_samples_2`
  with "Rendered depth value [ 0, 0, 0] is not correct: 0 != 0.5f", and
  `sample_count_early_fragment_tests_depth_samples_2` with "Rendered
  color image is not correct".

Lavapipe was `vulkan-swrast 1:26.3.1-3` (`mesa 1:26.3.1-3`), as at
GZ33r. The runs used `measure/gz28/run.sh` with `GZ28_LAVAPIPE=1`,
through the helper scripts `b2266-*.sh` and the work folder `b2266` on
helios. The lines of each run are in its `results/` there, not in the
repo.

### Host limits of lavapipe

The `early_fragment` cases of 2 samples cannot run on lavapipe, whose
colour framebuffers and images have 1, 4 and 8 samples only. Their
fragment jobs fail with "a render pass of 2 samples, which llvmpipe ...
does not give every colour framebuffer (TYPE_1 | TYPE_4 | TYPE_8)"
(GZ26b2c) and "a texture of R8G8B8A8_UNORM of 2 samples, which llvmpipe
... has no host image of" (GZ26b2d), in this run's log:

- `samplemask_early_fragment_tests_depth_samples_2`
- `samplemask_no_early_fragment_tests_depth_samples_2`
- `sample_count_early_fragment_tests_depth_samples_2`
- `sample_count_early_fragment_tests_depth_samples_2_maintenance5`
- `sample_count_early_fragment_tests_depth_alpha_to_coverage_samples_2_maintenance5`

They were not run on another host: this card does not use the host GPU.

### What is open

- `sample_count_early_fragment_tests_depth_samples_4` and
  `_samples_4_maintenance5` fail with "Rendered color image is not
  correct" on lavapipe, before and after this card. They are of 4
  samples, so they are no host limit, and their cause is not found.

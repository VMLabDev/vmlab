## GZ34c: `early_fragment_tests` with depth at 4 samples renders the wrong colour (open point of GZ33z) (card #2272)

Codes `C1` to `C6` belong to this section. No Apple file is in the repo or
in CI (C2). Mesa's `agx_nir_lower_sample_mask.c`, `agx_nir_prolog_epilog.c`
and `agx_linker.h`, and dEQP's `vktFragmentOperationsEarlyFragmentTests.cpp`,
were read for facts only (D3). Nothing of them is copied. Software Vulkan
ran only in the lavapipe container (MD15). This card did not use the host
GPU.

### The cause

- C1. The case. `sample_count_early_fragment_tests_depth_samples_4` (and
  `_maintenance5`) draws twice into a colour target of 4 samples cleared
  to (0, 0, 0, 1), with its resolve. The second draw has the pipeline's
  sample mask `0xAAAAAAAA` and a shader of `early_fragment_tests` that
  writes `gl_SampleMask[0] = 0` and the colour yellow. Every sample is
  killed after its early tests, so the resolved image must stay black.
- C2. What the model rendered. Printed alone (`GZ28_PRINT=1`,
  `VMLAB_HV_TEST_APPLE_GZ28_IMAGES=1`) at `5f5e017a5`, the result is
  black everywhere, with alpha 128 instead of 255 in the 496 pixels of the
  triangle that passes the depth test ("max difference = (0, 0, 0,
  0.498039)"). So samples 1 and 3, the ones of the pipeline's mask, were
  written (0, 0, 0, 0), and samples 0 and 2 kept the clear colour.
- C3. Why. With `early_fragment_tests` the tests run at the start
  (`run_tests_at_start`), and by rule 4 of `agx_nir_lower_sample_mask.c` a
  tested sample can no more be discarded by a `sample_mask`. So Mesa's
  epilog masks the colour in software: a discard is ANDed into a mask of
  the samples still written (`masked_samples`, the link flag
  `sample_mask_after_force_early`), and the epilog's `st_tile` takes that
  mask, in a register, as its sample mask. A `st_tile` leaves the samples
  outside its mask in the tile. The model wrote the colour output for the
  invocation's sample only when the `st_tile`'s mask named it, and else
  kept the output's start value, which was 0 in every channel. The host
  writes the output into each covered sample, so a sample that the store
  left out took (0, 0, 0, 0) instead of keeping the tile.
  The in-shader depth test of GZ33c and the `SampleMask` output of GZ33z
  were not the cause: the program writes no memory, so it runs no tests
  of its own, and its `sample_mask` keeps every sample.

### The fix

- C4. A render target whose `st_tile`s can leave out one of the draw's
  samples starts its output at the tile's value, read through the target's
  input attachment, as a target the program reads (`ld_tile`) and a
  partial store into an integer target (GZ31m) already do
  (`output_prologue`, `some_samples_store`, `translate/frag.rs`). The
  stores can leave out a sample when the immediates of all their sample
  masks miss one of the draw's samples, or when one has its mask in a
  register in a program with a `sample_mask`: Mesa masks the colour so
  only after a discard in a program of `early_fragment_tests`, whose tests
  ran by a `sample_mask` of every sample at the start
  (`run_tests_at_start`; a write of `gl_SampleMask` is a discard,
  `agx_nir_lower_sample_intrinsics.c`). A register in a program with no
  `sample_mask` is the sample of a loop over every sample (GZ9d, a
  multisampled background program), which leaves none out, so it reads no
  tile. The first form of the fix read the tile for every register mask,
  and `just ci::check` failed
  `mesas_multisampled_spilled_render_targets_are_written_a_sample_at_a_time`
  (`vmlab-hv-devices`), whose background program stores each sample by a
  register.
- C5. The test is
  `a_store_of_some_samples_keeps_the_tile_in_the_samples_it_leaves_out`
  (`vmlab-hv-agx`, `translate/frag_tests.rs`). A `st_tile` of white whose
  mask is a register naming no sample, or sample 1 only, or an immediate
  of no sample, gives the tile's value read from the input attachment; one
  whose register names the invocation's sample 0 gives white (each after
  a `sample_mask 255, 255`). A store of every sample reads no tile, nor
  do stores of sample 0 and sample 1 by immediates into a target of 2
  samples (into one of 4 samples they read it), nor a store by a register
  in a program with no `sample_mask`.

### The reruns on lavapipe

- C6. At `5f5e017a5` (`next`, before) and `78bc9934e` (this card's code;
  `9b413cbd3`, the first form of the fix, gave the same results),
  each list in one start of deqp-vk (`GZ28_BATCH=0`):

| Run | Pass | Fail | NoResult | NotSupported |
| --- | --- | --- | --- | --- |
| `fragment_operations`, 151 cases, before | 106 | 5 | 5 | 35 |
| `fragment_operations`, 151 cases, this card | 111 | 5 | 0 | 35 |
| `frag_side_effects`, 20 cases, before | 18 | 0 | 0 | 2 |
| `frag_side_effects`, 20 cases, this card | 18 | 0 | 0 | 2 |

  `sample_count_early_fragment_tests_depth_samples_4` and
  `_samples_4_maintenance5` go from Fail to Pass, also each alone and
  printed (`GZ28_BATCH=1`). `discard_early_fragment_tests_depth` and
  `_stencil` and `samplemask_early_fragment_tests_depth_samples_4` go from
  NoResult to Pass: they passed in the printed runs of GZ33r and GZ33z
  too, where the harness counted them NoResult (R8 of GZ33r). The five
  cases that fail are those of 2 samples, a host limit of lavapipe (below):
  `samplemask_early_fragment_tests_depth_samples_2` and
  `samplemask_no_early_fragment_tests_depth_samples_2` go from NoResult to
  Fail, and the three `sample_count_..._samples_2` cases fail with "Sample
  count value outside expected range" instead of "Rendered color image is
  not correct". No case goes from Pass to another result. The
  `frag_side_effects` cases have the same result before and after; the two
  `NotSupported` are `depth_bounds`.

  The eight `early_fragment` cases of R8 of GZ33r, each alone and printed
  (`GZ28_BATCH=1`, `GZ28_PRINT=1`), at `78bc9934e`:
  `early_fragment_tests_depth` and `_stencil`,
  `discard_early_fragment_tests_depth` and `_stencil` and
  `samplemask_early_fragment_tests_depth_samples_4` pass;
  `sample_count_early_fragment_tests_depth_samples_2` fails with "Rendered
  color image is not correct"; `samplemask_early_fragment_tests_depth_samples_2`
  (`.qpa`: "Value out of range") and
  `samplemask_no_early_fragment_tests_depth_samples_2` (`.qpa`: "Rendered
  depth value [ 0, 0, 0] is not correct: 0 != 0.5f") are counted
  NoResult, as at GZ33z.

Lavapipe was `vulkan-swrast 1:26.3.1-3` (`mesa 1:26.3.1-3`), as at GZ33z.
The runs used `measure/gz28/run.sh` with `GZ28_LAVAPIPE=1`, through the
helper scripts `b2272-*.sh` and the work folder `b2272` on helios. The
lines of each run are in its `results/` there, not in the repo.

### Host limits of lavapipe

The `early_fragment` cases of 2 samples still cannot run on lavapipe,
whose colour framebuffers and images have 1, 4 and 8 samples only: their
fragment jobs fail with "a render pass of 2 samples, which llvmpipe ...
does not give every colour framebuffer (TYPE_1 | TYPE_4 | TYPE_8)"
(GZ26b2c), in this run's log. Their results say nothing of the model.
They were not run on another host: this card does not use the host GPU.

### What is open

Nothing of this card. The cases of 2 samples need a host with 2-sample
colour targets.

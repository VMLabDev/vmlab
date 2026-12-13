## GZ33r: `early_fragment_tests` with depth, and a plain store not gated by the tests (N2 of GZ33o, C8 of GZ33c) (card #2253)

Codes `R1` to `R9` belong to this section. No Apple file is in the repo or
in CI (C2). Mesa's `agx_nir_lower_sample_mask.c`,
`agx_nir_lower_frag_sidefx.c`, `agx_linker.h` and `hk_cmd_draw.c` were
read for facts only (D3). Nothing of them is copied. Software Vulkan ran
only in the lavapipe container (MD15). This card did not use the host
GPU.

### The cause

- R1. `fragment_operations.early_fragment.early_fragment_tests_depth`
  failed with "Value out of range": its fragment shader declares
  `early_fragment_tests` and counts its invocations with
  `imageAtomicAdd`. The count must be that of the fragments that pass the
  depth test (416 to 608), and the model counted every fragment. Mesa
  lowers the image atomic to an `atomic` at the texel's address. For a
  program that declares `early_fragment_tests` and writes memory,
  `agx_nir_lower_sample_mask.c` puts a `sample_mask` of every sample at
  its start (`run_tests_at_start`): the AGX tests each sample there and
  kills the samples that fail, and a thread writes memory only for its
  live samples. The model's tests in the program (GZ33c, GZ33j) ran only
  in a program with an `imgw`, so the `atomic` was not gated, and the
  host tests depth after a shader that writes memory.
  `early_fragment_tests_stencil` failed in the same way.
- R2. C8 of GZ33c, as GZ33j left it open: a plain `store` (and an
  `atomic`) to guest memory was not gated by the tests in any program.

### Where the AGX gates a write, and the fix

- R3. The facts. A `sample_mask` runs the tests of the samples it names
  and kills those that fail, and with no `zs_emit` and no `sample_mask`
  the AGX tests before the program (GZ33j, J7). A `zs_emit` runs the
  tests late and kills no sample: `agx_nir_lower_frag_sidefx.c` puts one,
  of `FragCoord.z`, into a program that writes memory without
  `early_fragment_tests`, before its first colour output, "to ensure the
  side effects happen even for killed pixels", as the late tests of
  Vulkan require. The stores by address of a spilled render target are
  masked in software by Mesa's epilog with the coverage, which holds the
  tests' result (GZ33c), and are not affected by this.
- R4. The fix (`translate/frag.rs`, `kernel.rs`, `memory.rs`).
  `frag::plain_writes_tested` says whether a fragment program's plain
  `store` and `atomic` wait for the tests: the program has no `zs_emit`,
  and it has such a write after its first `sample_mask`, or has one and
  no `sample_mask`. Such a program runs the tests itself as GZ33c's
  programs do (it reads the old depth and stencil through the input
  attachments, and its draw is drawn a primitive at a time, GZ33j), and
  `device_store` and `atomic` are gated on the flag of the tests
  (`plain_write_passed`). A gated-off `atomic` returns 0. A program with
  a `zs_emit` writes whatever its tests give and, without an `imgw`,
  reads no depth for them, as before.
- R5. A first version of the fix (`8fd767acf`) also gated a write after
  a `zs_emit`. It gave the same dEQP results as R4 in the runs below, but
  it is against R3, so `d2b7d59b6` gates only the writes after a
  `sample_mask` or in a program with neither instruction.
- R6. The test is
  `a_plain_store_and_an_atomic_wait_for_the_tests_where_the_agx_runs_them`
  (`vmlab-hv-agx`, `translate/frag_tests.rs`), in the SPIR-V executor. A
  `store` of 7 and an `atomic` add of 5 into a word that holds 1, at
  `FragCoord.z` 0.25 under a `GREATER` depth test: after a `sample_mask
  255, 255` and in a program with neither instruction, they write over
  the old depth 0.0, do not write over 0.5, and read the depth input.
  Without tests they write and read no depth. Before a `zs_emit`, after
  one, and after a `sample_mask` in a program that also has one, they
  write over 0.5 and read no depth. The test has no wall-clock limit.

### The reruns on lavapipe

- R7. The 151 cases of the image's `fragment_operations` list, in one
  start of deqp-vk each time (`GZ28_BATCH=0`):

| Code | Pass | Fail | NoResult | NotSupported |
| --- | --- | --- | --- | --- |
| `52ac744d3` (`next`, before) | 104 | 7 | 5 | 35 |
| `8fd767acf` (R5) | 106 | 5 | 5 | 35 |
| `d2b7d59b6` (this card) | 106 | 5 | 5 | 35 |

  `early_fragment.early_fragment_tests_depth` and
  `early_fragment.early_fragment_tests_stencil` go from Fail to Pass, and
  none from Pass to Fail. Alone (`GZ28_BATCH=1`) at `d2b7d59b6` they pass
  in 0.5 s and 0.6 s, the count 496 and 512.

- R8. The cases that do not pass at `d2b7d59b6`, each alone with its log
  printed (`GZ28_PRINT=1`), and their first line:

| Case (`early_fragment.`) | Run alone | First line |
| --- | --- | --- |
| `discard_early_fragment_tests_depth` | NoResult, the log says Pass | "Rendered color image is not correct  Pass (Success)", count 496 |
| `discard_early_fragment_tests_stencil` | NoResult, the log says Pass | the same, count 512 |
| `samplemask_early_fragment_tests_depth_samples_4` | NoResult, the log says Pass | the same, count 528 |
| `samplemask_early_fragment_tests_depth_samples_2` | NoResult, the log says Fail | "Value out of range", count 0 |
| `samplemask_no_early_fragment_tests_depth_samples_2` | NoResult, the log says Fail | "Rendered depth value [ 0, 0, 0] is not correct: 0 != 0.5f" |
| `sample_count_early_fragment_tests_depth_samples_2` | Fail | "Rendered color image is not correct" |

  The four other `sample_count_early_fragment_tests_depth` cases of 2
  and 4 samples (with `_maintenance5` and `alpha_to_coverage`) fail with
  the same line in the batch. NoResult is the harness's: deqp-vk prints
  the case's message on the line of its result, which the harness does
  not read, and the case's `.qpa` result is the one in the column. The
  cases of 2 samples run fragment jobs that lavapipe refuses (GZ26b2c,
  GZ26b2d), and the colour of the multisampled cases is left open.

  The same eight cases alone at `52ac744d3`, by their `.qpa` result:
  `discard_early_fragment_tests_depth` and `_stencil` failed with "Value
  out of range" (count 1024, every fragment), as did
  `early_fragment_tests_depth` and `_stencil`. So the fix also makes the
  two `discard_` cases pass, though the harness counts them NoResult
  before and after. `samplemask_early_fragment_tests_depth_samples_4`
  passed with the count 1024 (its range is wide enough) and passes with
  528. The three cases of 2 samples failed with the same lines as now.

- R9. The 20 cases of `rasterization.frag_side_effects`, whose shaders
  write memory under the late tests (`stencil_never`, `depth_never`) or
  with a `sample_mask` (`sample_mask_before`, `_after`), in one start:
  16 Pass, 2 Fail and 2 NotSupported at `52ac744d3`, at `8fd767acf` and
  at `d2b7d59b6`, the same cases each time. The two that fail,
  `color_at_beginning.depth_never` and `color_at_end.depth_never`, fail
  before this card with "color buffer with unexpected values".

Lavapipe was `vulkan-swrast 1:26.3.1-3` (`mesa 1:26.3.1-3`,
`vulkan-icd-loader 1.4.363.0-1`). The runs used
`measure/gz28/run.sh` with `GZ28_LAVAPIPE=1`, through the helper scripts
`b2253-*.sh` and the work folder `b2253` on helios. The lines of each run
are in its `results/` there, not in the repo.

### What is open

- `rasterization.frag_side_effects.*.depth_never`: the colour of a draw
  whose depth test is `NEVER` and whose shader writes memory. Mesa makes
  the hardware test `ALWAYS` and the depth NaN for it
  (`force_never_in_shader`, `insert_z_write`).
- The multisampled `early_fragment` cases of R8.
- A program with a `zs_emit` and a `sample_mask` still runs the tests at
  both for its stores by address (GZ33j), where the AGX runs them at the
  `zs_emit` only (rule 5 of `agx_nir_lower_sample_mask.c`).

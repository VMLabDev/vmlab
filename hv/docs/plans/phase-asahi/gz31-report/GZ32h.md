## GZ32h: the review notes of #2143 and #2144 (N1, N2 of #2143, F1 of #2144, card #2153)

Codes `J1` to `J5` belong to this section. No Apple file is in the repo
or in CI (C2). The card ran on lavapipe only, in the container of MD15:
no host GPU and no lock.

- **J1. N1 of #2143.** An `imgw` of the preamble through a state slot
  that a state store fills at a computed offset (GZ32b) was taken
  without a word, where a sample in the same position is refused
  (`translate/sample.rs`). It is now refused by name: "an imgw in the
  preamble of a slot filled at a computed offset" (`translate/image.rs`,
  `imgw`). Test:
  `computed_tests::an_imgw_or_a_sample_in_the_preamble_through_a_slot_filled_at_a_computed_offset_is_refused`
  (the `imgw` and the `smpi` of GZ32b's tests in the preamble, as a
  kernel and as a fragment program, each refused by its line).
- **J2. N2 of #2143.** `compute::image_slots` took an error of
  `translate::computed_state_slots` as no computed slot
  (`unwrap_or_default`). It now returns the error, and
  `compute::translate_kernel`, `draw::storage_images` and
  `draw::written_images` pass it on with the name of the program. Test:
  `spill_tests::image_slots_passes_on_an_error_of_the_computed_slots` (a
  state store in the main part, which `bindless::find` refuses, is
  refused by name by all three).
- **J3. F1 of #2144.** The sentence of W4 of GZ32c that said the
  bindings key the translation is corrected: a draw's shaders are kept
  per plan by stage, USC word list and link (`known` in `draw.rs`), and
  the null slots come from the descriptors of that word list, so one key
  cannot have two sets of null slots within a plan.
- **J4. The rerun.** The 9 cases of `measure/gz32b/cases-binding_model.txt`
  on lavapipe (`vulkan-swrast 1:26.3.1-3`, `mesa 1:26.3.1-3`, llvmpipe on
  LLVM 23.1.5) in its container, on helios on 2026-12-13, in
  `/home/vmlab/src/stc/b2153`, at `da20f8913` (J1 and J2; the next commit
  changes only the formatting), with the assets of `gpu-assets` copied:
  5 pass and 4 fail, the same cases with the same lines as B6 of GZ32b.
  No new failure. The lines are in `measure/gz32h/lavapipe-binding_model.txt.gz`.
- **J5. Commands.** `b2153-run.sh ''` on helios (the scripts of GZ32b
  with `b2153` for `b2143`), which is:

```
GZ28_DIR=/home/vmlab/src/stc/b2153 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz32b/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```


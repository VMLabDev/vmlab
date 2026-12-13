## GZ32e: a computed `imgw` in a vertex shader, a stale load that overlaps from below, and the doc of `computed_key` (N1 to N3 of the review of #2136, card #2146)

Codes `I1` to `I6` belong to this section. `N1` to `N3` are the notes of
the review of #2136 (GZ31z). No Apple file is in the repo or in CI (C2).
The card ran on lavapipe only, in the container of MD15: no host GPU and
no lock.

- **I1. N2: a vertex shader's `imgw` at a computed offset.** The draw
  gave the images by address of the table's PBE descriptors, and their
  keys (`Bindings::computed_pbes`), to a fragment shader only. A vertex
  shader's `imgw` at a computed offset put its key in the probe, and in
  the real draw `imgw_computed` found no key of its tag and wrote
  nothing, with no line. The draw now gives them to a shader of either
  stage through one function, `draw::bind_computed_pbes`, after the
  stage's storage images. The key's tag still picks the stage's own
  `imgw`s (`TAG_VERTEX`), so a fragment shader's keys do not match a
  vertex shader's writes. Test:
  `probe_set_tests::a_shader_of_either_stage_takes_the_images_of_the_computed_pbes`
  (a vertex shader's key and an 8 by 8 PBE give the key at
  `COMPUTED_PBE_SLOT` and the image by address at its base).
- **I2. N3: a stale load that overlaps from below.** The stale-load check
  of Z5 (`draw::table_parts`) asked only whether the base of a written
  image fell in the loaded texture's range, so a write that starts before
  the texture and reaches into it passed. `draw::written_images` now
  gives each written image as a range, `draw::written_span`: from its
  base to the end of its last layer, the last row of a linear level and
  the last row of tiles of a tiled one (the tiles' padding is in the
  range, which only widens the check). The check is an overlap of the two
  ranges, and its line names the written range ("which the program also
  writes (at X to Y)"). Tests:
  `a_computed_load_of_an_image_the_program_writes_is_refused` (now also a
  write from 0x100 below the texture into it is refused, and one that
  ends at the texture's base is not) and
  `the_span_of_a_written_image_covers_its_last_row_and_layer` (a linear
  level of two layers and a tiled multisampled one), both in
  `probe_set_tests.rs`.
- **I3. N1.** The doc line of `computed_key` (`translate/computed.rs`)
  sat above `sample_tag`. It is back on `computed_key`. No test: no code
  changed.
- **I4. The rerun.** The 50 `binding_model` cases of Z8
  (`measure/gz31z/cases-binding_model.txt`), on helios on 2026-12-13, in
  `/home/vmlab/src/stc/b2146` (assets copied from `gpu-assets`), on
  lavapipe in its container (`vulkan-swrast 1:26.3.1-3`, `mesa
  1:26.3.1-3`, `vulkan-icd-loader 1.4.363.0-1`), in one start of
  `deqp-vk`, at `1cbfddf9c` (I1 and I2; the later commits of the card
  change only the format of the code and the tests): 21 pass and 29 fail,
  as in Z8. The same cases pass, and each failure has the same first line
  of vmlab-hv as in Z8 but for its addresses; the 2 lines of Z5 now give
  the written range. 34.0 s of case time, the slowest case 2.8 s. No case
  was without a result and no line was cut by the kernel. The lines are in
  `measure/gz32e/lavapipe-binding_model.txt.gz` (the `@H` lines at INFO
  that are not channel errors left out).
- **I5. No new failure.** I1 and I2 change no result of the 50 cases.
  Which of them, if any, has a vertex shader with an `imgw` at a computed
  offset was not read from the logs. The tests of I1 and I2 are the
  evidence of the fixes.
- **I6. Not run.** RADV and any other driver.

### Commands

On helios, as vmlab, with the assets at `/home/vmlab/src/stc/b2146/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2146 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 \
  GZ28_CASES=<checkout>/hv/docs/plans/phase-asahi/measure/gz31z/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

`b2146-setup.sh` brings `b2146/src` to the newest `card-2146` and copies
the assets, and `b2146-lvp.sh <tag>` runs the command above from it.


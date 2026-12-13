## GZ33b: one table for both programs of a draw, and a key tag past 16 KiB (Q3 of GZ32t, card #2211)

Codes `B1` to `B5` belong to this section. Its sources are O5 and O7 of
GZ32t, Z10 of GZ31z and GZ32b. No Apple file is in the repo or in CI
(C2). The card ran on lavapipe only, in the container of MD15: no host
GPU and no lock.

- **B1. The table of a draw is one for both programs.** `draw::resolve`
  reads one table from the probe of the draw and gives it to the vertex
  and the fragment program, so each program finds in it the keys of the
  other. `draw::table_parts` now binds such an element blank: Mesa's null
  texture at the zero page (`sampling::blank_descriptor`), shaped as the
  first array of the program (`sampling::null_texture`), at the element's
  place, so the program's own elements keep theirs. A key is the other
  program's when its tag's vertex bit (`translate::tag_is_vertex`) differs
  from that of every tag of the program (`Interface::table_tags`); every
  tag of one program has its stage's bit. A key of the program's own stage
  that no sample of it has is still refused by name, as before. The
  program never samples the blank element: its search for its own key,
  whose tag is its own, never finds the other program's key.
- **B2. The tag holds 64 KiB of a part.** The tag of a key is 18 bits,
  bits 40 to 57 (`translate::Tag`, a `u32`), where it was 16 bits, 40 to
  55: the vertex bit, the preamble bit, the PBE bit and 15 bits of the
  offset in half words. 64 KiB is the most code of a part that the model
  reads (`background::MAX_CODE`), so the refusal of `sample_tag` stays as
  a guard that no program the model reads reaches.
  `translate::BELOW_ZERO_KEY` moved from bit 56 to bit 62, below
  `SAMPLER_KEY` (bit 63). The address of a key stays below bit 40.
- **B3. Tests.**
  `probe_set_tests::an_element_of_the_other_program_of_the_draw_is_bound_blank`
  gives a table of a vertex key and a fragment key (tag `0x10338`, the
  `0x4338` of GZ32t in the new layout) to each program: each binds its
  own texture and the other element blank at the zero page with every
  channel zero, and a key of the program's own stage that no sample has
  is refused. `computed::tests::a_sample_past_16_kib_of_its_part_takes_a_tag_of_its_offset`
  runs the probe of a sample at byte 16,386 of the main part: its key has
  the tag of that offset, the address below it and no other bit, and with
  an offset below zero `below_zero` names the sample's byte.
  `a_sample_past_the_bytes_a_tag_holds_is_refused_by_name` now builds a
  program past 64 KiB.
- **B4. The rerun.** The 3 cases (`measure/gz33b/cases-binding_model.txt`)
  ran on helios on 2026-12-13, in `/home/vmlab/src/stc/b2211` (the assets
  copied from `gpu-assets`), on lavapipe in its container
  (`vulkan-swrast` and `mesa` 1:26.3.1-3, `vulkan-icd-loader`
  1.4.363.0-1), one start of `deqp-vk`, the code at `8b4ae6c49`. All 3
  pass. No line was cut and no start ended. The lines are in
  `measure/gz33b/gz33b-binding_model.txt.gz`.

| Case | GZ32t | GZ33b |
|---|---|---|
| `shader_access.primary_cmd_buf.bind2.with_template.uniform_texel_buffer.vertex_fragment.multiple_descriptor_sets.multiple_contiguous_descriptors.offset_zero` | Fail: a key of tag 0x4338, which no sample of the program has | Pass |
| `shader_access.secondary_cmd_buf.bind2.uniform_texel_buffer.vertex_fragment.multiple_descriptor_sets.multiple_discontiguous_descriptors.offset_nonzero` | Fail: a key of tag 0x4338, which no sample of the program has | Pass |
| `descriptorset_random.sets8.unifindexed.ubolimitlow.sbolimitlow.sampledimghigh.outimgtexlow.noiub.uab.frag.noia.0` | Fail: smpi at byte 16390, past the 16384 a key's tag holds | Pass |

- **B5. What stays.** The 67 cases of rung 3 of GZ32t (O6) are not
  changed: the 59 refused by O2's name, the 2 by GX16's and the 6 that
  read a wrong element, which no bit of the key shows. They did not run
  again here.

### Commands

```
GZ28_DIR=/home/vmlab/src/stc/b2211 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 \
  GZ28_CASES=<checkout>/hv/docs/plans/phase-asahi/measure/gz33b/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

On helios, `b2211-setup.sh` makes the work folder, the clone of the
branch and the copy of the assets. `b2211-lvp.sh <tag>` runs the command
above.

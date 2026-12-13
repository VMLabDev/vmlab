## GZ32t: a computed descriptor at an address that is not mapped (Q2, Q3 of GZ32o, card #2193)

Codes `O1` to `O7` belong to this section. Its sources are Q2 and Q3 of
GZ32o, Z9 of GZ31z and U1 of GZ31t. No Apple file is in the repo or in CI
(C2). The card ran on lavapipe only, in the container of MD15: no host GPU
and no lock.

- **O1. The cause of Q2 is rung 3 of GD18 (GX16), not a wrong key.**
  `descriptorset_random`'s `dynindexed` and `runtimesize` cases index each
  array by `[accum + i]`, and after each read do `accum |= temp - d`, where
  `d` is the number the descriptor holds
  (`vktBindingDescriptorSetRandomTests.cpp` of the deqp assets, read for
  facts). The real draw reads `temp == d`, so `accum` stays 0. The probe
  reads zero at a computed offset, so `accum` is `-d` or below, and the
  next index is below zero. The sample's offset register holds 32 bits,
  and the key is the 64-bit base plus that offset as an unsigned number:
  2^32 past the set. This matches the keys of GZ32o: every key with no entry is
  `0x30fc...` to `0x30ff...`, and the job's descriptor sets are at
  `0x2fff...`. All 59 cases of Q2 are `dynindexed` or `runtimesize`.
  `translate::key_address` takes the bits below the tag, as it should. No
  index goes past the array that a set binds, other than from such a
  value.
- **O2. The refusal by name.** The translation moves bit 31 of a 32-bit
  offset of a computed key (`computed_key`, so a sample, an `imgw` and a
  computed state store) to bit 56 of the key, `translate::BELOW_ZERO_KEY`,
  above the tag and below `SAMPLER_KEY`. `draw::read_table`, which draws
  and kernels both call, asks `translate::below_zero` first. When a key of
  the probe has that bit, the renderer refuses before it reads a
  descriptor: "rung 3 of GD18 (GX16): N key(s) at a 32-bit descriptor
  offset below zero, the first X of the sample at byte N of the main part
  (or the preamble, the `imgw`, the vertex shader;
  `translate::tag_place`): an offset the program computes from a value it
  loaded at a computed offset, which the probe loads as zero ...; the
  table is not read". The line names the sample whose offset is below
  zero, not the load before it: no dataflow is traced. Rung 3 is not
  built.
- **O3. Tests.** `computed::tests::a_probe_key_at_an_offset_below_zero_is_marked_and_refused_as_rung_3`
  runs the probe with offset `-96` and `0x40000000`: the first key has
  `BELOW_ZERO_KEY` and its tag, the second does not, and `below_zero`
  names the first one by its place.
  `tests::a_table_with_a_key_below_zero_is_refused_as_rung_3_before_it_is_read`
  reads two mapped keys, and then refuses the same keys with the bit set
  on one of them.
- **O4. The rerun.** The 70 failures of `binding_model` in GZ32o
  (`measure/gz32t/cases-binding_model.txt`) ran on helios on 2026-12-13,
  in `/home/vmlab/src/stc/b2193` (the assets copied from `gpu-assets`).
  The run used lavapipe in its container (`vulkan-swrast` and `mesa`
  1:26.3.1-3, `vulkan-icd-loader` 1.4.363.0-1), one start of `deqp-vk`
  (GZ31x), and the code at `f866e5924`. All 70 fail, as before. The 59 of
  Q2 now stop at the refusal of O2: 52 in draws and 7 in kernels, 6 of
  them at an `imgw`'s key and 7 at a preamble's. The 11 of Q3 have the
  same first line as in GZ32o. Every case gave a result, no line was cut,
  and no start ended (no `@C`, no `@N`). The case time was 69.6 s, and the
  slowest case took 7.7 s. The lines are in
  `measure/gz32t/gz32t-binding_model.txt.gz` (the `@H` lines at INFO that
  are not channel errors are left out).

| First line of vmlab-hv | GZ32o | GZ32t |
|---|---|---|
| the descriptor of a texture or the PBE descriptor at a computed offset at X: no entry at level N | 59 | 0 |
| rung 3 of GD18 (GX16): N key(s) at a 32-bit descriptor offset below zero (O2) | 0 | 59 |
| a texture with a Channels value no name has, or bits no field has | 4 | 4 |
| a written image: a linear image with mipmaps | 2 | 2 |
| GX16: draw N took N sample(s) its probe did not see (rung 3) | 2 | 2 |
| the vertex shader, computed texture N: a key of tag 0x4338, which no sample of the program has | 2 | 2 |
| smpi: a sample at a computed offset at byte 16390 of its part, past the 16384 a key's tag holds | 1 | 1 |

- **O5. Q3, the 11 smaller lines, has three causes.**
  - 8 are rung 3 (2 of them already named GX16). The 6 with a garbage
    texture or PBE word are `dynindexed` and `runtimesize` cases too. In
    them `accum + i` came out at zero or above from a loaded zero, so the
    key is in the set, at the wrong element. The texture or PBE descriptor
    of another binding is read there, or bytes that are not a descriptor.
    The two keys that the lines show are at `0x2fff...`. No bit of the key shows this.
    The renderer can tell it apart only by the descriptor it reads, and it
    does: it refuses that descriptor.
  - 1 (`sets8.unifindexed`) is the limit of Z10 and GZ32b: an `smpi` at
    byte 16,390 of the preamble, past the 16 KiB that a tag holds. It is
    not a wrong key.
  - 2 (`shader_access.*.bind2...uniform_texel_buffer.vertex_fragment`)
    are not a wrong key either. Tag `0x4338` has the preamble bit and not
    the vertex bit: it is a sample at byte 1,648 of the fragment shader's
    preamble. `draw::resolve` reads one table from the probe of the draw
    and gives it to both programs. `table_parts` of the vertex program
    then refuses the fragment shader's element. That is the case only
    when both programs sample at computed offsets.
- **O6. Count.** Of the 70, 67 are rung 3 (59 refused by O2's name, 2 by
  GX16's, 6 at a garbage descriptor of the same keys), 1 is the tag's
  limit and 2 are the shared table of O5.
- **O7. For the leader to card.** The table of a draw whose vertex and
  fragment programs both sample at computed offsets (O5, 2 cases): an
  element whose tag is the other program's can be bound blank in the
  program that does not sample it. The tag's 16 KiB (1 case) is the
  limit of GZ32b.

### Commands

```
GZ28_DIR=/home/vmlab/src/stc/b2193 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 \
  GZ28_CASES=<checkout>/hv/docs/plans/phase-asahi/measure/gz32t/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

On helios, `b2193-setup.sh` makes the work folder, the clone of the branch
and the copy of the assets. `b2193-lvp.sh <tag>` runs the command above.


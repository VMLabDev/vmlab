## GZ31d: C4 and C5 fixed, and their cases rerun (card #2084)

Codes `E1` to `E4` belong to this section.

**What changed** (`vmlab-hv-devices`, `apple/agx`):

- **C4.** Every renderable format of a render target has a host colour
  attachment now (`vulkan::host_format`). The formats GZ31 found without
  one were three, in 214 cases: `R9G9B9E5` float (channels 39, 83
  cases), `R5G5B5A1` (channels 14) in both orders, and `R4G4B4A4`
  (channels 12) in both orders. Each takes the host format of its bits,
  channel 0 in the low bits: `E5B9G9R9_UFLOAT_PACK32`, `A1R5G5B5_UNORM_PACK16`,
  `A4B4G4R4_UNORM_PACK16` and `A4R4G4B4_UNORM_PACK16`. `R5G5B5A1` with red
  in the low bits (Vulkan's `A1B5G5R5`, not in Vulkan 1.3) is the host's
  `A1R5G5B5` with red and blue swapped at load and at store
  (`Format::swap_host`, in `Target::load`, `Target::store` and the solid
  tiles of `Target::load_meta`). Whether the device renders to the host
  format is asked at each job (`colour_attachments`): where it does not,
  the job is refused by name.
- **C5.** The swizzles were `[3, 0, 1, 2]` and `[3, 2, 1, 0]` on the 4-bit
  channels, 94 cases: Vulkan's `B4G4R4A4` and `R4G4B4A4`, alpha in the low
  bits, whose PBE names alpha in memory channel 0 (the PBE's swizzle is the
  component of each memory channel, GZ28n L5). They are formats of their
  own (`Format::alpha_first`), whose host formats are
  `B4G4R4A4_UNORM_PACK16` and `R4G4B4A4_UNORM_PACK16`. Other orders, and
  alpha first on channels of another width, are still refused by name.
- **Tests** (`target_tests.rs`):
  `every_renderable_format_has_a_host_colour_attachment`,
  `red_in_the_low_bits_of_r5g5b5a1_is_swapped_with_blue_at_store_and_load`,
  `the_4_bit_formats_with_alpha_in_the_low_bits_are_stored`, and the two
  formats with alpha first in GZ26's proof
  `every_attachment_format_is_loaded_exactly_as_it_was_stored` (58 formats).

**The rerun.** The 308 cases with a line of C4 or C5 anywhere among their
lines of vmlab-hv, not only as the first (269 of `api`, 39 of
`pipeline.monolithic`; hence 308 and not the card's 300), by
`GZ28_NAMES`, on helios in
`/home/vmlab/src/stc/b2084` on the code at `e6e8bb1a7`, on RADV
`renderD129` (RAPHAEL_MENDOCINO) and on lavapipe (Mesa 26.3.1) in its
container. The lines are in `measure/gz31d/`, as in GZ31.

| Run | Cause | Cases | Pass | Fail |
|---|---|---|---|---|
| RADV | C4 | 214 | 209 | 5 |
| RADV | C5 | 94 | 92 | 2 |
| lavapipe | C4 | 214 | 127 | 87 |
| lavapipe | C5 | 94 | 90 | 4 |

No case of either run has a line of C4 or C5. What is left:

- **E1.** Six of `api` on RADV (four C4, two C5) are blits from
  `a2b10g10r10` or `a2r10g10b10`: each fails on C3's line ("load: the format
  rgb10a2 converts, which only i8, i16 and i32 do not"), in the kernel
  that reads the source. The same six fail so on lavapipe.
- **E2.** One case of `pipeline.monolithic` fails with no line of the
  model on both devices:
  `blend.dual_source.format.a1r5g5b5_unorm_pack16.output_variable.states.color_1ms1c_ca_add_alpha_1msa_cc_max-color_s1a_z_sub_alpha_sa_sc_add-color_da_da_max_alpha_s1a_cc_rsub-color_da_1ms1a_max_alpha_da_o_max`
  ("Image mismatch"). The other 38 dual-source cases, `a1r5g5b5` ones among
  them, pass. Not looked into.
- **E3.** Lavapipe renders to no `E5B9G9R9_UFLOAT_PACK32` (its features are
  `SAMPLED_IMAGE | BLIT_SRC | SAMPLED_IMAGE_FILTER_LINEAR | TRANSFER_SRC |
  TRANSFER_DST`), so the 80 `R9G9B9E5` cases that fail there are
  refused by name ("which llvmpipe ... does not render to"). RADV renders
  to it and they pass.
- **E4.** Lavapipe has no colour framebuffer and no image of 2 samples
  (GZ26b2c's and GZ26b2d's refusals): four `clear_color_attachment` cases
  of `sample_count_2` (two C4, two C5).

Commands, as vmlab on helios from the checkout of the branch (the assets
were copied from `b2082/assets`, as `b2071` was no longer on helios; they
are the same pinned build):

```
GZ28_DIR=/home/vmlab/src/stc/b2084 GZ28_NAMES=/home/vmlab/src/stc/b2084/api.names hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0
GZ28_DIR=/home/vmlab/src/stc/b2084 GZ28_NAMES=/home/vmlab/src/stc/b2084/pipeline.names hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 0
```

and the same with `GZ28_LAVAPIPE=1`. The name lists are the cases of
`measure/gz31/` with any line that names C4 or C5.


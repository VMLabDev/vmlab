## GZ31i: a sampled `A2B10G10R10_SINT`, a masked tile store, and E1 of GZ31d (card #2093)

Codes `F1` to `F4` belong to this section.

- **F1. `A2B10G10R10_SINT_PACK32` is widened at upload.** RADV
  (RAPHAEL_MENDOCINO) has no `SAMPLED_IMAGE` for that format, so the six
  `blit_image` cases of GZ31c's table that read it were refused ("samples
  no image of A2B10G10R10_SINT_PACK32"). A texture of one sample of that
  format is now uploaded as `R16G16B16A16_SINT`, each channel
  sign-extended from its 10 or 2 bits on the host CPU
  (`sampling::Decoded::Rgb10a2Sint`, `widen_rgb10a2_sint`), as GH6 does
  for ETC2 and GH15 for ASTC. The values a shader reads are the same, and
  a custom border is still packed in the guest's channels. Not
  conditional on the device: no format query, and the refusals stay
  before the device opens (GD8). A storage image keeps its raw format
  (`host_format` is unchanged), as it is written back word for word, and a
  multisampled texture too, as the pass that fills it renders its raw
  format. Test: `a_sampled_a2b10g10r10_sint_texture_is_widened_to_r16g16b16a16_sint`
  (`sampling_tests.rs`).
- **F2. E2 of GZ31d was a `st_tile` with a partial mask.** The images of
  the case (`VMLAB_HV_TEST_APPLE_GZ28_IMAGES`) differ only where the
  quad of the second state is drawn: red and alpha are 0 where the
  reference keeps the clear colour's (result `00ff0000`, reference
  `63ff00ff`). That quad's colour write mask is G and B, and its colour
  is `src * SRC1_ALPHA - dst * ZERO`, so the blend reads nothing of the
  destination. Mesa's compiler then stores G and B alone with a `st_tile`
  of mask `yz`, and loads no tile, as the tile of `a1r5g5b5` masks natively
  (`agx_tilebuffer_supports_mask`, read for facts under D3). The
  translator started the colour output at 0 and the host attachment's
  write mask was all of RGBA, so the components outside the mask were
  written as 0. The other dual-source cases load the tile (their factors
  read the destination) or store every channel, which is why only this
  one failed.
- **F3. The fix.** Each colour output of a translated fragment program
  records the components it writes (`translate::Output::mask`): the
  union of its `st_tile` masks, or all four when the program reads the
  tile, whose output then holds all of it. The draw's pipeline gives each
  render target that write mask (`vulkan::write_mask`, from
  `draw::Shader::writes`), so a component outside it keeps what the
  attachment held, as the tile does. A target the shader does not name
  takes every component, as before. Tests:
  `an_output_writes_the_components_of_its_stores_or_all_when_it_reads_the_tile`
  (`frag_tests.rs`) and
  `a_render_target_takes_only_the_components_its_shader_writes`
  (`target_tests.rs`).
- **F4. The rerun.** On helios in `/home/vmlab/src/stc/b2093` (assets
  copied from `b2086/assets`), RADV `renderD129` under
  `win3d-gpu-AMD1.lock`, lavapipe (Mesa 26.3.1) in its container. No Xid
  and no lost device. The lines are in `measure/gz31i/`.

| Run | Code | Cases | Pass | Fail |
|---|---|---|---|---|
| RADV, `api` | `08b9d0557` | 12 | 12 | 0 |
| lavapipe, `api` | `08b9d0557` | 12 | 9 | 3 |
| RADV, `pipeline.monolithic` | `08b9d0557` | 203 | 199 | 4 |
| lavapipe, `pipeline.monolithic` | `08b9d0557` | 203 | 199 | 4 |

The 12 of `api` are the six blits of E1 of GZ31d (no line of C3 now) and
the six of F1. All pass on RADV. On lavapipe the three of them that blit
into `E5B9G9R9_UFLOAT_PACK32` are E3 of GZ31d, refused by name. The 12
passed on RADV at `b001e32a4` too, before F3.

The 203 of `pipeline.monolithic` are every case of GZ31's 403 that was
not NotSupported, E2 among them, so that the change of every draw's write
mask is checked against the cases that passed before: the 139 that
passed in GZ31 pass, E2 passes on both devices, and all 165 of `blend`
pass. The four that fail are four `attachment_feedback_loop_layout`
stencil cases that failed in GZ31 too, on GZ9b's refusal of a fragment
shader that writes the stencil reference (C6). Case time on RADV 958.9 s,
the slowest case 8.1 s.

```
GZ28_DIR=/home/vmlab/src/stc/b2093 GZ28_NAMES=/home/vmlab/src/stc/b2093/api.names hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0
GZ28_DIR=/home/vmlab/src/stc/b2093 GZ28_NAMES=/home/vmlab/src/stc/b2093/pipeline.names hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 0
```

and the same with `GZ28_LAVAPIPE=1`. `api.names` holds the six cases of
`measure/gz31d/api.txt.gz` with C3's line and the six of
`measure/gz31/gz31c-api.txt.gz` with F1's refusal; `pipeline.names` the
cases of `measure/gz31/pipeline.monolithic.txt.gz` whose result is not
NotSupported.


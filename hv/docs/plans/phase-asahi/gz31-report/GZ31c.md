## GZ31c: the `rgb10a2` conversion of a kernel's load and store (C3, #2083)

Codes `E1` to `E4` are new and belong to this section.

- **E1. What `rgb10a2` is.** The ISA format 8 is `R10G10B10A2_UNORM` and
  nothing else (`AIL_ISA_FORMAT_RGB10A2` of Mesa's `layout.h`, read at
  `mesa-26.1.0` for facts, D3): three 10-bit unorm channels and a 2-bit
  unorm alpha, R in the low bits. The card's assumption of uint and snorm
  forms is wrong: the ISA names none. Mesa gives `R10G10B10A2_UINT` the
  ISA format `I16` and the sint forms none (`formats.c`), and its meta
  copy takes every format of 10, 10, 10 and 2 bits, the uint and sint
  ones too, through `R10G10B10A2_UNORM` (`hk_cmd_meta.c`,
  `canonical_format_pipe` and `load_store_formatted`). A unorm channel
  converted to a float and back gives its bits again, so the copy is a
  bit copy.
- **E2. The conversion.** `TexelFormat::isa_packed` (`texel.rs`, before
  GZ28r's `packed_float`) gives `rgb10a2` as a format of four unorm
  channels, and a `load` (`vertex.rs`) and a `store` (`kernel.rs`
  `store_packed`) convert it with the conversions images by address
  already had: a load divides each channel by its largest value, a store
  clamps to 0 to 1 and rounds to the nearest even. A 16-bit register
  takes the half float. Tests:
  `a_load_of_rgb10a2_converts_its_four_unorm_channels`
  (`vertex_tests.rs`),
  `a_store_of_rgb10a2_converts_four_components_into_one_word`
  (`kernel_tests.rs`), both against the model and the translated module,
  and `rgb10a2_gives_every_word_back_through_its_floats`
  (`texel_tests.rs`). Local memory's `lload` and `lstore` still take
  `i8`, `i16` and `i32` only; no case of GZ31 failed on them.
- **E3. The assets were built again.** `b2071/assets` was no longer on
  helios, and no other copy was found. `run.sh assets` built them in
  `b2083/assets`. GitHub answered the Asahi kernel's tarball with HTTP
  429, so that tarball was copied from `b2081/assets` (the script checks
  its pinned sha256).
- **E4. The rerun.** The 463 cases whose first line of vmlab-hv was C3's
  (443 of `api`, 20 of `pipeline.monolithic`, `GZ28_NAMES`) were rerun on
  helios on 2026-12-12 in the work folder `/home/vmlab/src/stc/b2083`, on
  RADV `renderD129` under `win3d-gpu-AMD1.lock`, at `e457ec228`. 341.6 s
  of case time, the slowest case 7.3 s. No Xid and no lost device. No
  case logs C3's line now. The lines are in
  `measure/gz31/gz31c-api.txt.gz` and
  `measure/gz31/gz31c-pipeline.monolithic.txt.gz`.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| api.copy_and_blit.copy_commands2.blit_image | 17 | 16 | 1 |
| api.copy_and_blit.copy_commands2.image_to_image | 15 | 15 | 0 |
| api.copy_and_blit.core.blit_image | 117 | 106 | 11 |
| api.copy_and_blit.core.image_to_image | 219 | 219 | 0 |
| api.copy_and_blit.dedicated_allocation.blit_image | 13 | 12 | 1 |
| api.copy_and_blit.dedicated_allocation.image_to_image | 15 | 15 | 0 |
| api.image_clearing.core.clear_color_attachment | 4 | 4 | 0 |
| api.image_clearing.core.clear_color_image | 13 | 0 | 13 |
| api.image_clearing.core.partial_clear_color_attachment | 3 | 3 | 0 |
| api.image_clearing.dedicated_allocation.clear_color_attachment | 4 | 4 | 0 |
| api.image_clearing.dedicated_allocation.clear_color_image | 20 | 0 | 20 |
| api.image_clearing.dedicated_allocation.partial_clear_color_attachment | 3 | 3 | 0 |
| pipeline.monolithic.blend.dual_source | 20 | 20 | 0 |
| **all** | 463 | 417 | 46 |

The 46 that still fail are other causes of GZ31, which the cases reached
once the conversion no longer stopped them:

| Cases | Result | First line of vmlab-hv in the case | Cause |
|---|---|---|---|
| 33 | `clear_color_image`: Color value mismatch, every value 0 | (no line of vmlab-hv) | C2 |
| 6 | `blit_image`: Result image is incorrect | the renderer: AMD Ryzen N 9950X N-Core Processor (RADV RAPHAEL_MENDOCINO) samples no image of A2B10G10R10_SINT_PACK32 | new: the host device does not sample this format |
| 4 | `blit_image`: Result image is incorrect | render target N: Format { ... }, which the renderer gives no host colour attachment | C4 |
| 2 | `blit_image`: Result image is incorrect | render target N: ... a swizzle the renderer does not store | C5 |
| 1 | `blit_image`: Result image is incorrect | render target N: a linear layered target | C6 |

The 33 clears read 0 in every channel, as 207 of the 373 clears of C2
did in GZ31.

```
GZ28_DIR=<work folder> GZ28_NAMES=<the 443 names> measure/gz28/run.sh api
GZ28_DIR=<work folder> GZ28_NAMES=<the 20 names> measure/gz28/run.sh pipeline.monolithic
python3 measure/gz28/table.py measure/gz31/gz31c-api.txt.gz 4
```


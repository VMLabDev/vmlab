## GZ33a: the decode of `rg11b10f` in a kernel in integer operations (E1 of GZ32p, card #2204)

Codes `A1` to `A6` belong to this section. No Apple file is in the repo or
in CI (C2).

**Result.** The 7 copies of B1 (`api.copy_and_blit.*.image_to_image` into
`b10g11r11_ufloat_pack32`) pass on lavapipe in the container, one start a
case, on the code of this card. On `next` they fail. The cause is P6 of
GZ32p: a decode through the host's `UnpackHalf2x16` that quiets a
signalling NaN on llvmpipe. The bits of the texels confirm it (A2). The
model now decodes `rg11b10f` in integer operations (A4).

| Code | Cases | lavapipe, one start a case |
|---|---|---|
| `next` at `899125b8c`, with the measurement patch | 7 | 7 Fail |
| this card at `efa93b6f9` | 7 | 7 Pass |
| this card at `efa93b6f9`, with the measurement patch | 7 | 7 Pass |

- **A1. Where.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2204`, lavapipe in the container (MD15,
  `vulkan-swrast` and `mesa` 26.3.1-3), assets copied from
  `/home/vmlab/src/stc/gpu-assets`. No host GPU was used. No case gave
  NoResult, and no `@N` or `@C` line was written. The one line of
  vmlab-hv at the level WARN in each run is the first job's
  `one call on the thread vcpu-0 ran 1 job in 1.2 s`, the pipeline build
  of the first case.
- **A2. The bits, read on the host.** The measurement patch
  `measure/gz33a/dump.patch` (not in the product) logs, for each kernel
  that touches an `R11G11B10` image, the kernel's loads, stores and float
  conversions, and the words of each of its images and sampled textures
  in guest memory as the kernel finds them. A dump inside the guest would
  need a changed dEQP image. The image's bytes in guest memory are the
  same bytes, so the dump reads them on the host. Mesa's copy runs as one
  launch for each region. The kernel converts the source in the guest's
  code (`and`, a shift, then `fadd h, -0.0` of a half), and that keeps a
  signalling NaN on lavapipe. In the same launch, the kernel loads each
  destination texel of a touched tile that the region does not cover
  (`smpi ts1, rw`) and stores it back. That load is `decode_texel`, which
  went through `UnpackHalf2x16`. So a texel that an earlier launch wrote
  as a signalling NaN gets its quiet bit set by the next launch. Over the
  7 cases, 76 texels change so: 16, 6, 12, 18, 4, 4 and 16 a case, which
  is the 4 to 18 a case of P5. Each one differs from the word it held by
  exactly the top mantissa bit of one 11-bit channel (`xor 0x20` for R,
  `0x10000` for G), for example `3ebbb7c1` to `3ebbb7e1`
  (`measure/gz33a/lavapipe-before-lost.txt`). With the fix, no texel
  changes (`lavapipe-after-lost.txt`).
- **A3. Why RADV passed.** The guest's commands are the same on both
  hosts. Vulkan does not fix what `UnpackHalf2x16` does with a NaN's
  bits. RADV keeps them, and llvmpipe quiets a signalling NaN. The model
  had the same fault: its `f16_to_f32` sets the quiet bit, so before this
  card the model said that a copy of `0x7c1` gives `0x7e1`
  (`every_value_of_the_packed_float_round_trips_bit_for_bit` expected
  it). That is review note N1 of #2189: the fix belongs in the model.
- **A4. The fix** (`vmlab-hv-agx`, `translate/texel.rs`).
  `model::ufloat_back` and the module's `ufloat_back` give the bits of
  the float of an 11-bit or 10-bit unsigned float with integer operations
  only. A normal value is rebiased from 15 to 127. An infinity or a NaN
  keeps every bit of its payload. A denormal is normalised through
  `FindUMsb`. `decode_texel` takes those bits as they are, with no float
  in between. The encode was already integer (GZ31e). A 16-bit float
  operand of an ALU instruction was already integer too
  (`half_to_float`).
- **A5. e5b9g9r9 (R3 of GZ31r) needs no change.** Its decode
  (`rgb9e5_back`) multiplies a 9-bit integer by 2 to the power of the
  exponent minus 24, which is a normal float from 2^-24 to 2^7. The
  product is exact on every IEEE host, and the format has no NaN, no
  infinity and no denormal result. R3's cases fail on the chip for the
  canonical form of the shared exponent, which is a different cause.
- **A6. Tests.**
  `a_load_of_rg11b10f_keeps_nans_infinities_denormals_and_the_largest_values`
  (`translate/vertex_tests.rs`) loads words with signalling and quiet NaNs
  of 11 and 10 bits, infinities, the largest values (65024 and 64512),
  the least and the largest denormals, zero and one. The model and the
  module, run on the executor, give the same bits, and the store gives
  the word back. `every_value_of_the_packed_float_round_trips_bit_for_bit`
  now expects every pattern of both widths back, NaNs included, and every
  value that is not a NaN equal to the half float's.

### Commands

On helios, as vmlab, `b2204-setup.sh` clones the branch into
`b2204/src` and copies the assets. `b2204-lvp.sh <tag> <commit> [nopatch]`
(`measure/gz33a/lvp.sh`) runs the 7 cases with `GZ28_LAVAPIPE=1
GZ28_BATCH=1` and `GZ28_NAMES` set to `measure/gz32p/names-b1-api.txt`,
applies `dump.patch` unless `nopatch` is given, and removes the patch
after the run. The two analysis scripts take a run's `.txt`:

```
python3 hv/docs/plans/phase-asahi/measure/gz33a/lost.py <work folder>/results/lavapipe-api-0-<time>.txt
python3 hv/docs/plans/phase-asahi/measure/gz33a/snan.py <work folder>/results/lavapipe-api-0-<time>.txt
```

`lavapipe-before.txt` and `lavapipe-after.txt` hold the `@R` and `@T`
lines of the run on `next` with the patch and of the run on the fix
without it.

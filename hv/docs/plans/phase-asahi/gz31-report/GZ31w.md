## GZ31w: fma under a denormal float control (R2, M5), and the two float-control vertex cases (R3, card #2130)

Codes `W1` to `W9` belong to this section; `R2` and `R3` are those of
GZ31q, `M5` that of GZ31g and `P6` that of GZ31p. No Apple file is in the
repo or in CI (C2). The card ran the cases on lavapipe in the container
first (MD15) and then on RADV `renderD129` under `win3d-gpu-AMD1.lock`
(three runs of 124 to 146 s each, the lock taken at once).

- **W1. R2 was fixed by GZ31p.** `opfma.fp16.vec3.rte.denorm_preserve.float_controls`
  passes on `next` at `efcbc5755` on lavapipe and on RADV. GZ31q's run
  was on `54bdf2bce`, before GZ31p's `half_fma` (#2113) merged. No change
  was needed for it.
- **W2. M5's fp32 case is RADV's split of `Fma`, which the model asked
  for.** On RADV the case printed
  `fma(0x1.fffffep+127, 0x1.fffffep+127, -inf) got: -nan, expected: -inf`
  and 15 more like it: a product past the largest float with an infinite
  addend of the other sign. The translator wrote the AGX's `ffma` as
  GLSL.std.450 `Fma`, which Mesa's SPIR-V front end makes `ffma_weak`
  (Vulkan gives `Fma` the precision of an `OpFMul` and an `OpFAdd`), and
  RADV splits it on a chip with `v_mad_f32`
  (`nir_float_muladd_support_prefers_split`, `ac_nir.c`): RAPHAEL_MENDOCINO
  is one. The rounded product is an infinity, and the sum a NaN. Neither
  candidate of P6 was the cause. Lavapipe fuses `Fma`, so the case passed
  there.
- **W3. The fix of M5.** The AGX's `ffma` is fused. Where the host has
  `VK_KHR_shader_fma` with `shaderFmaFloat32` (RADV, ANV and NVK do,
  lavapipe does not), the device enables it, and every translated module
  goes to the host with each GLSL `Fma` replaced by the `OpFmaKHR` of
  `SPV_KHR_fma` (`spirv::fuse_fma`, `Gpu::host_module`), which is fused.
  Ids and operands do not change. The capability `FMAKHR` and the
  extension come first in the module. A host without the feature takes
  the module as before. A first try, a guard that computed again where
  the host's `Fma` of two finite sources was not finite, fixed the
  infinities but not the rounding: on RADV the case then failed on
  `fma(0x1.fffffep+127, 0x1.fffffep-1, -0x1.fffffep+127)` (`-0x1p+104`
  for `-0x1.fffffep+103`), the rounding of a split product. So the guard
  was taken out for `OpFmaKHR`.
- **W4. The cause of the denormal vertex case.** The AGX's float
  instructions flush 32-bit denormal results ("AGX generally flushes FP32
  denorms", `agx_nir_lower_fminmax.c`). Mesa's `fmax` is an `fcmpsel`,
  which does not flush, and then an `fadd` of -0.0, which does. The
  translation kept the host's denormal, so `max` of two denormals gave
  `0x000003f0` for 0. The compute case of the same name
  (`compute.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero`)
  failed the same way on both hosts. It was added to the run. So the
  cause is the model's, not lavapipe's (GX5).
- **W5. The fix of W4.** `flush_denormal` (`translate/alu.rs`) turns a
  denormal result of each float operation with a 32-bit destination into
  the zero of its sign. Its sources are left as they are: Vulkan lets
  `DenormFlushToZero` keep a denormal source. A 16-bit result keeps a
  subnormal half. P6's flush had broken `vk_sample`'s two sparse tests:
  Mesa's border emulation mixes the residency code with `fadd` and
  `ffma`, and the code 1 is a denormal as a float, which the flush made
  0, resident. The code of a tile that is not resident is now
  `NOT_RESIDENT` (`0x3f800001`, bit 0 set in a normal float,
  `translate/residency.rs`). Mesa's driver only tests bit 0 (`iand` 1) and
  combines codes with `ior`.
- **W6. The cause of the `refract` case.** With an argument of infinity,
  Mesa's program computes `0.0 * inf` in an `ffma` and has an `fmul` by
  0.0. The SPIR-V of the translation had no float control, so the host's
  compiler took `0 * x` as 0. The NaN of the dot product was lost, and the
  result was `inf` where dEQP wants a NaN. The compute case of the same
  name failed the same way on lavapipe. The program came from a
  diagnostic run that logged every translated program, with a patch that
  is not committed.
- **W7. The fix of W6.** Every module declares `SignedZeroInfNanPreserve`
  of 32 bits (`SPV_KHR_float_controls`, core in Vulkan 1.2), as the AGX
  keeps them (`hk` names them preserved). The module's halves are 32-bit
  floats, so 32 bits covers them. The device logs a warning on a host
  without `shaderSignedZeroInfNanPreserveFloat32`. RADV and lavapipe have
  it.
- **W8. Tests.** `tests/alu.rs`:
  `a_32_bit_float_result_flushes_its_denormals` (Mesa's `fmax` of two
  denormals, a denormal and a negative denormal times 1, the least normal
  float, and a subnormal half), `a_module_takes_the_fused_fma_of_spv_khr_fma`
  (the rewrite of Mesa's `ffma` program and its results on the overflow
  triples of W2, where the same module split by hand gives a NaN), and
  `a_module_preserves_signed_zeros_infinities_and_nans`. The executor
  runs `OpFmaKHR`. `vk_sample`'s sparse tests now pass with the flush.
  The tests of `vmlab-hv-agx` on helios: all pass, `cargo fmt --check`
  and `cargo clippy -D warnings` of `vmlab-hv-agx` and `vmlab-hv-devices`
  are clean.
  On lavapipe in the container the tests of `apple::agx` found one
  reference that kept a denormal:
  `image_address_tests::a_load_by_address_reads_each_format_from_its_miptree_offset`
  runs Mesa's `read_write` kernel, which doubles an rgba32f texel of
  random words, against the GLSL on the executor, which does not flush.
  Its reference now holds the zero of its sign where the GLSL wrote a
  denormal into a 32-bit float channel. After that, on `bf8cde713`
  (`b2130-devlvp.sh apple::agx`): 441 passed, 0 failed, 1 ignored. The gate's sample of GZ28
  (`run.sh sample`) on lavapipe on `6ccb370e9`: 61 cases, all pass.
- **W9. R3 is not lavapipe's.** Both vertex cases fail on RADV as on
  lavapipe before the fixes, and pass on both after.

**The rerun.** Before: on `1076ac3e8` (`efcbc5755` of `next` plus the case
list). After: on `6ccb370e9`. All ran on helios on 2026-12-12 in
`/home/vmlab/src/stc/b2130`, with assets copied from `gpu-assets`, on
lavapipe (Mesa 26.3.1, `vulkan-swrast 1:26.3.1-3`) in its container and
on RADV (Mesa 26.2.6, `vulkan-radeon 3:26.2.6-1`, AMD Ryzen 9 9950X
graphics, RAPHAEL_MENDOCINO). The cases are the five of
`measure/gz31w/cases.txt`. A case took 18 to 24 s on either host. No
case lost the device, and no Xid appeared. The lines are in
`measure/gz31w/<host>-before.txt.gz`, `<host>-first.txt.gz` (`6647cb306`,
with the guard of W3) and `<host>-after.txt.gz`.

| Case | lavapipe before | RADV before | lavapipe after | RADV after |
|---|---|---|---|---|
| `compute.opfma.fp16.vec3.rte.denorm_preserve.float_controls` (R2) | Pass | Pass | Pass | Pass |
| `compute.opfma.fp32.vec3.undef.denorm_flush.float_controls` (M5) | Pass | Fail | Pass | Pass |
| `graphics.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero_vert` (R3) | Fail | Fail | Pass | Pass |
| `graphics.float_controls2.fp32.input_args.refract_testedWithout_NotNaN_OR_NotInf_arg1_inf_arg2_unused_res_nan_deco_vert` (R3) | Fail | Fail | Pass | Pass |
| `compute.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero` (W4) | Fail | Fail | Pass | Pass |

On `6647cb306` all five passed on lavapipe, and on RADV all except M5's
fp32 case (W3).

```
GZ28_DIR=/home/vmlab/src/stc/b2130 GZ28_LAVAPIPE=1 GZ28_PRINT=1 \
  GZ28_CASES=$PWD/hv/docs/plans/phase-asahi/measure/gz31w/cases.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2130 GZ28_PRINT=1 \
  GZ28_CASES=$PWD/hv/docs/plans/phase-asahi/measure/gz31w/cases.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 100000 1
```

The second command is the RADV run: `run.sh` takes the lock for at most
30 minutes. `GZ28_CASES` needs an absolute path, because `run.sh` changes
to `hv` first.


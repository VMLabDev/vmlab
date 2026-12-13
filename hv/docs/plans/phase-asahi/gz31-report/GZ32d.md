## GZ32d: `SignedZeroInfNanPreserve` only on a host that has `shaderSignedZeroInfNanPreserveFloat32` (N1 and N2 of #2130, card #2145)

Codes `H1` to `H6` belong to this section; `W6` and `W7` are those of
GZ31w. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **H1. The fault.** GZ31w (W7) put the execution mode
  `SignedZeroInfNanPreserve` of 32 bits on every translated module, and
  the device only logged a warning on a host without
  `shaderSignedZeroInfNanPreserveFloat32`. Vulkan does not allow the mode
  on such a host.
- **H2. The fix.** The device reads the property with Vulkan 1.2's other
  float-control properties (`Features::float_preserve`). On a host that
  has it, a module goes to the host as the translator wrote it. On a host
  without it, `vulkan::host_module` takes the mode, its capability and
  `SPV_KHR_float_controls` out of the module (the extension stays where
  another capability of it is left), before the `Fma` rewrite of W3
  (`spirv::without_float_preserve`). The translator still writes the mode,
  so the translation and the cache of translated kernels do not depend on
  the host.
- **H3. The refusal.** The plain path does not give the same bytes in
  general: W6 is a program whose result changed without the mode. So on a
  host without the property a module is refused, by name and position
  ("a translated module needs SignedZeroInfNanPreserve, which the host
  lacks (shaderSignedZeroInfNanPreserveFloat32): an OpIsNan, instruction
  N (result %id) (GZ32d)"), where it has an operation that a compiler folds
  under the rule that no value is a NaN, an infinity or -0: `OpIsNan` and
  `OpIsInf`, a float comparison of a value with itself, a multiply or an
  `Fma` with a constant zero factor (W6's `0 * x`), an add of the constant
  +0 or an `Fma` with the addend +0, a subtract from +0 or of -0, a
  subtract of a value from itself or an add of a value and its negation,
  and a divide of the constant zero or of a value by itself. The zeros
  whose fold is exact under IEEE (`x + -0`, `x - +0`, `-0 - x`, the addend
  -0) are not refused, so Mesa's `fadd` of -0.0 after an `fcmpsel` passes.
  The translator writes `OpIsNan` for the condition of a minimum or a
  maximum, a float to integer conversion and the half `fma`, so on such a
  host most programs with those are refused. A fold over several
  instructions, after the host's compiler has propagated constants, is not
  found by this check. RADV and lavapipe have the property, so no host of
  this phase takes the plain path.
- **H4. Tests.** `spirv::tests`:
  `a_module_for_a_host_without_the_float_control_has_no_preserve_mode`
  and `a_module_whose_result_depends_on_the_preserve_mode_is_refused_by_name`
  (each refused operation, and the exact zeros and an integer zero kept).
  `tests/alu.rs`:
  `a_module_for_a_host_without_the_preserve_feature_has_no_preserve_mode`
  (Mesa's `fmul` goes without the mode and gives the same result on the
  executor, Mesa's `fmax` is refused for its `OpIsNan`).
  `render_tests::a_module_has_the_preserve_mode_only_on_a_host_with_the_feature`
  (`vulkan::host_module` with and without the property, with and without
  the fused `Fma`).
- **H5. N2, the numbers.** Checked on helios on 2026-12-13 against
  `spirv-headers 1:1.4.363.0-1` and `vulkan-headers 1:1.4.363.0-1`:
  `SpvOpFmaKHR = 4427`, `SpvCapabilityFMAKHR = 6030`,
  `SpvCapabilitySignedZeroInfNanPreserve = 4466`,
  `SpvExecutionModeSignedZeroInfNanPreserve = 4461` and
  `VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FMA_FEATURES_KHR = 1000579000`,
  with `VkPhysicalDeviceShaderFmaFeaturesKHR` an `sType`, a `pNext` and
  `shaderFmaFloat16`, `shaderFmaFloat32`, `shaderFmaFloat64`, as
  `ShaderFmaFeatures` declares it. All match `spirv.rs` and `vulkan.rs`.
- **H6. The rerun.** The five cases of `measure/gz31w/cases.txt` on
  lavapipe (`vulkan-swrast 1:26.3.1-3`, `mesa 1:26.3.1-3`, llvmpipe on
  LLVM 23.1.5) in its container, on helios on 2026-12-13, in
  `/home/vmlab/src/stc/b2145`, at `3619ed987` (the fix), with the assets
  of `gpu-assets` copied: 5 of 5 pass, the same as GZ31w's lavapipe after.
  The device logged no warning of the property. The lines are in
  `measure/gz32d/lavapipe-after.txt.gz`. The command is the first one of
  GZ31w with `GZ28_DIR=/home/vmlab/src/stc/b2145`.

| Case | GZ31w lavapipe after | GZ32d lavapipe |
|---|---|---|
| `compute.opfma.fp16.vec3.rte.denorm_preserve.float_controls` | Pass | Pass |
| `compute.opfma.fp32.vec3.undef.denorm_flush.float_controls` | Pass | Pass |
| `graphics.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero_vert` | Pass | Pass |
| `graphics.float_controls2.fp32.input_args.refract_testedWithout_NotNaN_OR_NotInf_arg1_inf_arg2_unused_res_nan_deco_vert` | Pass | Pass |
| `compute.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero` | Pass | Pass |


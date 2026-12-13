## GZ31p: a texel buffer in a kernel (M3), a memory barrier in a fragment shader (M4), and a half fma (M5, card #2113)

Codes `P1` to `P8` belong to this section. No Apple file is in the repo or
in CI (C2). The card ran on lavapipe only, in the container of MD15: no
host GPU and no lock.

- **P1. The cause of M3.** All 24 cases (and
  `format_reinterpret.buffer.r32g32b32a32_uint_r32g32b32a32_sfloat`, which
  had the line and passed on RADV) use a storage texel buffer. Mesa's
  Vulkan driver makes a texel buffer a linear 2D image of
  `TEXTURE_BUFFER_WIDTH` (16,384) elements a row and the rows its elements
  fill (`hk_buffer_view.c`), so the last row runs past the buffer. GZ28r
  reads a sampled texel buffer up to its last element (`read_span`), but a
  kernel's storage image (`vulkan_kernels.rs`, `host_image`) read the
  whole layout, up to 256 KiB past the buffer's address, and failed on the
  first page that did not map. A PBE descriptor has no count of elements
  (only a texture descriptor has `Buffer size (sw)`).
- **P2. The fix of M3.** `WrittenImage::texel_buffer` names that shape
  (2D, linear, 16,384 wide, one layer, one level, one sample, no block
  format). A host storage image of such an image is read and written back
  up to the first page that does not map (`vulkan::mapped_prefix`,
  `image_span`). The rest reads zero and is never written. Mesa's shader
  writes no element at or past the count, so no byte past the buffer
  changes. An image that maps no byte is read whole as before, which names
  the fault.
- **P3. The fix of M4.** The four `device_scope_access.comp_draw` cases
  have Mesa's device-wide memory barrier sequence (GX13) in a fragment
  shader, which the translator refused. In a fragment shader each of
  these instructions is now the host's `OpMemoryBarrier` of the device's
  scope with `AcquireRelease | UniformMemory | ImageMemory`
  (`translate/memory.rs`, `memory_barrier`). In a kernel they stay
  nothing, and in a vertex shader they are refused by name ("a memory
  barrier outside a kernel or a fragment shader").
- **P4. The cause of the fp16 case of M5.** The before run printed
  `fma(0x5c01, 0x4200, 0x807f) got 0x6202, expected 0x6201`, and 15 more
  like it (dEQP stops at 16): 256.25 times 3, less a subnormal half, is just below 768.75,
  the midpoint between the halves 768.5 and 769. The translator computed
  `hfma` as a float fma and then rounded to a half. The float rounded the
  sum onto the midpoint, and the half rounded that to even, 769. The
  product of two halves is exact in a float, so the second rounding was
  the error.
- **P5. The fix of the fp16 case.** `half_fma` (`translate/alu.rs`) takes
  `hfma` of half sources as the float sum with its error by Knuth's
  two-sum, rounded to odd: the float moves one place toward the exact
  value where it is inexact and even. A float has 13 bits more than a
  half, so the rounding to the half after it is the correct one. Each of
  its operations is `NoContraction`, so the host neither fuses nor
  reorders the two-sum. A 32-bit `ffma` and an `hfma` of a 32-bit source
  are as before.
- **P6. The fp32 case of M5 is not a fault of the model on lavapipe.**
  `opfma.fp32.vec3.undef.denorm_flush.float_controls` passes on lavapipe
  before and after. It failed on RADV in GZ31g, which this card could not
  use. The AGX flushes 32-bit denormals ("Floating-point instructions
  flush denormals", `agx_nir_lower_fminmax.c`; `hk` names 32-bit
  denormals flushed, not preserved). The translator keeps them, and so the
  float rules of the host decide. A flush of every 32-bit denormal result
  was tried. It broke `vk_sample`'s two sparse tests: Mesa's `lod_min`
  path takes the residency code through `fadd` and `ffma`, and the model
  gives that code as a small integer, which is a denormal as a float
  (GZ27b). So the flush was taken out. Flushing as the AGX does needs a
  residency code that is not a denormal first. The RADV failure is still
  not traced: its signed zeros, infinities and NaNs under
  `SignedZeroInfNanPreserve` are one candidate, and the denormals are
  another.
- **P7. Tests.**
  `render_tests::a_kernel_reads_and_writes_a_texel_buffer_whose_last_row_does_not_map`
  runs Mesa's `read_write` kernel on a device over the first 16 elements
  of an rgba32f texel buffer whose row runs 256 KiB past `OUT`'s two
  mapped pages. It checks each element and checks that no other byte of
  the two pages changes. `memory_tests::a_fragment_shaders_memory_barrier_is_the_hosts`
  checks that Mesa's sequence of seven gives seven `OpMemoryBarrier` in a
  fragment shader and none in a kernel. `tests/alu.rs`'s
  `a_half_fma_rounds_the_exact_value_once` runs Mesa's 16-bit `ffma`
  program on a triple that a float fma rounds wrongly, and on 20,000
  triples of a fixed generator, against a reference rounded once. The
  tests of `apple::agx` on lavapipe (`b2113-devlvp.sh apple::agx`) on
  `73f989a1e`: 436 passed, 0 failed, 1 ignored. The tests of
  `vmlab-hv-agx`: all pass.
- **P8. The fixes are in the model for every driver.** Nothing was
  measured on a GPU, because this card did not use the host GPU.

**The rerun.** Before: on `54bdf2bce` (the `next` the card started from).
After: on `73f989a1e`. Both ran on helios on 2026-12-12, in
`/home/vmlab/src/stc/b2113` (the assets built there by `run.sh assets`,
the kernel's tarball copied from `b2088/assets` after its download got
HTTP 429), on lavapipe (Mesa 26.3.1, `vulkan-swrast 1:26.3.1-3`) in its
container. The cases are the 29 of GZ31g whose first line was M3's or M4's
(`measure/gz31p/cases-image.txt`) and the two of M5
(`measure/gz31p/cases-spirv_assembly.txt`). The lines are in
`measure/gz31p/lavapipe-before-<group>.txt.gz` and
`measure/gz31p/lavapipe-<group>.txt.gz`. The after runs took 109 s and
80 s.

| Cases | Before: pass | Before: fail | After: pass | After: fail |
|---|---|---|---|---|
| M3: `format_reinterpret.buffer` | 1 | 15 | 16 | 0 |
| M3: `load_store.with_format`, `store.with_format`, `qualifiers.restrict` | 0 | 9 | 9 | 0 |
| M4: `device_scope_access.comp_draw` | 0 | 4 | 4 | 0 |
| M5: `opfma.fp16.vec3.rte.denorm_preserve.float_controls` | 0 | 1 | 1 | 0 |
| M5: `opfma.fp32.vec3.undef.denorm_flush.float_controls` | 1 | 0 | 1 | 0 |

Before, each of the 29 image cases had the line of its cause, the one
that passed too: "no entry at level N" in 25 cases and "a memory barrier
outside a kernel" in 4. After, neither line appears. The only warning
after is in the fp16 case, before and after alike: one compute job took
2.1 s on llvmpipe, the guest's firmware timeout fired, the driver
recovered, and the case still ran to its result.

```
GZ28_DIR=/home/vmlab/src/stc/b2113 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31p/cases-image.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh image 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2113 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31p/cases-spirv_assembly.txt GZ28_PRINT=1 \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 100000 1
```


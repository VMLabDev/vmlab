## GZ32c: a level query of a null descriptor, and a null multisampled texture in a kernel (V11, V12 of GZ31v, card #2144)

Codes `W1` to `W7` belong to this section; `V8`, `V11` and `V12` are those
of GZ31v. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **W1. The cases.** The 4 `robustness2` null descriptor cases that
  still failed after GZ31v (V8): `samples_1.3d.frag` (`rgba32f`),
  `samples_1.cube.frag` (`rg32f`), `samples_1.cube_array.frag` (`r32ui`)
  and `samples_4.2d.comp` (`r32f`), in `measure/gz32c/cases-robustness.txt`.
- **W2. Before.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2144`, on lavapipe in the archlinux container
  (`GZ28_LAVAPIPE=1`, `vulkan-swrast 1:26.3.1-3`), at `c01fb7ae5` (the
  `next` the card started from and the case list), with the assets of
  `/home/vmlab/src/stc/gpu-assets` copied: all 4 fail. `samples_4.2d.comp`
  stops at "the texture at 0x100000000: a multisampled texture in a
  kernel". The three `.frag` cases fail with no line. In this run the
  `3d` case also met a guest GPU timeout (one render of 2.4 s on the
  host); a second run of it alone with the debug log had no timeout and
  still failed, so the timeout was the load of the host, not the cause.
  The lines are in `measure/gz32c/lavapipe-before-robustness.txt.gz`.
- **W3. The cause of V11.** The fragment cases check, once per
  invocation, that `textureQueryLod(texture0_1, gl_FragCoord.xyz)` of
  the null descriptor reads 0 in both components (`vktRobustnessExtsTests.cpp`,
  "textureQueryLod returns 0 when texture0_1 is null"). The `query_lod`
  of the slot named in V8 is that query. GZ28t made it `OpImageQueryLod`
  on the host image of the slot, which for a null descriptor is GZ31v's
  one-texel image (V7). The host computes a level from the derivatives
  of the coordinate. For a cube that coordinate is a direction, and the
  face coordinate of `gl_FragCoord.xyz` changes by far less than one
  texel a pixel, so the unclamped level (the second component) is
  negative and the check reads it. The `1d` and `2d` cases pass because
  their coordinate is in pixels, one texel of the one-texel image a
  pixel, so the level is 0. The `3d` case ran in the same program form
  and passes with the fix; its host level was not read on its own.
- **W4. The fix of V11.** `Bindings::null_textures` names the texture
  state slots whose descriptor is a null descriptor
  (`sampling::null_slots`, from `sampling::is_null`: the zero page, not
  sparse, every channel the constant 0), and the draw fills it. A level
  query of such a slot is the constant `(0, 0)` and asks the host
  nothing (`translate/sample.rs`, `query_lod`). The bindings do not key
  the translation: a draw's shaders are kept per plan by their stage,
  USC word list and link (`known` in `draw.rs`, `shader`), and the null
  slots are read from the descriptors of that same word list, so within
  one plan the null slots of one key cannot differ (GZ32h, F1 of the
  review of #2144). Test: `a_level_query_of_a_null_descriptor_reads_zero`
  (`vmlab-hv-agx/tests/sample.rs`: the 2D, 2D array, 3D and cube
  queries and the biased one, as 2D and as cube, at every pixel and
  uniform of the test of GZ28t, read `(0, 0, 0, 0)`, ask the host
  nothing, and pass `spirv-val`).
- **W5. V12, fixed.** A kernel's job records no pass that fills a
  multisampled texture (GZ26b2d), so the renderer refused one. A null
  descriptor needs no texel: its view reads the constant 0 in every
  channel (V7). A kernel now takes a multisampled texture that is a null
  descriptor as an image of four samples whose texels are not written,
  moved to the layout the compute stage reads (`Dispatches::blank` in
  `vulkan_kernels.rs`), and reads no guest memory for it. Any other
  multisampled texture in a kernel is refused with the same line as
  before, now before its bytes are read. Test:
  `render_tests::a_kernel_takes_a_null_descriptor_of_a_multisampled_texture_and_refuses_another`
  (on the device: the null descriptor shaped as a multisampled binding
  of each class is made and submitted with no error, and the same image
  at another address with its channels is refused by name).
- **W6. After.** The same list at `a3593f906` (the two fixes), in
  `measure/gz32c/lavapipe-robustness.txt.gz`: all 4 pass. The device
  tests of `apple::agx` on lavapipe (`b2144-devlvp.sh apple::agx::`) at
  `a3593f906`: 449 passed, 0 failed, 1 ignored.

| Case | Before | After |
|---|---|---|
| `rgba32f ... samples_1.3d.frag` | Fail, no line | Pass |
| `rg32f ... samples_1.cube.frag` | Fail, no line | Pass |
| `r32ui ... samples_1.cube_array.frag` | Fail, no line | Pass |
| `r32f ... samples_4.2d.comp` | Fail, "a multisampled texture in a kernel" | Pass |

- **W7. No case of GZ31v went back.** At `a3593f906` the null sweep of
  GZ31v (`measure/gz31v/cases-null-sweep.txt`) gives 14 passes and the 7
  `vert` cases NotSupported, as before, with the 3 `.frag` cases of `3d`,
  `cube` and `cube_array` that failed in V8 now passing
  (`measure/gz32c/lavapipe-null-sweep-robustness.txt.gz`). The 37 cases
  of `measure/gz31v/cases-robustness.txt` all pass
  (`measure/gz32c/lavapipe-gz31v-robustness.txt.gz`); in V8 4 of them
  failed, the 4 of W1. Not run: RADV, and any other driver (V13 of GZ31v
  stays open).

### Commands

On helios, as vmlab, with the assets at `/home/vmlab/src/stc/b2144/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2144 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz32c/cases-robustness.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh robustness 0 100000 1
```

`b2144-setup.sh` brings `b2144/src` to the newest `card-2144`,
`b2144-lvp.sh <case file> robustness [<log filter>]` runs a case list as
above, and `b2144-devlvp.sh apple::agx::` runs the device tests on
lavapipe.


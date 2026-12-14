## GZ33t: on RADV, message passing by address in a fragment shader, and wide Bresenham lines (K8 and K6 of GZ33n, card #2258)

Codes `T1` to `T8` are new and belong to this section. No Apple file is
in the repo or in CI (C2). Mesa's sources were read for facts only (D3),
at `mesa-26.1.0`: `src/asahi/vulkan/hk_cmd_draw.c` and
`hk_physical_device.c`, `src/amd/vulkan/radv_physical_device.c`,
`src/amd/common/ac_shader_util.c` and
`src/amd/compiler/instruction_selection/aco_select_nir_intrinsics.cpp`.

**Result.** K8 and K6 have one cause each, and each has a fix with a
test. The 2 fragment cases of K8 pass on RADV now, in two runs. RADV's compiler keeps a
load that is neither `Volatile` nor `Coherent` in the cache of the compute
unit, and the model wrote a fragment shader's loads by address as plain
loads (T2). K6 is not about adjacency. All 12 wide Bresenham cases of
`no_stipple` fail on RADV, with adjacency or without it, and all 12
narrow ones pass. The guest's driver states lines up to 16 pixels wide.
RADV draws 8 at most, and the model clamped the guest's width to the
host's (T4). Such a draw is now refused by name, so K6 still fails on
RADV, but with a line of vmlab-hv (T5). On lavapipe the 3 cases pass.

### How it ran

- **T1. Where.** On helios on 2026-12-14, in the work folder
  `/home/vmlab/src/stc/b2258`, made by `measure/gz33t/setup.sh`. The
  assets are a copy of `/home/vmlab/src/stc/gpu-assets`. The image of
  `deqp-vk` was built again in the copy with GZ33d's case lists, because
  `gpu-assets` has no `memory_model` list. RADV ran on `renderD129` with
  the RADV ICD alone (`RADV RAPHAEL_MENDOCINO`), under
  `win3d-gpu-AMD1.lock` with `timeout 1800` for each run
  (`measure/gz28/run.sh`). Each run is one hold of the lock, and the
  longest took 58 s. Lavapipe ran in the throwaway archlinux container
  (MD15: `vulkan-swrast` and `mesa` 26.3.1-3, `vulkan-icd-loader`
  1.4.363.0-1). Every case ran in a start of `deqp-vk` of its own
  (`GZ28_BATCH=1`), run by `measure/gz33t/run.sh`. No device was lost,
  and no log names an Xid. The before runs are on `2cc23daba` (`next` at
  `883f0a58b` and the helpers of this card). The after runs are on
  `deb63b888` (both fixes). `measure/gz33t/files.txt` names the file of
  each run. The `.txt.gz` files beside it hold its `@R`, `@T` and `@H`
  lines, without the `@I` and `@K` lines.

### K8: message passing by address in a fragment shader

- **T2. The cause: a plain load stays in the compute unit's cache on
  RADV.** The 2 cases write the payload in a storage buffer and the guard
  by address. They read the guard, then Mesa's device-wide sequence of
  memory barriers (GX13), then the payload. GZ31p made each barrier the
  host's `OpMemoryBarrier`, and GZ33g's G7 added an atomic on the zero
  bytes. RADV keeps both. But the model wrote each load by address of a
  fragment shader without `Volatile` (`device_word` in
  `translate/vertex.rs`), while a kernel's loads have been `Volatile`
  since GZ13's F1. ACO gives a load the device's scope only when its
  access is `ACCESS_COHERENT` or `ACCESS_VOLATILE`
  (`ac_get_hw_cache_flags`, `scope_is_device`). Any other load has the
  scope of the compute unit and is served from its first-level cache. So
  an invocation that saw its partner's guard could still read the payload
  from before the partner's store, from a line of that cache. GZ33g's G5
  tried `Volatile` on lavapipe, where it changed nothing because gallivm
  does not carry `Volatile` into LLVM. On RADV it is the fix.
- **T3. The fix and its test.** A fragment shader that has one of the
  memory barriers of GF24 reads memory by address with `Volatile` loads,
  as a kernel does (`Tx::volatile_loads`, `translate/mod.rs`). G7's atomic
  stays, for lavapipe. A fragment shader without a memory barrier keeps
  its plain loads, so no other draw changes. The test is
  `a_fragment_shaders_loads_by_address_after_a_memory_barrier_are_volatile_and_after_it`
  in `translate/vertex_tests.rs`. It translates Mesa's `load`, then the
  barrier sequence, then a second `load`, as a fragment shader. Every load
  of a guest word through an address is `Volatile`, and without the
  barriers none is. Then it runs the shader on the executor as a draw's
  invocation. The payload word changes when the fence's atomic reaches the
  zero bytes, as the store of an invocation that the fence makes visible.
  The guard's load reads the word as it was before, and the payload's load
  after the fence reads the new word. The executor runs one invocation in
  program order and has no cache, so it can show the order of the loads
  around the fence but not T2's cache. Without T3, the `Volatile` part of
  the test fails. The reruns on RADV show the cache.

### K6: wide Bresenham lines on RADV

- **T4. The cause: the host's widest line is narrower than the guest's.**
  The 24 Bresenham cases of `rasterization.primitives.no_stipple` ran
  before the fix on RADV (`measure/gz33t/names-lines.txt`). The 12 narrow
  ones pass, and the 12 `_wide` ones fail with `Incorrect rasterization`,
  for lines and line strips, with adjacency and without it, and at every
  stipple factor. Adjacency is not the cause. Without a geometry shader
  Mesa's Vulkan driver draws lines with adjacency as lines, with the
  adjacency taken out in the vertex prolog (`hk_rast_prim`,
  `libagx_remap_adj_count`). The images that the failing
  `bresenham_lines_wide` logged (`VMLAB_HV_TEST_APPLE_GZ28_IMAGES=1`)
  show where the result differs. In the iteration at 5 pixels, the result
  matches the reference row for row. In the iteration at 16 pixels, each
  line of the result is 8 pixels wide and each line of the reference is
  16. Mesa's Vulkan driver states `lineWidthRange` 1 to 16
  (`hk_physical_device.c`), and a `Line width` of 255 is 16 pixels
  (`agx_pack_line_width`). RADV states 0 to 8
  (`radv_physical_device.c`). The model gave the host
  `min(width, widest)` (GZ31k), so the host drew a 16-pixel line 8 pixels
  wide. Lavapipe's widest is 255, so the cases pass there (GZ32o).
- **T5. The fix: a refusal by name.** A job with a draw of lines wider
  than the host's widest is refused before anything is recorded
  (`host_line_width` in `vulkan.rs`). The line is: `a draw of lines 16
  pixels wide, past the 8 of <host>'s lineWidthRange, which would draw
  them 8 pixels wide (GZ33t)`. GZ31k's refusal of a wide line on a host
  without `wideLines` moved into the same function. A clamp gives a wrong
  image with no line. The guest's program asked for a width that its
  driver states it can draw, and Vulkan clamps only to the device's own
  range. A host that draws a Bresenham line 16 pixels wide another way
  (for example, as quads spread along the minor axis) is not built. The
  test is `a_line_wider_than_the_hosts_widest_is_refused_by_name`
  (`draw_bindings_tests.rs`). It reads a `Fragment face` word with
  `Line width` 255 as 16 pixels, and it checks that 16 is refused on a
  host whose widest is 8, that 1, 5 and 8 pass there, that 16 passes on a
  host whose widest is 255, and that 5 is refused without `wideLines`.

### The runs

- **T6. The 3 cases, before and after.**

| Run | Code | Host | Case | Result | First line of vmlab-hv |
|---|---|---|---|---|---|
| before | `2cc23daba` | RADV | K8, `coherent` | Fail | (none) |
| before | `2cc23daba` | RADV | K8, `noncoherent` | Fail | (none) |
| before | `2cc23daba` | RADV | K6 | Fail, `Incorrect rasterization` | (none) |
| after | `deb63b888` | RADV | K8, `coherent` | Pass | |
| after | `deb63b888` | RADV | K8, `noncoherent` | Pass | |
| after | `deb63b888` | RADV | K6 | Fail, `Incorrect rasterization` | T5's refusal, 10 and 16 pixels, as a channel error |
| after, again | `deb63b888` | RADV | K8, `coherent` | Pass | |
| after, again | `deb63b888` | RADV | K8, `noncoherent` | Pass | |
| after | `deb63b888` | lavapipe | K8, `coherent` | Pass | |
| after | `deb63b888` | lavapipe | K8, `noncoherent` | Pass | |
| after | `deb63b888` | lavapipe | K6 | Pass | |

- **T7. The 24 Bresenham cases after.** On `deb63b888` on RADV, the
  12 narrow cases pass, and each of the 12 wide cases fails with T5's
  line (`after-lines.txt.gz`), where before it failed with no line
  (`before-lines.txt.gz`).
- **T8. What is left.** K6 on RADV still fails, by name. Passing it needs
  a host whose widest line is 16 pixels or more, or a model that draws a
  wide Bresenham line in parts. Neither is part of this card.
  `lineWidthGranularity` also differs: the guest's driver steps by a
  sixteenth of a pixel and RADV by an eighth. No case of this card shows
  an effect of that.

### Commands

On helios, as vmlab:

```
b2258/setup.sh                                   # measure/gz33t/setup.sh: b2258/src, the assets, the image of deqp-vk
b2258/run.sh before radv 2cc23daba               # the 3 cases on renderD129 under the lock
VMLAB_HV_TEST_APPLE_GZ28_IMAGES=1 b2258/run.sh before-lines radv '' rasterization:names-lines.txt
b2258/run.sh after radv deb63b888
b2258/run.sh after-lines radv '' rasterization:names-lines.txt
b2258/run.sh after-again radv '' memory_model:names-memory_model.txt
b2258/run.sh after-lvp lvp                       # the 3 cases on lavapipe in the container
```

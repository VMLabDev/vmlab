## GZ33m: transform feedback of a geometry shader with strip outputs (T8 of GZ33h, card #2242)

Codes `M1` to `M8` belong to this section. Its source is T8 of GZ33h
(#2227) and its review note N2. No Apple file is in the repo or in CI (C2).
Mesa (`hk_cmd_draw.c`, `poly_nir_lower_gs.c`, `poly` `geometry.cl`) and the
CTS (`vktTransformFeedbackSimpleTests.cpp`) were read for facts only (D3).
Nothing of them is copied. Software Vulkan ran only in the lavapipe
container (MD15). No host GPU was used.

**Result.** The 12 cases of T8 pass on lavapipe, one start of `deqp-vk` a
case. The 3 cases of C7 of GZ33h still pass. The cause was not the strip
assembly or the order of the writes, which the card named as possible
places. The model dropped the one draw that writes the transform feedback,
because its every scissor was empty (M1). The fix runs the vertex stage of
such a draw (M3).

- **M1. The cause.** Each case draws 8 points into a geometry shader that
  writes line or triangle strips on two vertex streams, 0 and `s` (1 or
  3), with transform feedback of both streams and rasterization stream
  `s`. Mesa's Vulkan driver runs the geometry shader as compute kernels
  and then draws its rasterization shader (`create_gs_rast_shader`) as an
  indexed draw. That shader stores every captured vertex of every stream
  to the transform feedback buffers. A rasterization stream that is not 0
  is a rasterizer discard, except when a multistream geometry shader is
  bound (`hk_rast_discard`), so this draw does not set
  `Rasterizer discard`. The render pass of the case has no attachment.
  Mesa clamps each hardware scissor to the render area
  (`hk_flush_vp_state`), and the model's framebuffer of a job with no
  attachment has no area, so every scissor of the draw is empty. `draw.rs`
  dropped every draw whose scissors are all empty and that does not
  discard. The debug log of vmlab-hv
  (`GZ28_LOG=vmlab_hv_devices::apple::agx=debug`) at `a97071158` shows it
  for both cases: "a draw whose every scissor is empty is dropped" and
  "0 of its 1 draws are drawn". GZ33h's fix T4 to T6 kept the vertex
  stage only for draws that set `Rasterizer discard`.
- **M2. What failed before.** At `a97071158`,
  `simple.lines_or_triangles_line_strip_3` failed from primitive 54 to 127
  of 128 and `simple.lines_or_triangles_triangle_strip_1` from primitive
  182 to 255 of 256: zeros where the captured vertices belong. The earlier
  primitives held the right data. No draw ran in these jobs, so this
  report does not explain where that data came from. GZ33h saw the same
  form at another primitive (232 of 256 in
  `simple_optimized_gpl.lines_or_triangles_triangle_strip_1_ptsz`). After
  the fix, every primitive of every case is right.
- **M3. The fix.** A draw whose every scissor is empty is drawn as a
  draw under rasterizer discard (`draw.rs`, `resolve`). The hardware runs
  its vertex stage and rasterizes nothing: the host pipeline sets
  `rasterizerDiscardEnable` (`Raster::discard`), the draw has no fragment
  stage, no depth bias and no occlusion query, and it takes one pixel under
  an empty scissor (`discard_views`). Such a draw whose vertex shader
  stores nothing is still dropped, after its vertex shader is translated,
  as a discarding draw is. A draw that rasterizes keeps its scissors and
  its viewports as before (`3002f767e`).
- **M4. The test.**
  `a_strip_draw_whose_every_scissor_is_empty_runs_the_stores_of_its_vertex_shader`
  (`vmlab-hv-devices`, `render_tests.rs`) uses the capture scene of GZ30a
  (`capture_scene_of`). Its first draw is an indexed strip with 32-bit
  indices and the all-ones restart between two strips, as Mesa draws the
  rasterization shader of a strip-out geometry shader: a triangle strip of
  4 and 3 vertices, and a line strip of 3 and 4. Its scissor is an empty
  entry of the job's scissor array and it does not discard. Its vertex
  shader stores each vertex's position to the captured buffer. The test
  checks that the job has 2 host draws, that the captured buffer holds all
  7 vertices, that no pixel of the strips is coloured, and that the second
  draw draws the first three captured vertices in its colour. The test has
  no wall-clock limit. On lavapipe in the container
  (`measure/gz33m/devlvp.sh`) it passes at `3002f767e` and fails with
  `draw.rs` of `a97071158` (1 host draw where 2 are expected,
  `measure/gz33m/devold.sh`). The test of GZ33h
  (`a_draw_under_rasterizer_discard_runs_the_stores_of_its_vertex_shader`)
  still passes.

### The reruns

All on helios, in the work folder `/home/vmlab/src/stc/b2242`, on lavapipe
in the throwaway archlinux container (`vulkan-swrast` and `mesa`
26.3.1-3, `vulkan-icd-loader` 1.4.363.0-1), with a copy of
`/home/vmlab/src/stc/gpu-assets` and the image of `deqp-vk` built again
with the case lists of GZ33d. One start of `deqp-vk` a case
(`GZ28_BATCH=1`).

| Run | Commit | Pass | Fail | NotSupported |
| --- | --- | --- | --- | --- |
| `line_strip_3` and `triangle_strip_1` of `simple`, before | `a97071158` | 0 | 2 | 0 |
| The same 2, after | `25cc6f4bb`, `ced31e849` | 2 | 0 | 0 |
| The 12 cases of T8 (`measure/gz33m/names-lot.txt`) | `3002f767e` | 12 | 0 | 0 |
| The 3 cases of C7 (`measure/gz33m/names-c7.txt`) | `3002f767e` | 3 | 0 | 0 |

`25cc6f4bb` and `ced31e849` differ from `3002f767e` only in the test. The
12 cases took 1.3 s to 4.9 s each on the host. The 6 `_14` cases of T8's
list in GZ33h are NotSupported (`maxTransformFeedbackStreams` is 4) and are
not in `names-lot.txt`.

### What is open

- **M5.** M2: the data of the first primitives before the fix, with no
  draw run, is not explained. It does not change the cause or the fix: the
  cases pass with the draw run, and fail without it.

### Commands

On helios, as vmlab, `measure/gz33m/setup.sh` (`b2242-setup.sh`) clones the
branch into `b2242/src`, copies the assets and builds the image again.
Then:

```
b2242-rerun.sh names-lot.txt lot 1        # measure/gz33m/rerun.sh: the 12 cases, GZ28_BATCH=1
b2242-rerun.sh names-c7.txt c7 1          # the 3 cases of C7
b2242-count.sh b2242/results/lavapipe-transform_feedback-0-<time>.txt
b2242-devbuild.sh && b2242-devlvp.sh every_scissor_is_empty strip   # the device test on lavapipe
b2242-devold.sh <commit> && b2242-devlvp.sh every_scissor_is_empty old -old   # the same test with draw.rs before the fix
```

`GZ28_LOG=vmlab_hv_devices::apple::agx=debug` with `rerun.sh` gives the
debug lines of M1 (`@H` lines of the results file).

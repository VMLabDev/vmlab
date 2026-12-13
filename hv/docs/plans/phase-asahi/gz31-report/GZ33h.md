## GZ33h: transform feedback results, C7 of GZ33d (card #2227)

Codes `T1` to `T9` are new and belong to this section. No Apple file is in
the repo or in CI (C2). Mesa (`hk_cmd_draw.c`, `poly_nir_lower_gs.c`,
`libpoly` `geometry.cl`, `libagx` `query.cl`) and the CTS
(`vktTransformFeedbackSimpleTests.cpp`) were read for facts only (D3).
Nothing of them is copied. Software Vulkan ran only in the lavapipe
container (MD15). No host GPU was used.

**Result.** C7 was not about the counters or the point size. Every
transform feedback case that checks the captured data failed, with or
without a point size. The model dropped the draw that writes the data. Three
faults in the model's renderer caused this (T1 to T3), and all three are
fixed. The 3 cases of C7 pass, one start of `deqp-vk` a case. The GZ33d
sample of `transform_feedback` goes from 28 Pass and 3 Fail to 31 Pass and 0
Fail. A wider sample finds one more cause in the same group, which is open
(T8).

### The cause

Mesa's Vulkan driver writes transform feedback in a vertex shader. A
pipeline with transform feedback outputs runs a passthrough geometry
shader (`hk_cmd_draw.c`). Its rasterization shader
(`create_gs_rast_shader` of `poly_nir_lower_gs.c`) is the hardware vertex
shader of the draw, and it stores each captured vertex to the buffer by
address. The CTS draws these cases with rasterizer discard and with a render
pass of no attachments. A probe of 18 cases at `013e2a2bc`
(`measure/gz33h/names-probe.txt`: `basic`, `resume`, `draw_outside`,
`xfb_pointsize`, `xfb_clipdistance`, `winding` of lines and triangles, with
and without `_ptsz`) failed in 17 cases. Only `basic_triangles` passed, and
it captures nothing that it checks. The data was all zeros. No line of
vmlab-hv was logged. The debug lines that this card adds
(`60305ef2e`) showed the draw reaching the renderer and being dropped.

- T1. `draw.rs` dropped every draw whose `Cull` word sets
  `Rasterizer discard` (`hk_rast_discard` sets it), before it read the
  vertex shader. The hardware still runs the vertex stage of such a draw.
- T2. With rasterizer discard, the pipeline has no viewport, and Mesa
  programs a viewport of zeros (`hk_flush_vp_state`: "we can just program
  garbage"). `views` gives a draw whose every scissor is empty as `None`, and
  the draw was dropped there as well.
- T3. The rasterization shader of a discarding draw writes no position.
  The renderer refused every vertex shader that writes none ("the vertex
  shader at ... writes no position").

### The fix

- T4. `draw::Raster` has `discard`, from the `Cull` word. A discarding draw
  is kept when its vertex shader stores to guest memory, with no fragment
  stage, no depth bias and no occlusion query. A discarding draw whose vertex
  shader stores nothing is still dropped, after its vertex shader is
  translated, because it has no effect. The host pipeline sets `rasterizerDiscardEnable`
  (`HostRaster::discard`, part of the pipeline key) (`1fbd90523`).
- T5. A discarding draw takes its guest viewports where they draw
  something, and otherwise one pixel under an empty scissor
  (`draw::discard_views`). A viewport that is not finite does not refuse
  such a draw (`d428b8f01`).
- T6. `Shader::position` says whether a vertex program writes `Position`.
  The check moved from the translation to the draw: a draw that rasterizes
  still refuses a vertex shader with no position by name, and a discarding
  draw does not (`f3fc034a7`).
- T7. The test is
  `a_draw_under_rasterizer_discard_runs_the_stores_of_its_vertex_shader`
  (`vmlab-hv-devices`, `render_tests.rs`). It uses the capture scene of GZ30a,
  with a `Rasterizer discard` and a viewport of zeros on the discarding
  draws. If both draws discard, the captured buffer holds the triangle, no
  pixel changes, and only the storing draw is drawn. If only the first
  discards, the second draws the captured triangle in its own colour. A first
  program that is only the load and the store (no position) captures under
  discard, and a draw of it that rasterizes is refused with "writes no
  position". The test has no wall-clock limit. It and the GZ30a test pass on
  lavapipe in the container (`measure/gz33h/devlvp.sh`). The renderer also
  logs at debug level why it drops a draw (an empty scissor, no vertices, a
  discarding draw that stores nothing) and how many draws of a stream it
  draws (`60305ef2e`).

### The reruns

All on helios, in the work folder `/home/vmlab/src/stc/b2227`, on lavapipe in
the throwaway archlinux container (`vulkan-swrast` and `mesa` 26.3.1-3,
`vulkan-icd-loader` 1.4.363.0-1), with a copy of
`/home/vmlab/src/stc/gpu-assets` and the image of `deqp-vk` built again with
the case lists of GZ33d. The reruns ran at `24d9a7653`, unless the table
says otherwise.

| Run | How | Pass | Fail | NotSupported |
| --- | --- | --- | --- | --- |
| The 3 cases of C7 | one start a case (`GZ28_BATCH=1`) | 3 | 0 | 0 |
| The probe of 18, before (`013e2a2bc`) | one start | 1 | 17 | 0 |
| The probe of 18, after (`f3fc034a7`) | one start | 18 | 0 | 0 |
| GZ33d sample of `transform_feedback` (one in 446) | one start | 31 | 0 | 269 |
| GZ33d sample of `query_pool` (one in 61) | one start | 297 | 1 | 2 |
| `geometry` (all 199) | one start | 179 | 0 | 20 |
| GZ33d sample of `draw` (one in 103) | one start | 201 | 1 | 97 |
| `transform_feedback`, one in 45 | one start | 350 | 2 | 2,619 |

The 3 cases of C7 took 3.6 s
(`simple.draw_outside_endqueryindexed_streamid_0_1_131072`), 1.6 s
(`simple.winding_triangle_list_10_ptsz`) and 1.5 s
(`simple_fast_gpl.xfb_pointsize_4_512`). `query_pool`, `geometry` and `draw`
give the same counts as in GZ33d. The failure in `query_pool` is C9 and the
failure in `draw` is C5. So the draws that discard and are now drawn did not
make any case of those samples fail.

### What is open

- T8. A geometry shader with strip outputs and transform feedback
  (`simple*.lines_or_triangles_line_strip_3` and `_triangle_strip_1`, with and
  without `_ptsz`, in `simple`, `simple_fast_gpl` and `simple_optimized_gpl`)
  fails "Vertex data verification failed". All 12 fail again in one start
  (`measure/gz33h/names-lot.txt`). The `_14` cases are NotSupported. In
  `simple_optimized_gpl.lines_or_triangles_triangle_strip_1_ptsz`, the
  primitives before 232 are right, and primitives 232 to 255, the last 24 of
  256, are zeros. So the fault is in what is written, not in whether anything
  is written. Possible places to look are the indexed strip draw of the
  rasterization shader with restarts (`draw::index_data`) and the count of
  vertices that the pre-GS gives (`xfb_verts`). This is not one of the C7
  cases, and it is not fixed here.
- T9. At its end the wide run (one in 45) panicked on the guest's
  `rcu_sched detected stalls` (`tests/asahi/serial.rs:34`), after every case
  had given a result (0 without a result). This is C3 of GZ33d. Part of that
  run overlapped the end of a `just ci::check` on the same host.

### Commands

On helios, as vmlab, `measure/gz33h/setup.sh` (`b2227-setup.sh`) clones
the branch into `b2227/src`, copies the assets and builds the image again.
Then:

```
b2227-rerun.sh names-c7.txt c7 1          # measure/gz33h/rerun.sh: the cases of a names file, GZ28_BATCH=1
b2227-run.sh transform_feedback query_pool geometry draw   # measure/gz33h/run.sh: the GZ33d sample of each group
b2227-wide.sh 45                          # measure/gz33h/wide.sh: one in 45 of transform_feedback
b2227-count.sh b2227/results/lavapipe-<group>-0-<time>.txt # measure/gz33h/count.sh
b2227-devbuild.sh && b2227-devlvp.sh rasterizer_discard discard   # the device test on lavapipe
```

`GZ28_LOG=vmlab_hv_devices::apple::agx=debug` with `rerun.sh` gives the
debug lines of T1 and T2.

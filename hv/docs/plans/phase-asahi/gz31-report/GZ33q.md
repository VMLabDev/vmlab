## GZ33q: a depth clip that a dynamic state turns off (N1 of GZ33o, card #2252)

Codes `Q1` to `Q7` belong to this section. Its source is N1 of GZ33o
(#2245). No Apple file is in the repo or in CI (C2). The Mesa and deqp-vk
sources were read for facts only (D3). Nothing of them is copied.
Software Vulkan ran only in the lavapipe container (MD15). This card did
not use the host GPU.

**Result.** The cause is not the dynamic state and not the order of the
commands. The host clamped the depth of a draw to the wrong range. Every
case whose depth clip ends off failed, in all 8 orderings: 15 of the 23
`depth_clip_enable` cases that use no mesh shader. With the fix all 23
pass, and the 154 nearby depth clamp and clip cases give no failure.

- **Q1. What the case does.** `depth_clip_enable_true_to_false_explicit`
  builds a pipeline with `depthClipEnable` true, `depthClampEnable`
  false and a dynamic depth clip, and sets the depth clip to false with
  `vkCmdSetDepthClipEnableEXT`. The viewport's depth range is 0.5 to 1,
  the triangle is at clip z -0.5, the depth test is `LESS` with writes,
  and the expected depth is 0.25: the viewport transform with no clip and
  no clamp to the viewport range. `_implicit` does the same with no
  `VkPipelineRasterizationDepthClipStateCreateInfoEXT` in the pipeline.
  The case without a suffix goes from false to true and expects the
  clip. (`vktPipelineExtendedDynamicStateTests.cpp`, the "Depth clip
  enable" cases.)
- **Q2. What the guest driver writes.** Honeykrisp (`hk_cmd_draw.c` of
  Mesa 26.3.1) writes the `Cull` word with `Depth clip` from
  `vk_rasterization_state_depth_clip_enable` and `Depth clamp` as its
  opposite. So a draw with the clip off has `Depth clamp` set. It writes
  the scissor entry's `Min Z` and `Max Z` as the viewport's depth range
  only when the pipeline's `depthClampEnable` is on, and as 0 and 1
  otherwise (`hk_flush_vp_state`). It writes both again when
  `RS_DEPTH_CLIP_ENABLE` is dirty, so the dynamic change reaches the
  draw. The hardware clamps this draw to 0 to 1, and 0.25 goes through.
- **Q3. What the host did.** `draw::raster` read the `Cull` word
  correctly: no clip, clamp. The host pipeline took
  `depthClampEnable` true. Vulkan clamps to the viewport's depth range,
  which `draw::viewport` takes from the `Viewport` word (0.5 to 1). The
  model never read the scissor entry's `Min Z` and `Max Z`. So the host
  wrote 0.5, not 0.25.
- **Q4. The base run.** At `52ac744d3` (next), the 23 cases of
  `pipeline.monolithic.extended_dynamic_state.*.depth_clip_enable_true_to_false*`
  without `mesh_shader`, one start of `deqp-vk` a case (`rerun.sh
  clip.txt base`): 8 Pass (each case without a suffix) and 15 Fail
  (`Incorrect value found in attachments`, each `_explicit` and
  `_implicit` in `after_pipelines`, `before_draw`, `before_good_static`,
  `between_pipelines`, `cmd_buffer_start`, `three_draws_dynamic`,
  `two_draws_dynamic`, and `two_draws_static..._explicit`).
- **Q5. The fix.** `Raster::clamp_range` (`draw.rs`): a draw whose `Cull`
  word clamps, and whose every scissor entry read has `Min Z` at most 0
  and `Max Z` at least 1, takes no host clamp. A clamp to the viewport's
  range, and a draw with no scissor entry, keep the host's clamp. The
  draw builder collects the depth range of each entry that `views` reads.
  The host's clip stays as the `Cull` word gives it. A draw with no clip
  and no clamp already needs `VK_EXT_depth_clip_enable`, which the
  plan's check asks for (GZ31k). The test is
  `a_clamp_to_zero_to_one_is_no_host_clamp` (`draw_bindings_tests.rs`).
  It runs with no host device.
- **Q6. A limit.** With no host clamp, the [0, 1] clamp of the
  hardware becomes the host's own clamp of a fragment's depth. Lavapipe
  clamps, because vmlab-hv enables no `VK_EXT_depth_range_unrestricted`
  (`lvp_execute.c` sets `unclamped_fragment_depth_values` from it alone).
  Core Vulkan defines the clamp only with `depthClampZeroOne`. Without
  it, a depth outside 0 to 1 in a fixed-point attachment is undefined.
  `VK_EXT_depth_clamp_control` would give the exact range, but lavapipe
  26.3.1 has neither extension. A host GPU that does not clamp could
  still differ. This card did not use one.
- **Q7. The reruns**, on lavapipe in the container (`vulkan-swrast` and
  `mesa` 1:26.3.1-3, `vulkan-icd-loader` 1.4.363.0-1), at `ad569c886`
  (this branch, the fix), in `/home/vmlab/src/stc/b2252` with a copy of
  `gpu-assets`:

  | Run | Cases | Start of `deqp-vk` | Result |
  | --- | --- | --- | --- |
  | `base` (`52ac744d3`) | the 23 of Q4 | one a case | 8 Pass, 15 Fail |
  | `fix` | the 23 of Q4 | one a case | 23 Pass |
  | `fix-pipe` | 111 cases of `pipeline.monolithic` with `depth_clamp`, `depth_clip` or `negative_one`, no mesh shader, without the 23 | 50 a start | 16 Pass, 95 NotSupported |
  | `fix-clip` | 43 cases of `clipping` with `depth_clamp`, `depth_clip` or `clip_volume` | 50 a start | 43 Pass |

  72 of the 95 NotSupported cases are `depth.depth_clip_control`.
  Honeykrisp does not expose `VK_EXT_depth_clip_control`. None of the
  runs gave a case without a result or a line cut by the kernel.

The helper scripts are in `measure/gz33q/`: `setup.sh` (the work folder
b2252 at a commit, with a patch), `rerun.sh` (cases of a names file of a
group on lavapipe, printed), `pick.sh` (the regression set of Q7),
`reg.sh` (its two runs) and `tally.sh` (the results of a run).

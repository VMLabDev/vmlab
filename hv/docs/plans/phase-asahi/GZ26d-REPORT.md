---
slug: phase-asahi-gz26d
kind: verification
created: 2026-12-10
card: 1927
---

# GZ26d of phase asahi GS3: a 2D render target of more than one layer, and the baselines of GZ26c again

The verification report of GZ26d, from R1, R2 and F3 of
`GZ26c-REPORT.md` (cited here as GZ26c R1, R2 and F3) and the review
notes N1 and N2 of #1846. Codes `F1` and `F2` here are new and belong to
this report. Nothing of Mesa is copied (D3). No Apple file is in the repo
or in CI (C2). Every run was on `renderD129` through RADV's ICD alone,
under `win3d-gpu-AMD1.lock`, `timeout 1800`, with guest RAM imported as
a udmabuf, in the work folder `b1927` (`GZ26C_DIR`). No run met an Xid
or a lost device.

## What was built

- **A 2D target of more than one layer is its first layer**
  (`target.rs`, `decode_pbe`). GZ26c F3: Mesa's Vulkan driver stores a
  render pass that is not layered (a subpass whose view mask is 1)
  through the view's end-of-tile PBE, whose dimension is always 2D but
  whose layer count is the view's. A PBE of dimension 2D or 2D
  multisampled now decodes with one layer and its layer count is not
  read. Its address is already the view's first layer, and the load of
  the render pass reads the same target, so the store and the load reach
  that layer alone. The refusal `N layers on dimension 2` is gone. The
  arrays (dimensions 3 and 8) keep their layers.
- **The unit test** (`target_tests.rs`):
  `a_2d_descriptor_of_more_than_one_layer_is_its_first_layer`. A PBE of
  2, 4, 6, 10 and 32 layers on dimension 2 (one sample) and dimension 4
  (four samples) decodes as the target of one layer. Its span and packed
  form are those of one layer, and a store then a load writes the first
  layer and leaves every byte past it as it was. The two cases of
  `a_descriptor_the_renderer_does_not_take_is_refused_by_name` that
  expected the refusal are removed.
- **Every GPU job at debug** (N1; `agx.rs`). Each completed vertex,
  fragment and compute job has a line `<id>: <pipe> job <n> is done` at
  debug under the log target `vmlab_hv_devices::apple::agx::jobs`
  (`JOB_LOG`), beside the line of the first job at info.
- **The seam counts the render jobs** (`s1_apple.rs`). The seam of GZ26c
  starts its machine with that target at debug (`gs3_machine_logged`) and
  holds that `gs3-vk suspend` runs three vertex and three fragment jobs:
  two for the suspended and resumed render pass, one for the render pass
  that reads every sample through local read (GZ26b2d). If the suspended
  pass ran as one job the count would be two.
- **N2**: the usage comment of `measure/gz26c/run.sh` and the header of
  `GZ26c-REPORT.md` name the group
  `renderpasses.renderpass1.suballocation.simple`.

## The seam

At `ba7439020` (`measure/gz26d/logs/seam.log`): 1 passed, 0 failed, in
7.8 s. `gs3-vk suspend` printed `0 of 16384 samples are wrong, 16 on an
edge, 0 unread`, `0 samples of the shader's read differ from the
memory's`, `every sample is read back as its location's cover` and
`gs3-vk exit 0`, the counts of GZ26c. The log has vertex and fragment
jobs 1, 2 and 3, and the test printed `render jobs of gs3-vk suspend: 3
vertex, 3 fragment`. The vmlab-hv log has no warning and no error.

## The render pass baseline

`the_deqp_vk_renderpass_cases_of_gz26c_each_give_a_result` at
`ba7439020` (`measure/gz26d/logs/renderpass.txt`): 9 of 9 cases gave a
result, in 19.4 s. 1 passed, 0 failed.

| Case | GZ26c | GZ26d | vmlab-hv |
|---|---|---|---|
| `color` | Pass | Pass | |
| `color_depth` | NotSupported | NotSupported (`Format not supported`) | |
| `color_depth_stencil` | NotSupported | NotSupported (`Format not supported`) | |
| `color_stencil` | Pass | Pass | a compressed stencil buffer stored with its tiles marked uncompressed (GD6), information |
| `color_unused_omit_blend_state` | Pass, R1 | Pass | |
| `depth` | NotSupported | NotSupported (`Format not supported`) | |
| `depth_stencil` | NotSupported | NotSupported (`Format not supported`) | |
| `no_attachments` | Pass, R1 | Pass | |
| `stencil` | Pass | Pass | |

5 pass, 0 fail, 4 not supported, as in GZ26c.

- **F1. GZ26c R1 is gone.** The two cases that met `draw 0: no fragment
  shader in the PPP state` and a channel error in GZ26c have no line of
  vmlab-hv now. GZ25d (#1911) models a draw with no fragment shader. The
  four cases that are not supported are GZ26c F2: Mesa's driver offers
  no 24-bit depth format.

## The multiview baseline

`the_deqp_vk_multiview_cases_of_gz26c_each_give_a_result` at
`ba7439020` (`measure/gz26d/logs/multiview.txt`): 8 of 8 cases gave a
result, in 16.1 s. 1 passed, 0 failed.

| Case (`multiview.masks.no_queries.`) | GZ26c | GZ26d |
|---|---|---|
| `15` | Pass | Pass |
| `15_15_15_15` | Pass | Pass |
| `1_2_4_8` | Fail, R2 | Pass |
| `1_2_4_8_16_32` | Fail, R2 | Pass |
| `5_10_5_10` | Pass | Pass |
| `8` | Pass | Pass |
| `8_1_1_8` | Fail, R2 | Pass |
| `max_multi_view_view_count` | Fail, R2 | Pass |

8 pass, 0 fail. vmlab-hv logged only the lines of its start.

- **F2. GZ26c R2 is gone.** The four cases that failed on `render target
  0: N layers on dimension 2` pass, with no refusal and no channel
  error. This confirms GZ26c F3: the hardware renders such a PBE as its
  first layer.

## What is left

No failure is left in these two baselines. The four cases that are not
supported need a 24-bit depth format that the guest driver does not
offer.

## Commands

```sh
# on helios, as vmlab, in a checkout of the branch
export GZ26C_DIR=/home/vmlab/src/stc/b1927
bash hv/docs/plans/phase-asahi/measure/gz26c/run.sh assets
bash hv/docs/plans/phase-asahi/measure/gz26c/run.sh seam
bash hv/docs/plans/phase-asahi/measure/gz26c/run.sh renderpass
bash hv/docs/plans/phase-asahi/measure/gz26c/run.sh multiview
```

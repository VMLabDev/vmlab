---
slug: phase-asahi-gz26c
kind: verification
created: 2026-12-10
card: 1846
---

# GZ26c of phase asahi GS3: the seam of a suspended multisampled render pass, and two baselines

The verification report of GZ26c, which `GZ26-REPORT.md` split off: the
seam of the render pass of the Vulkan driver, and the dEQP baselines of
render passes (`dEQP-VK.renderpasses.renderpass1.suballocation.simple`,
the name at the pin of the card's `renderpass.suballocation.simple`, F1)
and multiview (`dEQP-VK.multiview.masks`), recorded as GZ23's is. Codes `F1` to `F4`
here are new and belong to this report. Mesa (mesa-26.3.1, fec8830e) was
read for facts only (D3): `asahi/vulkan/hk_cmd_draw.c`
(`hk_CmdBeginRendering`, `hk_CmdEndRendering`, the layer count of a view
mask), `asahi/vulkan/hk_cmd_buffer.c` (`hk_cs_init_graphics`) and
`asahi/vulkan/hk_image_view.c` (`translate_image_view_type`, `pack_pbe`).
Nothing of Mesa is copied. No Apple file is in the repo or in CI (C2).
Every run was on `renderD129` through RADV's ICD alone, under
`win3d-gpu-AMD1.lock`, `timeout 1800`, with guest RAM imported as a
udmabuf. No run met an Xid or a lost device.

## What was built

- **`gs3-vk suspend`** (`scripts/asahi-mesa/gs3-vk.c`). The frame of
  `gs3-vk samples` (GZ26b2c) as one render pass of dynamic rendering in
  two command buffers, submitted in one batch: the first begins the
  render pass with `VK_RENDERING_SUSPENDING_BIT`, clears an RGBA8 image of
  4 samples, 64 by 64, in optimal tiling and draws the first triangle; the
  second begins it again with `VK_RENDERING_RESUMING_BIT` (the same
  attachment and operations, as the specification asks) and draws the
  second triangle. The CPU reads every sample from the image's memory in
  the AGX layout and checks it against the two triangles' cover of its
  standard location, as `gs3-vk samples` does. In Mesa's driver each
  command buffer is a control stream of its own: a stream starts with the
  partial background program and ends with the partial end-of-tile
  program (`hk_cs_init_graphics`), a resumed render pass skips the clear
  of the first stream (`hk_CmdBeginRendering` returns early), and a
  suspended one is not resolved (`hk_CmdEndRendering`). So the host stores
  every sample at the end of the first part and loads every sample at the
  start of the second, through the upload and the read-back of GZ26b2c.
- **The seam** (`s1_apple.rs`):
  `a_multisampled_render_pass_on_mesa_honeykrisp_is_suspended_resumed_and_read_back`,
  on the machine of `gs3_machine`. It holds the lines of the check and no
  complaint in vmlab-hv's log.
- **The baselines** (`s1_apple.rs`):
  `the_deqp_vk_renderpass_cases_of_gz26c_each_give_a_result` and
  `the_deqp_vk_multiview_cases_of_gz26c_each_give_a_result`, each a list
  of `deqp_vk_cases_each_give_a_result` (GZ27c's form: one start of
  `deqp-vk` per case, each GPU line of vmlab-hv kept with the case that
  made it, `@R` and `@H` lines to `VMLAB_HV_TEST_APPLE_GZ26C_OUT`). They
  hold only that every case gave a result.
- **The case lists** (`scripts/asahi-deqp-vk.sh`):
  `renderpasses.renderpass1.suballocation.simple` (9 cases) and
  `multiview.masks` (8) on the image of `deqp-vk` (F1).
- **The run script** `measure/gz26c/run.sh`: `assets`, `seam`,
  `renderpass`, `multiview`, in the work folder `b1846` on helios.

## The seam

At `7babdc5f7` (`measure/gz26c/logs/seam.log`): 1 passed, 0 failed, in
7.4 s. `gs3-vk suspend` printed `framebufferColorSampleCounts 0x7`,
`the frame of 4 samples is done, 66048 bytes`, `0 of 16384 samples are
wrong, 16 on an edge`, `918 pixels inside, 108 pixels of both colours,
1152 samples of the second triangle`, `every sample is read back as its
location's cover` and `gs3-vk exit 0`. The vmlab-hv log has no refusal
and no warning of the renderer. These are the counts of `gs3-vk samples`
in GZ26b2c, so the suspended and resumed render pass gives the same
samples as two render passes.

## The render pass baseline

`the_deqp_vk_renderpass_cases_of_gz26c_each_give_a_result` at
`b2a5a675c` (`measure/gz26c/logs/renderpass.txt`): 9 of 9 cases gave a
result, in 17.6 s. 1 passed, 0 failed.

| Case | Result | vmlab-hv |
|---|---|---|
| `color` | Pass | |
| `color_depth` | NotSupported (`Format not supported`) | |
| `color_depth_stencil` | NotSupported (`Format not supported`) | |
| `color_stencil` | Pass | a compressed stencil buffer stored with its tiles marked uncompressed (GD6), information |
| `color_unused_omit_blend_state` | Pass | R1 |
| `depth` | NotSupported (`Format not supported`) | |
| `depth_stencil` | NotSupported (`Format not supported`) | |
| `no_attachments` | Pass | R1 |
| `stencil` | Pass | |

5 pass, 0 fail, 4 not supported. The four that are not supported use
`VK_FORMAT_X8_D24_UNORM_PACK32` or `VK_FORMAT_D24_UNORM_S8_UINT`
(`addSimpleTests` of `vktRenderPassTests.cpp`), which Mesa's driver does
not offer as an attachment (F2). They are not supported on the M1 either.

- **R1. A draw with no fragment shader in the PPP state** (`the renderer:
  draw 0: no fragment shader in the PPP state`, then a channel error on
  pipe 1 and `RecoverChannel`). The draw of these two cases writes no
  colour, so the aborted fragment job leaves the image as the test
  expects, and both pass. A draw that has no fragment shader but tests
  depth or stencil would fail. Not traced here.

## The multiview baseline

`the_deqp_vk_multiview_cases_of_gz26c_each_give_a_result` at `b2a5a675c`
(`measure/gz26c/logs/multiview.txt`): 8 of 8 cases gave a result, in
15.8 s. 1 passed, 0 failed.

| Case (`multiview.masks.no_queries.`) | Result | vmlab-hv |
|---|---|---|
| `15` | Pass | |
| `15_15_15_15` | Pass | |
| `1_2_4_8` | Fail | R2, 4 layers |
| `1_2_4_8_16_32` | Fail | R2, 10 layers |
| `5_10_5_10` | Pass | |
| `8` | Pass | |
| `8_1_1_8` | Fail | R2 twice, 6 layers |
| `max_multi_view_view_count` | Fail | R2, 32 layers |

4 pass, 4 fail.

- **R2. A layered view rendered as one layer** (`the renderer: render
  target 0: N layers on dimension 2`, then a channel error on pipe 1 and
  `RecoverChannel`). Each failing case has a subpass whose view mask is
  1. The refusal is GZ26's ("layers on a dimension of one layer"). F3
  gives its cause. Every case whose masks all have a bit past the first
  passes.

## Findings

- **F1. The card's render pass group has another name at the pin.** At
  the pin of `deqp-vk` (VK-GL-CTS `067e8832`) the render pass tests are
  under `dEQP-VK.renderpasses`, with `renderpass1`, `renderpass2` and
  `dynamic_rendering` below it (`createRenderPassesTests`). The group
  `dEQP-VK.renderpass.suballocation.simple` of the card is
  `dEQP-VK.renderpasses.renderpass1.suballocation.simple`, with the same 9
  cases. The tree also has `mustpass/main/vk-default/renderpass.txt`
  with the old names, which `vk-default.txt` does not list. The first
  case list was taken from it, and `deqp-vk` ran 0 cases for each name
  (`Passed: 0/0`). The case list is now taken by the new name.
- **F2. The guest driver has no 24-bit depth format.** Four cases of
  the render pass baseline are not supported for that reason. This is a
  fact of Mesa's driver for the AGX, not of the model.
- **F3. The cause of R2.** Mesa's driver gives a render pass
  `util_last_bit(viewMask)` layers, so a view mask of 1 gives one layer,
  and a render pass of one layer is not layered (`hk_cmd_draw.c`). A render
  pass that is not layered stores through the view's end-of-tile PBE of
  usage `HK_DESC_USAGE_BG_EOT`, whose dimension is always `2D`
  (`translate_image_view_type`), but whose layer count is the view's
  (`pack_pbe`: `cfg.layers = layers`). So the PBE names dimension 2 with
  the 4, 6, 10 or 32 layers of the test's view, and the renderer refuses
  it. Its address is the view's first layer. The hardware renders one
  layer on dimension `2D`, so the fix is to read such a PBE as a target
  of its first layer, with the layer count ignored, and to load it the
  same way. This card does not build it. With it, the 4 failing cases
  meet nothing that this baseline shows.
- **F4. The seam cannot tell one render job from two.** vmlab-hv logs only
  the first vertex and fragment job of the machine. The facts of Mesa
  above say the two command buffers are two control streams. The seam
  proves the samples, not the number of jobs.

## What is left

- R2 by F3: a PBE of dimension `2D` with more than one layer as its
  first layer.
- R1: a draw with no fragment shader.

## Commands

```sh
# on helios, as vmlab, in the checkout of the branch
bash hv/docs/plans/phase-asahi/measure/gz26c/run.sh assets
bash hv/docs/plans/phase-asahi/measure/gz26c/run.sh seam
bash hv/docs/plans/phase-asahi/measure/gz26c/run.sh renderpass
bash hv/docs/plans/phase-asahi/measure/gz26c/run.sh multiview
```

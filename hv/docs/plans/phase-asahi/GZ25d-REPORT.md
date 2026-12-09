---
slug: phase-asahi-gz25d
kind: verification
created: 2026-12-10
card: 1911
---

# GZ25d of phase asahi GS3: a depth bias on a 16-bit depth buffer, a draw with no fragment shader, and a read of an unstored attachment

R2, R3 and F3 of `GZ25c-REPORT.md`, the read of the tile of an attachment
that is not stored from its "What this card did not do", and the occlusion
baseline again. Codes `F1` to `F4` are new and belong to this report. Mesa
at `mesa-26.3.1` (commit `fec8830e`) and VK-GL-CTS at
`opengl-es-cts-3.2.14.1` (commit `067e8832`), as in GZ25c. No Apple file
is in the repo or in CI (C2). Measured on helios on 2026-12-10 in the work
folder `/home/vmlab/src/stc/b1911`, at `27306584f`, on `renderD129` (RADV's
ICD alone, guest RAM as a udmabuf) under C2's lock. The trimmed output is
in `measure/gz25d/logs/`.

## The result in short

- **Baseline: 432 cases, 432 pass, none fail, none crashed** (286 passed
  at GZ25c). vmlab-hv logged no refusal in any case.
- **R2 is fixed.** A depth bias on a 16-bit depth buffer is the
  hardware's integer formula, an offset in depth units, which the host
  takes as `VK_EXT_depth_bias_control`'s float representation.
- **R3 is fixed.** A draw with no fragment shader runs as a host pipeline
  of the vertex stage alone, so its depth test, its depth writes and its
  occlusion query count.
- **F3 of GZ25c is proved**: both `no_attachments_*` cases pass, the
  multisampled one too.
- **A draw that reads the tile of an attachment the job does not store**
  runs with a host attachment that is not written back.

## What this card changed

In `vmlab-hv-devices/src/apple/agx`:

- **The depth bias of a 16-bit depth buffer** (`draw.rs`, `depth_bias`;
  `zs.rs`, `DepthBias::integer`). `draw::depth_bias` no longer refuses it.
  The entry of the job's array is read as before and marked `integer`
  when the depth buffer is `Unorm16`. The renderer (`vulkan.rs`) enables
  `VK_EXT_depth_bias_control` where the device has `floatRepresentation`,
  and records each draw's bias with `vkCmdSetDepthBias2EXT`: an integer
  bias with `VK_DEPTH_BIAS_REPRESENTATION_FLOAT_EXT` (r = 1) and
  `depthBiasExact` where the device has it, every other bias with
  `LEAST_REPRESENTABLE_VALUE_FORMAT`, the meaning of `vkCmdSetDepthBias`.
  A device without the float representation refuses an integer bias by
  name before the job runs.
- **A draw with no fragment shader** (`draw.rs`, `Shader::none`). A draw
  whose PPP state has no `Fragment shader` takes a shader of no program,
  one for the plan. `draw_pipeline` makes no fragment module for it,
  `pipeline_of` gives the pipeline the vertex stage alone, and its colour
  write mask is 0. Its uniform buffer is 16 bytes of zero, in a set that no
  stage reads, as a descriptor's range may not be 0.
- **A read of the tile of an unstored attachment** (`draw.rs`,
  `Shader::unstored`, `Plan::unstored_reads`). A fragment shader's
  `ld_tile` of a tile offset that no stored attachment has reads the render
  target number that its own `st_tile` of that offset was given
  (`background::discard_map`, GZ25c). Such a read is no longer refused.
  The shader lists the number with the class of its writes. The renderer
  makes an attachment for each such number: the render area, the job's
  samples and layers, `R16G16B16A16_SFLOAT` for a float class, and
  `R32G32B32A32_UINT` or `_SINT` for an integer class. It is cleared to
  zero before the background program and never copied back. A read of an
  unmapped offset that the program does not write is still refused by
  name (`reads render target N, which the job does not store and the
  program does not write`).

The tests:

- `render_tests.rs`,
  `a_depth_bias_on_a_16_bit_depth_buffer_moves_the_depth_by_its_constant`:
  the blended scene into a 16-bit depth buffer, both draws biased by an
  entry of 4096 / 2^15 = 0.125. Every sure pixel stores its triangle's
  depth plus 0.125 within one step of 16 bits (2,510 biased pixels of
  4,786 checked), and the cleared pixels store 1. It replaces
  `a_depth_bias_on_a_16_bit_depth_buffer_is_refused_by_name`.
- `a_draw_with_no_fragment_shader_counts_its_samples_and_writes_no_colour`:
  the triangle scene's PPP record with no fragment shader. The counting
  query of the quad on the left half adds its 3,500 samples, the triangle
  outside the frame adds 0, and the target keeps the clear colour.
- `a_draw_with_no_fragment_shader_writes_its_depth`: the blended scene
  with no fragment shader. The stored depth buffer holds each front
  triangle's depth exactly, and every pixel keeps the clear colour.
- `a_draw_that_blends_into_an_unstored_attachment_runs_and_stores_its_depth`:
  the blended scene, whose fragment shader blends over the tile
  (`ld_tile`), with an end-of-tile program that is a `stop` alone. Both
  draws run, the stored depth buffer is exact, and no byte of the target's
  memory changes.
- `probe_set_tests.rs`,
  `the_shader_of_no_program_and_the_unstored_reads_of_a_plan`: the plan's
  view of `Shader::none` and of `Plan::unstored_reads`, without a device.

## Proofs

- **lavapipe** (`hv/docs/plans/phase-asahi/measure/gz6/run.sh`'s container
  half, `logs/lavapipe-render-tests.log`, `vulkan-swrast 26.3.1`):
  `apple::agx::render_tests`, 54 passed and 2 failed. The four new render
  tests passed. The 2 failures are the known reads of a corpus file that
  the container does not have (`cdm_tests.rs:1058`), as at GZ25c.
- **Vulkan seam** (`logs/seam-vk.log`): 1 passed, the same counts as at
  GZ25c: 3,500, 0 and 1 for the three queries, 5,250 for the count frame,
  3,500 for the robust frame, and no wrong pixel.
- **GL seam** (`logs/seam-gl.log`): 1 passed, with `nocompress`, `0 of 5
  queries are wrong, 0 of 14000 pixels are wrong` in both frames.
- **Baseline** (`logs/baseline.txt`, `logs/baseline-run.log`): all 432
  cases in one machine in 274 s. Its only `@H` lines are the five
  `INFO` lines of the first case, none a refusal.
- **`just ci::check`** exits 0 on helios at `27306584f`.

## The dEQP baseline

| Group (`occlusion_query.` and) | Cases | Pass | Fail |
|---|---|---|---|
| `basic_conservative`, `basic_precise` | 2 | 2 | 0 |
| `clear_attachments_only` | 1 | 1 | 0 |
| `clear_attachments_with_draw` | 1 | 1 | 0 |
| `copy_reset_results_*` | 48 | 48 | 0 |
| `copy_results_*` | 104 | 104 | 0 |
| `get_create_reset_results_*` | 48 | 48 | 0 |
| `get_reset_results_*` | 76 | 76 | 0 |
| `get_results_*` | 148 | 148 | 0 |
| `no_attachments_multisample`, `no_attachments_single_sample` | 2 | 2 | 0 |
| `stride_max`, `stride_zero` | 2 | 2 | 0 |
| **all** | 432 | 432 | 0 |

No failure is left.

## Findings

- **F1. The integer formula takes the entry as an offset in depth
  units.** Mesa's Vulkan driver (`hk_cmd_draw.c`, `hk_depth_bias_factor`)
  writes the application's constant factor divided by 2^15 for a
  `D16_UNORM` attachment, or by 2^16 when the bias is exact, and sets
  `DRM_ASAHI_RENDER_DBIAS_IS_INT` for that attachment (`hk_queue.c`). The
  quotient is the constant times the least representable value of a
  16-bit depth (or twice it), so the hardware adds the entry itself. The
  host reads it the same way through the float representation, whose r is
  1, whatever format the host gives the depth (a 16-bit depth with a
  stencil is a float depth on the host). Both host drivers have it
  (`lvp_device.c` and `radv_physical_device.c` at Mesa 26.3.1:
  `depthBiasControl`, `floatRepresentation`, `depthBiasExact`).
- **F2. Mesa's GL driver disagrees with its Vulkan driver.**
  `agx_upload_depth_bias` writes the GL units times two for any depth
  format, and `agx_pipe.c` sets the same flag for `Z16_UNORM`, so a GL
  bias on a 16-bit depth buffer would be an offset of 2 depth units for 1
  unit. The model follows the Vulkan driver, which passes the CTS. No GL
  test of this card draws a bias on a 16-bit buffer.
- **F3. The flag follows the depth format, not the render command.**
  The model sets the integer formula for a `Unorm16` depth buffer, as the
  Vulkan driver does for `D16_UNORM`. The driver also sets the flag for
  `VK_DEPTH_BIAS_REPRESENTATION_LEAST_REPRESENTABLE_VALUE_FORCE_UNORM_EXT`
  on a float depth buffer. That case is not modelled: the model does not
  read the flag from the firmware's render command.
- **F4. The unstored attachment and the background program share a number
  only when their tile maps agree.** The background program's write of
  the same offset reaches the new attachment when `discard_map` gives it
  the same render target number, as it does when the pass has one
  unstored attachment. Otherwise the attachment starts at zero. Its
  contents are never stored, so this changes only what the shader reads
  back from it. The baseline does not show whether any of its cases blend
  into an unstored attachment. The path is proved by the lavapipe test
  alone.

## What this card did not do

- The `FORCE_UNORM` representation on a float depth buffer (F3).
- The render tests on RADV (`measure/gz6/run.sh`'s second half). The
  seams and the baseline ran on RADV.

## Commands

```sh
# the agx render tests on lavapipe: the container half of gz6/run.sh, with
# the filter apple::agx::render_tests, from the branch's checkout as vmlab
hv/docs/plans/phase-asahi/measure/gz6/run.sh /home/vmlab/src/stc/b1911/unit
# the seams and the baseline, in b1911 (its cache and assets copied from b1908)
GZ25B_DIR=/home/vmlab/src/stc/b1911 hv/docs/plans/phase-asahi/measure/gz25b/seam.sh
```

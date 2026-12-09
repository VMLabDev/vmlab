---
slug: phase-asahi-gz25c
kind: verification
created: 2026-12-09
card: 1900
---

# GZ25c of phase asahi GS3: the draws of a fragment job that stores no render target

R1 of `GZ25b-REPORT.md`, its F2, and the occlusion baseline again. The
codes are those of `GS1-GPU.md` and `GZ25b-REPORT.md`. Codes `F1` to `F3`
and `R2`, `R3` are new and belong to this report. Mesa at `mesa-26.3.1`
(commit `fec8830e`) and VK-GL-CTS at `opengl-es-cts-3.2.14.1` (commit
`067e8832`), as in GZ25b. No Apple file is in the repo or in CI (C2).
Measured on helios on 2026-12-09 in the work folder
`/home/vmlab/src/stc/b1900`, at `d32d243ce`, on `renderD129` (RADV's ICD
alone, guest RAM as a udmabuf) under C2's lock. The trimmed output is in
`measure/gz25c/logs/`.

## The result in short

- **R1 is fixed.** A fragment job whose end-of-tile program stores no
  render target runs the draws of its stream, so their depth tests and
  occlusion queries count.
- **Baseline: 432 cases, 286 pass, 146 fail, none crashed** (49 passed
  before). Every failure that is left has a refusal of the renderer: 136
  are R2 (a depth bias on a 16-bit depth buffer) and 10 are R3 (a draw
  with no fragment shader).
- **F2 is gone.** The GL seam passes with compressed renderbuffers: the
  read-back's kernel runs, and every pixel is right.

## What this card changed

In `vmlab-hv-devices/src/apple/agx`:

- **`vulkan.rs`, `VulkanRenderer::run`.** A job with no stored target
  returns early only when it has no vertex stream or its program is not
  the guest's, and after the plan of its draws when the plan has none.
  Else it runs as any job: the background program and the draws, with no
  host colour attachment, and with the depth and stencil attachment and
  the host queries of its draws. `Gpu::render` makes a staging buffer of
  at least 16 bytes (Vulkan makes no buffer of 0 bytes).
- **The samples of such a job** (`target::samples_of_locations`): no PBE
  gives them, so they are those of `ppp_multisamplectl`, the default
  locations of 1, 2 or 4 samples, or 1 for 0. Other locations are refused
  by name, as `sample_locations` refuses them. `Gpu::render`,
  `record_and_wait` and `multisampled` take the job's samples as an
  argument now, not from the first target.
- **The tile writes of a draw** (`draw.rs`, `build`). A fragment shader's
  `st_tile` at an offset that no stored target has goes to a render target
  number that no target has, where the host has no attachment, so the
  write is discarded. This is the rule that F3 of `GZ26b-REPORT.md` made
  for the background program, now one function for both
  (`background::discard_map`). Before, such a draw was refused (`no
  render target at tile offset`). An `ld_tile` of such an offset is still
  refused by name (`reads render target N, which the job does not store`).
- **The GL seam** (`gles3_occlusion_queries_on_mesa_asahi_are_read_back`)
  takes the guest's `ASAHI_MESA_DEBUG` from
  `VMLAB_HV_TEST_APPLE_GZ25B_MESA_DEBUG` when it is set (empty for none),
  else `nocompress` as before.

The tests:

- `render_tests.rs`,
  `a_job_that_stores_no_render_target_runs_its_draws_and_counts_their_samples`:
  the triangle scene with an end-of-tile program that names no PBE and is
  a `stop` alone, as Mesa makes for a pass whose attachments are
  `storeOp` DONT_CARE. Two counting queries: the quad on the left half
  counts 3,500 samples, the triangle outside the frame 0, and no byte of
  the target's memory changes.
- `target_tests.rs`,
  `a_job_with_no_target_takes_its_samples_from_its_sample_locations`.

## Proofs

- **lavapipe** (`measure/gz6/run.sh`, in its container): the new render
  test passed. Of the 322 tests of `apple::agx`, 311 passed and 11
  failed, each at the read of a corpus file that the container does not
  have (`cdm_tests.rs:963`, `image_atomic_tests.rs:87`): the run mounts
  the test binary alone. The change does not touch them.
- **RADV on renderD129** (the same script): `apple::agx::render_tests`,
  52 passed, the new test among them.
- **Vulkan seam** (`logs/seam-vk.log`): 1 passed. `gs3-vk oq` printed the
  same counts as at GZ25b: 3,500, 0 and 1 for the three queries, 5,250
  for the count frame, 3,500 for the robust frame, and no wrong pixel.
- **GL seam** (`logs/seam-gl.log`): 1 passed, with `nocompress`.
- **Baseline** (`logs/baseline.txt`, `logs/baseline-run.log`): all 432
  cases in one machine in 279 s, each a start of `deqp-vk`.
  `logs/baseline.txt` holds each case's `@R` line and, for each case with
  one, the first refusal that vmlab-hv logged.

## The dEQP baseline

| Group (`occlusion_query.` and) | Cases | Pass | Fail | R2 | R3 |
|---|---|---|---|---|---|
| `basic_conservative`, `basic_precise` | 2 | 2 | 0 | | |
| `clear_attachments_only` | 1 | 1 | 0 | | |
| `clear_attachments_with_draw` | 1 | 1 | 0 | | |
| `copy_reset_results_*` | 48 | 48 | 0 | | |
| `copy_results_*` | 104 | 72 | 32 | 32 | |
| `get_create_reset_results_*` | 48 | 16 | 32 | 32 | |
| `get_reset_results_*` | 76 | 60 | 16 | 16 | |
| `get_results_*` | 148 | 84 | 64 | 56 | 8 |
| `no_attachments_multisample`, `no_attachments_single_sample` | 2 | 0 | 2 | | 2 |
| `stride_max`, `stride_zero` | 2 | 2 | 0 | | |
| **all** | 432 | 286 | 146 | 136 | 10 |

Every `draw_points` variant passes except `draw_points_no_color_attachments`.
Of the `draw_triangles` variants, 16 pass, the ones whose right answer is
zero (`copy_reset_results_*`). The 144 `Query result verification failed`
and the two `no_attachments_*` failures (`found 0 but expected 8`, `... 2`)
are each a job that the renderer refused, so no query of it counted:

- **R2. A depth bias on a 16-bit depth buffer** (136 failures: every
  `draw_triangles`, `_discard`, `_clear_color`, `_clear_depth` and
  `_no_color_attachments` case whose answer is not zero). The test's
  triangles draw with a depth bias into a `D16_UNORM` attachment, and
  `draw::depth_bias` refuses the bias on a 16-bit depth buffer by name
  (`a depth bias on a 16-bit depth buffer, an integer of the hardware
  whose host unit is the driver's`). The points draw no bias, so they pass.
- **R3. A draw with no fragment shader** (10 failures: the 8
  `draw_points_no_color_attachments` cases and both `no_attachments_*`).
  The pipeline has no fragment output, the driver binds no fragment
  shader, and `draw::plan` refuses the draw (`no fragment shader in the
  PPP state`). A host pipeline of the vertex stage alone would run it.

## Findings

- **F1. R1 had one cause, and the count it hid is right.** With the draws
  run, every case that draws points, and every case that draws triangles
  with no refusal, reads the count dEQP wants, the precise and the
  conservative forms, by `vkGetQueryPoolResults` and by the copy kernel.
- **F2. The compressed read-back works now** (`logs/seam-gl-compressed.log`,
  the GL seam with `ASAHI_MESA_DEBUG` empty). Both frames printed `0 of 5
  queries are wrong, 0 of 14000 pixels are wrong`, and vmlab-hv logged no
  refusal: the compute launch that GZ25b's F2 saw refused (`a USC Shared
  word of layout 0x2f`) runs since GZ18c (#1886). No new fault.
- **F3. A pass with no attachment takes its samples from its sample
  locations.** Only the two `no_attachments_*` cases have such a pass,
  and R3 refuses both first, so the multisampled form is not yet proved
  on the hardware's driver.

## What this card did not do

- **R2 and R3 are not fixed.**
- **A draw that reads the tile of an attachment that is not stored**
  (blending into a DONT_CARE attachment) is still refused by name: it
  needs a host attachment that is not written back.

## Commands

```sh
# the agx tests on lavapipe and on renderD129, as vmlab from the checkout
hv/docs/plans/phase-asahi/measure/gz6/run.sh /home/vmlab/src/stc/b1900/gz6
# the seams and the baseline, in b1900
GZ25B_DIR=/home/vmlab/src/stc/b1900 hv/docs/plans/phase-asahi/measure/gz25b/seam.sh
# F2: the GL seam with compressed renderbuffers
VMLAB_HV_TEST_APPLE_GZ25B_MESA_DEBUG= GZ25B_DIR=/home/vmlab/src/stc/b1900 \
    hv/docs/plans/phase-asahi/measure/gz25b/seam.sh gles3_occlusion_queries
```
